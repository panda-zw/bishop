<script lang="ts">
  import { onMount, onDestroy } from "svelte";
  import { Terminal } from "@xterm/xterm";
  import { FitAddon } from "@xterm/addon-fit";
  import { ImageAddon } from "@xterm/addon-image";
  import "@xterm/xterm/css/xterm.css";
  import { api } from "../api";
  import { terminals, scrollbackKeyFor, type TerminalTab } from "../terminals.svelte";
  import { theme } from "../theme.svelte";
  import { toast } from "../toast.svelte";
  import { bytesToB64, b64ToBytes, fileToB64 } from "../b64";
  import { explainError } from "../errors";
  import Button from "./ui/Button.svelte";

  interface Props { tab: TerminalTab; active: boolean }
  let { tab, active }: Props = $props();

  let container: HTMLDivElement | null = $state(null);
  let term: Terminal | null = null;
  let fit: FitAddon | null = null;
  let ro: ResizeObserver | null = null;
  let resizeTimer: ReturnType<typeof setTimeout> | null = null;
  let dropActive = $state(false);
  /// xterm is created and sized; a session may start once the pane is shown.
  let ready = $state(false);
  let sessionStarted = $state(false);
  let seenReconnectKey = 0;
  let destroyed = false;

  /// Inline preview cap — emitting an iTerm2 escape for a 50 MB image can
  /// stall xterm for seconds. The file still gets saved/uploaded at full size.
  const MAX_INLINE_PREVIEW_BYTES = 5 * 1024 * 1024;
  /// Drop/paste hard cap. Checked from File.size BEFORE reading anything, so a
  /// huge file never gets encoded or sent across IPC.
  const MAX_FILE_BYTES = 50 * 1024 * 1024;

  /// Scrollback ring buffer (raw bytes). Sent to disk periodically and on close.
  const MAX_BYTES = 256 * 1024;
  let scrollbuf = new Uint8Array(0);
  let saveHandle: ReturnType<typeof setInterval> | null = null;
  let dirty = false;

  function appendToBuf(bytes: Uint8Array) {
    if (bytes.length === 0) return;
    const combined = new Uint8Array(scrollbuf.length + bytes.length);
    combined.set(scrollbuf, 0);
    combined.set(bytes, scrollbuf.length);
    scrollbuf = combined.length > MAX_BYTES
      ? combined.slice(combined.length - MAX_BYTES)
      : combined;
    dirty = true;
  }

  const scrollKey = () => scrollbackKeyFor(tab);

  async function flushScrollback() {
    if (!dirty || scrollbuf.length === 0) return;
    try {
      await api.writeScrollback(scrollKey(), bytesToB64(scrollbuf));
      dirty = false;
    } catch (e) {
      console.warn("scrollback save failed", e);
    }
  }

  async function clearHistory() {
    scrollbuf = new Uint8Array(0);
    dirty = false;
    try {
      await api.clearScrollback(scrollKey());
      toast.success("Saved history cleared", "This tab's saved output was removed from this Mac.");
    } catch (e) {
      toast.error("Couldn't clear history", explainError(e).message);
    }
  }

  function fmtRelative(ts: number): string {
    if (!ts) return "";
    const diff = Math.max(0, Math.floor(Date.now() / 1000 - ts));
    if (diff < 60) return `${diff}s ago`;
    if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
    if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
    return new Date(ts * 1000).toLocaleString();
  }

  /// xterm palettes keyed to the app theme. Both define all 16 ANSI colours:
  /// the dark set is tuned for a near-black background, the light set uses
  /// darker hues so text stays readable (>= 4.5:1) on white.
  const XTERM_THEMES = {
    dark: {
      background: "#0a0a0a",
      foreground: "#e5e7eb",
      cursor: "#e5e7eb",
      cursorAccent: "#0a0a0a",
      selectionBackground: "#3b82f655",
      selectionForeground: "#e5e7eb",
      black: "#262626",
      red: "#f87171",
      green: "#4ade80",
      yellow: "#facc15",
      blue: "#60a5fa",
      magenta: "#c084fc",
      cyan: "#22d3ee",
      white: "#d1d5db",
      brightBlack: "#6b7280",
      brightRed: "#fca5a5",
      brightGreen: "#86efac",
      brightYellow: "#fde047",
      brightBlue: "#93c5fd",
      brightMagenta: "#d8b4fe",
      brightCyan: "#67e8f9",
      brightWhite: "#f9fafb",
    },
    light: {
      background: "#ffffff",
      foreground: "#0c1220",
      cursor: "#0c1220",
      cursorAccent: "#ffffff",
      selectionBackground: "#2563eb33",
      selectionForeground: "#0c1220",
      black: "#1f2937",
      red: "#b91c1c",
      green: "#15803d",
      yellow: "#a16207",
      blue: "#1d4ed8",
      magenta: "#7e22ce",
      cyan: "#0e7490",
      white: "#4b5563",
      brightBlack: "#6b7280",
      brightRed: "#dc2626",
      brightGreen: "#16a34a",
      brightYellow: "#b45309",
      brightBlue: "#2563eb",
      brightMagenta: "#9333ea",
      brightCyan: "#0891b2",
      brightWhite: "#111827",
    },
  } as const;

  /// ⌘-shortcuts owned by the app (palette, panels, deploy…). xterm must not
  /// swallow them while the terminal has focus. Ctrl combinations are NOT in
  /// this set — they belong to the shell (Ctrl+K, Ctrl+J, Ctrl+B, tmux prefix).
  const APP_KEYS = new Set(["k", "j", "b", "\\", "d", "r", "e", "t", "1", "2", "3", "4", "5", "6", "7", "8", "9"]);

  async function init() {
    // xterm measures the cell size once, when it opens: load the mono font
    // first or columns come out misaligned. Falls back after a short wait.
    try {
      await Promise.race([
        document.fonts.load(`${terminals.fontSize}px 'Geist Mono Variable'`),
        new Promise(r => setTimeout(r, 1500)),
      ]);
    } catch { /* system mono is fine */ }
    if (!container) return;

    term = new Terminal({
      fontFamily: "'Geist Mono Variable', ui-monospace, SFMono-Regular, Menlo, monospace",
      fontSize: terminals.fontSize,
      theme: XTERM_THEMES[theme.current],
      cursorBlink: true,
      convertEol: false,
      allowProposedApi: true,
      scrollback: 5000,
    });
    fit = new FitAddon();
    term.loadAddon(fit);
    // Inline image rendering for pasted/dropped images (iTerm2 + Sixel + Kitty).
    // Dropping an image into the tab emits an iTerm2 escape after the file path
    // so the user gets a visual confirmation above their command line.
    try { term.loadAddon(new ImageAddon()); } catch {}
    term.open(container);
    try { fit.fit(); } catch {}

    // Returning false hands the key event back to the page, where App.svelte's
    // window handler sees it. Only ⌘ (never Ctrl) is claimed.
    term.attachCustomKeyEventHandler((ev) => {
      if (ev.type === "keydown" && ev.metaKey && !ev.ctrlKey && !ev.altKey && APP_KEYS.has(ev.key.toLowerCase())) {
        return false;
      }
      return true;
    });

    // Keystrokes go to whichever PTY the tab currently owns (it changes on reconnect).
    const encoder = new TextEncoder();
    term.onData((data) => {
      const sid = terminals.byId(tab.id)?.streamId;
      if (!sid) return;
      api.termWrite(sid, bytesToB64(encoder.encode(data))).catch((e) => console.error("write", e));
    });

    // Replay saved scrollback once, for tabs restored from a previous launch.
    try {
      const current = terminals.byId(tab.id);
      if (current?.replayScrollback) {
        const prior = await api.readScrollback(scrollKey());
        terminals.updateTab(tab.id, { replayScrollback: false });
        if (prior.data && term) {
          const bytes = b64ToBytes(prior.data);
          const decoder = new TextDecoder("utf-8", { fatal: false });
          term.write(decoder.decode(bytes));
          const banner =
            `\r\n\x1b[90m── Previous session (${fmtRelative(prior.saved_at)}) ──\x1b[0m\r\n` +
            `\x1b[90m   Reconnecting… running processes from the previous session are not preserved.\x1b[0m\r\n` +
            (tab.target.use_tmux
              ? `\x1b[90m   This host uses tmux — attaching to the existing session if available.\x1b[0m\r\n`
              : "") +
            `\r\n`;
          term.write(banner);
        }
      }
    } catch { /* ignore */ }
    if (destroyed || !term) return;

    ro = new ResizeObserver(() => {
      if (!fit || !term) return;
      try { fit.fit(); } catch {}
      const sid = terminals.byId(tab.id)?.streamId;
      if (sid) scheduleResize(sid);
    });
    ro.observe(container);

    saveHandle = setInterval(flushScrollback, 15000);

    // Paste handler has to run at capture phase so it fires before xterm's
    // internal textarea consumes the event. When the clipboard holds files,
    // we preventDefault + stopPropagation and upload ourselves; otherwise we
    // no-op and xterm's text-paste path runs as usual.
    container.addEventListener("paste", handlePaste, { capture: true });

    seenReconnectKey = terminals.byId(tab.id)?.reconnectKey ?? 0;
    ready = true;
  }

  /// Start (or restart) the PTY for this tab. Listeners are registered by the
  /// store before the backend is asked to start, so nothing is lost.
  async function connect() {
    if (!term || !fit || destroyed) return;
    try { fit.fit(); } catch {}
    const decoder = new TextDecoder("utf-8", { fatal: false });
    try {
      await terminals.connect(
        tab.id,
        term.cols,
        term.rows,
        (bytes) => {
          term?.write(decoder.decode(bytes, { stream: true }));
          appendToBuf(bytes);
        },
        (code) => {
          terminals.updateTab(tab.id, { status: "closed" });
          const note = code && code !== 0 ? `[session ended — exit code ${code}]` : "[session ended]";
          term?.writeln(`\r\n\x1b[90m${note}\x1b[0m`);
          appendToBuf(new TextEncoder().encode(`\r\n${note}\r\n`));
          flushScrollback();
        },
      );
      const sid = terminals.byId(tab.id)?.streamId;
      if (sid && term) scheduleResize(sid);
    } catch {
      // The store recorded status "error" + message; the overlay renders it.
    }
  }

  /// Debounced termResize RPC — ResizeObserver fires on every pixel during a
  /// drag, which would spam the backend with 60+ calls/sec.
  function scheduleResize(streamId: string) {
    if (resizeTimer) clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => {
      if (!term) return;
      api.termResize(streamId, term.cols, term.rows).catch(() => {});
    }, 60);
  }

  // Sessions start lazily: a restored tab doesn't open its SSH session until
  // the panel is actually visible and the tab is the one showing.
  $effect(() => {
    if (!ready || sessionStarted) return;
    if (!(active && terminals.open)) return;
    sessionStarted = true;
    queueMicrotask(() => { void connect(); });
  });

  // "Reconnect" (or re-opening a dead tab) bumps reconnectKey.
  $effect(() => {
    const key = tab.reconnectKey;
    if (!ready || key === seenReconnectKey) return;
    seenReconnectKey = key;
    sessionStarted = true;
    term?.write("\r\n\x1b[90m[reconnecting…]\x1b[0m\r\n");
    queueMicrotask(() => { void connect(); });
  });

  $effect(() => {
    if (active && terminals.open && term && fit) {
      queueMicrotask(() => { try { fit!.fit(); term!.focus(); } catch {} });
    }
  });

  // Re-fit on layout / size / tab-count changes. Removing or adding a tab
  // reshuffles the grid; each surviving pane must re-measure its cell.
  $effect(() => {
    terminals.layout; terminals.maximized; terminals.panelHeight; terminals.tabs.length;
    if (!term || !fit) return;
    queueMicrotask(() => {
      try {
        fit!.fit();
        if (tab.streamId) scheduleResize(tab.streamId);
      } catch {}
    });
  });

  // Swap xterm colors when the app theme flips so already-open terminals
  // don't stay stuck with the old palette.
  $effect(() => {
    const current = theme.current;
    if (!term) return;
    try { term.options.theme = XTERM_THEMES[current]; } catch {}
  });

  // Live font-size changes — re-fit to recompute cols/rows, then push the
  // new geometry to the PTY so wrapping matches what the user sees.
  $effect(() => {
    const size = terminals.fontSize;
    if (!term) return;
    try {
      term.options.fontSize = size;
      queueMicrotask(() => {
        try {
          fit?.fit();
          if (tab.streamId) scheduleResize(tab.streamId);
        } catch {}
      });
    } catch {}
  });

  /// POSIX single-quote quoting — every path we write to the PTY goes through
  /// this so filenames with spaces/specials reach the shell as a single arg.
  function shellQuote(s: string): string {
    return `'${s.split("'").join("'\\''")}'`;
  }

  function extToMime(name: string): string {
    const ext = name.split(".").pop()?.toLowerCase() ?? "";
    if (ext === "png") return "image/png";
    if (ext === "jpg" || ext === "jpeg") return "image/jpeg";
    if (ext === "gif") return "image/gif";
    if (ext === "webp") return "image/webp";
    return "application/octet-stream";
  }

  /// Emit an iTerm2 inline-image escape into the LOCAL xterm (not the PTY).
  /// The remote/local shell never sees this — only xterm's ImageAddon renders
  /// it, giving the user a thumbnail preview above their typed command.
  function previewImageLocally(name: string, b64Data: string, size: number) {
    if (!term || size > MAX_INLINE_PREVIEW_BYTES) return;
    const b64Name = btoa(unescape(encodeURIComponent(name)));
    const esc =
      `\x1b]1337;File=name=${b64Name};size=${size};` +
      `inline=1;height=auto;width=auto;preserveAspectRatio=1:${b64Data}\x07\r\n`;
    term.write(esc);
  }

  /// Types `paths` into the PTY as space-separated shell-quoted args. No
  /// trailing newline — the user reviews and presses Enter themselves.
  function typePathsIntoShell(paths: string[]) {
    const cur = terminals.byId(tab.id);
    if (!cur?.streamId) return;
    const joined = paths.map(shellQuote).join(" ");
    api.termWrite(cur.streamId, bytesToB64(new TextEncoder().encode(joined))).catch((e) => console.error("type", e));
  }

  function fmtMB(bytes: number): string {
    return (bytes / 1_048_576).toFixed(1);
  }

  /// Core pipeline — invoked by both drop and paste. For each file: size
  /// check (before reading), native base64 read, backend upload with a visible
  /// "Uploading…" toast, preview if image, finally type the resulting paths
  /// into the PTY.
  async function processFiles(files: File[]) {
    if (files.length === 0) return;
    if (!terminals.byId(tab.id)?.streamId) {
      toast.warn("Terminal isn't connected", "Wait for the session to start (or reconnect) and try again.");
      return;
    }
    const paths: string[] = [];
    for (const file of files) {
      const filename = file.name || "pasted.bin";
      if (file.size > MAX_FILE_BYTES) {
        toast.error(
          `${filename} is too big to send this way`,
          `${fmtMB(file.size)} MB — the limit is ${MAX_FILE_BYTES / 1_048_576} MB. For larger files, use an SFTP app or scp instead.`,
        );
        continue;
      }
      const progress = toast.push({
        kind: "info",
        title: `Uploading ${filename}…`,
        body: tab.target.local ? "Saving to this Mac" : `Sending ${fmtMB(file.size)} MB to the server`,
      }, 0);
      try {
        const b64 = await fileToB64(file);
        const path = tab.target.local
          ? await api.pasteFileLocal(b64, filename)
          : await api.pasteFileRemote(tab.target, b64, filename);
        paths.push(path);

        const mime = file.type || extToMime(filename);
        if (mime.startsWith("image/")) previewImageLocally(filename, b64, file.size);
        toast.success("Saved", path);
      } catch (e) {
        toast.error(`Couldn't upload ${filename}`, explainError(e).message);
      } finally {
        toast.dismiss(progress);
      }
    }
    if (paths.length > 0) typePathsIntoShell(paths);
  }

  function handleDragOver(e: DragEvent) {
    if (!e.dataTransfer) return;
    // Only claim the event when actual files are being dragged — plain
    // text/URL drags stay with xterm's default behavior.
    const hasFiles = Array.from(e.dataTransfer.items).some(i => i.kind === "file");
    if (!hasFiles) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
    dropActive = true;
  }

  function handleDragLeave(e: DragEvent) {
    // Fires when the pointer leaves the entire pane, not child elements.
    if (e.currentTarget === e.target) dropActive = false;
  }

  async function handleDrop(e: DragEvent) {
    dropActive = false;
    if (!e.dataTransfer) return;
    const files = Array.from(e.dataTransfer.files);
    if (files.length === 0) return;
    e.preventDefault();
    await processFiles(files);
  }

  async function handlePaste(e: ClipboardEvent) {
    if (!e.clipboardData) return;
    const files: File[] = [];
    for (const item of Array.from(e.clipboardData.items)) {
      if (item.kind === "file") {
        const f = item.getAsFile();
        if (f) files.push(f);
      }
    }
    if (files.length === 0) return;
    // Only swallow the paste when files are present — regular text-paste
    // continues to flow into xterm normally.
    e.preventDefault();
    e.stopPropagation();
    await processFiles(files);
  }

  onMount(() => { init(); });
  onDestroy(() => {
    destroyed = true;
    if (ro) ro.disconnect();
    if (saveHandle) clearInterval(saveHandle);
    if (resizeTimer) clearTimeout(resizeTimer);
    if (container) container.removeEventListener("paste", handlePaste, { capture: true } as EventListenerOptions);
    // Detach Tauri listeners so they don't fire into a disposed xterm.
    // The backend PTY stays alive — only `terminals.closeTab` kills it.
    const current = terminals.byId(tab.id);
    try { current?.unlistenOut?.(); } catch {}
    try { current?.unlistenExit?.(); } catch {}
    if (current) terminals.updateTab(tab.id, { unlistenOut: null, unlistenExit: null });
    void flushScrollback();
    term?.dispose();
    term = null;
  });

  const failure = $derived(tab.status === "error" ? explainError(tab.errorMsg ?? "") : null);
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="relative group h-full w-full modal-sunken p-2"
  class:hidden={!active}
  class:drop-active={dropActive}
  ondragover={handleDragOver}
  ondragleave={handleDragLeave}
  ondrop={handleDrop}
>
  <div bind:this={container} class="h-full w-full"></div>

  <button
    type="button"
    class="absolute top-1.5 right-4 z-10 h-6 px-2 rounded-md border border-border bg-card/90 text-[11px] text-muted hover:text-foreground opacity-0 group-hover:opacity-100 focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 transition-opacity"
    onclick={clearHistory}
    aria-label="Clear saved history for this tab"
    title="Delete the output Bishop saved for this tab (it's replayed after a restart)"
  >Clear history</button>

  {#if tab.status === "connecting" && ready && sessionStarted}
    <div class="pointer-events-none absolute left-4 bottom-3 text-[11px] text-muted bg-card/80 border border-border rounded px-2 py-1" role="status">
      Connecting…
    </div>
  {/if}

  {#if failure}
    <div class="absolute inset-x-3 bottom-3 z-10 rounded-md border border-err/40 bg-card shadow-lg p-3 text-xs space-y-2" role="alert">
      <div class="font-medium text-foreground">Couldn't connect to {tab.subtitle || tab.label}</div>
      <div class="text-muted">{failure.message}{failure.hint ? ` ${failure.hint}` : ""}</div>
      {#if failure.raw && failure.raw !== failure.message}
        <details>
          <summary class="cursor-pointer text-muted hover:text-foreground">Show details</summary>
          <pre class="mt-1 max-h-28 overflow-auto font-mono text-[10px] whitespace-pre-wrap text-muted">{failure.raw}</pre>
        </details>
      {/if}
      <div class="flex gap-2">
        <Button size="sm" onclick={() => terminals.reconnect(tab.id)}>Try again</Button>
        <Button size="sm" variant="outline" onclick={() => terminals.closeTab(tab.id)}>Close tab</Button>
      </div>
    </div>
  {:else if tab.status === "closed"}
    <div class="absolute inset-x-3 bottom-3 z-10 flex items-center gap-2 rounded-md border border-border bg-card shadow-lg px-3 py-2 text-xs" role="status">
      <span class="flex-1 text-muted">This session has ended.</span>
      <Button size="sm" onclick={() => terminals.reconnect(tab.id)}>Reconnect</Button>
      <Button size="sm" variant="outline" onclick={() => terminals.closeTab(tab.id)}>Close tab</Button>
    </div>
  {/if}

  {#if dropActive}
    <div class="pointer-events-none absolute inset-2 rounded-md border-2 border-dashed border-accent bg-accent/10 flex items-center justify-center">
      <span class="text-sm text-accent font-medium">Drop to {tab.target.local ? "save locally" : "upload to remote"}</span>
    </div>
  {/if}
</div>

<script lang="ts">
  import { parseAnsi, stripAnsi } from "../ansi";
  import { api, openStream, onLogLine, onLogEnd, type OpenedStream } from "../api";
  import { explainError } from "../errors";
  import { pushCapped } from "../lines";
  import type { StreamEnd } from "../types";
  import Button from "./ui/Button.svelte";

  interface Props {
    projectPath: string;
    env: string;
    service: string;
    accent?: string;
    onClose?: () => void;
  }
  let { projectPath, env, service, accent = "#3b82f6", onClose }: Props = $props();

  let lines = $state<string[]>([]);
  let connecting = $state(true);
  let paused = $state(false);
  let wrap = $state(false);
  let filter = $state("");
  /// Set when the backend says the stream is over (`logs:<id>:end`).
  let ended = $state<StreamEnd | null>(null);
  let startError = $state<string | null>(null);
  /// Lines that arrived while paused — shown again on resume instead of dropped.
  let pending: string[] = [];
  let pendingCount = $state(0);
  let stream: OpenedStream | null = null;
  let viewport: HTMLDivElement | null = null;
  /// Only follow new output while the user is already at the bottom, so
  /// scrolling up to read isn't fought by every incoming line.
  let followTail = true;
  /// Monotonic token — any async callback tied to an older session is ignored.
  let epoch = 0;

  const MAX_LINES = 1000;

  // docker logs --timestamps prefixes each line with RFC3339, e.g.
  //   2026-04-14T19:42:15.123456789Z <rest>
  // Split that off so we can dim it.
  const tsRe = /^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z)\s(.*)$/s;
  function split(line: string): { ts: string; body: string } {
    const m = tsRe.exec(line);
    if (!m) return { ts: "", body: line };
    // Shorten to HH:MM:SS — date isn't useful in a live stream.
    const short = m[1].slice(11, 19);
    return { ts: short, body: m[2] };
  }

  const shown = $derived.by(() => {
    if (!filter.trim()) return lines;
    const q = filter.toLowerCase();
    return lines.filter(l => stripAnsi(l).toLowerCase().includes(q));
  });

  function onScroll() {
    if (!viewport) return;
    followTail = viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight < 24;
  }

  function scrollToEnd() {
    queueMicrotask(() => { if (followTail) viewport?.scrollTo({ top: viewport.scrollHeight }); });
  }

  function ingest(line: string) {
    if (connecting) connecting = false;
    if (paused) {
      pushCapped(pending, [line], MAX_LINES);
      pendingCount = pending.length;
      return;
    }
    pushCapped(lines, [line], MAX_LINES);
    scrollToEnd();
  }

  function togglePause() {
    paused = !paused;
    if (!paused && pending.length > 0) {
      pushCapped(lines, pending, MAX_LINES);
      pending = [];
      pendingCount = 0;
      scrollToEnd();
    }
  }

  async function start() {
    await stop();
    const myEpoch = ++epoch;
    lines = [];
    pending = [];
    pendingCount = 0;
    ended = null;
    startError = null;
    followTail = true;
    connecting = true;
    try {
      const s = await openStream(
        (id) => [
          onLogLine(id, (line) => { if (myEpoch === epoch) ingest(line); }),
          onLogEnd(id, (end) => {
            if (myEpoch !== epoch) return;
            ended = end;
            connecting = false;
          }),
        ],
        (id) => api.startLogStream(projectPath, env, service, id),
      );
      if (myEpoch !== epoch) {
        s.unlisten();
        try { await api.stopLogStream(s.id); } catch {}
        return;
      }
      stream = s;
      // Even with no output yet, settle the pane after a moment.
      setTimeout(() => { if (myEpoch === epoch) connecting = false; }, 1200);
    } catch (e) {
      if (myEpoch === epoch) {
        startError = explainError(e).message;
        connecting = false;
      }
    }
  }

  async function stop() {
    epoch++;
    const s = stream;
    stream = null;
    if (s) {
      s.unlisten();
      try { await api.stopLogStream(s.id); } catch {}
    }
  }

  function clear() { lines = []; }

  $effect(() => {
    projectPath; env; service;
    start();
    return () => { stop(); };
  });
</script>

<div class="border border-border rounded-lg overflow-hidden flex flex-col h-full border-l-[3px] bg-card" style="border-left-color: {accent}">
  <div class="flex items-center gap-2 px-3 h-9 border-b border-border bg-card">
    <span class="text-xs font-mono font-medium">{service}</span>
    <div class="flex-1 mx-2 relative">
      <svg viewBox="0 0 16 16" class="absolute left-2 top-1/2 -translate-y-1/2 w-3 h-3 text-muted pointer-events-none" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
        <circle cx="7" cy="7" r="4.5" />
        <path stroke-linecap="round" d="M10.5 10.5L13.5 13.5" />
      </svg>
      <input
        class="w-full h-7 bg-secondary/40 border border-transparent rounded-md pl-7 pr-2 text-xs font-mono placeholder:text-muted hover:bg-secondary/60 focus:bg-background focus-visible:outline-none focus-visible:border-ring/60 focus-visible:ring-0 transition-colors"
        placeholder="Filter logs"
        aria-label="Filter {service} logs"
        bind:value={filter}
      />
    </div>
    <button
      class="text-[11px] h-6 px-2 rounded-md border border-border hover:bg-secondary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
      onclick={() => (wrap = !wrap)}
      aria-label="Toggle line wrap (currently {wrap ? 'on' : 'off'})"
    >{wrap ? "no-wrap" : "wrap"}</button>
    <button
      class="text-[11px] h-6 px-2 rounded-md border border-border hover:bg-secondary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
      onclick={togglePause}
      aria-label={paused ? "Resume log stream" : "Pause log stream"}
    >{paused ? (pendingCount > 0 ? `resume (${pendingCount} new)` : "resume") : "pause"}</button>
    <button
      class="text-[11px] h-6 px-2 rounded-md border border-border hover:bg-secondary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
      onclick={clear}
      aria-label="Clear log buffer"
    >clear</button>
    {#if onClose}
      <button
        class="text-[11px] h-6 w-6 rounded-md border border-border hover:bg-secondary inline-flex items-center justify-center focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        onclick={onClose}
        aria-label="Close {service} log"
      >✕</button>
    {/if}
  </div>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div
    bind:this={viewport}
    onscroll={onScroll}
    class="flex-1 overflow-auto font-mono text-[11px] leading-[18px] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset"
    tabindex="0"
    role="log"
    aria-label="{service} log output"
    aria-live="off"
  >
    {#if connecting && lines.length === 0}
      <div class="px-3 py-3 space-y-1.5" aria-hidden="true">
        {#each [70, 92, 60, 85, 48, 78] as w, i (i)}
          <div class="flex gap-3">
            <div class="animate-pulse bg-secondary/70 h-3 w-12 rounded-sm shrink-0"></div>
            <div class="animate-pulse bg-secondary/50 h-3 rounded-sm" style="width: {w}%"></div>
          </div>
        {/each}
      </div>
    {:else if startError}
      <div class="px-3 py-4 text-xs font-sans space-y-2">
        <div class="text-err">Couldn't start the log stream. {startError}</div>
        <Button size="sm" variant="outline" onclick={start}>Try again</Button>
      </div>
    {:else if shown.length === 0}
      <div class="px-3 py-4 text-muted text-xs font-sans">
        {filter ? "No lines match your filter." : ended ? "No output was received." : "Waiting for log output…"}
      </div>
    {:else}
      {#each shown as line, i (i)}
        {@const parts = split(line)}
        <div class="flex gap-3 px-3 {i % 2 === 0 ? '' : 'bg-secondary/25'} {wrap ? '' : 'whitespace-nowrap'}">
          {#if parts.ts}
            <span class="text-muted shrink-0 select-none">{parts.ts}</span>
          {/if}
          <span class="{wrap ? 'whitespace-pre-wrap break-all' : 'whitespace-pre'}">{#each parseAnsi(parts.body) as seg, j (j)}{#if seg.cls || seg.color || seg.bold || seg.dim}<span class="{seg.cls ?? ''} {seg.bold ? 'font-semibold' : ''} {seg.dim ? 'opacity-70' : ''}" style={seg.color ? `color:${seg.color}` : undefined}>{seg.text}</span>{:else}{seg.text}{/if}{/each}</span>
        </div>
      {/each}
    {/if}
  </div>
  {#if ended}
    <div class="flex items-center gap-3 px-3 py-1.5 border-t border-border bg-secondary/40 text-xs" role="status">
      <span class={ended.ok ? "text-muted" : "text-warn"}>
        {ended.ok ? "The log stream ended." : "The log stream stopped."}
        {#if ended.message}<span class="text-muted"> {ended.message}</span>{/if}
      </span>
      <Button size="sm" variant="outline" class="ml-auto h-6 px-2" onclick={start}>Reconnect</Button>
    </div>
  {/if}
</div>

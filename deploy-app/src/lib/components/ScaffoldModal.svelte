<script lang="ts">
  import Modal from "./Modal.svelte";
  import Button from "./ui/Button.svelte";
  import { api } from "../api";
  import { toast } from "../toast.svelte";
  import { confirmDialog, confirmDiscard } from "../confirm.svelte";
  import { errText } from "../errors";
  import {
    templates, generateCompose, generateDockerfile, generateDockerignore,
    generateSharedCompose, generateSharedTraefik, generateSharedInitDb,
    type TemplateKind, type ScaffoldContext,
  } from "../templates";

  interface Props {
    projectPath: string;
    appName: string;
    envName: string;
    gitRepo: string | null;
    domain: string | null;
    appPort: number;
    extraContainers: string;
    initialTab?: FileKey;
    onClose: () => void;
    onSaved?: () => void;
  }
  let {
    projectPath, appName, envName, gitRepo, domain, appPort, extraContainers,
    initialTab = "compose", onClose, onSaved,
  }: Props = $props();

  type FileKey = "compose" | "dockerfile" | "dockerignore" | "sharedCompose" | "sharedTraefik" | "sharedInitDb";

  interface FileDef {
    key: FileKey;
    label: string;
    path: string;
    group: "app" | "shared";
  }

  const files: FileDef[] = [
    { key: "compose",       label: "docker-compose.prod.yml", path: ".deploy/infra/docker-compose.prod.yml", group: "app" },
    { key: "dockerfile",    label: "Dockerfile",              path: "Dockerfile",                            group: "app" },
    { key: "dockerignore",  label: ".dockerignore",           path: ".dockerignore",                         group: "app" },
    { key: "sharedCompose", label: "docker-compose.yml",      path: ".deploy/infra/shared/docker-compose.yml",        group: "shared" },
    { key: "sharedTraefik", label: "traefik.yml",             path: ".deploy/infra/shared/traefik/traefik.yml",       group: "shared" },
    { key: "sharedInitDb",  label: "init-databases.sh",       path: ".deploy/infra/shared/init-databases.sh",         group: "shared" },
  ];

  /* svelte-ignore state_referenced_locally */
  let tab = $state<FileKey>(initialTab);
  let kind = $state<TemplateKind>("node-api");
  let content = $state<Record<FileKey, string>>({
    compose: "", dockerfile: "", dockerignore: "",
    sharedCompose: "", sharedTraefik: "", sharedInitDb: "",
  });
  let exists = $state<Record<FileKey, boolean>>({
    compose: false, dockerfile: false, dockerignore: false,
    sharedCompose: false, sharedTraefik: false, sharedInitDb: false,
  });
  let touched = $state<Record<FileKey, boolean>>({
    compose: false, dockerfile: false, dockerignore: false,
    sharedCompose: false, sharedTraefik: false, sharedInitDb: false,
  });
  let loaded = $state(false);
  let loadError = $state<string | null>(null);
  let busy = $state(false);
  /// What each editor held when it was loaded or last saved — used to tell
  /// whether closing would throw work away.
  let baseline = $state<Record<FileKey, string>>({
    compose: "", dockerfile: "", dockerignore: "",
    sharedCompose: "", sharedTraefik: "", sharedInitDb: "",
  });
  /// The port the generated files expose. Editable because Bishop doesn't
  /// store it per environment; seeded from an existing compose file if it has one.
  /* svelte-ignore state_referenced_locally */
  let port = $state(appPort);

  const ctx = $derived<ScaffoldContext>({
    appName, envName, gitRepo, domain, appPort: port, extraContainers,
  });

  const dirty = $derived(!busy && loaded && files.some(f => content[f.key] !== baseline[f.key]));

  async function cancel() {
    if (dirty && !(await confirmDiscard("the edits you made to these files"))) return;
    onClose();
  }

  function defaultFor(k: FileKey, templateKind: TemplateKind): string {
    switch (k) {
      case "compose":       return generateCompose(templateKind, ctx);
      case "dockerfile":    return generateDockerfile(templateKind, ctx);
      case "dockerignore":  return generateDockerignore(templateKind);
      case "sharedCompose": return generateSharedCompose();
      case "sharedTraefik": return generateSharedTraefik();
      case "sharedInitDb":  return generateSharedInitDb();
    }
  }

  async function readExisting(k: FileKey): Promise<string | null> {
    switch (k) {
      case "compose":       return await api.readComposeFile(projectPath);
      case "dockerfile":    return await api.readDockerfile(projectPath);
      case "dockerignore":  return await api.readDockerignore(projectPath);
      case "sharedCompose": return await api.readSharedCompose(projectPath);
      case "sharedTraefik": return await api.readSharedTraefik(projectPath);
      case "sharedInitDb":  return await api.readSharedInitDb(projectPath);
    }
  }

  async function hasFile(k: FileKey): Promise<boolean> {
    switch (k) {
      case "compose":       return await api.hasComposeFile(projectPath);
      case "dockerfile":    return await api.hasDockerfile(projectPath);
      case "dockerignore":  return await api.hasDockerignore(projectPath);
      case "sharedCompose": return (await api.sharedFileStatus(projectPath)).compose;
      case "sharedTraefik": return (await api.sharedFileStatus(projectPath)).traefik;
      case "sharedInitDb":  return (await api.sharedFileStatus(projectPath)).init_db;
    }
  }

  async function writeFile(k: FileKey, body: string): Promise<void> {
    switch (k) {
      case "compose":       return await api.writeComposeFile(projectPath, body);
      case "dockerfile":    return await api.writeDockerfile(projectPath, body);
      case "dockerignore":  return await api.writeDockerignore(projectPath, body);
      case "sharedCompose": return await api.writeSharedCompose(projectPath, body);
      case "sharedTraefik": return await api.writeSharedTraefik(projectPath, body);
      case "sharedInitDb":  return await api.writeSharedInitDb(projectPath, body);
    }
  }

  async function load() {
    loadError = null;
    try {
      // Read existing files first so a port found in them seeds the defaults.
      for (const f of files) {
        const has = await hasFile(f.key);
        exists[f.key] = has;
        if (has) {
          content[f.key] = (await readExisting(f.key)) ?? "";
          touched[f.key] = true;
        }
      }
      const m = /server\.port=(\d{2,5})/.exec(content.compose);
      if (m) port = Number(m[1]);
      for (const f of files) {
        if (!exists[f.key]) content[f.key] = defaultFor(f.key, kind);
        baseline[f.key] = content[f.key];
      }
      loaded = true;
    } catch (e) {
      loadError = errText(e);
    }
  }

  /// Changing the port regenerates files that haven't been edited.
  function changePort(v: number) {
    port = v;
    if (!touched.compose)    content.compose = generateCompose(kind, ctx);
    if (!touched.dockerfile) content.dockerfile = generateDockerfile(kind, ctx);
  }

  function changeTemplate(k: TemplateKind) {
    kind = k;
    // Only regenerate app-level files that haven't been edited; shared files
    // are template-agnostic.
    if (!touched.compose)      content.compose = generateCompose(k, ctx);
    if (!touched.dockerfile)   content.dockerfile = generateDockerfile(k, ctx);
    if (!touched.dockerignore) content.dockerignore = generateDockerignore(k);
  }

  async function saveCurrent() {
    busy = true;
    try {
      await writeFile(tab, content[tab]);
      exists[tab] = true;
      baseline[tab] = content[tab];
      toast.success(`Saved ${files.find(f => f.key === tab)!.label}`);
      onSaved?.();
    } catch (e) {
      toast.error("Couldn't save the file", errText(e));
    } finally {
      busy = false;
    }
  }

  async function saveAllMissing() {
    busy = true;
    let saved = 0;
    try {
      for (const f of files) {
        if (!exists[f.key]) {
          await writeFile(f.key, content[f.key]);
          exists[f.key] = true;
          baseline[f.key] = content[f.key];
          saved++;
        }
      }
      toast.success(`Created ${saved} file${saved === 1 ? "" : "s"}`);
      onSaved?.();
      onClose();
    } catch (e) {
      toast.error("Couldn't save the files", errText(e));
    } finally {
      busy = false;
    }
  }

  async function resetToTemplate() {
    if (content[tab] !== defaultFor(tab, kind)) {
      const ok = await confirmDialog.ask({
        title: "Start this file over?",
        message: "Your edits to this file will be replaced with Bishop's default version. (Nothing is saved to disk until you press Save.)",
        confirmLabel: "Replace with default",
        destructive: true,
      });
      if (!ok) return;
    }
    content[tab] = defaultFor(tab, kind);
    touched[tab] = false;
  }

  function onKeydown(e: KeyboardEvent) {
    const target = e.target as HTMLTextAreaElement;
    if (e.key === "Enter") {
      const { value, selectionStart: start } = target;
      const lineStart = value.lastIndexOf("\n", start - 1) + 1;
      const match = value.slice(lineStart, start).match(/^\s*/);
      const indent = match ? match[0] : "";
      if (indent) {
        e.preventDefault();
        const before = value.slice(0, start);
        const after = value.slice(target.selectionEnd);
        content[tab] = before + "\n" + indent + after;
        queueMicrotask(() => {
          target.selectionStart = target.selectionEnd = start + 1 + indent.length;
        });
      }
    } else if (e.key === "Tab" && !e.shiftKey) {
      // Tab indents. Shift+Tab is left alone so keyboard users can leave the editor.
      e.preventDefault();
      const { value, selectionStart: start, selectionEnd: end } = target;
      content[tab] = value.slice(0, start) + "  " + value.slice(end);
      queueMicrotask(() => {
        target.selectionStart = target.selectionEnd = start + 2;
      });
    }
  }

  const missingCount = $derived(files.filter(f => !exists[f.key]).length);
  const appFiles = $derived(files.filter(f => f.group === "app"));
  const sharedFiles = $derived(files.filter(f => f.group === "shared"));

  $effect(() => { load(); });
</script>

<Modal title="Deployment files — {appName}" wide {onClose} {dirty}>
  <div class="flex h-[70vh]">
    <!-- Left column: template picker + file list -->
    <div class="w-64 shrink-0 border-r border-border bg-card flex flex-col overflow-auto">
      <div class="px-4 pt-4 pb-2 text-[10px] font-semibold uppercase tracking-widest text-muted">What kind of app is it?</div>
      <div class="px-2 space-y-0.5">
        {#each templates as t (t.kind)}
          <button
            type="button"
            class="w-full text-left px-2 py-1.5 rounded-md text-sm transition-colors
              {kind === t.kind ? 'bg-secondary text-foreground' : 'text-muted hover:text-foreground hover:bg-secondary/60'}"
            onclick={() => changeTemplate(t.kind)}
          >
            <div class="font-medium">{t.label}</div>
            <div class="text-[11px] text-muted leading-snug">{t.languageHint}</div>
          </button>
        {/each}
      </div>

      <div class="px-4 pt-3 pb-1">
        <label class="block text-[11px] text-muted" for="scaffold-port">Port your app listens on</label>
        <input
          id="scaffold-port"
          type="number"
          min="1"
          max="65535"
          class="mt-1 w-24 h-8 rounded-md border border-input bg-background px-2 text-xs font-mono"
          value={port}
          onchange={(e) => changePort(Number((e.currentTarget as HTMLInputElement).value) || 3000)}
        />
      </div>

      <div class="px-4 pt-4 pb-2 text-[10px] font-semibold uppercase tracking-widest text-muted">Your app's files</div>
      <div class="px-2 space-y-0.5">
        {#each appFiles as f (f.key)}
          <button
            type="button"
            class="w-full flex items-center gap-2 px-2 py-1.5 rounded-md text-sm transition-colors
              {tab === f.key ? 'bg-secondary text-foreground' : 'text-muted hover:text-foreground hover:bg-secondary/60'}"
            onclick={() => (tab = f.key)}
          >
            <span class="w-1.5 h-1.5 rounded-full {exists[f.key] ? 'bg-ok' : 'bg-warn'}"></span>
            <span class="flex-1 truncate">{f.label}</span>
            <span class="text-[10px] text-muted">{exists[f.key] ? "exists" : "new"}</span>
          </button>
        {/each}
      </div>

      <div class="px-4 pt-5 pb-2 text-[10px] font-semibold uppercase tracking-widest text-muted">
        Shared by all apps on the server
      </div>
      <div class="px-2 space-y-0.5">
        {#each sharedFiles as f (f.key)}
          <button
            type="button"
            class="w-full flex items-center gap-2 px-2 py-1.5 rounded-md text-sm transition-colors
              {tab === f.key ? 'bg-secondary text-foreground' : 'text-muted hover:text-foreground hover:bg-secondary/60'}"
            onclick={() => (tab = f.key)}
          >
            <span class="w-1.5 h-1.5 rounded-full {exists[f.key] ? 'bg-ok' : 'bg-warn'}"></span>
            <span class="flex-1 truncate">{f.label}</span>
            <span class="text-[10px] text-muted">{exists[f.key] ? "exists" : "new"}</span>
          </button>
        {/each}
      </div>

      <div class="mt-auto p-3 border-t border-border">
        <div class="text-[11px] text-muted leading-snug">
          Files marked <span class="text-warn">new</span> don't exist yet. Save them one at a time, or
          use "Create all missing" below to write them all with these defaults.
        </div>
      </div>
    </div>

    <!-- Right column: editor -->
    <div class="flex-1 flex flex-col min-w-0">
      <div class="flex items-center justify-between px-4 h-10 border-b border-border">
        <div class="text-xs font-mono text-muted">
          {files.find(f => f.key === tab)?.path}
        </div>
        <button
          type="button"
          class="text-[11px] text-muted hover:text-foreground underline underline-offset-4"
          onclick={resetToTemplate}
          disabled={busy}
          title="Discard edits and go back to Bishop's default version of this file"
        >start over from default</button>
      </div>

      {#if loadError}
        <div class="flex-1 flex flex-col items-center justify-center gap-3 p-6 text-center" role="alert">
          <div class="text-sm font-medium">Couldn't read the project's files</div>
          <div class="text-xs text-muted max-w-sm">{loadError}</div>
          <Button size="sm" variant="outline" onclick={load}>Try again</Button>
        </div>
      {:else if !loaded}
        <div class="flex-1 flex items-center justify-center text-xs text-muted" role="status">Loading…</div>
      {:else}
        <textarea
          class="flex-1 w-full resize-none bg-background text-foreground font-mono text-[12px] leading-[18px] px-4 py-3 outline-none border-0 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60"
          bind:value={content[tab]}
          oninput={() => (touched[tab] = true)}
          onkeydown={onKeydown}
          spellcheck="false"
          aria-label={files.find(f => f.key === tab)?.label}
        ></textarea>
        <div class="px-4 py-1 border-t border-border text-[10px] text-muted">
          Tab indents. Press Shift+Tab to move out of the editor.
        </div>
      {/if}
    </div>
  </div>

  {#snippet footer()}
    <Button size="sm" variant="outline" onclick={cancel} disabled={busy}>Cancel</Button>
    <Button size="sm" variant="outline" onclick={saveCurrent} disabled={busy || !loaded}>
      Save {files.find(f => f.key === tab)?.label}
    </Button>
    <Button size="sm" onclick={saveAllMissing} disabled={busy || !loaded || missingCount === 0}>
      {busy ? "Saving…" : missingCount === 0 ? "Everything exists" : `Create all missing (${missingCount})`}
    </Button>
  {/snippet}
</Modal>

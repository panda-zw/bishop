<script lang="ts">
  import { app } from "../stores.svelte";
  import { api } from "../api";
  import { getVersion } from "@tauri-apps/api/app";
  import { errText } from "../errors";
  import { theme } from "../theme.svelte";
  import { confirmDialog } from "../confirm.svelte";
  import { toast } from "../toast.svelte";
  import Modal from "./Modal.svelte";
  import Button from "./ui/Button.svelte";
  import { monitor } from "../monitor.svelte";

  interface Props { onClose: () => void }
  let { onClose }: Props = $props();

  let opStatus = $state<{ installed: boolean; signed_in: boolean } | null>(null);
  let version = $state("");
  $effect(() => { getVersion().then(v => (version = v)).catch(() => {}); });

  const remove = (path: string) => app.removeProject(path);

  async function refreshOp() {
    try { opStatus = await api.opStatus(); } catch { opStatus = { installed: false, signed_in: false }; }
  }

  let scriptStatus = $state<Record<string, boolean>>({});
  async function refreshScriptStatus() {
    const next: Record<string, boolean> = {};
    for (const p of app.projects) {
      try { next[p.path] = await api.hasLocalDeployScript(p.path); }
      catch { next[p.path] = false; }
    }
    scriptStatus = next;
  }

  async function installScript(path: string) {
    try {
      await api.installDeployScript(path);
      toast.success("Deploy script installed");
      await refreshScriptStatus();
    } catch (e) {
      toast.error("Couldn't install the deploy script", errText(e));
    }
  }

  $effect(() => { refreshOp(); refreshScriptStatus(); });
</script>

<Modal title="Settings" {onClose}>
  <div class="p-5 space-y-6">
    <section class="space-y-2.5">
      <h3 class="text-xs font-semibold uppercase tracking-wider text-muted">Projects</h3>
      {#if app.projects.length === 0}
        <div class="text-xs text-muted">No projects yet. Add one from the sidebar.</div>
      {:else}
        <div class="space-y-1.5">
          {#each app.projects as p (p.path)}
            <div class="flex items-center gap-3 px-3 py-2 border border-border rounded-md bg-card">
              <div class="flex-1 min-w-0">
                <div class="text-sm font-medium">{p.name}</div>
                <div class="text-xs text-muted font-mono truncate mt-0.5">{p.path}</div>
                {#if p.error}
                  <div class="text-[11px] mt-1 text-warn" title={p.error}>Settings couldn't be read: {p.error}</div>
                {/if}
                <div class="text-[11px] mt-1 flex items-center gap-1.5">
                  <span class="inline-block w-1.5 h-1.5 rounded-full {scriptStatus[p.path] ? 'bg-ok' : 'bg-warn'}" aria-hidden="true"></span>
                  <span class="text-muted">
                    {scriptStatus[p.path] ? "Project has its own copy of the deploy script" : "Using Bishop's built-in deploy script"}
                  </span>
                </div>
              </div>
              <Button size="sm" variant="outline" onclick={() => installScript(p.path)}>
                {scriptStatus[p.path] ? "Reinstall script" : "Add script to project"}
              </Button>
              <Button size="sm" variant="ghost" class="text-err hover:text-err hover:bg-err/10" onclick={() => remove(p.path)}>Remove</Button>
            </div>
          {/each}
        </div>
      {/if}
    </section>

    <section class="space-y-2.5">
      <h3 class="text-xs font-semibold uppercase tracking-wider text-muted">1Password</h3>
      {#if !opStatus}
        <div class="text-xs text-muted">Checking…</div>
      {:else if !opStatus.installed}
        <div class="text-xs">
          <span class="text-err font-medium">Not installed.</span>
          <span class="text-muted">Install the 1Password command-line tool (<span class="font-mono text-foreground">op</span>) if you want to fill app settings from 1Password.</span>
        </div>
      {:else if !opStatus.signed_in}
        <div class="text-xs">
          <span class="text-warn font-medium">Installed, not signed in.</span>
          <span class="text-muted">Sign in from a Bishop terminal tab by typing <span class="font-mono text-foreground">op signin</span>.</span>
        </div>
      {:else}
        <div class="text-xs text-ok">
          Signed in. In App settings, choose "from 1Password" and paste a secret reference (it starts with <span class="font-mono">op://</span>).
        </div>
      {/if}
      <Button size="sm" variant="ghost" class="text-muted" onclick={refreshOp}>Re-check</Button>
    </section>

    <section class="space-y-2.5">
      <h3 class="text-xs font-semibold uppercase tracking-wider text-muted">Alerts</h3>
      <label class="flex items-start gap-3 cursor-pointer">
        <button
          type="button"
          role="switch"
          aria-checked={monitor.alertsOn}
          aria-labelledby="alerts-label"
          aria-describedby="alerts-desc"
          class="mt-0.5 relative w-8 h-[18px] rounded-full shrink-0 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50
            {monitor.alertsOn ? 'bg-accent' : 'bg-secondary border border-border'}"
          onclick={() => (monitor.alertsOn = !monitor.alertsOn)}
        >
          <span class="absolute top-[2px] w-3.5 h-3.5 rounded-full bg-white shadow transition-[left] {monitor.alertsOn ? 'left-[16px]' : 'left-[2px]'}" aria-hidden="true"></span>
        </button>
        <span>
          <span id="alerts-label" class="text-sm block">Tell me when an app goes down</span>
          <span id="alerts-desc" class="text-xs text-muted block mt-0.5 leading-relaxed">
            A macOS notification when an app stops or keeps restarting, a server can't be reached, or a disk is
            nearly full, and again when it's fixed. Only while Bishop is open (the menu bar counts).
          </span>
        </span>
      </label>
    </section>

    <section class="space-y-2.5">
      <h3 class="text-xs font-semibold uppercase tracking-wider text-muted">Appearance</h3>
      <div class="flex gap-2">
        <Button size="sm" variant={theme.current === 'dark' ? 'default' : 'outline'} onclick={() => theme.set('dark')}>Dark</Button>
        <Button size="sm" variant={theme.current === 'light' ? 'default' : 'outline'} onclick={() => theme.set('light')}>Light</Button>
      </div>
    </section>

    <section class="space-y-2.5">
      <h3 class="text-xs font-semibold uppercase tracking-wider text-muted">Keyboard shortcuts</h3>
      <div class="text-xs grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5">
        <kbd class="font-mono text-muted">⌘K</kbd><span>Command palette</span>
        <kbd class="font-mono text-muted">⌘D</kbd><span>Deploy</span>
        <kbd class="font-mono text-muted">⌘R</kbd><span>Restart</span>
        <kbd class="font-mono text-muted">⌘E</kbd><span>App settings (.env)</span>
        <kbd class="font-mono text-muted">⌘T</kbd><span>Open terminal for this env</span>
        <kbd class="font-mono text-muted">⌘B</kbd><span>Collapse / expand sidebar</span>
        <kbd class="font-mono text-muted">⌘J</kbd><span>Toggle terminal panel</span>
        <kbd class="font-mono text-muted">⌘\</kbd><span>Maximize / restore terminal</span>
        <kbd class="font-mono text-muted">⌘1–9</kbd><span>Switch terminal tab (or environment)</span>
        <kbd class="font-mono text-muted">⌘0</kbd><span>Monitoring</span>
      </div>
    </section>

    <section class="space-y-2.5">
      <h3 class="text-xs font-semibold uppercase tracking-wider text-muted">About</h3>
      <div class="text-xs text-muted">
        Bishop {version ? `v${version}` : ""} — puts your apps on servers you own.
        (Under the hood it uses the <span class="font-mono text-foreground">./deploy</span> command-line tool.)
      </div>
    </section>
  </div>
</Modal>

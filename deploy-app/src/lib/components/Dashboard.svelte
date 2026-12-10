<script lang="ts">
  import { app, dashActions } from "../stores.svelte";
  import { api } from "../api";
  import type { Container } from "../types";
  import ContainerList from "./ContainerList.svelte";
  import LogViewer from "./LogViewer.svelte";
  import EnvVarsModal from "./EnvVarsModal.svelte";
  import HistoryModal from "./HistoryModal.svelte";
  import MetricsPanel from "./MetricsPanel.svelte";
  import EditRemoteModal from "./EditRemoteModal.svelte";
  import ScaffoldModal from "./ScaffoldModal.svelte";
  import Button from "./ui/Button.svelte";
  import { confirmDialog } from "../confirm.svelte";
  import { toast } from "../toast.svelte";
  import { explainError, errText, type ExplainedError } from "../errors";
  import { network } from "../network.svelte";
  import { menuKeys } from "../menu";

  const PALETTE = ["#3b82f6", "#22c55e", "#f59e0b", "#ef4444", "#a855f7", "#06b6d4", "#ec4899"];

  let containers = $state<Container[]>([]);
  let selected = $state<Set<string>>(new Set());
  let error = $state<ExplainedError | null>(null);
  let loading = $state(false);
  /// Re-selecting the first container only happens once per (project, env), so
  /// closing a log pane stays closed across the 5 s refresh.
  let autoSelected = false;
  /// A refresh is already waiting on the server — don't pile up SSH calls.
  let refreshing = false;
  let showMetrics = $state(false);
  let restartingName = $state<string | null>(null);
  let setupOpen = $state(false);

  /// Close a dropdown when clicking outside its root.
  function closeOnClickOutside(node: HTMLElement, cb: () => void) {
    const handler = (e: MouseEvent) => {
      if (!node.contains(e.target as Node)) cb();
    };
    document.addEventListener("mousedown", handler);
    return { destroy() { document.removeEventListener("mousedown", handler); } };
  }
  /// Monotonic token so in-flight refreshes tied to a stale (project, env) combo get ignored.
  let epoch = 0;

  async function restartOne(name: string) {
    const proj = app.activeProject; const env = app.activeEnv;
    if (!proj || !env) return;
    const ok = await confirmDialog.ask({
      title: `Restart ${name}?`,
      message: "The container will stop and restart. In-flight requests may be dropped.",
      confirmLabel: "Restart",
      destructive: true,
    });
    if (!ok) return;
    restartingName = name;
    try {
      await api.restartService(proj.path, env.name, name);
      await refresh(proj.path, env.name, epoch);
      toast.success(`Restarted ${name}`);
    } catch (e) {
      toast.error("Restart failed", errText(e));
    } finally {
      restartingName = null;
    }
  }
  let pollHandle: ReturnType<typeof setInterval> | null = null;

  const selectedList = $derived(Array.from(selected));

  function accentFor(name: string) {
    const idx = selectedList.indexOf(name);
    return PALETTE[idx >= 0 ? idx % PALETTE.length : 0];
  }

  function toggleSelected(name: string) {
    const next = new Set(selected);
    if (next.has(name)) next.delete(name); else next.add(name);
    selected = next;
  }

  async function refresh(projectPath: string, envName: string, myEpoch: number) {
    if (refreshing) return;
    refreshing = true;
    try {
      const data = await api.getContainers(projectPath, envName);
      if (myEpoch !== epoch) return;  // stale response — discard
      containers = data;
      error = null;
      if (!autoSelected && data.length > 0) {
        autoSelected = true;
        selected = new Set([data[0].name]);
      }
    } catch (e) {
      if (myEpoch !== epoch) return;
      error = explainError(e);
    } finally {
      refreshing = false;
      if (myEpoch === epoch) loading = false;
    }
  }

  function retryNow() {
    const proj = app.activeProject; const env = app.activeEnv;
    if (!proj || !env) return;
    loading = containers.length === 0;
    void refresh(proj.path, env.name, epoch);
  }

  /// Skip a poll while the window is hidden or offline.
  function pollTick(projectPath: string, envName: string, myEpoch: number) {
    if (document.hidden || !network.online) return;
    void refresh(projectPath, envName, myEpoch);
  }

  const deploying = $derived(dashActions.deploying);

  $effect(() => {
    const proj = app.activeProject;
    const env = app.activeEnv;
    // Invalidate any pending responses from a previous (project, env).
    const myEpoch = ++epoch;
    if (pollHandle) { clearInterval(pollHandle); pollHandle = null; }
    containers = [];
    selected = new Set();
    error = null;
    autoSelected = false;
    refreshing = false;
    if (!proj || !env) { loading = false; return; }
    loading = true;
    refresh(proj.path, env.name, myEpoch);
    pollHandle = setInterval(() => pollTick(proj.path, env.name, myEpoch), 5000);
    const onVisible = () => { if (!document.hidden) pollTick(proj.path, env.name, myEpoch); };
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      if (pollHandle) clearInterval(pollHandle);
      document.removeEventListener("visibilitychange", onVisible);
    };
  });

  /// Rows for the log panes: one column for 1–2 panes, two columns beyond that,
  /// each pane keeping a readable minimum height (the section scrolls).
  const logGrid = $derived.by(() => {
    const n = selectedList.length;
    const cols = n <= 2 ? 1 : 2;
    const rows = Math.ceil(n / cols);
    return `grid-template-columns: repeat(${cols}, minmax(0, 1fr)); grid-template-rows: repeat(${rows}, minmax(180px, 1fr));`;
  });
</script>

{#if !app.activeProject}
  {@const firstTime = app.projects.length === 0}
  <div class="flex-1 flex items-center justify-center p-10 overflow-auto">
    <div class="max-w-md text-center space-y-6">
      <div class="mx-auto w-14 h-14 rounded-xl border border-border bg-card flex items-center justify-center shadow-sm">
        <svg viewBox="0 0 24 24" class="w-7 h-7 text-primary" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
          <path stroke-linecap="round" stroke-linejoin="round" d="M3 7.5l9-4.5 9 4.5M3 7.5l9 4.5 9-4.5M3 7.5v9l9 4.5M21 7.5v9l-9 4.5M12 12v9"/>
        </svg>
      </div>
      {#if app.loadError}
        <div class="space-y-3 text-left rounded-lg border border-err/40 bg-err/5 p-4" role="alert">
          <h2 class="text-sm font-semibold">Bishop couldn't read your project list</h2>
          <p class="text-xs text-muted leading-relaxed">
            Your projects are still on disk, but Bishop's settings file couldn't be opened.
            Nothing has been deleted. Try again, and if it keeps happening, restart Bishop.
          </p>
          <details class="text-xs">
            <summary class="cursor-pointer text-muted hover:text-foreground">Show details</summary>
            <pre class="mt-1 max-h-32 overflow-auto font-mono text-[11px] whitespace-pre-wrap text-muted">{app.loadError}</pre>
          </details>
          <Button size="sm" onclick={() => app.loadProjects()}>Try again</Button>
        </div>
      {:else}
        <div class="space-y-2">
          <h2 class="text-lg font-semibold tracking-tight">
            {firstTime ? "Welcome to Bishop" : "Select a project"}
          </h2>
          <p class="text-sm text-muted leading-relaxed">
            {#if firstTime}
              Bishop puts your apps on servers you own. Take the 5-step tour to publish a
              sample Next.js app in about 15 minutes, or set up a project you already have.
            {:else}
              Pick a project from the sidebar, or add another one.
            {/if}
          </p>
        </div>
        <div class="flex flex-col sm:flex-row items-stretch sm:items-center justify-center gap-2">
          {#if firstTime}
            <Button size="md" onclick={() => (dashActions.showOnboarding = true)}>
              Take the tour
            </Button>
            <Button size="md" variant="outline" onclick={() => dashActions.openInit()}>
              Set up my own project
            </Button>
          {:else}
            <Button size="md" onclick={() => dashActions.openInit()}>Set up another project</Button>
            <Button size="md" variant="outline" onclick={() => dashActions.openSettings()}>Open settings</Button>
          {/if}
        </div>
        {#if firstTime}
          <p class="text-[11px] text-muted">
            You can re-open the tour any time from the command palette (⌘K).
          </p>
        {/if}
      {/if}
    </div>
  </div>
{:else if app.activeProject.error}
  <div class="flex-1 flex items-center justify-center p-10 overflow-auto">
    <div class="max-w-md w-full space-y-4 rounded-lg border border-warn/40 bg-warn/5 p-5" role="alert">
      <div>
        <h2 class="text-base font-semibold tracking-tight">{app.activeProject.name} needs attention</h2>
        <p class="text-xs text-muted mt-1 font-mono truncate">{app.activeProject.path}</p>
      </div>
      <p class="text-sm text-muted leading-relaxed">
        Bishop couldn't read this project's deployment settings, so its environments aren't shown.
        If you moved or deleted the folder, remove it from Bishop and add it again from its new place.
      </p>
      <details class="text-xs">
        <summary class="cursor-pointer text-muted hover:text-foreground">Show details</summary>
        <pre class="mt-1 max-h-32 overflow-auto font-mono text-[11px] whitespace-pre-wrap text-muted">{app.activeProject.error}</pre>
      </details>
      <div class="flex gap-2">
        <Button size="sm" variant="outline" onclick={() => app.loadProjects()}>Check again</Button>
        <Button size="sm" variant="destructive" onclick={() => app.removeProject(app.activeProject!.path)}>Remove from Bishop</Button>
      </div>
    </div>
  </div>
{:else if !app.activeEnv}
  <div class="flex-1 flex items-center justify-center p-10 overflow-auto">
    <div class="max-w-md text-center space-y-5">
      <div class="mx-auto w-14 h-14 rounded-xl border border-border bg-card flex items-center justify-center shadow-sm">
        <svg viewBox="0 0 24 24" class="w-7 h-7 text-muted" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
          <path stroke-linecap="round" stroke-linejoin="round" d="M5 12h14M12 5v14"/>
        </svg>
      </div>
      <div class="space-y-2">
        <h2 class="text-lg font-semibold tracking-tight">No environments yet</h2>
        <p class="text-sm text-muted leading-relaxed">
          <span class="font-medium text-foreground">{app.activeProject.name}</span> isn't connected to a server yet.
          An environment is one place your app runs, such as a "staging" server for testing or a "production" server for real visitors.
        </p>
      </div>
      <div class="flex justify-center gap-2">
        <Button size="md" onclick={() => dashActions.openInit(app.activeProject!.path)}>Add an environment</Button>
      </div>
    </div>
  </div>
{:else}
  <div class="flex-1 flex flex-col p-6 gap-6 overflow-hidden">
    <header class="flex flex-wrap items-center justify-between gap-x-4 gap-y-3">
      <div class="min-w-0 max-w-full">
        <h1 class="text-lg font-semibold tracking-tight truncate">
          {app.activeProject.name}
          <span class="text-muted font-normal">/</span>
          {app.activeEnv.name}
        </h1>
        <div class="text-xs text-muted font-mono flex items-center gap-2 mt-0.5 flex-wrap">
          <span>{app.activeEnv.ssh_user}@{app.activeEnv.ssh_host}</span>
          <span class="text-muted/60">·</span>
          <button
            class="hover:text-foreground"
            onclick={() => {
              // Open a terminal tab directly in the app's remote folder.
              import("../terminals.svelte").then(({ terminals }) => {
                const env = app.activeEnv!;
                terminals.addOrFocusTab(
                  { user: env.ssh_user, host: env.ssh_host, initial_cwd: env.app_dir },
                  `${app.activeProject!.name} · ${env.name}`,
                  `${env.ssh_user}@${env.ssh_host}`,
                );
              });
            }}
            title="Open a terminal in this folder on the server"
          >{app.activeEnv.app_dir}</button>
          <span class="text-muted/60">·</span>
          <button class="hover:text-foreground underline underline-offset-4" onclick={() => (dashActions.showEditRemote = true)}>edit</button>
        </div>
      </div>
      <div class="flex flex-wrap items-center gap-1.5">
        <Button
          size="sm"
          onclick={() => dashActions.deploy()}
          aria-disabled={deploying}
          title={deploying ? "A deploy to this environment is already running. Click to see its progress." : "Send the latest code to this environment"}
        >
          {#if deploying}
            <span class="w-3 h-3 rounded-full border-2 border-current border-t-transparent animate-spin" aria-hidden="true"></span>
            Deploying…
          {:else}
            Deploy
          {/if}
        </Button>
        <Button size="sm" variant="outline" onclick={() => dashActions.restart()} disabled={dashActions.restarting || deploying} title={deploying ? "Wait for the deploy to finish" : "Restart the main app without deploying new code"}>
          {dashActions.restarting ? "Restarting…" : "Restart"}
        </Button>
        <Button size="sm" variant="outline" onclick={() => dashActions.openEnv()} title="View and edit the app's settings (environment variables) on the server">App settings</Button>
        <Button size="sm" variant="outline" onclick={() => dashActions.openHistory()} title="See past deploys and their logs">History</Button>
        <Button size="sm" variant="outline" onclick={() => dashActions.runCheck()} title="Check that the server and app are working">Check</Button>
        <span class="w-px h-5 bg-border mx-0.5" aria-hidden="true"></span>
        <Button size="sm" variant="ghost" onclick={() => dashActions.openTerminal()} title="Open an SSH terminal to this server">Terminal</Button>
        <div class="relative" use:closeOnClickOutside={() => (setupOpen = false)}>
          <Button
            size="sm"
            variant="ghost"
            aria-haspopup="menu"
            aria-expanded={setupOpen}
            onclick={() => (setupOpen = !setupOpen)}
            onkeydown={(e) => { if (e.key === "ArrowDown" && !setupOpen) { e.preventDefault(); setupOpen = true; } }}
          >
            Setup
            <svg viewBox="0 0 10 10" class="w-2.5 h-2.5 text-muted" fill="currentColor" aria-hidden="true">
              <path d="M2 3.5l3 3 3-3H2z"/>
            </svg>
          </Button>
          {#if setupOpen}
            <div
              role="menu"
              aria-label="Setup"
              use:menuKeys={{ close: () => (setupOpen = false) }}
              class="absolute right-0 top-full mt-1 w-64 bishop-modal border rounded-md shadow-lg py-1 z-10"
            >
              <button
                role="menuitem"
                class="w-full text-left px-3 py-1.5 text-xs hover:bg-secondary focus-visible:bg-secondary focus-visible:outline-none"
                onclick={() => { setupOpen = false; dashActions.runStep('setup-server'); }}
              >
                <div>Prepare this server</div>
                <div class="text-[10px] text-muted">Installs what the server needs (Docker, web server, database). Safe to repeat.</div>
              </button>
              <button
                role="menuitem"
                class="w-full text-left px-3 py-1.5 text-xs hover:bg-secondary focus-visible:bg-secondary focus-visible:outline-none"
                onclick={() => { setupOpen = false; dashActions.runStep('setup-app'); }}
              >
                <div>Prepare this app on the server</div>
                <div class="text-[10px] text-muted">Creates the app's folder and settings file on the server.</div>
              </button>
              <div class="border-t border-border my-1" role="separator"></div>
              <button
                role="menuitem"
                class="w-full text-left px-3 py-1.5 text-xs hover:bg-secondary focus-visible:bg-secondary focus-visible:outline-none"
                onclick={() => { setupOpen = false; dashActions.openScaffold('compose'); }}
              >
                <div>Create or edit deployment files</div>
                <div class="text-[10px] text-muted">The Dockerfile and docker-compose.prod.yml that describe how your app runs.</div>
              </button>
            </div>
          {/if}
        </div>
      </div>
    </header>

    {#if error}
      <div class="border border-err/30 bg-err/10 rounded-md px-3 py-2.5 text-xs flex flex-wrap items-start gap-x-3 gap-y-2" role="alert">
        <div class="flex-1 min-w-[220px] space-y-0.5">
          <div class="font-medium text-foreground">
            {containers.length > 0 ? "Couldn't refresh the container list." : "Couldn't reach this server."}
            <span class="font-normal text-muted">{error.message}</span>
          </div>
          {#if error.hint}<div class="text-muted">{error.hint}</div>{/if}
          {#if error.raw && error.raw !== error.message}
            <details class="pt-0.5">
              <summary class="cursor-pointer text-muted hover:text-foreground">Show details</summary>
              <pre class="mt-1 max-h-28 overflow-auto font-mono text-[10px] whitespace-pre-wrap text-muted">{error.raw}</pre>
            </details>
          {/if}
        </div>
        <Button size="sm" variant="outline" onclick={retryNow}>Try again</Button>
      </div>
    {/if}

    <section>
      <div class="flex items-baseline justify-between mb-2.5">
        <div class="text-[10px] font-medium uppercase tracking-wider text-muted">Containers</div>
        <div class="text-xs text-muted flex items-center gap-3">
          <span>{selected.size} selected</span>
          <span class="text-muted/60">·</span>
          <button class="hover:text-foreground underline underline-offset-4" onclick={() => (showMetrics = !showMetrics)}>
            {showMetrics ? "hide metrics" : "show metrics"}
          </button>
        </div>
      </div>
      <ContainerList
        {containers}
        {selected}
        {loading}
        onToggle={toggleSelected}
        onRestart={restartOne}
        {restartingName}
        unreachable={!!error && containers.length === 0}
        onRetry={retryNow}
      />
    </section>

    {#if showMetrics}
      <section>
        <div class="text-[10px] font-medium uppercase tracking-wider text-muted mb-2.5">Metrics</div>
        <MetricsPanel
          projectPath={app.activeProject.path}
          env={app.activeEnv.name}
          appName={app.activeEnv.app_name}
        />
      </section>
    {/if}

    {#if selectedList.length > 0}
      <section class="flex-1 min-h-0 grid gap-3 overflow-auto" style={logGrid}>
        {#each selectedList as name (name)}
          <LogViewer
            projectPath={app.activeProject.path}
            env={app.activeEnv.name}
            service={name}
            accent={accentFor(name)}
            onClose={() => toggleSelected(name)}
          />
        {/each}
      </section>
    {/if}
  </div>
{/if}

{#if dashActions.showEnv && app.activeProject && app.activeEnv}
  <EnvVarsModal
    projectPath={app.activeProject.path}
    env={app.activeEnv.name}
    onClose={() => (dashActions.showEnv = false)}
  />
{/if}

{#if dashActions.showHistory && app.activeProject && app.activeEnv}
  <HistoryModal
    projectPath={app.activeProject.path}
    env={app.activeEnv.name}
    onClose={() => (dashActions.showHistory = false)}
  />
{/if}


{#if dashActions.showEditRemote && app.activeProject && app.activeEnv}
  <EditRemoteModal
    project={app.activeProject}
    env={app.activeEnv}
    onClose={() => (dashActions.showEditRemote = false)}
  />
{/if}

{#if dashActions.showScaffold && app.activeProject && app.activeEnv}
  <ScaffoldModal
    projectPath={app.activeProject.path}
    appName={app.activeEnv.app_name}
    envName={app.activeEnv.name}
    gitRepo={app.activeProject.git_repo}
    domain={app.activeEnv.domain}
    appPort={3000}
    extraContainers={""}
    initialTab={dashActions.scaffoldInitialTab}
    onSaved={() => (dashActions.scaffoldSaved = true)}
    onClose={() => {
      dashActions.showScaffold = false;
      // The deploy that opened this editor continues once files were saved.
      const resume = dashActions.resumeDeploy && dashActions.scaffoldSaved;
      dashActions.resumeDeploy = false;
      dashActions.scaffoldSaved = false;
      if (resume) void dashActions.deploy();
    }}
  />
{/if}

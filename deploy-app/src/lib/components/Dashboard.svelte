<script lang="ts">
  import { serviceContainers } from "../containers";
  import { app, dashActions } from "../stores.svelte";
  import { api } from "../api";
  import type { Container, DeployRow } from "../types";
  import type { EnvTab } from "../stores.svelte";
  import ContainerList from "./ContainerList.svelte";
  import SetupChecklist from "./SetupChecklist.svelte";
  import LogViewer from "./LogViewer.svelte";
  import AppSettingsView from "./AppSettingsView.svelte";
  import HistoryView from "./HistoryView.svelte";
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
  let moreOpen = $state(false);
  /// Newest deploy of this environment, for the status line.
  let lastDeploy = $state<DeployRow | null>(null);
  /// Re-render relative times ("5 min ago") once a minute.
  let now = $state(Date.now());
  $effect(() => {
    const h = setInterval(() => (now = Date.now()), 60_000);
    return () => clearInterval(h);
  });

  const TABS: { id: EnvTab; label: string }[] = [
    { id: "overview", label: "Overview" },
    { id: "history", label: "History" },
    { id: "settings", label: "App settings" },
  ];

  function onTabKey(e: KeyboardEvent, i: number) {
    let next = -1;
    if (e.key === "ArrowRight") next = (i + 1) % TABS.length;
    else if (e.key === "ArrowLeft") next = (i - 1 + TABS.length) % TABS.length;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = TABS.length - 1;
    if (next < 0) return;
    e.preventDefault();
    void dashActions.setTab(TABS[next].id);
    document.getElementById(`env-tab-${TABS[next].id}`)?.focus();
  }

  function ago(iso: string): string {
    const s = Math.max(0, (now - new Date(iso).getTime()) / 1000);
    if (s < 60) return "just now";
    const m = Math.floor(s / 60);
    if (m < 60) return `${m} min ago`;
    const h = Math.floor(m / 60);
    if (h < 24) return `${h} h ago`;
    const d = Math.floor(h / 24);
    if (d < 30) return `${d} day${d === 1 ? "" : "s"} ago`;
    return new Date(iso).toLocaleDateString(undefined, { dateStyle: "medium" });
  }

  /// One-glance health of this environment, from the container list.
  const health = $derived.by((): { tone: "ok" | "warn" | "err" | "muted"; text: string } => {
    if (deploying) return { tone: "warn", text: "Deploying…" };
    if (error && containers.length === 0) return { tone: "err", text: "Can't reach the server" };
    if (loading && containers.length === 0) return { tone: "muted", text: "Checking…" };
    if (containers.length === 0) return { tone: "muted", text: "Nothing running yet" };
    const services = serviceContainers(containers);
    const up = services.filter(c => c.state === "running" && c.health !== "unhealthy").length;
    if (up === services.length) return { tone: "ok", text: "Running" };
    if (up === 0) return { tone: "err", text: "Down" };
    return { tone: "warn", text: `${up} of ${services.length} running` };
  });
  // A deploy that finished after the settings were saved recreated the app
  // container, so the saved settings are live now.
  $effect(() => {
    const proj = app.activeProject; const env = app.activeEnv; const d = lastDeploy;
    if (!proj || !env || !d || d.status !== "success" || !d.finished_at) return;
    const since = dashActions.needsRestartSince(proj.path, env.name);
    if (since !== null && new Date(d.finished_at).getTime() > since) {
      dashActions.markNeedsRestart(proj.path, env.name, false);
    }
  });

  const toneDot = { ok: "bg-ok", warn: "bg-warn", err: "bg-err", muted: "bg-muted" } as const;

  function deployWord(status: string) {
    if (status === "success") return "succeeded";
    if (status === "failed") return "failed";
    if (status === "running") return "running";
    if (status === "interrupted") return "interrupted";
    return status;
  }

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
      if (name === "app") dashActions.markNeedsRestart(proj.path, env.name, false);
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
      // History is local, so it's cheap to refresh with every poll.
      api.listDeploys(projectPath, envName)
        .then(rows => { if (myEpoch === epoch) lastDeploy = rows[0] ?? null; })
        .catch(() => {});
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
    lastDeploy = null;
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
            <Button size="md" onclick={() => dashActions.openSetup({ intro: true })}>
              Take the tour
            </Button>
            <Button size="md" variant="outline" onclick={() => dashActions.openSetup()}>
              Set up my own project
            </Button>
          {:else}
            <Button size="md" onclick={() => dashActions.openSetup()}>Set up another project</Button>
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
        <Button size="md" onclick={() => dashActions.openSetup({ path: app.activeProject!.path })}>Add an environment</Button>
      </div>
    </div>
  </div>
{:else}
  <div class="flex-1 flex flex-col p-6 gap-6 overflow-hidden">
    <header class="flex flex-wrap items-start justify-between gap-x-4 gap-y-3">
      <div class="min-w-0 max-w-full space-y-1">
        <h1 class="text-lg font-semibold tracking-tight truncate">
          {app.activeProject.name}
          <span class="text-muted font-normal">/</span>
          {app.activeEnv.name}
        </h1>
        <div class="text-xs text-muted flex items-center gap-x-2 gap-y-1 flex-wrap">
          <span class="inline-flex items-center gap-1.5 font-medium {health.tone === 'muted' ? 'text-muted' : 'text-foreground'}">
            <span class="w-2 h-2 rounded-full {toneDot[health.tone]} {deploying ? 'animate-pulse' : ''}" aria-hidden="true"></span>
            {health.text}
          </span>
          {#if dashActions.needsRestart(app.activeProject.path, app.activeEnv.name)}
            <span class="text-muted/60" aria-hidden="true">·</span>
            <button
              class="text-warn hover:underline underline-offset-4"
              onclick={() => dashActions.restart()}
              title="You changed app settings. They take effect when the app restarts."
            >Settings changed, restart to apply</button>
          {/if}
          {#if lastDeploy}
            <span class="text-muted/60" aria-hidden="true">·</span>
            <button
              class="hover:text-foreground"
              onclick={() => dashActions.setTab("history")}
              title="See this deploy in History"
            >
              Last deploy {ago(lastDeploy.started_at)},
              <span class={lastDeploy.status === "failed" ? "text-err" : lastDeploy.status === "success" ? "" : "text-warn"}>{deployWord(lastDeploy.status)}</span>
            </button>
          {:else if !loading}
            <span class="text-muted/60" aria-hidden="true">·</span>
            <span>Never deployed from this Mac</span>
          {/if}
          <span class="text-muted/60" aria-hidden="true">·</span>
          <span class="font-mono truncate" title="{app.activeEnv.ssh_user}@{app.activeEnv.ssh_host}:{app.activeEnv.app_dir}">
            {app.activeEnv.ssh_user}@{app.activeEnv.ssh_host}
          </span>
        </div>
      </div>
      <div class="flex items-center gap-1.5">
        <Button
          size="sm"
          onclick={() => dashActions.deploy()}
          aria-disabled={deploying}
          title={deploying ? "A deploy to this environment is already running. Click to see its progress." : "Send the latest code to this environment (⌘D)"}
        >
          {#if deploying}
            <span class="w-3 h-3 rounded-full border-2 border-current border-t-transparent animate-spin" aria-hidden="true"></span>
            Deploying…
          {:else}
            Deploy
          {/if}
        </Button>
        <Button size="sm" variant="outline" onclick={() => dashActions.restart()} disabled={dashActions.restarting || deploying} title={deploying ? "Wait for the deploy to finish" : "Restart the main app without deploying new code (⌘R)"}>
          {dashActions.restarting ? "Restarting…" : "Restart"}
        </Button>
        <div class="relative" use:closeOnClickOutside={() => (moreOpen = false)}>
          <Button
            size="sm"
            variant="ghost"
            aria-label="More actions"
            title="More actions"
            aria-haspopup="menu"
            aria-expanded={moreOpen}
            onclick={() => (moreOpen = !moreOpen)}
            onkeydown={(e) => { if (e.key === "ArrowDown" && !moreOpen) { e.preventDefault(); moreOpen = true; } }}
          >
            <svg viewBox="0 0 16 16" class="w-4 h-4" fill="currentColor" aria-hidden="true">
              <circle cx="3" cy="8" r="1.4"/><circle cx="8" cy="8" r="1.4"/><circle cx="13" cy="8" r="1.4"/>
            </svg>
          </Button>
          {#if moreOpen}
            {@const item = "w-full text-left px-3 py-1.5 text-xs hover:bg-secondary focus-visible:bg-secondary focus-visible:outline-none"}
            <div
              role="menu"
              aria-label="More actions"
              use:menuKeys={{ close: () => (moreOpen = false) }}
              class="absolute right-0 top-full mt-1 w-72 bishop-modal border rounded-md shadow-lg py-1 z-20"
            >
              <button role="menuitem" class={item} onclick={() => { moreOpen = false; dashActions.runCheck(); }}>
                <div>Run a health check</div>
                <div class="text-[10px] text-muted">Checks that the server and the app are working.</div>
              </button>
              <button role="menuitem" class="{item} flex items-center justify-between" onclick={() => { moreOpen = false; dashActions.openTerminal(); }}>
                <span>Open a terminal on the server</span>
                <span class="text-[10px] text-muted">⌘T</span>
              </button>
              <div class="border-t border-border my-1" role="separator"></div>
              <div class="px-3 pt-1 pb-0.5 text-[10px] font-medium uppercase tracking-wider text-muted" aria-hidden="true">Setup</div>
              <button role="menuitem" class={item} onclick={() => { moreOpen = false; dashActions.runStep('setup-server'); }}>
                <div>Prepare this server</div>
                <div class="text-[10px] text-muted">Installs Docker, the web server and the database. Safe to repeat.</div>
              </button>
              <button role="menuitem" class={item} onclick={() => { moreOpen = false; dashActions.runStep('setup-app'); }}>
                <div>Prepare this app on the server</div>
                <div class="text-[10px] text-muted">Creates the app's folder and settings file on the server.</div>
              </button>
              <button role="menuitem" class={item} onclick={() => { moreOpen = false; dashActions.openScaffold('compose'); }}>
                <div>Create or edit deployment files</div>
                <div class="text-[10px] text-muted">The Dockerfile and docker-compose.prod.yml.</div>
              </button>
              <div class="border-t border-border my-1" role="separator"></div>
              <button role="menuitem" class={item} onclick={() => { moreOpen = false; dashActions.showEditRemote = true; }}>
                Edit connection details…
              </button>
            </div>
          {/if}
        </div>
      </div>
    </header>

    <div role="tablist" aria-label="Environment" class="flex items-center gap-1 border-b border-border -mt-2">
      {#each TABS as t, i (t.id)}
        {@const active = dashActions.tab === t.id}
        <button
          id="env-tab-{t.id}"
          role="tab"
          aria-selected={active}
          aria-controls="env-panel"
          tabindex={active ? 0 : -1}
          class="relative px-3 py-2 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 rounded-t-sm {active ? 'text-foreground' : 'text-muted hover:text-foreground'}"
          onclick={() => dashActions.setTab(t.id)}
          onkeydown={(e) => onTabKey(e, i)}
        >
          {t.label}
          {#if active}<span class="absolute inset-x-2 -bottom-px h-0.5 rounded-full bg-primary" aria-hidden="true"></span>{/if}
        </button>
      {/each}
    </div>

    <div id="env-panel" role="tabpanel" aria-labelledby="env-tab-{dashActions.tab}" class="flex-1 min-h-0 flex flex-col gap-6 -mt-2 pt-1 overflow-hidden">
    {#key `${app.activeProject.path}\n${app.activeEnv.name}`}
    {#if dashActions.tab === "history"}
      <HistoryView projectPath={app.activeProject.path} env={app.activeEnv.name} revision={lastDeploy ? `${lastDeploy.id}:${lastDeploy.status}` : ""} />
    {:else if dashActions.tab === "settings"}
      <AppSettingsView projectPath={app.activeProject.path} env={app.activeEnv.name} />
    {:else}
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

    <SetupChecklist
      projectPath={app.activeProject.path}
      env={app.activeEnv}
      {containers}
      {lastDeploy}
      loading={(loading && containers.length === 0) || !!error}
    />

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
    {/if}
    {/key}
    </div>
  </div>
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

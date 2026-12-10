<script lang="ts">
  import { app } from "../stores.svelte";
  import { monitor, fmtBytes, fmtPct, type AppRow, type Tone } from "../monitor.svelte";
  import Button from "./ui/Button.svelte";
  import ServerCard from "./ServerCard.svelte";
  import MonitorAppDetail from "./MonitorAppDetail.svelte";
  import RangeSwitch from "./RangeSwitch.svelte";

  let refreshing = $state(false);
  let now = $state(Date.now());
  $effect(() => {
    const h = setInterval(() => (now = Date.now()), 10_000);
    return () => clearInterval(h);
  });

  // Fresh numbers on opening the page, instead of waiting for the next round.
  $effect(() => { void refresh(); });

  async function refresh() {
    refreshing = true;
    try { await monitor.refreshNow(); } finally { refreshing = false; }
  }

  const apps = $derived(monitor.apps);
  const issues = $derived(monitor.issues);
  const servers = $derived(Object.values(monitor.servers).sort((a, b) => a.host.localeCompare(b.host)));
  const running = $derived(apps.filter(a => a.tone === "ok").length);
  const reachable = $derived(servers.filter(s => s.snapshot && !s.error).length);
  const lastChecked = $derived(Math.max(0, ...servers.map(s => s.checkedAt ?? 0)));

  const dot: Record<Tone, string> = { ok: "bg-ok", warn: "bg-warn", err: "bg-err", muted: "bg-muted" };
  const ink: Record<Tone, string> = { ok: "text-foreground", warn: "text-warn", err: "text-err", muted: "text-muted" };

  function ago(t: number) {
    if (!t) return "never";
    const s = Math.round((now - t) / 1000);
    if (s < 10) return "just now";
    if (s < 60) return `${s} s ago`;
    const m = Math.round(s / 60);
    return m < 60 ? `${m} min ago` : `${Math.round(m / 60)} h ago`;
  }

  function deployAgo(iso: string) {
    const m = Math.round((now - new Date(iso).getTime()) / 60000);
    if (m < 60) return `${Math.max(m, 0)} min ago`;
    const h = Math.round(m / 60);
    if (h < 48) return `${h} h ago`;
    return `${Math.round(h / 24)} days ago`;
  }

  const appsOn = (key: string) => apps.filter(a => a.server === key).length;

  /// Memory as a share of the app's server, for the table's bars.
  function memShare(a: AppRow): number | null {
    const total = monitor.servers[a.server]?.snapshot?.mem_total_bytes;
    return a.memBytes !== null && total ? (a.memBytes / total) * 100 : null;
  }
  const focus = $derived(app.monitorFocus);
</script>

{#snippet bar(share: number | null, text: string)}
  <div class="flex items-center gap-2 min-w-[110px]">
    <div class="flex-1 h-1.5 rounded-full bg-secondary overflow-hidden" aria-hidden="true">
      {#if share !== null}
        <div class="h-full rounded-full {share >= 85 ? 'bg-warn' : 'bg-accent'}" style="width: {Math.max(2, Math.min(100, share))}%"></div>
      {/if}
    </div>
    <span class="tabular-nums w-14 text-right shrink-0">{text}</span>
  </div>
{/snippet}

{#if focus}
  <MonitorAppDetail projectPath={focus.projectPath} env={focus.env} />
{:else}
<div class="relative flex-1 overflow-auto">
  <div class="max-w-6xl mx-auto p-6 space-y-6">
    <header class="flex flex-wrap items-end justify-between gap-3">
      <div>
        <h1 class="text-lg font-semibold tracking-tight">Monitoring</h1>
        <p class="text-xs text-muted mt-0.5">
          Every app and server Bishop deploys to. Checked {ago(lastChecked)}; every 15 seconds while this page is open, every minute otherwise.
        </p>
      </div>
      <div class="flex items-center gap-2">
      <RangeSwitch />
      <Button size="sm" variant="outline" onclick={refresh} disabled={refreshing}>
        {#if refreshing}
          <span class="w-3 h-3 rounded-full border-2 border-current border-t-transparent animate-spin" aria-hidden="true"></span>
          Checking…
        {:else}
          Check now
        {/if}
      </Button>
      </div>
    </header>

    {#if apps.length === 0}
      <div class="border border-border rounded-lg bg-card p-8 text-center space-y-2">
        <h2 class="text-sm font-semibold">Nothing to monitor yet</h2>
        <p class="text-xs text-muted">Add a project with at least one environment, and its server and app will show up here.</p>
      </div>
    {:else}
      <!-- Headline numbers -->
      <section class="grid grid-cols-1 sm:grid-cols-3 gap-3" aria-label="Summary">
        <div class="border border-border rounded-lg bg-card px-4 py-3">
          <div class="text-[11px] text-muted">Apps running</div>
          <div class="text-2xl font-semibold tabular-nums mt-0.5">{running}<span class="text-muted text-base font-normal"> / {apps.length}</span></div>
        </div>
        <div class="border border-border rounded-lg bg-card px-4 py-3">
          <div class="text-[11px] text-muted">Servers online</div>
          <div class="text-2xl font-semibold tabular-nums mt-0.5">{reachable}<span class="text-muted text-base font-normal"> / {servers.length}</span></div>
        </div>
        <div class="border rounded-lg px-4 py-3 {issues.some(i => i.tone === 'err') ? 'border-err/40 bg-err/5' : issues.length ? 'border-warn/40 bg-warn/5' : 'border-border bg-card'}">
          <div class="text-[11px] text-muted">Needs attention</div>
          <div class="text-2xl font-semibold tabular-nums mt-0.5 {issues.some(i => i.tone === 'err') ? 'text-err' : issues.length ? 'text-warn' : ''}">{issues.length}</div>
        </div>
      </section>

      <!-- Needs attention -->
      <section aria-labelledby="mon-issues">
        <h2 id="mon-issues" class="text-[10px] font-medium uppercase tracking-wider text-muted mb-2.5">Needs attention</h2>
        {#if issues.length === 0}
          <div class="border border-border rounded-lg bg-card px-4 py-3 text-xs text-muted flex items-center gap-2">
            <span class="w-1.5 h-1.5 rounded-full bg-ok" aria-hidden="true"></span>
            {lastChecked ? "All clear. Every app is running and no server is short on CPU, memory or disk." : "Checking your servers…"}
          </div>
        {:else}
          <ul class="border border-border rounded-lg bg-card divide-y divide-border">
            {#each issues as issue, i (i)}
              <li class="px-4 py-2.5 flex items-start gap-3">
                <span class="mt-1 w-2 h-2 rounded-full shrink-0 {dot[issue.tone]}" aria-hidden="true"></span>
                <div class="flex-1 min-w-0">
                  <div class="text-sm font-medium">
                    <span class="sr-only">{issue.tone === "err" ? "Problem:" : "Warning:"}</span>{issue.title}
                  </div>
                  <div class="text-xs text-muted mt-0.5 break-words">{issue.detail}</div>
                </div>
                {#if issue.focus}
                  <Button size="sm" variant="ghost" onclick={() => app.openMonitor(issue.focus)}>Details</Button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
      </section>

      <!-- Servers -->
      <section aria-labelledby="mon-servers">
        <h2 id="mon-servers" class="text-[10px] font-medium uppercase tracking-wider text-muted mb-2.5">Servers</h2>
        <div class="grid gap-3" style="grid-template-columns: repeat(auto-fill, minmax(300px, 1fr));">
          {#each servers as s (s.key)}
            <ServerCard server={s} apps={appsOn(s.key)} />
          {/each}
        </div>
      </section>

      <!-- Apps -->
      <section aria-labelledby="mon-apps">
        <h2 id="mon-apps" class="text-[10px] font-medium uppercase tracking-wider text-muted mb-2.5">Apps</h2>
        <div class="relative border border-border rounded-lg bg-card overflow-x-auto">
          <table class="w-full text-xs">
            <thead>
              <tr class="text-left text-muted border-b border-border">
                <th scope="col" class="font-medium px-4 py-2">App</th>
                <th scope="col" class="font-medium px-3 py-2">Status</th>
                <th scope="col" class="font-medium px-3 py-2">Server</th>
                <th scope="col" class="font-medium px-3 py-2" title="Share of the server's total CPU">CPU <span class="font-normal">(of server)</span></th>
                <th scope="col" class="font-medium px-3 py-2" title="Memory in use, and its share of the server's memory">Memory</th>
                <th scope="col" class="font-medium px-3 py-2">Last deploy</th>
                <th scope="col" class="px-3 py-2"><span class="sr-only">Open</span></th>
              </tr>
            </thead>
            <tbody class="divide-y divide-border">
              {#each apps as a (a.project.path + "\n" + a.env.name)}
                <tr class="hover:bg-secondary/40 cursor-pointer" onclick={() => app.openMonitor({ projectPath: a.project.path, env: a.env.name })}>
                  <td class="px-4 py-2.5">
                    <span class="font-medium">{a.project.name}</span>
                    <span class="text-muted"> / {a.env.name}</span>
                  </td>
                  <td class="px-3 py-2.5">
                    <span class="inline-flex items-center gap-1.5 {ink[a.tone]}">
                      <span class="w-1.5 h-1.5 rounded-full shrink-0 {dot[a.tone]}" aria-hidden="true"></span>{a.status}
                    </span>
                  </td>
                  <td class="px-3 py-2.5 font-mono text-muted">{a.env.ssh_host}</td>
                  <td class="px-3 py-2.5">{@render bar(a.cpuPct, fmtPct(a.cpuPct))}</td>
                  <td class="px-3 py-2.5">{@render bar(memShare(a), fmtBytes(a.memBytes))}</td>
                  <td class="px-3 py-2.5 text-muted">
                    {#if a.lastDeploy}
                      {deployAgo(a.lastDeploy.started_at)}{#if a.lastDeploy.status === "failed"}, <span class="text-err">failed</span>{/if}
                    {:else}—{/if}
                  </td>
                  <td class="px-3 py-2.5 text-right">
                    <button
                      class="text-muted hover:text-foreground underline underline-offset-4 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 rounded-sm"
                      onclick={(e) => { e.stopPropagation(); app.openMonitor({ projectPath: a.project.path, env: a.env.name }); }}
                      aria-label="Details for {a.project.name} {a.env.name}"
                    >Details</button>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      </section>
    {/if}
  </div>
</div>
{/if}

<script lang="ts">
  import { untrack } from "svelte";
  import { api } from "../api";
  import { app, dashActions } from "../stores.svelte";
  import { monitor, cpuShare, containerLabel, fmtBytes, fmtPct, LIMITS, type Tone } from "../monitor.svelte";
  import type { ContainerStat, SamplePoint } from "../types";
  import { isFinishedJob } from "../containers";
  import Button from "./ui/Button.svelte";
  import TrendChart from "./TrendChart.svelte";
  import ServerCard from "./ServerCard.svelte";
  import RangeSwitch from "./RangeSwitch.svelte";

  interface Props { projectPath: string; env: string }
  let { projectPath, env }: Props = $props();

  const row = $derived(monitor.apps.find(a => a.project.path === projectPath && a.env.name === env) ?? null);
  const server = $derived(row ? monitor.servers[row.server] ?? null : null);
  const cores = $derived(server?.snapshot?.cores ?? null);

  /// Stored readings per container name.
  let history = $state<Record<string, SamplePoint[]>>({});

  $effect(() => {
    void server?.snapshot?.at;
    const r = row;
    if (!r) return;
    const names = r.containers.map(c => c.name);
    const key = r.server;
    untrack(() => {
      Promise.all(names.map(async n => [n, await api.monitorHistory(key, n).catch(() => [])] as const))
        .then(pairs => { history = Object.fromEntries(pairs); });
    });
  });

  const pts = (name: string, pick: (p: SamplePoint) => number | null) =>
    (history[name] ?? []).map(p => ({ t: new Date(p.at).getTime(), v: pick(p) }));

  const dot: Record<Tone, string> = { ok: "bg-ok", warn: "bg-warn", err: "bg-err", muted: "bg-muted" };
  const ink: Record<Tone, string> = { ok: "text-foreground", warn: "text-warn", err: "text-err", muted: "text-muted" };

  function containerTone(c: ContainerStat, all: ContainerStat[]): Tone {
    const { state, health } = c;
    if (isFinishedJob(c, all)) return "muted";
    if (state === "running" && health !== "unhealthy") return health === "starting" ? "warn" : "ok";
    return "err";
  }

  function openEnvPage(tab: "overview" | "history" = "overview") {
    if (!row) return;
    app.selectProject(row.project, row.env.name);
    void dashActions.setTab(tab);
  }
</script>

<div class="flex-1 overflow-auto">
  <div class="max-w-6xl mx-auto p-6 space-y-6">
    <nav aria-label="Breadcrumb">
      <button class="text-xs text-muted hover:text-foreground inline-flex items-center gap-1" onclick={() => app.openMonitor()}>
        <svg viewBox="0 0 16 16" class="w-3 h-3" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><path stroke-linecap="round" stroke-linejoin="round" d="M10 4l-4 4 4 4"/></svg>
        Monitoring
      </button>
    </nav>

    {#if !row}
      <p class="text-sm text-muted">This environment is no longer in Bishop.</p>
    {:else}
      <header class="flex flex-wrap items-start justify-between gap-3">
        <div class="min-w-0">
          <h1 class="text-lg font-semibold tracking-tight truncate">
            {row.project.name} <span class="text-muted font-normal">/</span> {row.env.name}
          </h1>
          <div class="text-xs mt-1 flex flex-wrap items-center gap-x-2 gap-y-1">
            <span class="inline-flex items-center gap-1.5 font-medium {ink[row.tone]}">
              <span class="w-2 h-2 rounded-full {dot[row.tone]}" aria-hidden="true"></span>{row.status}
            </span>
            <span class="text-muted/60" aria-hidden="true">·</span>
            <span class="text-muted">CPU {fmtPct(row.cpuPct)}</span>
            <span class="text-muted/60" aria-hidden="true">·</span>
            <span class="text-muted">Memory {fmtBytes(row.memBytes)}</span>
            {#if row.env.domain}
              <span class="text-muted/60" aria-hidden="true">·</span>
              <span class="text-muted font-mono">{row.env.domain}</span>
            {/if}
          </div>
        </div>
        <div class="flex flex-wrap items-center gap-1.5">
          <RangeSwitch />
          {#if row.lastDeploy?.status === "failed"}
            <Button size="sm" variant="outline" onclick={() => openEnvPage("history")}>See failed deploy</Button>
          {/if}
          <Button size="sm" onclick={() => openEnvPage()}>Open logs and actions</Button>
        </div>
      </header>

      <section aria-labelledby="mon-containers">
        <h2 id="mon-containers" class="text-[10px] font-medium uppercase tracking-wider text-muted mb-2.5">Containers</h2>
        {#if row.containers.length === 0}
          <div class="border border-border rounded-lg bg-card p-4 text-xs text-muted">
            {row.status === "Checking…" ? "Checking the server…" : "No containers for this app are on the server. Deploy it, or check that the app name in its settings matches."}
          </div>
        {:else}
          <div class="space-y-3">
            {#each row.containers as c (c.name)}
              {@const tone = containerTone(c, row.containers)}
              <article class="border border-border rounded-lg bg-card p-4" aria-label="Container {c.name}">
                <div class="flex flex-wrap items-baseline justify-between gap-2 mb-3">
                  <div class="min-w-0">
                    <h3 class="text-sm font-semibold">{containerLabel(c, row).sub}</h3>
                    <p class="text-[11px] text-muted font-mono truncate">{c.name}</p>
                  </div>
                  <span class="text-xs inline-flex items-center gap-1.5 {ink[tone]}">
                    <span class="w-1.5 h-1.5 rounded-full {dot[tone]}" aria-hidden="true"></span>{c.status}
                  </span>
                </div>
                <div class="grid gap-4 sm:grid-cols-2">
                  <div>
                    <div class="flex items-baseline justify-between text-xs mb-1">
                      <span class="text-muted">CPU (share of server), {monitor.hours} h</span>
                      <span class="font-semibold tabular-nums">{fmtPct(cpuShare(c.cpu_pct, cores))}</span>
                    </div>
                    <TrendChart points={pts(c.name, p => cpuShare(p.cpu_pct, cores))} label="CPU" format={fmtPct} minTop={25} threshold={LIMITS.cpu[0]} height={96} hours={monitor.hours} />
                  </div>
                  <div>
                    <div class="flex items-baseline justify-between text-xs mb-1">
                      <span class="text-muted">Memory, {monitor.hours} h</span>
                      <span class="tabular-nums">
                        <span class="font-semibold">{fmtBytes(c.mem_bytes)}</span>
                        {#if c.mem_limit_bytes && c.mem_pct !== null && c.mem_pct > 0}
                          <span class="text-muted"> ({fmtPct(c.mem_pct)} of {fmtBytes(c.mem_limit_bytes)})</span>
                        {/if}
                      </span>
                    </div>
                    <TrendChart points={pts(c.name, p => p.mem_bytes)} label="Memory" format={fmtBytes} height={96} hours={monitor.hours} />
                  </div>
                </div>
              </article>
            {/each}
          </div>
        {/if}
      </section>

      {#if server}
        <section aria-labelledby="mon-server">
          <h2 id="mon-server" class="text-[10px] font-medium uppercase tracking-wider text-muted mb-2.5">Server</h2>
          <div class="max-w-md">
            <ServerCard {server} apps={monitor.apps.filter(a => a.server === server.key).length} />
          </div>
        </section>
      {/if}
    {/if}
  </div>
</div>

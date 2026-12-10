<script lang="ts">
  import { untrack } from "svelte";
  import { api } from "../api";
  import { app } from "../stores.svelte";
  import type { SamplePoint } from "../types";
  import {
    LIMITS, busyness, containerLabel, cpuShare, diskPct, fmtBytes, fmtPct, memPct, monitor, toneFor,
    type ServerState, type Tone,
  } from "../monitor.svelte";
  import Meter from "./Meter.svelte";
  import TrendChart from "./TrendChart.svelte";

  interface Props { server: ServerState; apps: number }
  let { server, apps }: Props = $props();

  let history = $state<SamplePoint[]>([]);
  /// Which resource the "biggest users" list ranks by.
  let rankBy = $state<"mem" | "cpu">("mem");

  // Reload the stored trend whenever a new reading arrives.
  $effect(() => {
    void server.snapshot?.at;
    const key = server.key;
    untrack(() => {
      api.monitorHistory(key).then(h => { history = h; }).catch(() => {});
    });
  });

  const s = $derived(server.snapshot);
  const busy = $derived(s ? busyness(s.load1, s.cores) : null);
  const pts = (pick: (p: SamplePoint) => number | null) =>
    history.map(p => ({ t: new Date(p.at).getTime(), v: pick(p) }));

  /// The five running containers using the most of the chosen resource,
  /// whoever deployed them, each as a share of the whole server.
  const top = $derived.by(() => {
    if (!s) return [];
    return s.containers
      .filter(c => c.state === "running")
      .map(c => {
        const share = rankBy === "mem"
          ? (c.mem_bytes !== null && s.mem_total_bytes ? (c.mem_bytes / s.mem_total_bytes) * 100 : null)
          : cpuShare(c.cpu_pct, s.cores);
        return { c, share, owner: monitor.ownerOf(server.key, c) };
      })
      .filter(x => x.share !== null)
      .sort((a, b) => (b.share ?? 0) - (a.share ?? 0))
      .slice(0, 5);
  });
  const running = $derived(s ? s.containers.filter(c => c.state === "running").length : 0);

  const busyInk: Record<Tone, string> = { ok: "text-muted", warn: "text-warn", err: "text-err", muted: "text-muted" };

  function uptime(secs: number | null) {
    if (secs === null) return null;
    const d = Math.floor(secs / 86400);
    if (d >= 1) return `up ${d} day${d === 1 ? "" : "s"}`;
    const h = Math.floor(secs / 3600);
    return h >= 1 ? `up ${h} h` : "up < 1 h";
  }
</script>

<article class="border border-border rounded-lg bg-card p-4 space-y-4 min-w-0" aria-label="Server {server.host}">
  <header class="flex items-start justify-between gap-2">
    <div class="min-w-0">
      <h3 class="text-sm font-semibold font-mono truncate" title={server.key}>{server.host}</h3>
      <p class="text-[11px] text-muted">
        {apps} app{apps === 1 ? "" : "s"}
        {#if s} · {running} container{running === 1 ? "" : "s"} running{/if}
        {#if s && uptime(s.uptime_secs)} · {uptime(s.uptime_secs)}{/if}
      </p>
    </div>
    {#if server.error}
      <span class="text-[11px] font-medium text-err inline-flex items-center gap-1.5 shrink-0">
        <span class="w-1.5 h-1.5 rounded-full bg-err" aria-hidden="true"></span>Unreachable
      </span>
    {:else if s}
      <span class="text-[11px] font-medium text-ok inline-flex items-center gap-1.5 shrink-0">
        <span class="w-1.5 h-1.5 rounded-full bg-ok" aria-hidden="true"></span>Online
      </span>
    {:else}
      <span class="text-[11px] text-muted shrink-0">Checking…</span>
    {/if}
  </header>

  {#if server.error}
    <p class="text-xs text-muted leading-relaxed">{server.error}{s ? " Showing the last reading." : ""}</p>
  {/if}

  {#if s}
    <div class="space-y-2.5 {server.error ? 'opacity-60' : ''}">
      <div>
        <Meter label="CPU" pct={s.cpu_pct} tone={toneFor(s.cpu_pct, LIMITS.cpu)} value={fmtPct(s.cpu_pct)} detail={s.cores ? `of ${s.cores} CPU${s.cores === 1 ? "" : "s"}` : ""} />
        {#if busy}
          <p class="text-[11px] mt-1 {busyInk[busy.tone]}" title={busy.hint}>
            {busy.word}{busy.tone === "ok" ? ": plenty of room" : busy.tone === "warn" ? ": close to full use" : ": work is waiting"}
          </p>
        {/if}
      </div>
      <Meter label="Memory" pct={memPct(s)} tone={toneFor(memPct(s), LIMITS.mem)} value={fmtPct(memPct(s))} detail="{fmtBytes(s.mem_used_bytes)} of {fmtBytes(s.mem_total_bytes)}" />
      <Meter label="Disk" pct={diskPct(s)} tone={toneFor(diskPct(s), LIMITS.disk)} value={fmtPct(diskPct(s))} detail="{fmtBytes(s.disk_used_bytes)} of {fmtBytes(s.disk_total_bytes)}" />
    </div>

    <div>
      <div class="grid grid-cols-2 gap-3">
        <div>
          <div class="text-[10px] uppercase tracking-wider text-muted mb-1">CPU, {monitor.hours} h</div>
          <TrendChart points={pts(p => p.cpu_pct)} label="CPU" format={fmtPct} max={100} height={48} hours={monitor.hours} threshold={LIMITS.cpu[0]} thresholdNote={false} />
        </div>
        <div>
          <div class="text-[10px] uppercase tracking-wider text-muted mb-1">Memory, {monitor.hours} h</div>
          <TrendChart points={pts(p => p.mem_pct)} label="Memory" format={fmtPct} max={100} height={48} hours={monitor.hours} threshold={LIMITS.mem[0]} thresholdNote={false} />
        </div>
      </div>
      <p class="text-[10px] text-muted mt-1.5 flex items-center gap-1.5">
        <svg width="16" height="4" aria-hidden="true"><line x1="0" x2="16" y1="2" y2="2" class="stroke-warn/60" stroke-width="1" stroke-dasharray="4 3" /></svg>
        Above the dashed line counts as high ({LIMITS.cpu[0]}%).
      </p>
    </div>

    {#if top.length > 0}
      <section aria-label="Biggest users of {rankBy === 'mem' ? 'memory' : 'CPU'} on {server.host}">
        <div class="flex items-center justify-between mb-1.5">
          <h4 class="text-[10px] uppercase tracking-wider text-muted">Biggest users</h4>
          <div class="inline-flex rounded-md border border-border p-0.5 text-[10px]" role="group" aria-label="Rank by">
            <button
              class="px-1.5 py-0.5 rounded-sm {rankBy === 'mem' ? 'bg-secondary text-foreground' : 'text-muted hover:text-foreground'}"
              aria-pressed={rankBy === "mem"}
              onclick={() => (rankBy = "mem")}
            >Memory</button>
            <button
              class="px-1.5 py-0.5 rounded-sm {rankBy === 'cpu' ? 'bg-secondary text-foreground' : 'text-muted hover:text-foreground'}"
              aria-pressed={rankBy === "cpu"}
              onclick={() => (rankBy = "cpu")}
            >CPU</button>
          </div>
        </div>
        <ul class="space-y-1.5">
          {#each top as { c, share, owner } (c.name)}
            {@const name = containerLabel(c, owner)}
            <li>
              <button
                class="w-full text-left group rounded-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-default"
                disabled={!owner}
                onclick={() => owner && app.openMonitor({ projectPath: owner.project.path, env: owner.env.name })}
                title={owner ? `Open ${name.title}` : c.name}
              >
                <div class="flex items-baseline justify-between gap-2 text-[11px]">
                  <span class="min-w-0 truncate">
                    <span class="text-foreground {owner ? 'group-hover:underline underline-offset-2' : ''}">{name.title}</span>
                    <span class="text-muted"> · {name.sub}</span>
                  </span>
                  <span class="tabular-nums shrink-0">
                    <span class="font-semibold">{rankBy === "mem" ? fmtBytes(c.mem_bytes) : fmtPct(share)}</span>
                    {#if rankBy === "mem"}<span class="text-muted"> {fmtPct(share)}</span>{/if}
                  </span>
                </div>
                <div class="h-1 mt-0.5 rounded-full bg-secondary overflow-hidden" aria-hidden="true">
                  <div class="h-full rounded-full bg-accent" style="width: {Math.max(1.5, Math.min(100, share ?? 0))}%"></div>
                </div>
              </button>
            </li>
          {/each}
        </ul>
      </section>
    {/if}
  {/if}
</article>

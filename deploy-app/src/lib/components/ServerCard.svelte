<script lang="ts">
  import { untrack } from "svelte";
  import { api } from "../api";
  import type { SamplePoint } from "../types";
  import { LIMITS, diskPct, fmtBytes, fmtPct, memPct, toneFor, type ServerState } from "../monitor.svelte";
  import Meter from "./Meter.svelte";
  import TrendChart from "./TrendChart.svelte";

  interface Props { server: ServerState; apps: number }
  let { server, apps }: Props = $props();

  let history = $state<SamplePoint[]>([]);

  // Reload the stored trend whenever a new reading arrives.
  $effect(() => {
    void server.snapshot?.at;
    const key = server.key;
    untrack(() => {
      api.monitorHistory(key).then(h => { history = h; }).catch(() => {});
    });
  });

  const s = $derived(server.snapshot);
  const pts = (pick: (p: SamplePoint) => number | null) =>
    history.map(p => ({ t: new Date(p.at).getTime(), v: pick(p) }));

  function uptime(secs: number | null) {
    if (secs === null) return null;
    const d = Math.floor(secs / 86400);
    if (d >= 1) return `up ${d} day${d === 1 ? "" : "s"}`;
    const h = Math.floor(secs / 3600);
    return h >= 1 ? `up ${h} h` : "up < 1 h";
  }
</script>

<article class="border border-border rounded-lg bg-card p-4 space-y-3 min-w-0" aria-label="Server {server.host}">
  <header class="flex items-start justify-between gap-2">
    <div class="min-w-0">
      <h3 class="text-sm font-semibold font-mono truncate" title={server.key}>{server.host}</h3>
      <p class="text-[11px] text-muted">
        {apps} app{apps === 1 ? "" : "s"}
        {#if s?.cores} · {s.cores} CPU{s.cores === 1 ? "" : "s"}{/if}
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
      <Meter label="CPU" pct={s.cpu_pct} tone={toneFor(s.cpu_pct, LIMITS.cpu)} value={fmtPct(s.cpu_pct)} detail={s.load1 !== null ? `load ${s.load1.toFixed(2)}` : ""} />
      <Meter label="Memory" pct={memPct(s)} tone={toneFor(memPct(s), LIMITS.mem)} value={fmtPct(memPct(s))} detail="{fmtBytes(s.mem_used_bytes)} of {fmtBytes(s.mem_total_bytes)}" />
      <Meter label="Disk" pct={diskPct(s)} tone={toneFor(diskPct(s), LIMITS.disk)} value={fmtPct(diskPct(s))} detail="{fmtBytes(s.disk_used_bytes)} of {fmtBytes(s.disk_total_bytes)}" />
    </div>
    <div class="grid grid-cols-2 gap-3 pt-1">
      <div>
        <div class="text-[10px] uppercase tracking-wider text-muted mb-1">CPU, 24 h</div>
        <TrendChart points={pts(p => p.cpu_pct)} label="CPU" format={fmtPct} max={100} height={40} />
      </div>
      <div>
        <div class="text-[10px] uppercase tracking-wider text-muted mb-1">Memory, 24 h</div>
        <TrendChart points={pts(p => p.mem_pct)} label="Memory" format={fmtPct} max={100} height={40} />
      </div>
    </div>
  {/if}
</article>

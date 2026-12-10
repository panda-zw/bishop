<script lang="ts">
  import { api, openStream, onMetrics, onMetricsEnd, type OpenedStream } from "../api";
  import { explainError } from "../errors";
  import type { StreamEnd } from "../types";
  import Button from "./ui/Button.svelte";

  interface Props {
    projectPath: string;
    env: string;
    appName: string;
  }
  let { projectPath, env, appName }: Props = $props();

  interface Row {
    name: string;
    cpu: string;   // "0.12%"
    mem: string;   // "123MiB / 2GiB"
    memPct: string;
    net: string;
    block: string;
  }

  let rows = $state<Record<string, Row>>({});
  let error = $state<string | null>(null);
  let ended = $state<StreamEnd | null>(null);
  let stream: OpenedStream | null = null;
  /// Monotonic token: a start() that resolves after the effect already cleaned
  /// up (or restarted) must not keep its stream alive.
  let epoch = 0;

  const displayed = $derived.by(() => {
    const prefix = `${appName}-`;
    return Object.values(rows)
      .filter(r => r.name === appName || r.name.startsWith(prefix))
      .sort((a, b) => a.name.localeCompare(b.name));
  });

  function ingest(raw: string) {
    try {
      const j: Record<string, string> = JSON.parse(raw);
      const name = j.Name ?? j.Container ?? "";
      if (!name) return;
      rows = {
        ...rows,
        [name]: {
          name,
          cpu: j.CPUPerc ?? "",
          mem: j.MemUsage ?? "",
          memPct: j.MemPerc ?? "",
          net: j.NetIO ?? "",
          block: j.BlockIO ?? "",
        },
      };
    } catch {}
  }

  async function start() {
    await stop();
    const myEpoch = ++epoch;
    error = null;
    ended = null;
    try {
      const s = await openStream(
        (id) => [
          onMetrics(id, (raw) => { if (myEpoch === epoch) ingest(raw); }),
          onMetricsEnd(id, (end) => { if (myEpoch === epoch) ended = end; }),
        ],
        (id) => api.startMetrics(projectPath, env, id),
      );
      if (myEpoch !== epoch) {
        s.unlisten();
        try { await api.stopMetrics(s.id); } catch {}
        return;
      }
      stream = s;
    } catch (e) {
      if (myEpoch === epoch) error = explainError(e).message;
    }
  }

  async function stop() {
    epoch++;
    const s = stream;
    stream = null;
    if (s) {
      s.unlisten();
      try { await api.stopMetrics(s.id); } catch {}
    }
  }

  $effect(() => {
    projectPath; env;
    rows = {};
    start();
    return () => { stop(); };
  });
</script>

{#if error}
  <div class="flex items-center gap-3 text-xs text-err border border-err/30 bg-err/10 rounded-md px-3 py-2" role="alert">
    <span class="flex-1">Couldn't load live stats. {error}</span>
    <Button size="sm" variant="outline" onclick={start}>Try again</Button>
  </div>
{:else if displayed.length === 0}
  {#if ended}
    <div class="flex items-center gap-3 text-xs text-muted border border-border rounded-md px-3 py-2" role="status">
      <span class="flex-1">
        Live stats stopped before any data arrived.{ended.message ? ` ${ended.message}` : ""}
      </span>
      <Button size="sm" variant="outline" onclick={start}>Reconnect</Button>
    </div>
  {:else}
    <div class="text-xs text-muted" role="status">Waiting for the first stats from the server…</div>
  {/if}
{:else}
  <div class="border border-border rounded-lg overflow-hidden bg-card">
    <table class="w-full text-xs font-mono">
      <thead>
        <tr class="text-[10px] uppercase tracking-wider text-muted">
          <th class="text-left px-4 h-8 font-medium">container</th>
          <th class="text-right px-4 h-8 font-medium w-20">cpu</th>
          <th class="text-right px-4 h-8 font-medium w-20">mem%</th>
          <th class="text-right px-4 h-8 font-medium">memory</th>
        </tr>
      </thead>
      <tbody class="divide-y divide-border">
        {#each displayed as r (r.name)}
          <tr class="hover:bg-secondary/40 transition-colors">
            <td class="px-4 py-1.5 truncate">{r.name}</td>
            <td class="text-right px-4 py-1.5 tabular-nums">{r.cpu}</td>
            <td class="text-right px-4 py-1.5 tabular-nums">{r.memPct}</td>
            <td class="text-right px-4 py-1.5 tabular-nums">{r.mem}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
  {#if ended}
    <div class="mt-2 flex items-center gap-3 text-xs text-muted" role="status">
      <span class="flex-1">Live updates stopped.{ended.message ? ` ${ended.message}` : ""} The numbers above are the last ones received.</span>
      <Button size="sm" variant="outline" onclick={start}>Reconnect</Button>
    </div>
  {/if}
{/if}

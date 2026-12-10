<script lang="ts">
  /// One series over the last `hours`, as a 2px line. A gap in the readings
  /// (Bishop was closed, or the server was unreachable) breaks the line rather
  /// than drawing a straight bridge across time nobody measured.
  interface Point { t: number; v: number | null }
  interface Props {
    points: Point[];
    /// Accessible name and tooltip label, e.g. "CPU".
    label: string;
    format: (v: number) => string;
    /// Fixed top of the y-axis (100 for percentages); otherwise fits the data.
    max?: number;
    /// When fitting the data, never scale the axis below this, so small
    /// wiggles don't look like spikes.
    minTop?: number;
    hours?: number;
    height?: number;
    /// Show "24 h ago / now" and the top value.
    axis?: boolean;
    /// Where "high" starts, drawn as a dashed amber line (e.g. 85 for 85%).
    threshold?: number;
    /// Explain the dashed line under the chart. Off where a shared note does it.
    thresholdNote?: boolean;
  }
  let { points, label, format, max, minTop = 0, hours = 24, height = 56, axis = true, threshold, thresholdNote = true }: Props = $props();

  const W = 300; // viewBox width; the SVG stretches to its container
  const GAP_MS = 5 * 60_000;

  let el = $state<SVGSVGElement | null>(null);
  let hover = $state<number | null>(null); // index into `valid`
  let now = $state(Date.now());
  $effect(() => {
    void points;
    now = Date.now();
  });

  const start = $derived(now - hours * 3600_000);
  const valid = $derived(points.filter((p): p is { t: number; v: number } => p.v !== null && p.t >= start));
  const top = $derived.by(() => {
    if (max !== undefined) return max;
    const m = Math.max(0, ...valid.map(p => p.v));
    return Math.max(m > 0 ? m * 1.15 : 1, minTop);
  });

  const x = (t: number) => ((t - start) / (now - start)) * W;
  const y = (v: number) => height - 2 - (Math.min(v, top) / top) * (height - 4);

  const path = $derived.by(() => {
    let d = "";
    let prev: number | null = null;
    for (const p of valid) {
      const cmd = prev === null || p.t - prev > GAP_MS ? "M" : "L";
      d += `${cmd}${x(p.t).toFixed(1)},${y(p.v).toFixed(1)}`;
      prev = p.t;
    }
    return d;
  });

  /// A lone reading between gaps has no line to sit on; draw it as a dot.
  const lone = $derived(valid.filter((p, i) => {
    const before = valid[i - 1], after = valid[i + 1];
    return (!before || p.t - before.t > GAP_MS) && (!after || after.t - p.t > GAP_MS);
  }));

  function nearest(clientX: number) {
    if (!el || valid.length === 0) return null;
    const r = el.getBoundingClientRect();
    const t = start + ((clientX - r.left) / r.width) * (now - start);
    let best = 0;
    for (let i = 1; i < valid.length; i++) {
      if (Math.abs(valid[i].t - t) < Math.abs(valid[best].t - t)) best = i;
    }
    return best;
  }

  function onKey(e: KeyboardEvent) {
    if (valid.length === 0) return;
    const last = valid.length - 1;
    if (e.key === "ArrowLeft") hover = Math.max(0, (hover ?? last + 1) - 1);
    else if (e.key === "ArrowRight") hover = Math.min(last, (hover ?? -1) + 1);
    else if (e.key === "Home") hover = 0;
    else if (e.key === "End") hover = last;
    else if (e.key === "Escape") hover = null;
    else return;
    e.preventDefault();
  }

  const hovered = $derived(hover !== null ? valid[hover] ?? null : null);
  const latest = $derived(valid[valid.length - 1] ?? null);

  function when(t: number) {
    return new Date(t).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  }

  const summary = $derived(
    valid.length === 0
      ? `${label}: no readings yet`
      : `${label} over the last ${hours} hours. Latest ${format(latest!.v)}, highest ${format(Math.max(...valid.map(p => p.v)))}.`,
  );
</script>

<div class="relative">
  <!-- The summary is the accessible name; arrow keys move the readout for sighted keyboard users. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <svg
    bind:this={el}
    viewBox="0 0 {W} {height}"
    preserveAspectRatio="none"
    class="w-full block overflow-visible text-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 rounded-sm"
    style="height: {height}px"
    role="img"
    aria-label={summary}
    tabindex={valid.length ? 0 : -1}
    onpointermove={(e) => (hover = nearest(e.clientX))}
    onpointerleave={() => (hover = null)}
    onkeydown={onKey}
    onblur={() => (hover = null)}
  >
    <!-- Recessive baseline and top rule -->
    <line x1="0" x2={W} y1={height - 1} y2={height - 1} class="stroke-border" stroke-width="1" vector-effect="non-scaling-stroke" />
    <line x1="0" x2={W} y1="1" y2="1" class="stroke-border/50" stroke-width="1" stroke-dasharray="2 3" vector-effect="non-scaling-stroke" />
    {#if threshold !== undefined && threshold <= top}
      <line x1="0" x2={W} y1={y(threshold)} y2={y(threshold)} class="stroke-warn/60" stroke-width="1" stroke-dasharray="4 3" vector-effect="non-scaling-stroke" />
    {/if}
    {#if path}
      <path d={path} fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" vector-effect="non-scaling-stroke" />
    {/if}
    {#each lone as p (p.t)}
      <line x1={x(p.t)} x2={x(p.t)} y1={y(p.v)} y2={y(p.v)} stroke="currentColor" stroke-width="4" stroke-linecap="round" vector-effect="non-scaling-stroke" />
    {/each}
    {#if hovered}
      <line x1={x(hovered.t)} x2={x(hovered.t)} y1="0" y2={height} class="stroke-muted" stroke-width="1" vector-effect="non-scaling-stroke" />
    {/if}
  </svg>

  {#if hovered}
    {@const left = Math.min(Math.max((x(hovered.t) / W) * 100, 12), 88)}
    <div
      class="pointer-events-none absolute -top-1 -translate-y-full -translate-x-1/2 bishop-modal border rounded-md shadow-lg px-2 py-1 text-[11px] whitespace-nowrap z-10"
      style="left: {left}%"
    >
      <span class="font-semibold text-foreground tabular-nums">{format(hovered.v)}</span>
      <span class="text-muted"> {label} · {when(hovered.t)}</span>
    </div>
  {/if}

  {#if axis}
    <div class="flex justify-between text-[10px] text-muted mt-1 tabular-nums">
      <span>{hours} h ago {#if thresholdNote && threshold !== undefined && threshold <= top}<span class="text-warn/80"> · dashed line = high ({format(threshold)})</span>{/if}</span>
      {#if valid.length === 0}
        <span>No readings yet</span>
      {:else}
        <span>peak {format(Math.max(...valid.map(p => p.v)))}</span>
      {/if}
      <span>now</span>
    </div>
  {/if}
</div>

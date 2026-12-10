<script lang="ts">
  import type { Tone } from "../monitor.svelte";

  /// A labelled bar against a limit. The fill carries severity; the value is
  /// always printed, so the state never depends on colour alone.
  interface Props {
    label: string;
    pct: number | null;
    tone: Tone;
    value: string;
    detail?: string;
  }
  let { label, pct, tone, value, detail = "" }: Props = $props();

  const fill = { ok: "bg-accent", warn: "bg-warn", err: "bg-err", muted: "bg-muted" } as const;
  const track = { ok: "bg-accent/15", warn: "bg-warn/15", err: "bg-err/15", muted: "bg-secondary" } as const;
  const word = { ok: "", warn: "High", err: "Critical", muted: "" } as const;
</script>

<div class="space-y-1">
  <div class="flex items-baseline justify-between gap-2 text-xs">
    <span class="text-muted">{label}</span>
    <span class="tabular-nums">
      {#if word[tone]}<span class="{tone === 'err' ? 'text-err' : 'text-warn'} font-medium mr-1">{word[tone]}</span>{/if}
      <span class="font-semibold text-foreground">{value}</span>
      {#if detail}<span class="text-muted"> {detail}</span>{/if}
    </span>
  </div>
  <div
    class="h-1.5 rounded-full overflow-hidden {track[tone]}"
    role="meter"
    aria-label={label}
    aria-valuemin={0}
    aria-valuemax={100}
    aria-valuenow={pct ?? undefined}
    aria-valuetext={detail ? `${value} ${detail}` : value}
  >
    <div class="h-full rounded-full {fill[tone]} transition-[width] duration-500" style="width: {Math.min(100, Math.max(pct ?? 0, pct ? 2 : 0))}%"></div>
  </div>
</div>

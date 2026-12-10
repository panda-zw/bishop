<script lang="ts">
  import { monitor } from "../monitor.svelte";

  const OPTIONS = [
    { h: 1, label: "1 h" },
    { h: 6, label: "6 h" },
    { h: 24, label: "24 h" },
  ] as const;
</script>

<div class="inline-flex rounded-md border border-border p-0.5 text-xs" role="group" aria-label="Time range for charts">
  {#each OPTIONS as o (o.h)}
    <button
      class="px-2 py-1 rounded-sm transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50
        {monitor.hours === o.h ? 'bg-secondary text-foreground font-medium' : 'text-muted hover:text-foreground'}"
      aria-pressed={monitor.hours === o.h}
      title="Show the last {o.label} on every chart"
      onclick={() => (monitor.hours = o.h)}
    >{o.label}</button>
  {/each}
</div>

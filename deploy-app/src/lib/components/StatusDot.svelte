<script lang="ts">
  /// finished: a one-off job that exited cleanly (grey, not red).
  interface Props { state: string; health?: string | null; finished?: boolean }
  let { state, health = null, finished = false }: Props = $props();

  const color = $derived.by(() => {
    if (finished) return "bg-muted";
    if (state === "running" && health !== "unhealthy") return "bg-ok";
    if (state === "restarting" || health === "starting") return "bg-warn";
    if (state === "exited" || health === "unhealthy") return "bg-err";
    return "bg-muted";
  });

  const label = $derived(finished ? "finished" : health ?? state);
</script>

<span
  class="inline-block w-2 h-2 rounded-full {color}"
  role="img"
  aria-label={label}
  title={label}
></span>

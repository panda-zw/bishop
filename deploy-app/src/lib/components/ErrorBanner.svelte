<script lang="ts">
  /// Structured error banner — renders a BishopError above the raw log.
  /// Frontend is responsible for dispatching the action (open_scaffold,
  /// run_step, etc.) since only the surrounding page knows context like
  /// the current project + env.

  import type { BishopError } from "../types";
  import Button from "./ui/Button.svelte";
  import { dashActions } from "../stores.svelte";
  import { openExternal } from "../external";

  interface Props {
    error: BishopError;
    /// Called when the user clicks the action button. Override per-surface;
    /// defaults here cover the common deploy flow.
    onAction?: (err: BishopError) => void;
    /// What the "retry" action should do on this surface (re-run the step,
    /// re-test the connection, …). Without it a retry action is not offered.
    onRetry?: () => void;
  }

  let { error, onAction, onRetry }: Props = $props();

  let showRaw = $state(false);
  let copied = $state(false);
  let copyTimer: ReturnType<typeof setTimeout> | null = null;

  /// Whether the action button can actually do something here.
  const actionUsable = $derived.by(() => {
    const a = error.action;
    if (!a) return false;
    if (onAction) return true;
    if (a.kind === "retry") return !!onRetry;
    if (a.kind === "open_url" || a.kind === "copy") return !!a.payload;
    return true;
  });

  async function copyText(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = true;
      if (copyTimer) clearTimeout(copyTimer);
      copyTimer = setTimeout(() => (copied = false), 2000);
    } catch {}
  }

  function defaultAction(err: BishopError) {
    const a = err.action;
    if (!a) return;
    switch (a.kind) {
      case "open_url":
        if (a.payload) void openExternal(a.payload);
        break;
      case "retry":
        onRetry?.();
        break;
      case "open_scaffold":
        dashActions.openScaffold((a.payload ?? "compose") as any);
        break;
      case "run_step":
        if (a.payload && (a.payload === "setup-server" || a.payload === "setup-app")) {
          dashActions.runStep(a.payload);
        }
        break;
      case "copy":
        if (a.payload) void copyText(a.payload);
        break;
    }
  }

  function handle() {
    (onAction ?? defaultAction)(error);
  }
</script>

<div class="mx-5 mt-3 mb-1 rounded-md border border-err/40 bg-err/5 overflow-hidden">
  <div class="flex items-start gap-3 px-4 py-3">
    <span class="mt-0.5 shrink-0 w-5 h-5 inline-flex items-center justify-center rounded-full bg-err/15 text-err text-xs font-semibold" aria-hidden="true">!</span>
    <div class="flex-1 min-w-0">
      <div class="flex items-start justify-between gap-3">
        <div class="text-sm font-medium text-foreground">{error.message}</div>
        <code class="shrink-0 text-[10px] font-mono text-muted mt-0.5">{error.code}</code>
      </div>
      {#if error.hint}
        <div class="mt-1.5 text-xs text-muted leading-relaxed">{error.hint}</div>
      {/if}
      <div class="mt-2.5 flex items-center gap-2 flex-wrap">
        {#if error.action && actionUsable}
          <Button size="sm" onclick={handle}>
            {error.action.kind === "copy" && copied ? "Copied" : error.action.label}
          </Button>
        {/if}
        {#if error.docs_url}
          <Button size="sm" variant="outline" onclick={() => openExternal(error.docs_url!)}>
            Read the docs
          </Button>
        {/if}
        {#if error.raw}
          <button
            type="button"
            class="text-[11px] text-muted hover:text-foreground underline-offset-2 hover:underline"
            onclick={() => (showRaw = !showRaw)}
          >
            {showRaw ? "Hide" : "Show"} technical details
          </button>
          {#if showRaw}
            <button
              type="button"
              class="text-[11px] text-muted hover:text-foreground underline-offset-2 hover:underline"
              onclick={() => copyText(error.raw!)}
            >{copied ? "Copied" : "Copy"}</button>
          {/if}
        {/if}
      </div>
      {#if showRaw && error.raw}
        <pre class="mt-2 max-h-40 overflow-auto rounded bg-background/60 border border-border/60 p-2 text-[10px] leading-[15px] font-mono text-muted whitespace-pre-wrap">{error.raw}</pre>
      {/if}
    </div>
  </div>
</div>

<script lang="ts">
  import { confirmDialog } from "../confirm.svelte";
  import { trapFocus } from "../focus";
  import Button from "./ui/Button.svelte";

  /// Capture phase on window so Escape is consumed here and never reaches a
  /// modal underneath. Enter is NOT handled: it activates whichever button has
  /// focus (Cancel by default for destructive questions).
  function onKey(e: KeyboardEvent) {
    if (!confirmDialog.pending) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      confirmDialog.answer(false);
    }
  }
</script>

<svelte:window onkeydowncapture={onKey} />

{#if confirmDialog.pending}
  {@const p = confirmDialog.pending}
  {#key p.id}
    <div class="fixed inset-0 z-[55] flex items-center justify-center p-6">
      <div aria-hidden="true" class="absolute inset-0 bg-black/70 backdrop-blur-sm"></div>
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="confirm-title"
        aria-describedby={p.message ? "confirm-message" : undefined}
        use:trapFocus={{ initial: "[data-initial]" }}
        class="bishop-modal relative border rounded-lg shadow-2xl shadow-black/60 w-full max-w-sm p-5 space-y-4"
      >
        <div>
          <h2 id="confirm-title" class="text-sm font-semibold tracking-tight">{p.title}</h2>
          {#if p.message}
            <p id="confirm-message" class="text-xs text-muted mt-1.5 leading-relaxed whitespace-pre-line">{p.message}</p>
          {/if}
        </div>
        <div class="flex justify-end gap-2">
          <Button
            size="sm"
            variant="outline"
            data-initial={p.destructive ? "" : undefined}
            onclick={() => confirmDialog.answer(false)}
          >
            {p.cancelLabel ?? "Cancel"}
          </Button>
          <Button
            size="sm"
            variant={p.destructive ? "destructive" : "default"}
            data-initial={p.destructive ? undefined : ""}
            onclick={() => confirmDialog.answer(true)}
          >{p.confirmLabel ?? "Confirm"}</Button>
        </div>
      </div>
    </div>
  {/key}
{/if}

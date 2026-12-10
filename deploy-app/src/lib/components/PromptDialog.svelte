<script lang="ts">
  import { promptDialog } from "../prompt.svelte";
  import { trapFocus } from "../focus";
  import Button from "./ui/Button.svelte";
  import Input from "./ui/Input.svelte";

  let value = $state("");
  let problem = $state<string | null>(null);
  let seen = -1;

  // Reset the field whenever a new prompt reaches the front of the queue.
  $effect(() => {
    const p = promptDialog.pending;
    if (p && p.id !== seen) {
      seen = p.id;
      value = p.initialValue ?? "";
      problem = null;
    }
  });

  function onKey(e: KeyboardEvent) {
    if (!promptDialog.pending) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      promptDialog.answer(null);
    }
  }

  function submit(e: Event) {
    e.preventDefault();
    const p = promptDialog.pending;
    if (!p) return;
    const v = value.trim();
    const err = p.validate ? p.validate(v) : (v ? null : "Enter a value to continue.");
    if (err) { problem = err; return; }
    promptDialog.answer(v);
  }
</script>

<svelte:window onkeydowncapture={onKey} />

{#if promptDialog.pending}
  {@const p = promptDialog.pending}
  {#key p.id}
    <div class="fixed inset-0 z-[56] flex items-center justify-center p-6">
      <div aria-hidden="true" class="absolute inset-0 bg-black/70 backdrop-blur-sm"></div>
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="prompt-title"
        use:trapFocus={{ initial: "input" }}
        class="bishop-modal relative border rounded-lg shadow-2xl shadow-black/60 w-full max-w-md p-5"
      >
      <form onsubmit={submit} class="space-y-4">
        <div>
          <h2 id="prompt-title" class="text-sm font-semibold tracking-tight">{p.title}</h2>
          {#if p.message}
            <p class="text-xs text-muted mt-1.5 leading-relaxed whitespace-pre-line">{p.message}</p>
          {/if}
        </div>
        <div class="space-y-1.5">
          <Input
            class="font-mono"
            placeholder={p.placeholder}
            bind:value
            aria-label={p.title}
            aria-invalid={problem ? "true" : undefined}
            oninput={() => (problem = null)}
          />
          {#if problem}
            <div class="text-[11px] text-err" role="alert">{problem}</div>
          {/if}
        </div>
        <div class="flex justify-end gap-2">
          <Button size="sm" variant="outline" type="button" onclick={() => promptDialog.answer(null)}>Cancel</Button>
          <Button size="sm" type="submit">{p.confirmLabel ?? "OK"}</Button>
        </div>
      </form>
      </div>
    </div>
  {/key}
{/if}

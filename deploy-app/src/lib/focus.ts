const FOCUSABLE =
  'a[href], button:not([disabled]), textarea:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])';

export function focusablesIn(root: HTMLElement): HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE))
    .filter(el => el.offsetParent !== null || el.getClientRects().length > 0);
}

/// Svelte action for dialogs: moves focus inside (to `initial` if it matches,
/// else the first control), keeps Tab / Shift+Tab inside the node, and puts
/// focus back where it was when the dialog goes away.
export function trapFocus(node: HTMLElement, opts: { initial?: string } = {}) {
  const previous = document.activeElement as HTMLElement | null;

  queueMicrotask(() => {
    const target = (opts.initial ? node.querySelector<HTMLElement>(opts.initial) : null)
      ?? focusablesIn(node)[0];
    target?.focus();
  });

  function onKey(e: KeyboardEvent) {
    if (e.key !== "Tab") return;
    const list = focusablesIn(node);
    if (list.length === 0) { e.preventDefault(); return; }
    const first = list[0];
    const last = list[list.length - 1];
    const active = document.activeElement as HTMLElement | null;
    if (e.shiftKey) {
      if (active === first || !node.contains(active)) { e.preventDefault(); last.focus(); }
    } else if (active === last || !node.contains(active)) {
      e.preventDefault();
      first.focus();
    }
  }

  node.addEventListener("keydown", onKey);
  return {
    destroy() {
      node.removeEventListener("keydown", onKey);
      previous?.focus?.();
    },
  };
}

/// Keyboard behaviour for a dropdown menu (`role="menu"` with `role="menuitem*"`
/// children): focuses the first item on open, Arrow/Home/End move between
/// items, Escape closes and returns focus to the trigger, Tab closes.
export function menuKeys(node: HTMLElement, opts: { close: () => void }) {
  let current = opts;
  const trigger = node.parentElement?.querySelector<HTMLElement>('[aria-haspopup="menu"]') ?? null;
  const items = () => Array.from(node.querySelectorAll<HTMLElement>('[role^="menuitem"]'));

  queueMicrotask(() => items()[0]?.focus());

  function onKey(e: KeyboardEvent) {
    const list = items();
    const i = list.indexOf(document.activeElement as HTMLElement);
    switch (e.key) {
      case "Escape":
        e.preventDefault();
        e.stopPropagation(); // don't also close the modal underneath
        current.close();
        trigger?.focus();
        break;
      case "ArrowDown":
        e.preventDefault();
        list[(i + 1) % list.length]?.focus();
        break;
      case "ArrowUp":
        e.preventDefault();
        list[(i - 1 + list.length) % list.length]?.focus();
        break;
      case "Home":
        e.preventDefault();
        list[0]?.focus();
        break;
      case "End":
        e.preventDefault();
        list[list.length - 1]?.focus();
        break;
      case "Tab":
        current.close();
        break;
    }
  }

  node.addEventListener("keydown", onKey);
  return {
    update(next: { close: () => void }) { current = next; },
    destroy() { node.removeEventListener("keydown", onKey); },
  };
}

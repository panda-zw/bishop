export interface ConfirmOptions {
  title: string;
  message?: string;
  confirmLabel?: string;
  cancelLabel?: string;
  destructive?: boolean;
}

interface PendingConfirm extends ConfirmOptions {
  id: number;
  resolve: (ok: boolean) => void;
}

/// Confirmation dialogs are queued: a second `ask()` while one is showing waits
/// its turn instead of replacing (and orphaning) the first promise.
function createConfirm() {
  const state = $state<{ queue: PendingConfirm[] }>({ queue: [] });
  let seq = 0;

  return {
    get pending(): PendingConfirm | null { return state.queue[0] ?? null; },

    ask(opts: ConfirmOptions): Promise<boolean> {
      return new Promise<boolean>((resolve) => {
        state.queue = [...state.queue, { ...opts, id: ++seq, resolve }];
      });
    },

    answer(ok: boolean) {
      const head = state.queue[0];
      if (!head) return;
      state.queue = state.queue.slice(1);
      head.resolve(ok);
    },
  };
}

export const confirmDialog = createConfirm();
export type ConfirmStore = ReturnType<typeof createConfirm>;

/// Standard "you have unsaved edits" question, used by modals before they
/// throw work away.
export function confirmDiscard(what = "your changes"): Promise<boolean> {
  return confirmDialog.ask({
    title: "Discard unsaved changes?",
    message: `If you close now, ${what} will be lost.`,
    confirmLabel: "Discard",
    cancelLabel: "Keep editing",
    destructive: true,
  });
}

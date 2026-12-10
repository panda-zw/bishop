export interface PromptOptions {
  title: string;
  message?: string;
  placeholder?: string;
  initialValue?: string;
  confirmLabel?: string;
  /// Return an error message to keep the dialog open, or null when valid.
  validate?: (value: string) => string | null;
}

interface PendingPrompt extends PromptOptions {
  id: number;
  resolve: (value: string | null) => void;
}

/// In-app replacement for window.prompt (which does nothing in the Tauri
/// webview). Queued like confirmDialog.
function createPrompt() {
  const state = $state<{ queue: PendingPrompt[] }>({ queue: [] });
  let seq = 0;

  return {
    get pending(): PendingPrompt | null { return state.queue[0] ?? null; },

    ask(opts: PromptOptions): Promise<string | null> {
      return new Promise<string | null>((resolve) => {
        state.queue = [...state.queue, { ...opts, id: ++seq, resolve }];
      });
    },

    answer(value: string | null) {
      const head = state.queue[0];
      if (!head) return;
      state.queue = state.queue.slice(1);
      head.resolve(value);
    },
  };
}

export const promptDialog = createPrompt();

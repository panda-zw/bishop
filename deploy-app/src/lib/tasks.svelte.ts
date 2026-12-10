/**
 * Background task manager (factory-style store).
 *
 * Owns the lifecycle of long-running CLI streams (deploy / check / step).
 * Modals render state from here instead of holding it locally, so closing a
 * modal doesn't kill the stream — it just hides it. A running task keeps
 * accumulating lines and can be re-attached to its modal later.
 *
 * Streams are "listen first": the frontend picks the stream id, registers
 * every listener, and only then asks the backend to start. Output emitted
 * before a listener exists would otherwise be lost.
 */

import {
  api, openStream, onDeployLine, onDeployDone, onDeployError,
  onHealthLine, onHealthDone, onStepLine, onStepDone,
} from "./api";
import { toast } from "./toast.svelte";
import { confirmDialog } from "./confirm.svelte";
import { pushCapped } from "./lines";
import { setupProgress } from "./setupProgress.svelte";
import type { BishopError } from "./types";
import type { UnlistenFn } from "@tauri-apps/api/event";

export type TaskKind = "deploy" | "check" | "step";
export type TaskStatus = "running" | "success" | "failed" | "cancelled";

export interface Task {
  id: string;
  streamId: string;
  kind: TaskKind;
  title: string;
  commandLine: string;
  description?: string;
  projectPath: string;
  env: string;
  status: TaskStatus;
  exitCode: number | null;
  lines: string[];
  /// Structured error if the backend matched one from the catalog. Rendered
  /// as a banner above the raw log.
  bishopError: BishopError | null;
  startedAt: number;
  finishedAt: number | null;
  /// When the task last printed anything.
  lastOutputAt: number;
  /// The quiet spell the user chose to keep waiting through (its
  /// lastOutputAt), so the "may be stuck" warning doesn't come straight back.
  waitedThrough: number | null;
}

type TaskSeed = Omit<
  Task,
  "id" | "streamId" | "status" | "exitCode" | "lines" | "bishopError" | "startedAt" | "finishedAt"
  | "lastOutputAt" | "waitedThrough"
>;

const MAX_LINES = 5000;

/// A deploy or setup step that prints nothing for this long may be stuck:
/// typically an image upload that stalled on a slow connection, which can
/// hang for a long time without failing. Long enough that a big layer on a
/// slow but working link (which also prints nothing) doesn't trip it.
export const STALL_AFTER_MS = 8 * 60_000;

function createTasks() {
  const state = $state({
    items: [] as Task[],
    activeId: null as string | null,
    /// Ticks while tasks run, so "quiet for" times and stall warnings update.
    now: Date.now(),
  });
  let clock: ReturnType<typeof setInterval> | null = null;
  /// Tasks the user has already been notified about as possibly stuck.
  const stallNotified = new Set<string>();

  /// task id -> detach function for every listener registered for its stream.
  const listeners = new Map<string, () => void>();
  let seq = 0;

  function byId(id: string): Task | null {
    return state.items.find(t => t.id === id) ?? null;
  }

  /// Append in place — copying the whole 5000-line array for every event made
  /// long deploys quadratic.
  function pushLine(id: string, line: string) {
    const t = state.items.find(x => x.id === id);
    if (!t) return;
    pushCapped(t.lines, [line], MAX_LINES);
    t.lastOutputAt = Date.now();
  }

  function quietMs(t: Task): number {
    return Math.max(0, state.now - t.lastOutputAt);
  }

  function isStalled(t: Task): boolean {
    return t.status === "running"
      && (t.kind === "deploy" || t.kind === "step")
      && t.waitedThrough !== t.lastOutputAt
      && quietMs(t) >= STALL_AFTER_MS;
  }

  function tick() {
    state.now = Date.now();
    const running = state.items.filter(t => t.status === "running");
    for (const t of running) {
      if (!isStalled(t)) { stallNotified.delete(t.id); continue; }
      if (stallNotified.has(t.id)) continue;
      stallNotified.add(t.id);
      const mins = Math.round(quietMs(t) / 60_000);
      const title = `${t.title} may be stuck`;
      const body = `No new output for ${mins} minutes. Open Bishop to keep waiting, or stop and retry.`;
      void api.monitorAlert(title, body, { kind: "task", id: t.id }).then(shown => { if (!shown) toast.warn(title, body); }, () => toast.warn(title, body));
    }
    if (running.length === 0 && clock) { clearInterval(clock); clock = null; }
  }

  function startClock() {
    state.now = Date.now();
    if (!clock) clock = setInterval(tick, 15_000);
  }

  function updateStatus(id: string, status: TaskStatus, code: number | null) {
    const i = state.items.findIndex(t => t.id === id);
    if (i < 0) return;
    state.items[i] = { ...state.items[i], status, exitCode: code, finishedAt: Date.now() };
  }

  function finishTask(id: string, result: { ok: boolean; code: number | null }) {
    const t = byId(id);
    if (!t || t.status !== "running") return;
    updateStatus(id, result.ok ? "success" : "failed", result.code);
    detach(id);
    if (result.ok && t.kind === "step") setupProgress.recordStep(t.commandLine, t.projectPath, t.env);
  }

  function detach(id: string) {
    const un = listeners.get(id);
    if (!un) return;
    try { un(); } catch {}
    listeners.delete(id);
  }

  function createTask(seed: TaskSeed & { streamId: string }): Task {
    const id = `task-${++seq}`;
    const task: Task = {
      id,
      ...seed,
      status: "running",
      exitCode: null,
      lines: [],
      bishopError: null,
      startedAt: Date.now(),
      finishedAt: null,
      lastOutputAt: Date.now(),
      waitedThrough: null,
    };
    state.items = [...state.items, task];
    startClock();
    return task;
  }

  function removeTask(id: string) {
    detach(id);
    state.items = state.items.filter(x => x.id !== id);
    if (state.activeId === id) state.activeId = null;
  }

  function setBishopError(id: string, err: BishopError) {
    const i = state.items.findIndex(t => t.id === id);
    if (i < 0) return;
    state.items[i] = { ...state.items[i], bishopError: err };
  }

  /// Create the task, register every listener, THEN start the backend stream
  /// with our own id so no early output is lost. On failure the task is
  /// removed and the error rethrown (e.g. "A deploy to staging is already
  /// running.").
  async function launch(
    seed: TaskSeed,
    register: (taskId: string, streamId: string) => Promise<UnlistenFn>[],
    start: (streamId: string) => Promise<unknown>,
  ): Promise<string> {
    const streamId = crypto.randomUUID();
    const task = createTask({ ...seed, streamId });
    try {
      const opened = await openStream(() => register(task.id, streamId), start, streamId);
      listeners.set(task.id, opened.unlisten);
      // The stream may already have finished while start() was resolving.
      const t = byId(task.id);
      if (!t || t.status !== "running") opened.unlisten();
    } catch (e) {
      removeTask(task.id);
      throw e;
    }
    state.activeId = task.id;
    toastOnFinish(task.id);
    return task.id;
  }

  function toastOnFinish(id: string) {
    const check = () => {
      const t = byId(id);
      if (!t) return;
      if (t.status === "running") { setTimeout(check, 400); return; }
      if (state.activeId === id) return;
      if (t.status === "success") toast.success(t.title, "Completed successfully.");
      else if (t.status === "failed") toast.error(t.title, `Failed${t.exitCode !== null ? ` (exit ${t.exitCode})` : ""}`);
    };
    setTimeout(check, 400);
  }

  /// Stop a running task now (no question asked). Detaches the listeners so
  /// a late event from the dying process can't flip the status back.
  async function stopNow(id: string): Promise<boolean> {
    const cur = byId(id);
    if (!cur || cur.status !== "running") return false; // finished while the dialog was open
    try {
      if (cur.kind === "deploy") await api.cancelDeploy(cur.streamId);
      else if (cur.kind === "check") await api.cancelHealthCheck(cur.streamId);
      else if (cur.kind === "step") await api.cancelCliStep(cur.streamId);
    } catch {}
    detach(id);
    updateStatus(id, "cancelled", null);
    return true;
  }


  const self = {
    get items() { return state.items; },
    get activeId() { return state.activeId; },

    get active(): Task | null {
      return state.items.find(t => t.id === state.activeId) ?? null;
    },

    get running(): Task[] {
      return state.items.filter(t => t.status === "running");
    },

    byId,

    show(id: string) { state.activeId = id; },
    hide() { state.activeId = null; },

    dismiss(id: string) {
      const t = byId(id);
      if (!t || t.status === "running") return;
      removeTask(id);
    },

    /// True while a deploy for this exact (project, env) is running or starting.
    isDeploying(projectPath: string, env: string): boolean {
      return state.items.some(t =>
        t.kind === "deploy" && t.status === "running" && t.projectPath === projectPath && t.env === env);
    },

    /// The running deploy for (project, env), if any — so callers can reopen it.
    runningDeploy(projectPath: string, env: string): Task | null {
      return state.items.find(t =>
        t.kind === "deploy" && t.status === "running" && t.projectPath === projectPath && t.env === env) ?? null;
    },

    /// Ask first, then stop. Detaches the listeners so a late event from the
    /// dying process can't flip the status back.
    async cancel(id: string): Promise<boolean> {
      const t = byId(id);
      if (!t || t.status !== "running") return false;
      const ok = await confirmDialog.ask({
        title: `Stop "${t.title}"?`,
        message: t.kind === "deploy"
          ? "Stopping a deploy partway can leave the server half-updated. You can run the deploy again afterwards."
          : t.kind === "step"
            ? "Stopping a setup step partway can leave the server half-configured. It's safe to run it again."
            : "The check will stop and report nothing.",
        confirmLabel: "Stop it",
        cancelLabel: "Keep running",
        destructive: true,
      });
      if (!ok) return false;
      return stopNow(id);
    },

    /// How long a running task has printed nothing for.
    quietMs,
    /// True when a running deploy or step has printed nothing for a long
    /// time and the user hasn't chosen to keep waiting.
    isStalled,

    /// Hide the "may be stuck" warning until the task prints again.
    keepWaiting(id: string) {
      const t = byId(id);
      if (t) t.waitedThrough = t.lastOutputAt;
    },

    /// Stop a deploy that looks stuck and start the same deploy again. The
    /// finished build steps are cached, so the retry is usually quick.
    async stopAndRetry(id: string): Promise<boolean> {
      const t = byId(id);
      if (!t || t.status !== "running" || t.kind !== "deploy") return false;
      const ok = await confirmDialog.ask({
        title: `Stop and retry "${t.title}"?`,
        message: "Bishop stops this deploy and starts it again. Steps that already finished are reused, so the retry is usually quick. If the deploy was partway through updating the server, the retry finishes the job.",
        confirmLabel: "Stop and retry",
        cancelLabel: "Keep waiting",
      });
      if (!ok) return false;
      const { projectPath, env } = t;
      const wasOpen = state.activeId === id;
      if (!(await stopNow(id))) return false;
      // The old run frees its slot only once its process has exited (up to a
      // few seconds after the stop); try again until it has.
      for (let i = 0; i < 20; i++) {
        try {
          const next = await self.startDeploy(projectPath, env);
          if (!wasOpen) state.activeId = null;
          return !!next;
        } catch (e) {
          if (!String(e).includes("already running")) { toast.error("Couldn't restart the deploy", String(e)); return false; }
          await new Promise(r => setTimeout(r, 1000));
        }
      }
      toast.error("Couldn't restart the deploy", "The stopped deploy is still shutting down. Try again in a moment.");
      return false;
    },

    async startDeploy(projectPath: string, env: string): Promise<string> {
      if (self.isDeploying(projectPath, env)) {
        throw new Error(`A deploy to ${env} is already running.`);
      }
      return launch(
        {
          kind: "deploy",
          title: `Deploy — ${env}`,
          commandLine: `./deploy ${env}`,
          projectPath, env,
        },
        (taskId, streamId) => [
          onDeployLine(streamId, (l) => pushLine(taskId, l)),
          onDeployDone(streamId, (r) => finishTask(taskId, r)),
          onDeployError(streamId, (err) => setBishopError(taskId, err)),
        ],
        (streamId) => api.startDeploy(projectPath, env, streamId),
      );
    },

    async startHealthCheck(projectPath: string, env: string): Promise<string> {
      return launch(
        {
          kind: "check",
          title: `Health check — ${env}`,
          commandLine: `./deploy check ${env}`,
          projectPath, env,
        },
        (taskId, streamId) => [
          onHealthLine(streamId, (l) => pushLine(taskId, l)),
          onHealthDone(streamId, (r) => finishTask(taskId, r)),
        ],
        (streamId) => api.startHealthCheck(projectPath, env, streamId),
      );
    },

    async startCliStep(
      projectPath: string,
      subcommand: string,
      env: string,
      opts?: { title?: string; description?: string; acmeEmail?: string | null },
    ): Promise<string> {
      return launch(
        {
          kind: "step",
          title: opts?.title ?? `${subcommand} — ${env}`,
          commandLine: `./deploy ${subcommand} ${env}`,
          description: opts?.description,
          projectPath, env,
        },
        (taskId, streamId) => [
          onStepLine(streamId, (l) => pushLine(taskId, l)),
          onStepDone(streamId, (r) => finishTask(taskId, r)),
        ],
        (streamId) => api.startCliStep(projectPath, subcommand, env, streamId, opts?.acmeEmail ?? null),
      );
    },
  };

  return self;
}

export const tasks = createTasks();
export type TasksStore = ReturnType<typeof createTasks>;

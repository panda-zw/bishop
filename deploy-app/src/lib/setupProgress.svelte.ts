/// Which one-time setup steps have finished for each environment, so the
/// "Finish setting up" checklist can tick them off. Kept between launches.
///
/// Keys: `server:<project>\n<env>` and `app:<project>\n<env>` (a setup step
/// that succeeded), `hidden:<project>\n<env>` (checklist dismissed).

import { SvelteSet } from "svelte/reactivity";

const KEY = "bishop-setup-progress";

function load(): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch { return []; }
}

const done = new SvelteSet<string>(load());

function save() {
  try { localStorage.setItem(KEY, JSON.stringify([...done])); } catch {}
}

export type SetupMark = "server" | "app" | "hidden";

export const setupProgress = {
  has(mark: SetupMark, projectPath: string, env: string): boolean {
    return done.has(`${mark}:${projectPath}\n${env}`);
  },
  set(mark: SetupMark, projectPath: string, env: string, on = true) {
    const k = `${mark}:${projectPath}\n${env}`;
    if (on === done.has(k)) return;
    if (on) done.add(k); else done.delete(k);
    save();
  },
  /// Record a finished `./deploy setup-server|setup-app <env>` step.
  recordStep(commandLine: string, projectPath: string, env: string) {
    const m = /^\.\/deploy (setup-server|setup-app) /.exec(commandLine);
    if (m) this.set(m[1] === "setup-server" ? "server" : "app", projectPath, env);
  },
};

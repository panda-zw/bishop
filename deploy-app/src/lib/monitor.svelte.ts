/// Monitoring across every project: one reading per server, shared by all
/// the environments that live on it, turned into per-app status and a list of
/// things that need attention.

import { api } from "./api";
import { app } from "./stores.svelte";
import { network } from "./network.svelte";
import { explainError } from "./errors";
import type { ContainerStat, DeployRow, Environment, Project, ServerSnapshot } from "./types";

/// Poll intervals: quick while someone is looking at the monitoring page.
const FAST_MS = 15_000;
const SLOW_MS = 60_000;

export type Tone = "ok" | "warn" | "err" | "muted";

export interface ServerState {
  key: string;              // user@host
  host: string;
  snapshot: ServerSnapshot | null;
  error: string | null;
  checkedAt: number | null;
  loading: boolean;
}

export interface AppRow {
  project: Project;
  env: Environment;
  server: string;
  containers: ContainerStat[];
  tone: Tone;
  status: string;
  cpuPct: number | null;
  memBytes: number | null;
  lastDeploy: DeployRow | null;
}

export interface Issue {
  tone: "warn" | "err";
  title: string;
  detail: string;
  /// Where "Open" goes: an app drill-down, or nothing for a server-wide issue.
  focus: { projectPath: string; env: string } | null;
  server: string;
}

/// A readable name for any container: the Bishop app it belongs to when there
/// is one, else its compose project and service, else its raw name.
export function containerLabel(c: ContainerStat, owner: AppRow | undefined): { title: string; sub: string } {
  const svc = c.service ?? c.name;
  if (owner) return { title: `${owner.project.name} / ${owner.env.name}`, sub: svc };
  if (c.project) return { title: c.project, sub: `${svc} · not deployed by Bishop` };
  return { title: c.name, sub: "not deployed by Bishop" };
}

export const serverKey = (e: Environment) => `${e.ssh_user}@${e.ssh_host}`;
const envKey = (projectPath: string, env: string) => `${projectPath}\n${env}`;

/// Compose's project name for an app folder: lowercase, only [a-z0-9_-].
/// Must match `compose_project_name` in containers.rs.
function composeProject(appName: string) {
  return appName.toLowerCase().replace(/[^a-z0-9_-]/g, "");
}

/// Same rule as `belongs_to_app` in containers.rs.
export function belongsTo(c: ContainerStat, appName: string) {
  if (c.project !== null) return c.project === composeProject(appName);
  return c.name === appName || c.name === `${appName}-app`;
}

/// Thresholds for server resources: [warn, err] in percent.
export const LIMITS = { cpu: [85, 95], mem: [85, 95], disk: [85, 95] } as const;

export function toneFor(pct: number | null, [warn, err]: readonly [number, number]): Tone {
  if (pct === null) return "muted";
  if (pct >= err) return "err";
  if (pct >= warn) return "warn";
  return "ok";
}

/// Docker reports CPU per core (200% = two cores flat out). As a share of
/// the whole server it reads like the server's own CPU figure.
export function cpuShare(raw: number | null, cores: number | null): number | null {
  if (raw === null) return null;
  return cores && cores > 0 ? Math.min(100, raw / cores) : raw;
}

/// How busy the server has been over the last minute, in words. Load average
/// divided by CPU count: under 0.7 there's room to spare, over 1 work queues up.
export function busyness(load1: number | null, cores: number | null): { word: string; tone: Tone; hint: string } | null {
  if (load1 === null || !cores) return null;
  const r = load1 / cores;
  const hint = `Load ${load1.toFixed(2)} on ${cores} CPU${cores === 1 ? "" : "s"}: on average ${load1.toFixed(1)} tasks wanted a CPU over the last minute.`;
  if (r < 0.7) return { word: "Calm", tone: "ok", hint };
  if (r < 1) return { word: "Busy", tone: "warn", hint };
  return { word: "Overloaded", tone: "err", hint: hint + " Work is waiting its turn, so apps may feel slow." };
}

export function fmtBytes(n: number | null): string {
  if (n === null || !isFinite(n)) return "—";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return `${n >= 100 || i === 0 ? n.toFixed(0) : n.toFixed(1)} ${u[i]}`;
}

export function fmtPct(n: number | null): string {
  if (n === null || !isFinite(n)) return "—";
  return n < 10 ? `${n.toFixed(1)}%` : `${Math.round(n)}%`;
}

function pct(used: number | null, total: number | null) {
  return used !== null && total ? (used / total) * 100 : null;
}
export const memPct = (s: ServerSnapshot) => pct(s.mem_used_bytes, s.mem_total_bytes);
export const diskPct = (s: ServerSnapshot) => pct(s.disk_used_bytes, s.disk_total_bytes);

function appStatus(srv: ServerState | undefined, cs: ContainerStat[], deployed: boolean): { tone: Tone; status: string } {
  if (!srv || (!srv.snapshot && !srv.error)) return { tone: "muted", status: "Checking…" };
  if (srv.error) return { tone: "err", status: "Server unreachable" };
  if (!srv.snapshot!.docker_ok) return { tone: "err", status: "Docker isn't responding" };
  if (cs.length === 0) return deployed ? { tone: "err", status: "No containers" } : { tone: "muted", status: "Not deployed yet" };
  const restarting = cs.filter(c => c.state === "restarting");
  if (restarting.length) return { tone: "err", status: `${restarting.map(c => c.service ?? c.name).join(", ")} keeps restarting` };
  const unhealthy = cs.filter(c => c.health === "unhealthy");
  if (unhealthy.length) return { tone: "err", status: `${unhealthy.map(c => c.service ?? c.name).join(", ")} unhealthy` };
  const stopped = cs.filter(c => c.state !== "running");
  if (stopped.length) return { tone: "err", status: `${stopped.map(c => c.service ?? c.name).join(", ")} stopped` };
  if (cs.some(c => c.health === "starting")) return { tone: "warn", status: "Starting" };
  return { tone: "ok", status: "Running" };
}

function sum(xs: (number | null)[]): number | null {
  const v = xs.filter((x): x is number => x !== null);
  return v.length ? v.reduce((a, b) => a + b, 0) : null;
}

function createMonitor() {
  const state = $state({
    /// Time range for every chart on the monitoring pages.
    hours: 24 as 1 | 6 | 24,
    servers: {} as Record<string, ServerState>,
    lastDeploys: {} as Record<string, DeployRow | null>,
  });
  const inFlight = new Set<string>();
  let timer: ReturnType<typeof setTimeout> | null = null;
  let started = false;

  /// Every (project, env) that can be monitored.
  function targets() {
    const out: { project: Project; env: Environment }[] = [];
    for (const p of app.projects) {
      if (p.error) continue;
      for (const e of p.remotes) out.push({ project: p, env: e });
    }
    return out;
  }

  async function pollServer(key: string, projectPath: string, env: string, host: string) {
    if (inFlight.has(key)) return;
    inFlight.add(key);
    const prev = state.servers[key];
    state.servers[key] = {
      key, host,
      snapshot: prev?.snapshot ?? null,
      error: prev?.error ?? null,
      checkedAt: prev?.checkedAt ?? null,
      loading: true,
    };
    try {
      const snap = await api.monitorServer(projectPath, env);
      state.servers[key] = { key, host, snapshot: snap, error: null, checkedAt: Date.now(), loading: false };
    } catch (e) {
      // Keep the last good reading on screen, but mark the server unreachable.
      state.servers[key] = {
        key, host, snapshot: prev?.snapshot ?? null,
        error: explainError(e).message, checkedAt: Date.now(), loading: false,
      };
    } finally {
      inFlight.delete(key);
    }
  }

  async function refreshDeploys() {
    const next: Record<string, DeployRow | null> = {};
    await Promise.all(targets().map(async ({ project, env }) => {
      try {
        const rows = await api.listDeploys(project.path, env.name);
        next[envKey(project.path, env.name)] = rows[0] ?? null;
      } catch { /* history is best-effort */ }
    }));
    state.lastDeploys = next;
  }

  /// One round: each distinct server once, through the first environment on it.
  async function pollAll() {
    const seen = new Set<string>();
    const jobs: Promise<void>[] = [];
    for (const { project, env } of targets()) {
      const key = serverKey(env);
      if (seen.has(key)) continue;
      seen.add(key);
      jobs.push(pollServer(key, project.path, env.name, env.ssh_host));
    }
    // Forget servers no environment uses any more.
    for (const k of Object.keys(state.servers)) if (!seen.has(k)) delete state.servers[k];
    jobs.push(refreshDeploys());
    await Promise.all(jobs);
  }

  function schedule() {
    if (timer) clearTimeout(timer);
    const fast = app.view === "monitor" && !document.hidden;
    timer = setTimeout(tick, fast ? FAST_MS : SLOW_MS);
  }

  async function tick() {
    if (network.online) await pollAll();
    schedule();
  }

  const self = {
    get servers() { return state.servers; },
    get hours() { return state.hours; },
    set hours(h: 1 | 6 | 24) { state.hours = h; },

    /// The Bishop app a container belongs to, if any.
    ownerOf(server: string, c: ContainerStat): AppRow | undefined {
      return self.apps.find(a => a.server === server && belongsTo(c, a.env.app_name));
    },

    /// Start background polling (idempotent). The first round runs at once.
    start() {
      if (started) return;
      started = true;
      void tick();
      // Speed up as soon as the window comes back or the page opens.
      document.addEventListener("visibilitychange", () => { if (!document.hidden) schedule(); });
    },

    /// Poll now (e.g. on opening the page or pressing Refresh), then keep the rhythm.
    async refreshNow() {
      await pollAll();
      schedule();
    },

    get apps(): AppRow[] {
      return targets().map(({ project, env }) => {
        const server = serverKey(env);
        const srv = state.servers[server];
        const cs = (srv?.snapshot?.containers ?? []).filter(c => belongsTo(c, env.app_name));
        const lastDeploy = state.lastDeploys[envKey(project.path, env.name)] ?? null;
        const { tone, status } = appStatus(srv, cs, lastDeploy !== null);
        return {
          project, env, server, containers: cs, tone, status,
          cpuPct: cpuShare(sum(cs.map(c => c.cpu_pct)), srv?.snapshot?.cores ?? null),
          memBytes: sum(cs.map(c => c.mem_bytes)),
          lastDeploy,
        };
      });
    },

    get issues(): Issue[] {
      const out: Issue[] = [];
      for (const srv of Object.values(state.servers)) {
        const s = srv.snapshot;
        if (srv.error) {
          out.push({ tone: "err", title: `Can't reach ${srv.host}`, detail: srv.error, focus: null, server: srv.key });
          continue;
        }
        if (!s) continue;
        if (!s.docker_ok) out.push({ tone: "err", title: `Docker isn't responding on ${srv.host}`, detail: "Bishop couldn't list containers. Docker may be stopped, or this user can't use it.", focus: null, server: srv.key });
        const d = diskPct(s), m = memPct(s);
        const dt = toneFor(d, LIMITS.disk), mt = toneFor(m, LIMITS.mem), ct = toneFor(s.cpu_pct, LIMITS.cpu);
        if (dt === "warn" || dt === "err") out.push({ tone: dt, title: `${srv.host} is ${fmtPct(d)} full`, detail: `${fmtBytes((s.disk_total_bytes ?? 0) - (s.disk_used_bytes ?? 0))} free. Old Docker images are a common cause; \`docker system prune\` removes unused ones.`, focus: null, server: srv.key });
        if (mt === "warn" || mt === "err") out.push({ tone: mt, title: `${srv.host} memory at ${fmtPct(m)}`, detail: `${fmtBytes(s.mem_used_bytes)} of ${fmtBytes(s.mem_total_bytes)} in use. Apps may slow down or be stopped by the system.`, focus: null, server: srv.key });
        if (ct === "warn" || ct === "err") out.push({ tone: ct, title: `${srv.host} CPU at ${fmtPct(s.cpu_pct)}`, detail: "The server is busy. If this lasts, apps will respond slowly.", focus: null, server: srv.key });
      }
      for (const a of self.apps) {
        const focus = { projectPath: a.project.path, env: a.env.name };
        const name = `${a.project.name} / ${a.env.name}`;
        // A server-wide problem is already listed once above.
        const serverDown = state.servers[a.server]?.error || state.servers[a.server]?.snapshot?.docker_ok === false;
        if (!serverDown && (a.tone === "err" || a.tone === "warn")) {
          out.push({ tone: a.tone, title: `${name}: ${a.status}`, detail: a.containers.map(c => `${c.service ?? c.name}: ${c.status}`).join(" · ") || "Nothing is running for this app on the server.", focus, server: a.server });
        }
        if (a.lastDeploy?.status === "failed") {
          out.push({ tone: "warn", title: `${name}: last deploy failed`, detail: "The previous version may still be running. Open History to see what went wrong.", focus, server: a.server });
        }
      }
      return out.sort((x, y) => (x.tone === y.tone ? 0 : x.tone === "err" ? -1 : 1));
    },
  };
  return self;
}

export const monitor = createMonitor();

/**
 * Factory-style Svelte 5 stores.
 *
 * We deliberately avoid classes with `$state` class fields — that pattern
 * fails under Vite HMR because each module reload compiles a fresh class
 * definition whose `$state` signals live in a new runtime, leaving older
 * component subscriptions pointing at the previous runtime's signals.
 *
 * A factory closure keeps state in plain closure-captured variables proxied
 * through a single `$state({...})` object. The exported object's getters and
 * setters forward to that one proxy. Templates always read through the proxy
 * getter, so reactivity never fractures across compilations.
 */

import type { Project, Environment } from "./types";
import { api } from "./api";
import { confirmDialog, confirmDiscard } from "./confirm.svelte";
import { toast } from "./toast.svelte";
import { tasks } from "./tasks.svelte";
import { errText, rawError } from "./errors";
import { getSavedAcmeEmail } from "./acme";

/// Environment health states shown by the sidebar dots.
///   unknown  — haven't checked yet (initial load, or checking in progress)
///   up       — app container is running and healthy
///   starting — app container is restarting or still in "starting" health
///   missing  — SSH works but no containers with the expected name exist
///   down     — SSH unreachable, or app container exited
type EnvStatus = "unknown" | "up" | "starting" | "missing" | "down";

function createAppState() {
  const state = $state({
    projects: [] as Project[],
    activeProject: null as Project | null,
    activeEnv: null as Environment | null,
    /// Keyed by `${projectPath}::${envName}`.
    envStatuses: {} as Record<string, EnvStatus>,
    sidebarCollapsed: false,
    /// Which page fills the main area: one environment, or monitoring.
    view: "env" as "env" | "monitor",
    /// Monitoring drill-down: the (project, env) shown in detail, if any.
    monitorFocus: null as { projectPath: string; env: string } | null,
    /// Set when the project list couldn't be read (e.g. a damaged settings file).
    loadError: null as string | null,
  });

  /// (project, env) pairs with a probe in flight — slow SSH calls must not stack up.
  const probing = new Set<string>();

  // Hydrate from localStorage — the reactive proxy is already installed.
  try {
    state.sidebarCollapsed = localStorage.getItem("bishop-sidebar-collapsed") === "1";
  } catch {}


  function reachKey(projectPath: string, envName: string) {
    return `${projectPath}::${envName}`;
  }

  const self = {
    // ---- reactive accessors ----
    get projects() { return state.projects; },
    set projects(v: Project[]) { state.projects = v; },

    get activeProject() { return state.activeProject; },
    set activeProject(v: Project | null) { state.activeProject = v; },

    get activeEnv() { return state.activeEnv; },
    set activeEnv(v: Environment | null) { state.activeEnv = v; },

    get envStatuses() { return state.envStatuses; },

    get sidebarCollapsed() { return state.sidebarCollapsed; },

    get view() { return state.view; },
    get monitorFocus() { return state.monitorFocus; },
    /// Open the monitoring page, optionally drilled into one app.
    openMonitor(focus: { projectPath: string; env: string } | null = null) {
      state.view = "monitor";
      state.monitorFocus = focus;
    },

    get loadError() { return state.loadError; },

    // ---- methods ----
    /// Select a project. Re-selecting the active project keeps the current
    /// environment; pass `envName` to pick one explicitly (e.g. the one a
    /// wizard just created).
    selectProject(p: Project, envName?: string) {
      state.view = "env";
      const same = state.activeProject?.path === p.path;
      state.activeProject = p;
      const wanted = envName ?? (same ? state.activeEnv?.name : undefined);
      state.activeEnv =
        (wanted ? p.remotes.find(e => e.name === wanted) : undefined) ?? p.remotes[0] ?? null;
    },

    /// Add or replace a project by path — never creates a duplicate row.
    upsertProject(p: Project) {
      const i = state.projects.findIndex(x => x.path === p.path);
      state.projects = i >= 0
        ? state.projects.map(x => (x.path === p.path ? p : x))
        : [...state.projects, p];
    },

    /// (Re)load the project list. A failure is kept in `loadError` so the UI
    /// can say what happened instead of looking like "no projects".
    async loadProjects(): Promise<boolean> {
      try {
        const list = await api.listProjects();
        state.projects = list;
        state.loadError = null;
        const cur = state.activeProject;
        if (cur) {
          const fresh = list.find(p => p.path === cur.path);
          if (fresh) {
            // Refreshing the list must not pull the user off the monitoring page.
            const view = state.view;
            self.selectProject(fresh);
            state.view = view;
          }
        }
        return true;
      } catch (e) {
        state.loadError = rawError(e);
        return false;
      }
    },

    /// Stop tracking a project (files on disk are untouched). Asks first.
    async removeProject(path: string): Promise<boolean> {
      const ok = await confirmDialog.ask({
        title: "Remove project from Bishop?",
        message: "Bishop will stop tracking this project. Files on disk are untouched.",
        confirmLabel: "Remove",
        destructive: true,
      });
      if (!ok) return false;
      try {
        await api.removeProject(path);
      } catch (e) {
        toast.error("Couldn't remove the project", errText(e));
        return false;
      }
      state.projects = state.projects.filter(p => p.path !== path);
      api.refreshTray().catch(() => {});
      if (state.activeProject?.path === path) {
        const next = state.projects[0];
        if (next) self.selectProject(next);
        else { state.activeProject = null; state.activeEnv = null; }
      }
      toast.success("Project removed");
      return true;
    },

    selectEnv(e: Environment) {
      state.view = "env";
      state.activeEnv = e;
    },

    reachKey,

    /// Back-compat alias — earlier callers used reachFor(); now it returns
    /// the derived EnvStatus.
    reachFor(projectPath: string, envName: string): EnvStatus {
      return self.statusFor(projectPath, envName);
    },

    statusFor(projectPath: string, envName: string): EnvStatus {
      return state.envStatuses[reachKey(projectPath, envName)] ?? "unknown";
    },

    async probeAll() {
      for (const proj of state.projects) {
        for (const env of proj.remotes) {
          void self.probeOne(proj.path, env.name);
        }
      }
    },

    /// Probe one (project, env) pair. Uses `docker ps` over SSH so the result
    /// doubles as a reachability check AND an application-health signal.
    async probeOne(projectPath: string, envName: string) {
      const key = reachKey(projectPath, envName);
      const project = state.projects.find(p => p.path === projectPath);
      const env = project?.remotes.find(e => e.name === envName);
      if (!env) return;
      if (probing.has(key)) return;
      probing.add(key);

      try {
        const containers = await api.getContainers(projectPath, envName);
        const appContainer =
          containers.find(c => c.name === `${env.app_name}-app`)
          ?? containers.find(c => c.name.endsWith("-app"))
          ?? null;

        let status: EnvStatus;
        if (containers.length === 0 || !appContainer) {
          status = "missing";
        } else if (appContainer.state === "restarting" || appContainer.health === "starting") {
          status = "starting";
        } else if (appContainer.state === "running"
          && (appContainer.health === "healthy" || appContainer.health === null)) {
          status = "up";
        } else {
          status = "down";
        }

        state.envStatuses = { ...state.envStatuses, [key]: status };
      } catch {
        // SSH unreachable or docker ps errored — surface as down.
        state.envStatuses = { ...state.envStatuses, [key]: "down" };
      } finally {
        probing.delete(key);
      }
    },

    setSidebarCollapsed(v: boolean) {
      state.sidebarCollapsed = v;
      try { localStorage.setItem("bishop-sidebar-collapsed", v ? "1" : "0"); } catch {}
    },

    toggleSidebar() { self.setSidebarCollapsed(!state.sidebarCollapsed); },
  };

  return self;
}

export const app = createAppState();
export type AppStore = ReturnType<typeof createAppState>;

/// UI flags for modals + imperative actions the command palette can trigger.
export type EnvTab = "overview" | "history" | "settings";

function createDashActions() {
  const state = $state({
    /// Which tab of the environment page is showing.
    tab: "overview" as EnvTab,
    /// The App settings tab holds an unsaved edit — switching away asks first.
    settingsDirty: false,
    /// "<project>\n<env>" keys whose saved app settings aren't live until a restart.
    needsRestart: {} as Record<string, number>,
    showSettings: false,
    /// The setup wizard, when open: whether to start with the welcome page
    /// (first run, or the tour), and the project folder to add an environment to.
    setup: null as { intro: boolean; path: string | null } | null,
    showEditRemote: false,
    showScaffold: false,
    scaffoldInitialTab: "compose" as
      | "compose" | "dockerfile" | "dockerignore"
      | "sharedCompose" | "sharedTraefik" | "sharedInitDb",
    restarting: false,
    /// A deploy was interrupted to create deployment files; resume it once they're saved.
    resumeDeploy: false,
    scaffoldSaved: false,
  });

  const self = {
    get tab() { return state.tab; },
    get settingsDirty() { return state.settingsDirty; },

    needsRestart(projectPath: string, env: string) {
      return `${projectPath}\n${env}` in state.needsRestart;
    },
    /// When the settings were last saved, or null if nothing is waiting.
    needsRestartSince(projectPath: string, env: string): number | null {
      return state.needsRestart[`${projectPath}\n${env}`] ?? null;
    },
    markNeedsRestart(projectPath: string, env: string, on: boolean) {
      const k = `${projectPath}\n${env}`;
      const { [k]: _, ...rest } = state.needsRestart;
      state.needsRestart = on ? { ...rest, [k]: Date.now() } : rest;
    },
    set settingsDirty(v: boolean) { state.settingsDirty = v; },

    /// Switch the environment page's tab. Leaving App settings with an
    /// unsaved edit asks before throwing it away.
    async setTab(next: EnvTab) {
      if (next === state.tab) return;
      if (state.tab === "settings" && state.settingsDirty && !(await confirmDiscard())) return;
      state.settingsDirty = false;
      state.tab = next;
    },

    get showSettings() { return state.showSettings; },
    set showSettings(v: boolean) { state.showSettings = v; },

    get setup() { return state.setup; },
    /// Open the setup wizard. intro: start with the welcome page. path: add an
    /// environment to this existing project (its folder is already chosen).
    openSetup(opts: { intro?: boolean; path?: string } = {}) {
      state.setup = { intro: opts.intro ?? false, path: opts.path ?? null };
    },
    closeSetup() { state.setup = null; },

    get showEditRemote() { return state.showEditRemote; },
    set showEditRemote(v: boolean) { state.showEditRemote = v; },

    get showScaffold() { return state.showScaffold; },
    set showScaffold(v: boolean) { state.showScaffold = v; },
    get scaffoldInitialTab() { return state.scaffoldInitialTab; },

    openScaffold(
      initialTab: typeof state.scaffoldInitialTab = "compose",
    ) {
      if (!app.activeProject) return;
      state.scaffoldInitialTab = initialTab;
      state.showScaffold = true;
    },

    get restarting() { return state.restarting; },

    get resumeDeploy() { return state.resumeDeploy; },
    set resumeDeploy(v: boolean) { state.resumeDeploy = v; },
    get scaffoldSaved() { return state.scaffoldSaved; },
    set scaffoldSaved(v: boolean) { state.scaffoldSaved = v; },

    /// True while a deploy for the active environment is running.
    get deploying(): boolean {
      return !!app.activeProject && !!app.activeEnv
        && tasks.isDeploying(app.activeProject.path, app.activeEnv.name);
    },

    async deploy() {
      if (!app.activeProject || !app.activeEnv) return;
      const env = app.activeEnv;
      const proj = app.activeProject;

      // One deploy per environment at a time (button, ⌘D, palette, double click).
      const alreadyRunning = tasks.runningDeploy(proj.path, env.name);
      if (alreadyRunning) {
        toast.info(`A deploy to ${env.name} is already running`, "Showing its progress.");
        tasks.show(alreadyRunning.id);
        return;
      }

      // Prerequisite check — the CLI scp's several files to the server during
      // every deploy. Missing any of them produces a cryptic scp error; detect
      // up front and route the user to the scaffold flow with a clear message.
      try {
        const [hasCompose, shared] = await Promise.all([
          api.hasComposeFile(app.activeProject.path),
          api.sharedFileStatus(app.activeProject.path),
        ]);
        const missing: { key: typeof state.scaffoldInitialTab; label: string }[] = [];
        if (!hasCompose)       missing.push({ key: "compose",       label: "docker-compose.prod.yml" });
        if (!shared.compose)   missing.push({ key: "sharedCompose", label: "shared/docker-compose.yml" });
        if (!shared.traefik)   missing.push({ key: "sharedTraefik", label: "shared/traefik/traefik.yml" });
        if (!shared.init_db)   missing.push({ key: "sharedInitDb",  label: "shared/init-databases.sh" });

        if (missing.length > 0) {
          const list = missing.map(m => `• ${m.label}`).join("\n");
          const open = await confirmDialog.ask({
            title: `${missing.length} setup file${missing.length === 1 ? "" : "s"} missing`,
            message: `Bishop needs these files before it can copy your app to the server:\n\n${list}\n\nBishop can create them with sensible defaults. You can review and edit them before saving, and the deploy continues afterwards.`,
            confirmLabel: "Review and create",
            cancelLabel: "Cancel deploy",
          });
          if (!open) return;
          state.scaffoldInitialTab = missing[0].key;
          state.scaffoldSaved = false;
          state.resumeDeploy = true;
          state.showScaffold = true;
          return;
        }

        // Known-stale-template migrations. Older scaffolds of
        // docker-compose.prod.yml used `env_file: ../../.env` — docker compose
        // runs from the app dir on the server, so that path resolves to
        // /opt/.env (parent of the app dir) and the deploy fails. Offer a
        // targeted one-line fix that preserves all other edits.
        const migrations = await detectComposeMigrations(app.activeProject.path);
        if (migrations.length > 0) {
          const fixList = migrations.map(m => `• ${m.summary}`).join("\n");
          const ok = await confirmDialog.ask({
            title: "Fix an out-of-date setup file before deploying?",
            message: `Your docker-compose.prod.yml (in .deploy/infra) has settings from an older Bishop version that will fail on the server:\n\n${fixList}\n\nBishop can fix these in place. Every other line stays untouched.`,
            confirmLabel: "Fix and deploy",
            cancelLabel: "Cancel",
          });
          if (!ok) return;
          try {
            await applyComposeMigrations(app.activeProject.path, migrations);
            toast.success("Updated docker-compose.prod.yml");
          } catch (e) {
            toast.error("Couldn't update the file", errText(e));
            return;
          }
        }
      } catch { /* non-fatal — fall through and let the CLI's own error surface */ }

      const isProd = env.name === "production" || env.name === "prod" || env.name === "main";
      const ok = await confirmDialog.ask({
        title: `Deploy to ${env.name}?`,
        message: isProd
          ? `Bishop will send your latest code to ${env.ssh_host} and replace the running app. This is a live production environment, so visitors may notice a brief interruption.`
          : `Bishop will send your latest code to ${env.ssh_host} and replace the running app with the new version. (Behind the scenes this runs ./deploy ${env.name}.)`,
        confirmLabel: "Deploy",
        destructive: isProd,
      });
      if (!ok) return;
      try { await tasks.startDeploy(proj.path, env.name); }
      catch (e) { toast.error("Couldn't start the deploy", errText(e)); }
    },

    openEnv() { if (app.activeProject && app.activeEnv) void self.setTab("settings"); },
    openHistory() { if (app.activeProject && app.activeEnv) void self.setTab("history"); },

    openTerminal() {
      // Dynamic import to avoid the circular stores ↔ terminals dependency.
      import("./terminals.svelte").then(({ terminals }) => {
        if (app.activeProject && app.activeEnv) {
          const env = app.activeEnv;
          terminals.addOrFocusTab(
            { user: env.ssh_user, host: env.ssh_host, initial_cwd: env.app_dir },
            `${app.activeProject!.name} · ${env.name}`,
            `${env.ssh_user}@${env.ssh_host}`,
          );
        } else {
          terminals.show();
        }
      });
    },

    openSettings() { state.showSettings = true; },

    async runCheck() {
      if (!app.activeProject || !app.activeEnv) return;
      try { await tasks.startHealthCheck(app.activeProject.path, app.activeEnv.name); }
      catch (e) { toast.error("Couldn't start the check", errText(e)); }
    },

    async runStep(sub: "setup-server" | "setup-app") {
      if (!app.activeProject || !app.activeEnv) return;
      const env = app.activeEnv;
      const ok = await confirmDialog.ask({
        title: sub === "setup-server" ? `Prepare ${env.ssh_host}?` : `Prepare the app on ${env.ssh_host}?`,
        message: sub === "setup-server"
          ? `Installs what the server needs to run your apps: Docker, a web server that handles HTTPS (Traefik), and shared database and cache services (Postgres, Redis). Safe to repeat. Takes about 3–5 minutes.`
          : `Creates this app's folder and settings file (.env) on the server. Safe to repeat.`,
        confirmLabel: "Start",
      });
      if (!ok) return;
      try {
        await tasks.startCliStep(app.activeProject.path, sub, env.name, {
          title: sub === "setup-server" ? `Prepare server — ${env.name}` : `Prepare app — ${env.name}`,
          description: sub === "setup-server"
            ? `Installing Docker, Traefik, Postgres and Redis on ${env.ssh_host}.`
            : `Creating this app's folder and .env on ${env.ssh_host}.`,
          acmeEmail: sub === "setup-server" ? (getSavedAcmeEmail() || null) : null,
        });
      } catch (e) { toast.error(`Couldn't start the ${sub === "setup-server" ? "server" : "app"} setup`, errText(e)); }
    },

    async restart() {
      const proj = app.activeProject; const env = app.activeEnv;
      if (!proj || !env) return;
      if (state.restarting) return;
      if (tasks.isDeploying(proj.path, env.name)) {
        toast.info("A deploy is in progress", `Wait for the deploy to ${env.name} to finish before restarting.`);
        return;
      }
      const ok = await confirmDialog.ask({
        title: `Restart the app on ${env.name}?`,
        message: `Stops and starts the main app on ${env.ssh_host}. Visitors may see a brief interruption.`,
        confirmLabel: "Restart",
        destructive: true,
      });
      if (!ok) return;
      if (tasks.isDeploying(proj.path, env.name)) return;
      state.restarting = true;
      try {
        await api.restartService(proj.path, env.name, "app");
        self.markNeedsRestart(proj.path, env.name, false);
        toast.success(`Restarted app on ${env.name}`);
      } catch (e) {
        toast.error("Restart failed", errText(e));
      } finally {
        state.restarting = false;
      }
    },
  };

  return self;
}

export const dashActions = createDashActions();
export type DashActionsStore = ReturnType<typeof createDashActions>;

/// -------------------------------------------------------------------------
/// Compose file migrations — targeted fixes for known-bad patterns left over
/// from older template versions. Each migration names itself for the confirm
/// dialog and carries an idempotent transformer.
/// -------------------------------------------------------------------------

interface ComposeMigration {
  id: string;
  summary: string;
  pattern: RegExp;
  replacement: string;
}

const COMPOSE_MIGRATIONS: ComposeMigration[] = [
  {
    id: "env-file-parent-parent",
    summary: "Rewrite env_file: ../../.env → .env (path was wrong for the server layout).",
    pattern: /^(\s*-?\s*)(\.\.\/\.\.\/\.env)\s*$/gm,
    replacement: "$1.env",
  },
  {
    id: "ghcr-triple-slash",
    summary: "Fix broken GHCR image reference (ghcr.io///github.com/... → ghcr.io/...).",
    // Produced by an earlier git-URL parser bug on HTTPS remotes.
    pattern: /ghcr\.io\/+(?:github|gitlab|bitbucket)\.(?:com|org)\//g,
    replacement: "ghcr.io/",
  },
  {
    id: "network-name-traefik",
    summary: "Rename app network 'traefik' → 'proxy' (matches the shared stack + CLI network creation).",
    // Only rewrite within the networks list / network declarations, not any
    // text that happens to contain 'traefik'.
    pattern: /(^\s*-\s*)traefik(\s*$)/gm,
    replacement: "$1proxy$2",
  },
  {
    id: "network-name-traefik-decl",
    summary: "Rename top-level network declaration 'traefik:' → 'proxy:'.",
    pattern: /(^networks:\s*\n(?:.*\n)*?\s+)traefik:/gm,
    replacement: "$1proxy:",
  },
  {
    id: "network-name-shared",
    summary: "Rename app network 'shared' → 'shared-db' (matches the shared stack).",
    pattern: /(^\s*-\s*)shared(\s*$)/gm,
    replacement: "$1shared-db$2",
  },
  {
    id: "network-name-shared-decl",
    summary: "Rename top-level network declaration 'shared:' → 'shared-db:'.",
    pattern: /(^networks:\s*\n(?:.*\n)*?\s+)shared:(?!-db)/gm,
    replacement: "$1shared-db:",
  },
];

async function detectComposeMigrations(projectPath: string): Promise<ComposeMigration[]> {
  const content = await api.readComposeFile(projectPath);
  if (!content) return [];
  return COMPOSE_MIGRATIONS.filter(m => {
    // `test` with a stateful /g RegExp is fine here because we create fresh
    // copies when actually applying — but reset lastIndex to be safe.
    m.pattern.lastIndex = 0;
    return m.pattern.test(content);
  });
}

async function applyComposeMigrations(projectPath: string, migrations: ComposeMigration[]): Promise<void> {
  let content = await api.readComposeFile(projectPath);
  if (!content) return;
  for (const m of migrations) {
    m.pattern.lastIndex = 0;
    content = content.replace(m.pattern, m.replacement);
  }
  await api.writeComposeFile(projectPath, content);
}

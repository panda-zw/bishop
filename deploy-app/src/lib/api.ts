import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { AlertTarget, ServerSnapshot, SamplePoint,
  Project, Container, EnvLine, DeployDone, DeployRow, StreamEnd,
  TerminalTarget, SavedHost, SshConfigHost, BishopError,
} from "./types";
import { splitLines } from "./lines";

export interface SshTestResult {
  ok: boolean;
  message: string | null;
  error: BishopError | null;
  raw: string | null;
}

export const api = {
  addProject: (path: string) => invoke<Project>("add_project", { path }),
  listProjects: () => invoke<Project[]>("list_projects"),
  removeProject: (path: string) => invoke<void>("remove_project", { path }),
  getContainers: (projectPath: string, env: string) =>
    invoke<Container[]>("get_containers", { projectPath, env }),
  startLogStream: (projectPath: string, env: string, service: string, streamId?: string) =>
    invoke<string>("start_log_stream", { projectPath, env, service, streamId }),
  stopLogStream: (streamId: string) =>
    invoke<void>("stop_log_stream", { streamId }),
  startDeploy: (projectPath: string, env: string, streamId?: string) =>
    invoke<string>("start_deploy", { projectPath, env, streamId }),
  cancelDeploy: (streamId: string) =>
    invoke<void>("cancel_deploy", { streamId }),
  restartService: (projectPath: string, env: string, service: string) =>
    invoke<void>("restart_service", { projectPath, env, service }),
  getEnvVars: (projectPath: string, env: string) =>
    invoke<EnvLine[]>("get_env_vars", { projectPath, env }),
  setEnvVar: (projectPath: string, env: string, key: string, value: string) =>
    invoke<void>("set_env_var", { projectPath, env, key, value }),
  deleteEnvVar: (projectPath: string, env: string, key: string) =>
    invoke<void>("delete_env_var", { projectPath, env, key }),
  listDeploys: (projectPath: string, env: string) =>
    invoke<DeployRow[]>("list_deploys", { projectPath, env }),
  getDeployLog: (id: number) =>
    invoke<string | null>("get_deploy_log", { id }),
  startHealthCheck: (projectPath: string, env: string, streamId?: string) =>
    invoke<string>("start_health_check", { projectPath, env, streamId }),
  cancelHealthCheck: (streamId: string) =>
    invoke<void>("cancel_health_check", { streamId }),
  startTerminal: (target: TerminalTarget, cols: number, rows: number, streamId?: string) =>
    invoke<string>("start_terminal", { target, cols, rows, streamId }),
  termWrite: (streamId: string, data: string) =>
    invoke<void>("term_write", { streamId, data }),
  termResize: (streamId: string, cols: number, rows: number) =>
    invoke<void>("term_resize", { streamId, cols, rows }),
  termClose: (streamId: string) =>
    invoke<void>("term_close", { streamId }),
  startMetrics: (projectPath: string, env: string, streamId?: string) =>
    invoke<string>("start_metrics", { projectPath, env, streamId }),
  stopMetrics: (streamId: string) =>
    invoke<void>("stop_metrics", { streamId }),
  monitorServer: (projectPath: string, env: string) =>
    invoke<ServerSnapshot>("monitor_server", { projectPath, env }),
  /// target: what to open if the user comes back to Bishop from the notification.
  monitorAlert: (title: string, body: string, target?: AlertTarget) =>
    invoke<boolean>("monitor_alert", { title, body, target: target ?? null }),
  monitorHistory: (server: string, container?: string | null, hours?: number) =>
    invoke<SamplePoint[]>("monitor_history", { server, container: container ?? null, hours: hours ?? null }),
  testSsh: (user: string, host: string, port?: number | null, identityFile?: string | null) =>
    invoke<SshTestResult>("test_ssh", { user, host, port: port ?? undefined, identityFile: identityFile || undefined }),
  cloneSample: (destParent: string, folderName: string) =>
    invoke<string>("clone_sample", { destParent, folderName }),
  pasteFileLocal: (data: string, filename: string) =>
    invoke<string>("paste_file_local", { data, filename }),
  pasteFileRemote: (target: TerminalTarget, data: string, filename: string) =>
    invoke<string>("paste_file_remote", { target, data, filename }),
  opStatus: () => invoke<{ installed: boolean; signed_in: boolean }>("op_status"),
  opRead: (reference: string) => invoke<string>("op_read", { reference }),
  initProject: (input: InitProjectInput) => invoke<Project>("init_project", { input }),
  updateRemote: (input: UpdateRemoteInput) => invoke<Project>("update_remote", { input }),
  pingEnv: (projectPath: string, env: string) =>
    invoke<boolean>("ping_env", { projectPath, env }),
  startCliStep: (
    projectPath: string, subcommand: string, env: string,
    streamId?: string, acmeEmail?: string | null,
  ) =>
    invoke<string>("start_cli_step", { projectPath, subcommand, env, streamId, acmeEmail: acmeEmail || undefined }),
  cancelCliStep: (streamId: string) =>
    invoke<void>("cancel_cli_step", { streamId }),
  installDeployScript: (projectPath: string) =>
    invoke<string>("install_deploy_script", { projectPath }),
  hasLocalDeployScript: (projectPath: string) =>
    invoke<boolean>("has_local_deploy_script", { projectPath }),
  listSavedHosts: () => invoke<SavedHost[]>("list_saved_hosts"),
  addSavedHost: (host: Omit<SavedHost, "id"> & { id?: string }) =>
    invoke<SavedHost>("add_saved_host", { host: { id: "", ...host } }),
  updateSavedHost: (host: SavedHost) =>
    invoke<void>("update_saved_host", { host }),
  removeSavedHost: (id: string) =>
    invoke<void>("remove_saved_host", { id }),
  listSshConfigHosts: () => invoke<SshConfigHost[]>("list_ssh_config_hosts"),
  readScrollback: (hostKey: string) =>
    invoke<{ data: string; saved_at: number }>("read_scrollback", { hostKey }),
  writeScrollback: (hostKey: string, data: string) =>
    invoke<void>("write_scrollback", { hostKey, data }),
  clearScrollback: (hostKey: string) =>
    invoke<void>("clear_scrollback", { hostKey }),
  refreshTray: () => invoke<void>("refresh_tray"),
  setTrayTooltip: (tooltip: string) => invoke<void>("set_tray_tooltip", { tooltip }),
  hasComposeFile: (projectPath: string) => invoke<boolean>("has_compose_file", { projectPath }),
  readComposeFile: (projectPath: string) => invoke<string | null>("read_compose_file", { projectPath }),
  writeComposeFile: (projectPath: string, content: string) =>
    invoke<void>("write_compose_file", { projectPath, content }),
  hasDockerfile: (projectPath: string) => invoke<boolean>("has_dockerfile", { projectPath }),
  readDockerfile: (projectPath: string) => invoke<string | null>("read_dockerfile", { projectPath }),
  writeDockerfile: (projectPath: string, content: string) =>
    invoke<void>("write_dockerfile", { projectPath, content }),

  hasSharedFiles: (projectPath: string) => invoke<boolean>("has_shared_files", { projectPath }),
  sharedFileStatus: (projectPath: string) =>
    invoke<{ compose: boolean; init_db: boolean; traefik: boolean }>("shared_file_status", { projectPath }),
  readSharedCompose: (projectPath: string) => invoke<string | null>("read_shared_compose", { projectPath }),
  writeSharedCompose: (projectPath: string, content: string) =>
    invoke<void>("write_shared_compose", { projectPath, content }),
  readSharedTraefik: (projectPath: string) => invoke<string | null>("read_shared_traefik", { projectPath }),
  writeSharedTraefik: (projectPath: string, content: string) =>
    invoke<void>("write_shared_traefik", { projectPath, content }),
  readSharedInitDb: (projectPath: string) => invoke<string | null>("read_shared_init_db", { projectPath }),
  writeSharedInitDb: (projectPath: string, content: string) =>
    invoke<void>("write_shared_init_db", { projectPath, content }),

  hasDockerignore: (projectPath: string) => invoke<boolean>("has_dockerignore", { projectPath }),
  readDockerignore: (projectPath: string) => invoke<string | null>("read_dockerignore", { projectPath }),
  writeDockerignore: (projectPath: string, content: string) =>
    invoke<void>("write_dockerignore", { projectPath, content }),
};

export interface UpdateRemoteInput {
  project_path: string;
  env_name: string;
  ssh_user: string;
  ssh_host: string;
  app_name: string;
  domain?: string | null;
}

export interface InitProjectInput {
  project_path: string;
  env_name: string;
  ssh_user: string;
  ssh_host: string;
  app_name: string;
  domain?: string | null;
  app_port?: number | null;
  health_string?: string | null;
  health_path?: string | null;
  extra_containers?: string | null;
  data_dirs?: string | null;
  auto_secrets?: string | null;
  domain_templates?: string | null;
  /// Replace an existing environment of the same name. Without it the backend
  /// rejects with "An environment named '<env>' already exists."
  overwrite?: boolean;
}

/// ---------------------------------------------------------------------------
/// Event listeners. Line streams (logs / deploy / health / step) may deliver
/// several lines per event, joined by "\n"; the callbacks below always get one
/// line at a time. Terminal output stays base64.
/// ---------------------------------------------------------------------------

function lineListener(event: string, cb: (line: string) => void): Promise<UnlistenFn> {
  return listen<string>(event, (e) => {
    for (const line of splitLines(e.payload)) cb(line);
  });
}

export function onLogLine(streamId: string, cb: (line: string) => void): Promise<UnlistenFn> {
  return lineListener(`logs:${streamId}`, cb);
}

export function onLogEnd(streamId: string, cb: (end: StreamEnd) => void): Promise<UnlistenFn> {
  return listen<StreamEnd>(`logs:${streamId}:end`, (e) => cb(e.payload));
}

export function onDeployLine(streamId: string, cb: (line: string) => void): Promise<UnlistenFn> {
  return lineListener(`deploy:${streamId}`, cb);
}

export function onDeployDone(streamId: string, cb: (result: DeployDone) => void): Promise<UnlistenFn> {
  return listen<DeployDone>(`deploy:${streamId}:done`, (e) => cb(e.payload));
}

export function onDeployError(streamId: string, cb: (err: BishopError) => void): Promise<UnlistenFn> {
  return listen<BishopError>(`deploy:${streamId}:error`, (e) => cb(e.payload));
}

export function onHealthLine(streamId: string, cb: (line: string) => void): Promise<UnlistenFn> {
  return lineListener(`health:${streamId}`, cb);
}

export function onHealthDone(streamId: string, cb: (result: DeployDone) => void): Promise<UnlistenFn> {
  return listen<DeployDone>(`health:${streamId}:done`, (e) => cb(e.payload));
}

export function onTermOut(streamId: string, cb: (b64: string) => void): Promise<UnlistenFn> {
  return listen<string>(`term:${streamId}:out`, (e) => cb(e.payload));
}

export function onTermExit(streamId: string, cb: (code: number) => void): Promise<UnlistenFn> {
  return listen<number>(`term:${streamId}:exit`, (e) => cb(e.payload));
}

export function onMetrics(streamId: string, cb: (json: string) => void): Promise<UnlistenFn> {
  return listen<string>(`metrics:${streamId}`, (e) => {
    // One JSON object per line; tolerate several joined by "\n".
    for (const line of splitLines(e.payload)) cb(line);
  });
}

export function onMetricsEnd(streamId: string, cb: (end: StreamEnd) => void): Promise<UnlistenFn> {
  return listen<StreamEnd>(`metrics:${streamId}:end`, (e) => cb(e.payload));
}

export function onStepLine(streamId: string, cb: (line: string) => void): Promise<UnlistenFn> {
  return lineListener(`step:${streamId}`, cb);
}

export function onStepDone(streamId: string, cb: (result: DeployDone) => void): Promise<UnlistenFn> {
  return listen<DeployDone>(`step:${streamId}:done`, (e) => cb(e.payload));
}

/// ---------------------------------------------------------------------------
/// Listen-before-start. Output that is emitted before the frontend listens is
/// lost, so the frontend picks the stream id, registers every listener (and
/// waits for each registration to complete), and only then invokes the command
/// with that id. If registration or the command fails, nothing is left behind.
/// ---------------------------------------------------------------------------

export interface OpenedStream {
  id: string;
  /// Detach every listener registered for this stream. Safe to call twice.
  unlisten: () => void;
}

export async function openStream(
  register: (id: string) => Promise<UnlistenFn>[],
  start: (id: string) => Promise<unknown>,
  id: string = crypto.randomUUID(),
): Promise<OpenedStream> {
  const settled = await Promise.allSettled(register(id));
  const fns: UnlistenFn[] = [];
  let failure: unknown = null;
  let failed = false;
  for (const r of settled) {
    if (r.status === "fulfilled") fns.push(r.value);
    else { failed = true; failure = r.reason; }
  }
  const unlisten = () => {
    for (const fn of fns.splice(0)) { try { fn(); } catch {} }
  };
  if (failed) { unlisten(); throw failure; }
  try {
    await start(id);
  } catch (e) {
    unlisten();
    throw e;
  }
  return { id, unlisten };
}

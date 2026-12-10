/// One-off jobs (migrations, `*-init`, seeding) run once at deploy time and
/// exit on their own. Docker reports them as "Exited (0) …": that's success,
/// not an app that went down.
type ContainerLike = { state: string; status?: string | null };

export function exitedCleanly(c: ContainerLike): boolean {
  return c.state === "exited" && /^Exited \(0\)/.test(c.status ?? "");
}

/// The containers that are meant to keep running. Containers that exited
/// cleanly are left out, unless nothing else is running: then the whole
/// app was stopped, and they all count.
export function serviceContainers<T extends ContainerLike>(cs: T[]): T[] {
  const live = cs.filter(c => !exitedCleanly(c));
  return live.length ? live : cs;
}

/// A finished job, shown grey rather than red: it exited cleanly and the rest
/// of its app is still there.
export function isFinishedJob<T extends ContainerLike>(c: T, all: T[]): boolean {
  return exitedCleanly(c) && all.some(o => !exitedCleanly(o));
}

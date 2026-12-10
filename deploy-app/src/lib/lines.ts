/// Line-stream payloads (deploy / health / step / logs events) may carry
/// several lines joined by "\n". Split them back into individual lines,
/// ignoring the single empty piece produced by a trailing newline.
export function splitLines(payload: string): string[] {
  if (!payload) return [];
  const parts = payload.split("\n");
  if (parts.length > 1 && parts[parts.length - 1] === "") parts.pop();
  return parts.map(p => (p.endsWith("\r") ? p.slice(0, -1) : p));
}

/// Append `incoming` to `buf` in place and trim the oldest entries so at most
/// `max` remain. Mutating in place avoids copying a 5000-line array per event.
export function pushCapped<T>(buf: T[], incoming: T[], max: number): void {
  if (incoming.length === 0) return;
  for (const x of incoming) buf.push(x);
  if (buf.length > max) buf.splice(0, buf.length - max);
}

/// Parse what people type into a "connect to…" box:
///   ssh root@1.2.3.4 -p 2222        ssh -p 2222 -i ~/.ssh/key user@host
///   user@host:2222                  host:2222        user@[::1]:22
///   my-alias                        1.2.3.4
/// Returns null for input that can't be a destination.

export interface ParsedHost {
  user?: string;
  host?: string;
  port?: number;
  identity?: string;
  alias?: string;
}

function validPort(s: string): number | null {
  if (!/^\d{1,5}$/.test(s)) return null;
  const n = Number(s);
  return n >= 1 && n <= 65535 ? n : null;
}

function splitHostPort(s: string): { host: string; port?: number } | null {
  const m6 = /^\[([^\]]+)\](?::(\d+))?$/.exec(s);
  if (m6) {
    if (m6[2]) {
      const p = validPort(m6[2]);
      if (p === null) return null;
      return { host: m6[1], port: p };
    }
    return { host: m6[1] };
  }
  const i = s.lastIndexOf(":");
  // Exactly one colon means host:port. Several colons without brackets is a
  // bare IPv6 address, which is a host with no port.
  if (i >= 0 && s.indexOf(":") === i) {
    const port = validPort(s.slice(i + 1));
    const host = s.slice(0, i);
    if (port === null || !host) return null;
    return { host, port };
  }
  return { host: s };
}

function parseTarget(s: string): ParsedHost | null {
  if (!s || /\s/.test(s) || s.startsWith("-")) return null;
  const at = s.lastIndexOf("@");
  if (at >= 0) {
    const user = s.slice(0, at);
    const hp = splitHostPort(s.slice(at + 1));
    if (!user || !hp || !hp.host) return null;
    if (user.startsWith("-") || hp.host.startsWith("-")) return null;
    return { user, host: hp.host, port: hp.port };
  }
  // host:port with no user.
  if (/^[^:\s]+:\d+$/.test(s)) {
    const hp = splitHostPort(s);
    if (!hp) return null;
    return { host: hp.host, port: hp.port };
  }
  return { alias: s };
}

export function parseHostInput(input: string): ParsedHost | null {
  const s = input.trim();
  if (!s) return null;

  if (!/^ssh(\s|$)/.test(s)) return parseTarget(s);

  const tokens = s.split(/\s+/).slice(1);
  let port: number | undefined;
  let identity: string | undefined;
  let loginName: string | undefined;
  let target: string | undefined;

  for (let i = 0; i < tokens.length; i++) {
    const t = tokens[i];
    if (t === "-p" || t === "-i" || t === "-l") {
      const v = tokens[++i];
      if (v === undefined) return null;
      if (t === "-p") {
        const p = validPort(v);
        if (p === null) return null;
        port = p;
      } else if (t === "-i") identity = v;
      else loginName = v;
    } else if (/^-p\d+$/.test(t)) {
      const p = validPort(t.slice(2));
      if (p === null) return null;
      port = p;
    } else if (t.startsWith("-")) {
      continue; // unknown flag: ignore
    } else if (!target) {
      target = t;
    }
  }
  if (!target) return null;
  const r = parseTarget(target);
  if (!r) return null;
  if (loginName && !r.user) {
    // `ssh -l bob host` — an alias becomes a plain host once a user is given.
    r.user = loginName;
    if (r.alias) { r.host = r.alias; delete r.alias; }
  }
  return { ...r, port: port ?? r.port, identity };
}

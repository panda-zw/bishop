/// Turn whatever `invoke()` rejected with into text a person can act on.
/// The raw text is always kept so it can be shown under "Show details".

export interface ExplainedError {
  message: string;
  hint?: string;
  raw: string;
}

export function rawError(e: unknown): string {
  let s: string;
  if (typeof e === "string") s = e;
  else if (e instanceof Error) s = e.message;
  else if (e && typeof e === "object" && "message" in e) s = String((e as { message: unknown }).message);
  else s = String(e);
  return s.replace(/^Error:\s*/, "").trim();
}

const RULES: Array<{ re: RegExp; message: string; hint?: string }> = [
  { re: /permission denied/i,
    message: "The server refused your login.",
    hint: "Check the user name and that your SSH key is added to the server." },
  { re: /could not resolve hostname|name or service not known|nodename nor servname/i,
    message: "Can't find a server at that address.",
    hint: "Check the address for typos, and that you're online." },
  { re: /connection timed out|operation timed out|timed out/i,
    message: "The server didn't answer in time.",
    hint: "It may be offline, or a firewall is blocking SSH." },
  { re: /connection refused/i,
    message: "The server isn't accepting connections.",
    hint: "SSH may not be running on the server, or the port is different." },
  { re: /no route to host|network is unreachable/i,
    message: "Can't reach the server from this network.",
    hint: "Check your internet connection." },
  { re: /host key verification failed|remote host identification has changed/i,
    message: "The server's identity doesn't match what Bishop remembers.",
    hint: "This can happen after a server is rebuilt. Remove its old entry from ~/.ssh/known_hosts and try again." },
  { re: /connection closed by|connection reset|broken pipe/i,
    message: "The connection to the server dropped.",
    hint: "Try again in a moment." },
];

export function explainError(e: unknown): ExplainedError {
  const raw = rawError(e);
  for (const r of RULES) {
    if (r.re.test(raw)) return { message: r.message, hint: r.hint, raw };
  }
  const first = raw.split("\n").find(l => l.trim()) ?? raw;
  const message = raw.length <= 400 ? raw : first.slice(0, 300) + "…";
  return { message: message || "Something went wrong.", raw };
}

/// One-line friendly text for toasts and inline messages.
export function errText(e: unknown): string {
  return explainError(e).message;
}

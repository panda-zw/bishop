/// The optional "email for SSL certificate notices" given to setup-server.
/// Remembered locally so wizards and the Setup menu can reuse it.

const KEY = "bishop-acme-email";

export function isValidEmail(v: string): boolean {
  return /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(v.trim());
}

export function getSavedAcmeEmail(): string {
  try { return localStorage.getItem(KEY) ?? ""; } catch { return ""; }
}

export function saveAcmeEmail(v: string) {
  try {
    const t = v.trim();
    if (t) localStorage.setItem(KEY, t); else localStorage.removeItem(KEY);
  } catch {}
}

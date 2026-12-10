import { open } from "@tauri-apps/plugin-shell";

/// Open a web page in the user's browser. `window.open` doesn't leave the
/// webview in Tauri, so go through the shell plugin. Only http(s) is allowed.
export async function openExternal(url: string): Promise<void> {
  if (!/^https?:\/\//i.test(url)) return;
  try {
    await open(url);
  } catch {
    try { window.open(url, "_blank", "noopener"); } catch {}
  }
}

/// Click handler for `<a href="https://…">` so links open in the browser.
export function interceptLink(e: MouseEvent) {
  const a = e.currentTarget as HTMLAnchorElement | null;
  const href = a?.getAttribute("href");
  if (!href) return;
  e.preventDefault();
  void openExternal(href);
}

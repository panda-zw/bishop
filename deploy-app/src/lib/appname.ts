/**
 * Default server app name for a project folder + environment.
 *
 * The backend only accepts `[A-Za-z0-9_-]` without a leading `-` (dots would
 * be read as the start of the domain in `user@host:app.domain`), so a folder
 * like "My Site.v2" becomes "my-site-v2".
 */
export function defaultAppName(folderPath: string, envName: string): string {
  const folder = folderPath.split("/").filter(Boolean).pop() ?? "";
  const base = folder
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-+|-+$/g, "") || "app";
  return envName === "production" ? base : `${base}-${envName}`;
}

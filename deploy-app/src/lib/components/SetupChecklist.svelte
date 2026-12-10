<script lang="ts">
  /// "Finish setting up": the one-time steps for a new environment, as a
  /// checklist at the top of its Overview. Each step is ticked from what
  /// Bishop can see (a setup step that succeeded, the server already running
  /// Traefik for other apps, the files in the project, a successful deploy).
  /// Once the app has deployed and is running, the checklist goes away; the
  /// steps stay in the "…" menu for re-running.

  import { untrack } from "svelte";
  import { api } from "../api";
  import { dashActions } from "../stores.svelte";
  import { tasks } from "../tasks.svelte";
  import { monitor, serverKey } from "../monitor.svelte";
  import { setupProgress } from "../setupProgress.svelte";
  import type { Container, DeployRow, Environment } from "../types";
  import Button from "./ui/Button.svelte";

  interface Props {
    projectPath: string;
    env: Environment;
    containers: Container[];
    lastDeploy: DeployRow | null;
    /// Containers haven't been read yet, or the server can't be reached:
    /// Bishop can't tell what's set up, so the checklist stays hidden.
    loading: boolean;
  }
  let { projectPath, env, containers, lastDeploy, loading }: Props = $props();

  // ---------- deployment files ----------
  type FileTab = "compose" | "sharedCompose" | "sharedTraefik" | "sharedInitDb";
  let missingFiles = $state<{ tab: FileTab; label: string }[] | null>(null);

  async function checkFiles() {
    try {
      const [compose, shared] = await Promise.all([api.hasComposeFile(projectPath), api.sharedFileStatus(projectPath)]);
      const missing: { tab: FileTab; label: string }[] = [];
      if (!compose) missing.push({ tab: "compose", label: "docker-compose.prod.yml" });
      if (!shared.compose) missing.push({ tab: "sharedCompose", label: "shared/docker-compose.yml" });
      if (!shared.traefik) missing.push({ tab: "sharedTraefik", label: "shared/traefik/traefik.yml" });
      if (!shared.init_db) missing.push({ tab: "sharedInitDb", label: "shared/init-databases.sh" });
      missingFiles = missing;
    } catch {
      missingFiles = null;
    }
  }
  // Check now, and again whenever the files editor closes.
  $effect(() => {
    if (!dashActions.showScaffold) untrack(checkFiles);
  });

  // ---------- what's done ----------
  const running = $derived(containers.some(c => c.state === "running"));
  const deployed = $derived(lastDeploy?.status === "success");
  /// The server already runs Bishop's web server, e.g. for other apps.
  const serverHasTraefik = $derived(
    (monitor.servers[serverKey(env)]?.snapshot?.containers ?? []).some(c => /(^|[-_])traefik([-_]|$)/.test(c.name) && c.state === "running"),
  );

  const serverDone = $derived(setupProgress.has("server", projectPath, env.name) || serverHasTraefik || running || deployed);
  const appDone = $derived(setupProgress.has("app", projectPath, env.name) || running || deployed);
  const filesDone = $derived(missingFiles !== null && missingFiles.length === 0);
  const deployDone = $derived(running || deployed);

  const hidden = $derived(setupProgress.has("hidden", projectPath, env.name));
  const show = $derived(!loading && !deployDone && !hidden);

  function stepTask(sub: "setup-server" | "setup-app") {
    return tasks.items.find(t => t.kind === "step" && t.status === "running"
      && t.projectPath === projectPath && t.env === env.name && t.commandLine.startsWith(`./deploy ${sub} `)) ?? null;
  }
  const serverTask = $derived(stepTask("setup-server"));
  const appTask = $derived(stepTask("setup-app"));
  const deployTask = $derived(tasks.runningDeploy(projectPath, env.name));

  interface Item {
    id: string;
    title: string;
    detail: string;
    done: boolean;
    doneNote?: string;
    runningTaskId: string | null;
    action: string;
    run: () => void;
  }
  const items = $derived<Item[]>([
    {
      id: "server",
      title: "Prepare the server",
      detail: `Installs Docker, a web server that handles https (Traefik), Postgres and Redis on ${env.ssh_host}. About 3–5 minutes.`,
      done: serverDone,
      doneNote: serverHasTraefik && !setupProgress.has("server", projectPath, env.name) ? "Already set up for other apps" : undefined,
      runningTaskId: serverTask?.id ?? null,
      action: "Prepare",
      run: () => dashActions.runStep("setup-server"),
    },
    {
      id: "app",
      title: "Prepare the app on the server",
      detail: "Creates the app's folder and its settings file (.env).",
      done: appDone,
      runningTaskId: appTask?.id ?? null,
      action: "Prepare",
      run: () => dashActions.runStep("setup-app"),
    },
    {
      id: "files",
      title: "Create the deployment files",
      detail: missingFiles && missingFiles.length
        ? `Missing: ${missingFiles.map(m => m.label).join(", ")}. Bishop fills in sensible defaults you can review.`
        : "How the app runs on the server (docker-compose) and the shared web server and database settings.",
      done: filesDone,
      runningTaskId: null,
      action: "Create",
      run: () => dashActions.openScaffold(missingFiles?.[0]?.tab ?? "compose"),
    },
    {
      id: "deploy",
      title: "Deploy for the first time",
      detail: "Builds your app and publishes it.",
      done: deployDone,
      runningTaskId: deployTask?.id ?? null,
      action: "Deploy",
      run: () => void dashActions.deploy(),
    },
  ]);
  const doneCount = $derived(items.filter(i => i.done).length);
  /// The first step still to do gets the main button.
  const nextId = $derived(items.find(i => !i.done)?.id ?? null);
</script>

{#if show}
  <section class="border border-border rounded-lg bg-card" aria-labelledby="setup-checklist-title">
    <div class="flex items-baseline justify-between gap-3 px-4 pt-3 pb-2">
      <div>
        <h2 id="setup-checklist-title" class="text-sm font-semibold">Finish setting up {env.name}</h2>
        <p class="text-xs text-muted mt-0.5">{doneCount} of {items.length} done. Each step is safe to run again.</p>
      </div>
      <button
        class="text-xs text-muted hover:text-foreground underline underline-offset-4 rounded-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        onclick={() => setupProgress.set("hidden", projectPath, env.name)}
        title="Hide this checklist. The steps stay in the … menu."
      >Hide</button>
    </div>
    <ol class="px-2 pb-2">
      {#each items as item, i (item.id)}
        {@const isNext = item.id === nextId}
        <li class="flex items-start gap-3 rounded-md px-2 py-2.5 {isNext ? 'bg-secondary/50' : ''}">
          <span
            class="mt-0.5 w-5 h-5 shrink-0 rounded-full border flex items-center justify-center text-[10px] font-semibold
              {item.done ? 'bg-ok text-background border-ok' : item.runningTaskId ? 'border-warn text-warn' : 'border-border text-muted'}"
            aria-hidden="true"
          >{item.done ? "✓" : i + 1}</span>
          <div class="flex-1 min-w-0">
            <div class="text-sm {item.done ? 'text-muted' : 'font-medium'}">
              {item.title}<span class="sr-only">{item.done ? " (done)" : item.runningTaskId ? " (running)" : ""}</span>
            </div>
            {#if item.done && item.doneNote}
              <div class="text-xs text-muted mt-0.5">{item.doneNote}</div>
            {:else if !item.done}
              <div class="text-xs text-muted mt-0.5">{item.detail}</div>
            {/if}
          </div>
          {#if item.runningTaskId}
            <Button size="sm" variant="outline" onclick={() => tasks.show(item.runningTaskId!)}>Running… view</Button>
          {:else if !item.done}
            <Button size="sm" variant={isNext ? "default" : "outline"} onclick={item.run}>{item.action}</Button>
          {/if}
        </li>
      {/each}
    </ol>
  </section>
{/if}

<script lang="ts">
  import { app } from "../stores.svelte";
  import { api } from "../api";
  import Modal from "./Modal.svelte";
  import Button from "./ui/Button.svelte";
  import Input from "./ui/Input.svelte";
  import Field from "./ui/Field.svelte";
  import { dashActions } from "../stores.svelte";
  import { tasks } from "../tasks.svelte";
  import { toast } from "../toast.svelte";
  import { confirmDialog, confirmDiscard } from "../confirm.svelte";
  import { errText, rawError } from "../errors";
  import { getSavedAcmeEmail, saveAcmeEmail, isValidEmail } from "../acme";

  interface Props { onClose: () => void }
  let { onClose }: Props = $props();

  let step = $state(0);

  /* svelte-ignore state_referenced_locally */
  let projectPath = $state(dashActions.initPath ?? "");
  let envName = $state("staging");
  let sshUser = $state("root");
  let sshHost = $state("");
  let appName = $state("");
  let domain = $state("");
  let appPort = $state<number>(3000);
  let healthString = $state("ok");
  let healthPath = $state("/health");
  let extraContainers = $state("");
  let dataDirs = $state("");
  let autoSecrets = $state("JWT_SECRET");
  let domainTemplates = $state("");
  /* svelte-ignore state_referenced_locally */
  let acmeEmail = $state(getSavedAcmeEmail());
  const acmeEmailBad = $derived(acmeEmail.trim() !== "" && !isValidEmail(acmeEmail));

  // Opened for an existing folder (e.g. a project with no environments yet):
  // suggest an app name straight away.
  $effect(() => {
    if (projectPath && !appName) {
      const base = projectPath.split("/").filter(Boolean).pop()?.toLowerCase().replace(/_/g, "-") ?? "app";
      appName = envName === "production" ? base : `${base}-${envName}`;
    }
  });

  let busy = $state(false);
  let error = $state<string | null>(null);
  let created = $state(false);

  type StepState = "pending" | "running" | "done" | "failed";
  let serverTaskId = $state<string | null>(null);
  let appTaskId = $state<string | null>(null);

  /// Derive step state from the task store so we stay in sync even if the user
  /// minimized/cancelled the task from the background bar.
  const serverState = $derived.by<StepState>(() => stateFromTask(serverTaskId));
  const appState = $derived.by<StepState>(() => stateFromTask(appTaskId));

  function stateFromTask(id: string | null): StepState {
    if (!id) return "pending";
    const t = tasks.byId(id);
    if (!t) return "pending";
    if (t.status === "running") return "running";
    if (t.status === "success") return "done";
    return "failed";
  }

  async function runStep(sub: "setup-server" | "setup-app") {
    if (sub === "setup-server" && acmeEmailBad) {
      toast.warn("Check the email address", "Fix it or leave it blank, then run this step again.");
      return;
    }
    try {
      if (sub === "setup-server") saveAcmeEmail(acmeEmail);
      const id = await tasks.startCliStep(projectPath, sub, envName.trim(), {
        title: sub === "setup-server"
          ? `Prepare server — ${envName}`
          : `Prepare app — ${envName}`,
        description: sub === "setup-server"
          ? `Installing Docker, a web server (Traefik), Postgres and Redis on ${sshUser}@${sshHost}.`
          : `Creating this app's folder and .env on ${sshUser}@${sshHost}.`,
        acmeEmail: sub === "setup-server" ? (acmeEmail.trim() || null) : null,
      });
      if (sub === "setup-server") serverTaskId = id; else appTaskId = id;
    } catch (e) {
      toast.error(`Couldn't start the ${sub === "setup-server" ? "server" : "app"} setup`, errText(e));
    }
  }

  async function pickDir() {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const p = await open({ directory: true, multiple: false });
    if (typeof p === "string") {
      projectPath = p;
      if (!appName) {
        const base = p.split("/").pop()!.toLowerCase().replace(/_/g, "-");
        appName = envName === "production" ? base : `${base}-${envName}`;
      }
    }
  }

  async function submit() {
    busy = true; error = null;
    try {
      const input = {
        project_path: projectPath,
        env_name: envName.trim(),
        ssh_user: sshUser.trim(),
        ssh_host: sshHost.trim(),
        app_name: appName.trim(),
        domain: domain.trim() || null,
        app_port: appPort,
        health_string: healthString,
        health_path: healthPath,
        extra_containers: extraContainers,
        data_dirs: dataDirs,
        auto_secrets: autoSecrets,
        domain_templates: domainTemplates,
      };
      let proj;
      try {
        proj = await api.initProject(input);
      } catch (e) {
        // The backend refuses to silently replace an existing environment.
        if (/already exists/i.test(rawError(e))) {
          const ok = await confirmDialog.ask({
            title: `Replace the "${input.env_name}" environment?`,
            message: `This project already has an environment called "${input.env_name}". Replacing it overwrites its saved server settings with what you entered here. Your code and the server itself are not touched.`,
            confirmLabel: "Replace it",
            cancelLabel: "Keep the existing one",
            destructive: true,
          });
          if (!ok) { busy = false; return; }
          proj = await api.initProject({ ...input, overwrite: true });
        } else {
          throw e;
        }
      }

      // Register project in Bishop's stored list (writes settings.json).
      try {
        await api.addProject(projectPath);
      } catch {}

      // Install a project-local copy of the deploy script so subsequent commands
      // find it without falling back to the bundled one. Non-blocking.
      try {
        const hasLocal = await api.hasLocalDeployScript(projectPath);
        if (!hasLocal) await api.installDeployScript(projectPath);
      } catch (e) {
        // Non-fatal — the bundled copy still works.
        console.warn("install_deploy_script:", e);
      }

      // Refresh list + select the new one.
      await app.loadProjects();
      const picked = app.projects.find(p => p.path === proj.path);
      // Select the environment just created, not whichever one is listed first.
      if (picked) app.selectProject(picked, envName.trim());
      api.refreshTray().catch(() => {});
      created = true;
    } catch (e) {
      error = errText(e);
    } finally {
      busy = false;
    }
  }

  /// Anything entered that would be lost on close.
  const dirty = $derived(!created && !busy && (
    (projectPath !== (dashActions.initPath ?? "")) || sshHost.trim() !== "" || domain.trim() !== ""
  ));

  async function cancel() {
    if (dirty && !(await confirmDiscard("what you've entered"))) return;
    onClose();
  }

  function deployNow() {
    const proj = app.projects.find(p => p.path === projectPath);
    if (proj) app.selectProject(proj, envName.trim());
    onClose();
    void dashActions.deploy();
  }
</script>

<Modal title="Set up a project" wide {onClose} {dirty}>
  <div class="p-5 space-y-5">
    {#if created}
      {@const canDeploy = serverState === "done" && appState === "done"}
      <div class="space-y-4">
        <div class="text-sm text-ok flex items-center gap-2">
          <span class="w-1.5 h-1.5 rounded-full bg-current"></span>
          Saved. Bishop is now tracking this project.
        </div>
        <div class="text-sm font-medium">Next steps</div>
        <div class="text-xs text-muted -mt-2">
          These run on <span class="font-mono text-foreground">{sshUser}@{sshHost}</span>.
          You can watch each one live and stop it at any time.
        </div>

        <ol class="space-y-2">
          <!-- Step 1: setup-server -->
          <li class="flex items-start gap-3 px-3 py-3 border border-border rounded-md bg-card">
            <span class="w-6 h-6 shrink-0 rounded-full border flex items-center justify-center text-[11px] font-semibold
              {serverState === 'done' ? 'bg-ok text-background border-ok' :
               serverState === 'running' ? 'border-warn text-warn' :
               serverState === 'failed' ? 'border-err text-err' :
               'border-border text-muted'}">
              {serverState === 'done' ? '✓' : serverState === 'failed' ? '!' : '1'}
            </span>
            <div class="flex-1 min-w-0">
              <div class="text-sm font-medium">Prepare the server</div>
              <div class="text-xs text-muted mt-0.5">Installs Docker, a web server that handles https (Traefik), and shared database services (Postgres, Redis). Takes about 3–5 minutes.</div>
              <details class="mt-1.5">
                <summary class="text-[11px] text-muted cursor-pointer hover:text-foreground">Technical details</summary>
                <div class="text-[11px] text-muted font-mono mt-1">./deploy setup-server {envName}</div>
              </details>
            </div>
            <div class="flex items-center gap-2">
              {#if serverState === 'running' && serverTaskId}
                <button class="text-xs text-muted hover:text-foreground underline" onclick={() => tasks.show(serverTaskId!)}>view</button>
              {/if}
              <Button
                size="sm"
                variant={serverState === 'done' ? 'outline' : 'default'}
                disabled={serverState === 'running'}
                onclick={() => runStep('setup-server')}
              >
                {serverState === 'done' ? 'Re-run' : serverState === 'failed' ? 'Retry' : serverState === 'running' ? 'Running…' : 'Run'}
              </Button>
            </div>
          </li>

          <!-- Step 2: setup-app -->
          <li class="flex items-start gap-3 px-3 py-3 border border-border rounded-md bg-card">
            <span class="w-6 h-6 shrink-0 rounded-full border flex items-center justify-center text-[11px] font-semibold
              {appState === 'done' ? 'bg-ok text-background border-ok' :
               appState === 'running' ? 'border-warn text-warn' :
               appState === 'failed' ? 'border-err text-err' :
               'border-border text-muted'}">
              {appState === 'done' ? '✓' : appState === 'failed' ? '!' : '2'}
            </span>
            <div class="flex-1 min-w-0">
              <div class="text-sm font-medium">Prepare your app on the server</div>
              <div class="text-xs text-muted mt-0.5">Creates the app's folder and its settings file (<span class="font-mono">.env</span>) on the server.</div>
              <details class="mt-1.5">
                <summary class="text-[11px] text-muted cursor-pointer hover:text-foreground">Technical details</summary>
                <div class="text-[11px] text-muted font-mono mt-1">./deploy setup-app {envName}</div>
              </details>
            </div>
            <div class="flex items-center gap-2">
              {#if appState === 'running' && appTaskId}
                <button class="text-xs text-muted hover:text-foreground underline" onclick={() => tasks.show(appTaskId!)}>view</button>
              {/if}
              <Button
                size="sm"
                variant={appState === 'done' ? 'outline' : 'default'}
                disabled={appState === 'running' || serverState !== 'done'}
                onclick={() => runStep('setup-app')}
              >
                {appState === 'done' ? 'Re-run' : appState === 'failed' ? 'Retry' : appState === 'running' ? 'Running…' : 'Run'}
              </Button>
            </div>
          </li>

          <!-- Step 3: first deploy -->
          <li class="flex items-start gap-3 px-3 py-3 border border-border rounded-md bg-card">
            <span class="w-6 h-6 shrink-0 rounded-full border border-border text-muted flex items-center justify-center text-[11px] font-semibold">3</span>
            <div class="flex-1 min-w-0">
              <div class="text-sm font-medium">First deploy</div>
              <div class="text-xs text-muted mt-0.5">Builds your app and publishes it. You can also do this later from the dashboard.</div>
            </div>
            <Button
              size="sm"
              variant={canDeploy ? 'default' : 'outline'}
              disabled={!canDeploy}
              onclick={deployNow}
            >
              Deploy
            </Button>
          </li>
        </ol>

        <div class="flex justify-end pt-1">
          <Button size="sm" variant="outline" onclick={onClose}>Close wizard</Button>
        </div>
      </div>
    {:else}
      <div class="space-y-4">
        <div class="text-xs text-muted">
          Bishop saves these details in a <span class="font-mono text-foreground">.deploy</span> folder inside your project
          (<span class="font-mono text-foreground">.deploy/remotes/{envName || "&lt;env&gt;"}</span>).
        </div>

        <Field label="Project folder" hint="The folder on your computer containing the app's code.">
          <div class="flex gap-2">
            <Input class="font-mono" placeholder="/path/to/project" bind:value={projectPath} />
            <Button size="md" variant="outline" onclick={pickDir}>Choose…</Button>
          </div>
        </Field>

        <div class="grid grid-cols-2 gap-4">
          <Field label="Environment name" hint="A short name for this deployment, e.g. staging, production.">
            <Input placeholder="staging" bind:value={envName} />
          </Field>
          <Field label="App name on server" hint="The unique name this app uses for its containers and folders on the server.">
            <Input placeholder="my-app-staging" bind:value={appName} />
          </Field>
          <Field label="Login name" hint="The account used to log into the server. Usually root, or a deploy user.">
            <Input bind:value={sshUser} />
          </Field>
          <Field label="Server address" hint="The server's IP address or domain name.">
            <Input placeholder="203.0.113.10" bind:value={sshHost} />
          </Field>
          <div class="col-span-2">
            <Field
              label="Public domain"
              optional
              hint="The web address people will use. Its DNS settings must already point at the server's address. Leave blank to use the server's IP address instead."
            >
              <Input placeholder="staging.example.com" bind:value={domain} />
            </Field>
          </div>
          <div class="col-span-2">
            <Field
              label="Email for SSL certificate notices"
              optional
              hint="Let's Encrypt (the free service that provides https) uses it to warn you if a certificate is about to expire. Never shared."
            >
              <Input type="email" placeholder="you@example.com" bind:value={acmeEmail} aria-invalid={acmeEmailBad ? "true" : undefined} />
            </Field>
            {#if acmeEmailBad}<div class="text-[11px] text-err mt-1" role="alert">That doesn't look like an email address.</div>{/if}
          </div>
        </div>

        <details class="text-sm">
          <summary class="cursor-pointer text-xs font-medium text-muted hover:text-foreground select-none rounded-sm px-1 py-0.5 -mx-1 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
            Advanced config <span class="text-muted font-normal">— only change these if you know you need to</span>
          </summary>
          <div class="grid grid-cols-2 gap-4 mt-3 pt-3 border-t border-border">
            <Field label="App port" hint="The port your app listens on inside its container. Most web apps use 3000 or 8000.">
              <Input type="number" bind:value={appPort} />
            </Field>
            <Field label="Health check path" hint="The page Bishop opens to check the app is up. Most apps use /health.">
              <Input class="font-mono" placeholder="/health" bind:value={healthPath} />
            </Field>
            <Field label="Health check text" hint="A word the app returns when it's healthy. Deploy waits for this before declaring success.">
              <Input bind:value={healthString} />
            </Field>
            <div class="col-span-2">
              <Field
                label="Extra containers"
                optional
                hint="Other services your app needs besides the main one — separated by spaces. For example: redis-worker minio"
              >
                <Input class="font-mono" placeholder="redis-worker minio" bind:value={extraContainers} />
              </Field>
            </div>
            <div class="col-span-2">
              <Field
                label="Folders to keep between deploys"
                optional
                hint="Folders that hold data you don't want wiped on each deploy (uploads, caches, etc). Space-separated."
              >
                <Input class="font-mono" placeholder="uploads minio" bind:value={dataDirs} />
              </Field>
            </div>
            <div class="col-span-2">
              <Field
                label="Secrets to auto-generate"
                optional
                hint="Names of env vars the server should fill with random values the first time you set up (like JWT_SECRET). Space-separated."
              >
                <Input class="font-mono" bind:value={autoSecrets} />
              </Field>
            </div>
            <div class="col-span-2">
              <Field
                label="Domain-based env vars"
                optional
                hint={"Env vars whose value depends on your domain. Use ${DOMAIN} as the placeholder. Space-separated KEY=template pairs."}
              >
                <Input class="font-mono" placeholder="CALLBACK_URL=https://${'${DOMAIN}'}/cb" bind:value={domainTemplates} />
              </Field>
            </div>
          </div>
        </details>

        {#if error}
          <div class="text-xs text-err border border-err/30 bg-err/10 rounded-md px-3 py-2" role="alert">{error}</div>
        {/if}
      </div>
    {/if}
  </div>
  {#snippet footer()}
    {#if !created}
      <Button size="sm" variant="outline" onclick={cancel} disabled={busy}>Cancel</Button>
      <Button size="sm"
        disabled={busy || !projectPath || !envName || !sshHost || !appName || acmeEmailBad}
        onclick={submit}
      >{busy ? "Saving…" : "Save"}</Button>
    {/if}
  {/snippet}
</Modal>


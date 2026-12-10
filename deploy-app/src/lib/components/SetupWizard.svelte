<script lang="ts">
  /// The one way to add a project (or another environment) to Bishop: pick
  /// the folder, connect to a server, name the app, then prepare the server
  /// and deploy. Opened three ways:
  ///   - first run, or "Take the tour" (intro): starts with a welcome page
  ///   - "Set up a project": starts at the folder
  ///   - "Add an environment" on an existing project (path): the folder is
  ///     already chosen, so it starts at the server
  ///
  /// The server step tests the SSH login before anything is saved, so a bad
  /// key or address shows up in seconds instead of halfway through setup.

  import { app, dashActions } from "../stores.svelte";
  import { api, type SshTestResult } from "../api";
  import { tasks } from "../tasks.svelte";
  import { toast } from "../toast.svelte";
  import { defaultAppName } from "../appname";
  import Modal from "./Modal.svelte";
  import Button from "./ui/Button.svelte";
  import Input from "./ui/Input.svelte";
  import Field from "./ui/Field.svelte";
  import ErrorBanner from "./ErrorBanner.svelte";
  import { confirmDialog, confirmDiscard } from "../confirm.svelte";
  import { errText, rawError } from "../errors";
  import { interceptLink } from "../external";
  import { getSavedAcmeEmail, saveAcmeEmail, isValidEmail } from "../acme";
  import type { BishopError } from "../types";

  interface Props {
    /// Start with the welcome page.
    intro?: boolean;
    /// Add an environment to this project: its folder is already chosen.
    path?: string | null;
    onClose: () => void;
  }
  let { intro = false, path = null, onClose }: Props = $props();

  // ---------- steps ----------
  type StepId = "welcome" | "project" | "server" | "app" | "finish";
  /* svelte-ignore state_referenced_locally */
  const steps: StepId[] = [
    ...(intro ? ["welcome" as const] : []),
    ...(path ? [] : ["project" as const]),
    "server", "app", "finish",
  ];
  let index = $state(0);
  const step = $derived(steps[index]);

  const titles: Record<StepId, string> = {
    welcome: "Welcome to Bishop",
    project: "Pick your project",
    server: "Connect to a server",
    app: "Name your app",
    finish: "Prepare the server and deploy",
  };
  /* svelte-ignore state_referenced_locally */
  const heading = $derived(path ? `Add an environment: ${titles[step].toLowerCase()}` : titles[step]);

  // ---------- project ----------
  /* svelte-ignore state_referenced_locally */
  let projectPath = $state(path ?? "");
  let cloning = $state(false);
  let cloneError = $state<string | null>(null);
  let usedStarter = $state(false);

  async function pickDir() {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const p = await open({ directory: true, multiple: false });
    if (typeof p === "string") { projectPath = p; usedStarter = false; }
  }

  /// Clone the Bishop starter into a folder the user picks, for trying the
  /// whole flow without an app of their own.
  async function useStarter() {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const parent = await open({ directory: true, multiple: false, title: "Where should Bishop put the starter project?" });
    if (typeof parent !== "string") return;
    cloning = true;
    cloneError = null;
    try {
      projectPath = await api.cloneSample(parent, "bishop-starter-nextjs");
      usedStarter = true;
      if (!appNameTouched) { appName = "bishop-starter"; appNameTouched = true; }
      appPort = 3000;
    } catch (e) {
      cloneError = rawError(e);
    } finally {
      cloning = false;
    }
  }

  // ---------- server ----------
  let sshUser = $state("root");
  let sshHost = $state("");
  let sshPort = $state<number | null>(null);
  let sshKey = $state("");
  let testing = $state(false);
  let testResult = $state<SshTestResult | null>(null);
  /// The user chose to go on without a passing test (e.g. an SSH config
  /// setup the test can't reproduce).
  let skippedTest = $state(false);
  const sshOk = $derived(testResult?.ok === true);
  const usesNonDefault = $derived((!!sshPort && sshPort !== 22) || !!sshKey.trim());

  // A test result only describes the details it was run with.
  $effect(() => {
    sshUser; sshHost; sshPort; sshKey;
    testResult = null;
    skippedTest = false;
  });

  async function runSshTest() {
    if (!sshUser.trim() || !sshHost.trim()) return;
    testing = true;
    testResult = null;
    try {
      testResult = await api.testSsh(sshUser.trim(), sshHost.trim(), sshPort || null, sshKey.trim() || null);
    } catch (e) {
      testResult = { ok: false, message: null, error: null, raw: rawError(e) };
    } finally {
      testing = false;
    }
  }

  // ---------- app ----------
  let envName = $state("staging");
  let appName = $state("");
  /// Once the user types an app name, stop suggesting one.
  let appNameTouched = $state(false);
  let domain = $state("");
  let appPort = $state<number>(3000);
  let healthPath = $state("/health");
  let healthString = $state("ok");
  let extraContainers = $state("");
  let dataDirs = $state("");
  let autoSecrets = $state("JWT_SECRET");
  let domainTemplates = $state("");
  /* svelte-ignore state_referenced_locally */
  let acmeEmail = $state(getSavedAcmeEmail());
  const acmeEmailBad = $derived(acmeEmail.trim() !== "" && !isValidEmail(acmeEmail));

  // Suggest an app name from the folder and environment until the user edits it.
  $effect(() => {
    if (appNameTouched || !projectPath.trim()) return;
    appName = defaultAppName(projectPath, envName.trim() || "staging");
  });

  // ---------- finish ----------
  let creating = $state(false);
  let createError = $state<BishopError | null>(null);
  let created = $state(false);
  let serverTaskId = $state<string | null>(null);
  let appTaskId = $state<string | null>(null);

  type TaskState = "pending" | "running" | "done" | "failed";
  function stateFromTask(id: string | null): TaskState {
    if (!id) return "pending";
    const t = tasks.byId(id);
    if (!t) return "pending";
    if (t.status === "running") return "running";
    if (t.status === "success") return "done";
    return "failed";
  }
  // Read from the task store, so a step stopped from the tasks bar shows here too.
  const serverState = $derived(stateFromTask(serverTaskId));
  const appState = $derived(stateFromTask(appTaskId));

  async function save() {
    creating = true;
    createError = null;
    const input = {
      project_path: projectPath.trim(),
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
    try {
      let proj;
      try {
        proj = await api.initProject(input);
      } catch (e) {
        // Bishop never silently replaces an existing environment.
        if (!/already exists/i.test(rawError(e))) throw e;
        const ok = await confirmDialog.ask({
          title: `Replace the "${input.env_name}" environment?`,
          message: `This project already has an environment called "${input.env_name}". Replacing it overwrites its saved server settings with what you entered here. Your code and the server itself are not touched.`,
          confirmLabel: "Replace it",
          cancelLabel: "Keep the existing one",
          destructive: true,
        });
        if (!ok) return;
        proj = await api.initProject({ ...input, overwrite: true });
      }
      try { await api.addProject(input.project_path); } catch {}
      // A project-local copy of the deploy script; the bundled one works too.
      try {
        if (!(await api.hasLocalDeployScript(input.project_path))) await api.installDeployScript(input.project_path);
      } catch (e) { console.warn("install_deploy_script:", e); }

      await app.loadProjects();
      const picked = app.projects.find(p => p.path === proj.path);
      if (picked) app.selectProject(picked, input.env_name);
      api.refreshTray().catch(() => {});
      created = true;
    } catch (e) {
      createError = {
        code: "INIT_PROJECT_FAILED",
        message: "Couldn't save the project.",
        hint: "Check that the folder can be written to and that the details you entered are valid.",
        raw: rawError(e),
      };
    } finally {
      creating = false;
    }
  }

  async function runStep(sub: "setup-server" | "setup-app") {
    if (sub === "setup-server" && acmeEmailBad) {
      toast.warn("Check the email address", "Fix it or leave it blank, then run this step again.");
      return;
    }
    try {
      if (sub === "setup-server") saveAcmeEmail(acmeEmail);
      const id = await tasks.startCliStep(projectPath.trim(), sub, envName.trim(), {
        title: sub === "setup-server" ? `Prepare server — ${envName}` : `Prepare app — ${envName}`,
        description: sub === "setup-server"
          ? `Installing Docker, a web server (Traefik), Postgres and Redis on ${sshUser}@${sshHost}.`
          : `Creating the app's folder and .env on ${sshUser}@${sshHost}.`,
        acmeEmail: sub === "setup-server" ? (acmeEmail.trim() || null) : null,
      });
      if (sub === "setup-server") serverTaskId = id; else appTaskId = id;
    } catch (e) {
      toast.error(`Couldn't start the ${sub === "setup-server" ? "server" : "app"} setup`, errText(e));
    }
  }

  function deployNow() {
    const proj = app.projects.find(p => p.path === projectPath.trim());
    if (proj) app.selectProject(proj, envName.trim());
    onClose();
    void dashActions.deploy();
  }

  // ---------- navigation ----------
  const canAdvance = $derived.by(() => {
    switch (step) {
      case "welcome": return true;
      case "project": return projectPath.trim().length > 0 && !cloning;
      case "server": return sshOk || skippedTest;
      case "app": return !!envName.trim() && !!appName.trim() && !acmeEmailBad;
      default: return false;
    }
  });
  function next() { if (canAdvance && index < steps.length - 1) index++; }
  function back() { if (index > 0 && !creating) index--; }

  /// Anything entered (past the welcome page) that closing would lose.
  const dirty = $derived(!created && steps[index] !== "welcome" && (
    (!path && projectPath.trim() !== "") || sshHost.trim() !== "" || domain.trim() !== "" || appNameTouched
  ));
  async function cancel() {
    if (dirty && !(await confirmDiscard("what you've entered"))) return;
    onClose();
  }

  function stepCircle(state: TaskState): string {
    return state === "done" ? "bg-ok text-background border-ok"
      : state === "running" ? "border-warn text-warn"
      : state === "failed" ? "border-err text-err"
      : "border-border text-muted";
  }
  function runLabel(state: TaskState): string {
    return state === "done" ? "Re-run" : state === "failed" ? "Retry" : state === "running" ? "Running…" : "Run";
  }
</script>

<Modal title={heading} wide {onClose} {dirty}>
  <div class="px-5 py-4">
    {#if steps.length > 1}
      <ol class="flex items-center gap-1 mb-5" aria-label="Setup steps">
        {#each steps as s, i (s)}
          {@const done = i < index}
          {@const current = i === index}
          <li class="flex items-center gap-1 flex-1 min-w-0 last:flex-none">
            <span
              class="shrink-0 w-6 h-6 rounded-full border flex items-center justify-center text-[11px] font-semibold transition-colors
                {done ? 'bg-ok text-background border-ok' : current ? 'border-primary text-primary bg-primary/10' : 'border-border text-muted'}"
              aria-current={current ? "step" : undefined}
              title={titles[s]}
            >{done ? "✓" : i + 1}<span class="sr-only">: {titles[s]}</span></span>
            {#if i < steps.length - 1}
              <div class="flex-1 h-px {done ? 'bg-ok' : 'bg-border'} transition-colors" aria-hidden="true"></div>
            {/if}
          </li>
        {/each}
      </ol>
    {/if}

    {#if step === "welcome"}
      <div class="space-y-4 text-sm leading-relaxed">
        <p>
          Bishop puts your app on a server you own, so people can visit it on the internet.
          You'll point it at a Linux server, it'll install what's needed (Docker, plus a web
          server that handles HTTPS, and a database), and then publish your app. It takes about 15 minutes.
        </p>
        <div class="rounded-md border border-border bg-secondary/40 px-4 py-3 space-y-2">
          <div class="text-xs font-semibold uppercase tracking-wider text-muted">Before you start</div>
          <ul class="text-xs text-muted space-y-1.5 list-disc list-inside">
            <li>A fresh Linux server (Ubuntu 22.04 or newer works best) that you can log into as "root" over SSH.</li>
            <li>Your app's code in a folder on this Mac.</li>
            <li>Optional: a domain name (like myapp.com) whose DNS settings point at the server's address. It gives your app a secure https:// link.</li>
          </ul>
        </div>
        <p class="text-xs text-muted">
          No server yet? An inexpensive option is a small cloud server from
          <a class="underline hover:text-foreground" href="https://hetzner.com/cloud" target="_blank" rel="noreferrer" onclick={interceptLink}>Hetzner Cloud</a>
          or DigitalOcean (about $5 a month). Come back once you can log into it.
        </p>
      </div>
    {/if}

    {#if step === "project"}
      <div class="space-y-4 text-sm">
        <p class="text-muted">The folder on this Mac with your app's code. Bishop saves its settings in a <span class="font-mono text-foreground">.deploy</span> folder inside it.</p>
        <Field label="Project folder">
          <div class="flex gap-2">
            <Input class="font-mono" placeholder="/path/to/your/project" bind:value={projectPath} />
            <Button size="md" variant="outline" onclick={pickDir} disabled={cloning}>Choose…</Button>
          </div>
        </Field>
        {#if usedStarter && projectPath}
          <div class="text-xs text-ok flex items-center gap-1.5">
            <span class="w-1.5 h-1.5 rounded-full bg-current"></span>
            Starter cloned into <span class="font-mono text-foreground">{projectPath}</span>
          </div>
        {/if}
        <div class="rounded-md border border-border border-dashed px-4 py-3 flex items-start gap-3">
          <div class="flex-1">
            <div class="text-xs font-semibold uppercase tracking-wider text-muted mb-1">Just trying Bishop out?</div>
            <div class="text-xs text-muted">
              Clone the Next.js starter: a tiny app with a working Dockerfile and a
              <span class="font-mono text-foreground">/api/health</span> endpoint, ready for Bishop.
            </div>
          </div>
          <Button size="sm" variant="outline" onclick={useStarter} disabled={cloning}>
            {cloning ? "Cloning…" : "Use the starter"}
          </Button>
        </div>
        {#if cloneError}
          <div class="rounded-md border border-err/40 bg-err/5 px-4 py-3 text-xs" role="alert">
            <div class="font-medium text-foreground mb-1">Couldn't clone the starter</div>
            <pre class="font-mono text-muted whitespace-pre-wrap">{cloneError}</pre>
          </div>
        {/if}
      </div>
    {/if}

    {#if step === "server"}
      <div class="space-y-4 text-sm">
        {#if path}
          <p class="text-muted">
            Adding an environment to <span class="font-mono text-foreground">{path}</span>.
            First, check that Bishop can log into its server.
          </p>
        {:else}
          <p class="text-muted">First, check that Bishop can log into your server, before spending time on the real setup.</p>
        {/if}
        <div class="grid grid-cols-2 gap-4">
          <Field label="Login name" hint="Usually “root” on a brand-new server, or a deploy user.">
            <Input bind:value={sshUser} />
          </Field>
          <Field label="Server address" hint="The server's IP address or domain name. You can also use a name from your SSH config.">
            <Input placeholder="203.0.113.10" bind:value={sshHost} />
          </Field>
        </div>
        <details class="text-sm">
          <summary class="cursor-pointer text-xs font-medium text-muted hover:text-foreground select-none rounded-sm px-1 py-0.5 -mx-1 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
            My server uses a different port or a specific key file
          </summary>
          <div class="grid grid-cols-2 gap-4 mt-3">
            <Field label="Port" optional hint="Servers normally use 22.">
              <Input type="number" placeholder="22" bind:value={sshPort} />
            </Field>
            <Field label="Private key file" optional hint="Leave blank to use your usual keys (~/.ssh).">
              <Input class="font-mono" placeholder="~/.ssh/id_ed25519" bind:value={sshKey} />
            </Field>
          </div>
        </details>
        <div class="flex flex-wrap items-center gap-3">
          <Button size="sm" variant="outline" onclick={runSshTest} disabled={!sshUser.trim() || !sshHost.trim() || testing}>
            {testing ? "Testing…" : "Test connection"}
          </Button>
          {#if testResult?.ok}
            <span class="text-xs text-ok flex items-center gap-1.5" role="status">
              <span class="w-1.5 h-1.5 rounded-full bg-current"></span>
              Connected: {testResult.message}
            </span>
          {:else if sshHost.trim() && !testing && !skippedTest}
            <button class="text-xs text-muted underline hover:text-foreground rounded-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50" onclick={() => { skippedTest = true; }}>
              Continue without testing
            </button>
          {:else if skippedTest}
            <span class="text-xs text-muted">Not tested. Setup will tell you if the login doesn't work.</span>
          {/if}
        </div>
        {#if sshOk && usesNonDefault}
          <div class="rounded-md border border-warn/40 bg-warn/5 px-4 py-3 text-xs text-muted leading-relaxed">
            The test worked with that port or key, but deploys use your normal SSH settings. To make them work
            for this server, add it to <span class="font-mono text-foreground">~/.ssh/config</span> with the same port and key,
            then use that name as the server address.
          </div>
        {/if}
        {#if testResult && !testResult.ok}
          {#if testResult.error}
            <ErrorBanner error={testResult.error} onRetry={runSshTest} />
          {:else}
            <div class="rounded-md border border-err/40 bg-err/5 px-4 py-3 text-xs text-foreground" role="alert">
              <div class="font-medium mb-1">Couldn't connect</div>
              <pre class="font-mono text-muted whitespace-pre-wrap">{testResult.raw}</pre>
            </div>
          {/if}
        {/if}
      </div>
    {/if}

    {#if step === "app"}
      <div class="space-y-4 text-sm">
        <p class="text-muted">Name this copy of your app. You can add more environments (such as production) later.</p>
        <div class="grid grid-cols-2 gap-4">
          <Field label="Environment" hint="A short label, such as staging (for testing) or production (for real visitors).">
            <Input bind:value={envName} />
          </Field>
          <Field label="App name on server" hint="Names the app's folder and running pieces on the server. Must be unique on that server.">
            <Input bind:value={appName} oninput={() => { appNameTouched = true; }} />
          </Field>
          <Field label="App port" hint="The port your app listens on. Most web apps use 3000 or 8000.">
            <Input type="number" bind:value={appPort} />
          </Field>
          <Field label="Public domain" optional hint="Its DNS must already point at the server. Leave blank to use the server's IP address (no https).">
            <Input placeholder="staging.example.com" bind:value={domain} />
          </Field>
          <div class="col-span-2">
            <Field label="Email for SSL certificate notices" optional
              hint="Let's Encrypt (the free service that provides https) uses it to warn you if a certificate is about to expire. Never shared.">
              <Input type="email" placeholder="you@example.com" bind:value={acmeEmail} aria-invalid={acmeEmailBad ? "true" : undefined} />
            </Field>
            {#if acmeEmailBad}<div class="text-[11px] text-err mt-1" role="alert">That doesn't look like an email address.</div>{/if}
          </div>
        </div>
        <details class="text-sm">
          <summary class="cursor-pointer text-xs font-medium text-muted hover:text-foreground select-none rounded-sm px-1 py-0.5 -mx-1 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
            Advanced settings <span class="font-normal">— only change these if you know you need to</span>
          </summary>
          <div class="grid grid-cols-2 gap-4 mt-3 pt-3 border-t border-border">
            <Field label="Health check path" hint="The page Bishop opens to check the app is up.">
              <Input class="font-mono" placeholder="/health" bind:value={healthPath} />
            </Field>
            <Field label="Health check text" hint="A word the app returns when it's healthy. Deploys wait for it.">
              <Input bind:value={healthString} />
            </Field>
            <div class="col-span-2">
              <Field label="Extra containers" optional hint="Other services your app needs besides the main one, separated by spaces.">
                <Input class="font-mono" placeholder="redis-worker minio" bind:value={extraContainers} />
              </Field>
            </div>
            <div class="col-span-2">
              <Field label="Folders to keep between deploys" optional hint="Folders holding data that mustn't be wiped on each deploy (uploads, caches). Space-separated.">
                <Input class="font-mono" placeholder="uploads minio" bind:value={dataDirs} />
              </Field>
            </div>
            <div class="col-span-2">
              <Field label="Secrets to auto-generate" optional hint="Settings the server fills with random values the first time (like JWT_SECRET). Space-separated.">
                <Input class="font-mono" bind:value={autoSecrets} />
              </Field>
            </div>
            <div class="col-span-2">
              <Field label="Domain-based settings" optional hint={"Settings whose value depends on your domain, as KEY=template pairs. Use ${DOMAIN} as the placeholder."}>
                <Input class="font-mono" placeholder="CALLBACK_URL=https://${'${DOMAIN}'}/cb" bind:value={domainTemplates} />
              </Field>
            </div>
          </div>
        </details>
      </div>
    {/if}

    {#if step === "finish"}
      <div class="space-y-4 text-sm">
        {#if !created}
          <p class="text-muted">
            Ready. Bishop will save the settings for <span class="font-mono text-foreground">{envName}</span> in
            <span class="font-mono text-foreground">.deploy/remotes/{envName}</span> inside your project, then prepare
            <span class="font-mono text-foreground">{sshUser}@{sshHost}</span> and set up your app on it.
          </p>
          {#if createError}<ErrorBanner error={createError} />{/if}
          <Button size="md" disabled={creating} onclick={save}>{creating ? "Saving…" : "Save and continue"}</Button>
        {:else}
          <p class="text-sm text-muted" role="status">
            <span class="text-ok font-medium">Saved.</span>
            These run on <span class="font-mono text-foreground">{sshUser}@{sshHost}</span>; you can watch each one and stop it at any time.
          </p>
          <ol class="space-y-2">
            <li class="flex items-start gap-3 px-3 py-3 border border-border rounded-md bg-card">
              <span class="w-6 h-6 shrink-0 rounded-full border flex items-center justify-center text-[11px] font-semibold {stepCircle(serverState)}">
                {serverState === "done" ? "✓" : serverState === "failed" ? "!" : "1"}
              </span>
              <div class="flex-1 min-w-0">
                <div class="font-medium">Prepare the server</div>
                <div class="text-xs text-muted mt-0.5">Installs Docker, a web server that handles https (Traefik), and shared database services (Postgres, Redis). About 3–5 minutes. Safe to skip if this server already runs other Bishop apps.</div>
              </div>
              <div class="flex items-center gap-2">
                {#if serverState === "running" && serverTaskId}
                  <button class="text-xs text-muted hover:text-foreground underline" onclick={() => tasks.show(serverTaskId!)}>view</button>
                {/if}
                <Button size="sm" variant={serverState === "done" ? "outline" : "default"} disabled={serverState === "running"} onclick={() => runStep("setup-server")}>
                  {runLabel(serverState)}
                </Button>
              </div>
            </li>
            <li class="flex items-start gap-3 px-3 py-3 border border-border rounded-md bg-card">
              <span class="w-6 h-6 shrink-0 rounded-full border flex items-center justify-center text-[11px] font-semibold {stepCircle(appState)}">
                {appState === "done" ? "✓" : appState === "failed" ? "!" : "2"}
              </span>
              <div class="flex-1 min-w-0">
                <div class="font-medium">Prepare your app on the server</div>
                <div class="text-xs text-muted mt-0.5">Creates the app's folder and its settings file (<span class="font-mono">.env</span>).</div>
              </div>
              <div class="flex items-center gap-2">
                {#if appState === "running" && appTaskId}
                  <button class="text-xs text-muted hover:text-foreground underline" onclick={() => tasks.show(appTaskId!)}>view</button>
                {/if}
                <Button size="sm" variant={appState === "done" ? "outline" : "default"} disabled={appState === "running" || serverState === "running"} onclick={() => runStep("setup-app")}>
                  {runLabel(appState)}
                </Button>
              </div>
            </li>
            <li class="flex items-start gap-3 px-3 py-3 border border-border rounded-md bg-card">
              <span class="w-6 h-6 shrink-0 rounded-full border border-border text-muted flex items-center justify-center text-[11px] font-semibold">3</span>
              <div class="flex-1 min-w-0">
                <div class="font-medium">First deploy</div>
                <div class="text-xs text-muted mt-0.5">Builds your app and publishes it. You can also do this later.</div>
              </div>
              <Button size="sm" variant={appState === "done" ? "default" : "outline"} disabled={appState !== "done"} onclick={deployNow}>Deploy</Button>
            </li>
          </ol>
        {/if}
      </div>
    {/if}
  </div>

  {#snippet footer()}
    {#if step === "welcome"}
      <Button size="sm" variant="ghost" onclick={onClose}>Skip for now</Button>
      <Button size="sm" onclick={next}>Let's go</Button>
    {:else if step !== "finish"}
      {#if index > 0}
        <Button size="sm" variant="ghost" onclick={back}>Back</Button>
      {:else}
        <Button size="sm" variant="ghost" onclick={cancel}>Cancel</Button>
      {/if}
      <Button size="sm" onclick={next} disabled={!canAdvance}>Continue</Button>
    {:else if !created}
      <Button size="sm" variant="ghost" onclick={back} disabled={creating}>Back</Button>
      <Button size="sm" variant="outline" onclick={cancel} disabled={creating}>Cancel</Button>
    {:else}
      <Button size="sm" variant="outline" onclick={onClose}>Close</Button>
    {/if}
  {/snippet}
</Modal>

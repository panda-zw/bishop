<script lang="ts">
  /// First-run onboarding — five-step modal that takes a brand-new user from
  /// a cold install to a deployed app in ≤15 minutes. Auto-opens on launch
  /// when the user has no projects.
  ///
  /// Each step scopes itself tightly:
  ///   1. Welcome    — context + expectations
  ///   2. Project    — pick a folder (sample-app path coming in #13)
  ///   3. Server     — SSH creds with pre-flight test (catches bad keys cheaply)
  ///   4. Configure  — app identity + optional domain
  ///   5. Provision  — create project, run setup-server + setup-app, first deploy
  ///
  /// Failures in steps 3 and 5 route through <ErrorBanner> so users see
  /// catalog entries ("Permission denied — run `ssh-add`") instead of raw
  /// stderr traces.

  import { app, dashActions } from "../stores.svelte";
  import { api, type SshTestResult } from "../api";
  import { tasks } from "../tasks.svelte";
  import { toast } from "../toast.svelte";
  import Modal from "./Modal.svelte";
  import Button from "./ui/Button.svelte";
  import Input from "./ui/Input.svelte";
  import Field from "./ui/Field.svelte";
  import ErrorBanner from "./ErrorBanner.svelte";
  import { confirmDiscard } from "../confirm.svelte";
  import { errText, rawError } from "../errors";
  import { interceptLink } from "../external";
  import { getSavedAcmeEmail, saveAcmeEmail, isValidEmail } from "../acme";
  import type { BishopError } from "../types";

  interface Props { onClose: () => void }
  let { onClose }: Props = $props();

  // ---------- step state ----------
  type Step = 1 | 2 | 3 | 4 | 5;
  let step = $state<Step>(1);

  // Step 2 — project. Users either pick an existing folder or clone our starter.
  let projectPath = $state("");
  let cloning = $state(false);
  let cloneError = $state<string | null>(null);
  let usedStarter = $state(false);

  // Step 3 — server + SSH test
  let sshUser = $state("root");
  let sshHost = $state("");
  let sshPort = $state<number | null>(null);
  let sshKey = $state("");
  let testing = $state(false);
  let testResult = $state<SshTestResult | null>(null);
  const sshOk = $derived(testResult?.ok === true);
  const usesNonDefault = $derived(!!sshPort && sshPort !== 22 || !!sshKey.trim());

  // A passed (or failed) test only describes the details it was run with.
  $effect(() => {
    sshUser; sshHost; sshPort; sshKey;
    testResult = null;
  });

  // Step 4 — configure
  let envName = $state("staging");
  let appName = $state("");
  let domain = $state("");
  let appPort = $state<number>(3000);
  /* svelte-ignore state_referenced_locally */
  let acmeEmail = $state(getSavedAcmeEmail());
  const acmeEmailBad = $derived(acmeEmail.trim() !== "" && !isValidEmail(acmeEmail));

  // Step 5 — provision
  let creating = $state(false);
  let createError = $state<BishopError | null>(null);
  let projectCreated = $state(false);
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
  const serverState = $derived.by(() => stateFromTask(serverTaskId));
  const appState = $derived.by(() => stateFromTask(appTaskId));

  // ---------- derivations ----------
  /// Auto-fill appName from the project folder + env name on the way into step 4.
  function deriveAppName() {
    if (appName) return;
    const base = projectPath.split("/").pop()?.toLowerCase().replace(/_/g, "-") ?? "app";
    appName = envName === "production" ? base : `${base}-${envName}`;
  }

  // ---------- step 2 ----------
  async function pickDir() {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const p = await open({ directory: true, multiple: false });
    if (typeof p === "string") { projectPath = p; usedStarter = false; }
  }

  /// Clone the Bishop starter into a user-picked parent folder. Defaults the
  /// folder name so users who just want to try it out don't have to think.
  async function useStarter() {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const parent = await open({
      directory: true,
      multiple: false,
      title: "Where should Bishop put the starter project?",
    });
    if (typeof parent !== "string") return;

    cloning = true;
    cloneError = null;
    try {
      projectPath = await api.cloneSample(parent, "bishop-starter-nextjs");
      usedStarter = true;
      // Opinionated defaults for the starter so the rest of the wizard
      // is "press Continue four times" when trying it.
      if (!appName) appName = "bishop-starter";
      appPort = 3000;
    } catch (e) {
      cloneError = rawError(e);
    } finally {
      cloning = false;
    }
  }

  // ---------- step 3 ----------
  async function runSshTest() {
    if (!sshUser.trim() || !sshHost.trim()) return;
    testing = true;
    testResult = null;
    try {
      const result = await api.testSsh(
        sshUser.trim(), sshHost.trim(), sshPort || null, sshKey.trim() || null,
      );
      testResult = result;
    } catch (e) {
      testResult = { ok: false, message: null, error: null, raw: rawError(e) };
    } finally {
      testing = false;
    }
  }

  // ---------- step 5 ----------
  async function createProject() {
    creating = true;
    createError = null;
    try {
      const proj = await api.initProject({
        project_path: projectPath,
        env_name: envName.trim(),
        ssh_user: sshUser.trim(),
        ssh_host: sshHost.trim(),
        app_name: appName.trim(),
        domain: domain.trim() || null,
        app_port: appPort,
        health_string: "ok",
        extra_containers: "",
        data_dirs: "",
        auto_secrets: "JWT_SECRET",
        domain_templates: "",
      });
      try { await api.addProject(projectPath); } catch {}
      try {
        const hasLocal = await api.hasLocalDeployScript(projectPath);
        if (!hasLocal) await api.installDeployScript(projectPath);
      } catch (e) { console.warn("install_deploy_script:", e); }

      await app.loadProjects();
      const picked = app.projects.find(p => p.path === proj.path);
      // Select the environment just created, not whichever one is listed first.
      if (picked) app.selectProject(picked, envName.trim());
      api.refreshTray().catch(() => {});
      projectCreated = true;
    } catch (e) {
      createError = {
        code: "INIT_PROJECT_FAILED",
        message: "Couldn't create the project.",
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
      const id = await tasks.startCliStep(projectPath, sub, envName.trim(), {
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
    // Make sure the deploy targets the environment this wizard created.
    const proj = app.projects.find(p => p.path === projectPath);
    if (proj) app.selectProject(proj, envName.trim());
    onClose();
    void dashActions.deploy();
  }

  /// Anything typed beyond the welcome screen would be lost on close.
  const dirty = $derived(step > 1 && !projectCreated);
  async function cancel() {
    if (dirty && !(await confirmDiscard("what you've entered"))) return;
    onClose();
  }

  // ---------- step guards ----------
  const canAdvance = $derived.by(() => {
    switch (step) {
      case 1: return true;
      case 2: return projectPath.trim().length > 0;
      case 3: return sshOk;
      case 4: return envName.trim() && appName.trim();
      case 5: return true;
      default: return false;
    }
  });

  function next() {
    if (!canAdvance) return;
    if (step === 3) deriveAppName();
    if (step < 5) step = (step + 1) as Step;
  }

  function prev() {
    if (step > 1) step = (step - 1) as Step;
  }

  // ---------- step headings ----------
  const titles: Record<Step, string> = {
    1: "Welcome to Bishop",
    2: "Pick your project",
    3: "Connect to a server",
    4: "Name your app",
    5: "Provision and deploy",
  };
</script>

<Modal title={titles[step]} wide onClose={onClose} {dirty}>
  <div class="px-5 py-4">
    <!-- Stepper -->
    <div class="flex items-center gap-1 mb-5" role="navigation" aria-label="Onboarding steps">
      {#each [1, 2, 3, 4, 5] as i}
        {@const done = i < step}
        {@const current = i === step}
        <div class="flex items-center gap-1 flex-1 min-w-0">
          <span
            class="shrink-0 w-6 h-6 rounded-full border flex items-center justify-center text-[11px] font-semibold transition-colors
              {done ? 'bg-ok text-background border-ok' : current ? 'border-primary text-primary bg-primary/10' : 'border-border text-muted'}"
            aria-current={current ? "step" : undefined}
          >
            {done ? "✓" : i}
          </span>
          {#if i < 5}
            <div class="flex-1 h-px {done ? 'bg-ok' : 'bg-border'} transition-colors"></div>
          {/if}
        </div>
      {/each}
    </div>

    <!-- Step 1: Welcome -->
    {#if step === 1}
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

    <!-- Step 2: Project -->
    {#if step === 2}
      <div class="space-y-4 text-sm">
        <p class="text-muted">
          Point Bishop at a folder with your app's source — or clone our Next.js starter
          if you just want to try the flow end-to-end.
        </p>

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
            <div class="text-xs font-semibold uppercase tracking-wider text-muted mb-1">Don't have a project yet?</div>
            <div class="text-xs text-muted">
              Clone the Next.js starter — a tiny app with a working Dockerfile and a
              <span class="font-mono text-foreground">/api/health</span> endpoint pre-wired for Bishop.
            </div>
          </div>
          <Button size="sm" variant="outline" onclick={useStarter} disabled={cloning}>
            {cloning ? "Cloning…" : "Use the starter"}
          </Button>
        </div>

        {#if cloneError}
          <div class="rounded-md border border-err/40 bg-err/5 px-4 py-3 text-xs">
            <div class="font-medium text-foreground mb-1">Couldn't clone the starter</div>
            <pre class="font-mono text-muted whitespace-pre-wrap">{cloneError}</pre>
          </div>
        {/if}
      </div>
    {/if}

    <!-- Step 3: Server -->
    {#if step === 3}
      <div class="space-y-4 text-sm">
        <p class="text-muted">
          First we'll check that Bishop can log into your server, before spending time on the
          real setup.
        </p>
        <div class="grid grid-cols-2 gap-4">
          <Field label="Login name" hint="Usually “root” on a brand-new server.">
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
        <div class="flex items-center gap-3">
          <Button
            size="sm"
            variant="outline"
            onclick={runSshTest}
            disabled={!sshUser.trim() || !sshHost.trim() || testing}
          >
            {testing ? "Testing…" : "Test connection"}
          </Button>
          {#if testResult && testResult.ok}
            <span class="text-xs text-ok flex items-center gap-1.5">
              <span class="w-1.5 h-1.5 rounded-full bg-current"></span>
              Connected — {testResult.message}
            </span>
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
            <div class="rounded-md border border-err/40 bg-err/5 px-4 py-3 text-xs text-foreground">
              <div class="font-medium mb-1">Couldn't connect</div>
              <pre class="font-mono text-muted whitespace-pre-wrap">{testResult.raw}</pre>
            </div>
          {/if}
        {/if}
      </div>
    {/if}

    <!-- Step 4: Configure -->
    {#if step === 4}
      <div class="space-y-4 text-sm">
        <p class="text-muted">
          Name this deployment. You'll be able to add more environments (production, preview, etc.) later.
        </p>
        <div class="grid grid-cols-2 gap-4">
          <Field label="Environment" hint="A short label for this copy of your app, such as staging (for testing) or production (for real visitors).">
            <Input bind:value={envName} />
          </Field>
          <Field label="App name on server" hint="Used to name the app's folder and running pieces on the server.">
            <Input bind:value={appName} />
          </Field>
          <Field label="App port" hint="The port your app listens on. Most web apps use 3000 or 8000.">
            <Input type="number" bind:value={appPort} />
          </Field>
          <Field label="Public domain" optional hint="Leave blank to publish without a domain (no https).">
            <Input placeholder="staging.example.com" bind:value={domain} />
          </Field>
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
      </div>
    {/if}

    <!-- Step 5: Provision -->
    {#if step === 5}
      <div class="space-y-4 text-sm">
        {#if !projectCreated}
          <p class="text-muted">
            Ready to go. Bishop will save its settings in a <span class="font-mono text-foreground">.deploy</span> folder
            inside your project, then prepare <span class="font-mono text-foreground">{sshUser}@{sshHost}</span>
            and set up your app on it.
          </p>
          {#if createError}
            <ErrorBanner error={createError} />
          {/if}
          <Button size="md" disabled={creating} onclick={createProject}>
            {creating ? "Saving…" : "Save and continue"}
          </Button>
        {:else}
          <ol class="space-y-2">
            <li class="flex items-start gap-3 px-3 py-3 border border-border rounded-md">
              <span class="w-6 h-6 shrink-0 rounded-full border flex items-center justify-center text-[11px] font-semibold
                {serverState === 'done' ? 'bg-ok text-background border-ok' :
                 serverState === 'running' ? 'border-warn text-warn' :
                 serverState === 'failed' ? 'border-err text-err' : 'border-border text-muted'}">
                {serverState === 'done' ? '✓' : serverState === 'failed' ? '!' : '1'}
              </span>
              <div class="flex-1">
                <div class="font-medium">Prepare the server</div>
                <div class="text-xs text-muted mt-0.5">Installs Docker, a web server (Traefik), and shared database services (Postgres, Redis). About 3–5 minutes.</div>
              </div>
              <div class="flex items-center gap-2">
                {#if serverState === 'running' && serverTaskId}
                  <button class="text-xs text-muted hover:text-foreground underline" onclick={() => tasks.show(serverTaskId!)}>view</button>
                {/if}
                <Button size="sm" variant={serverState === 'done' ? 'outline' : 'default'}
                        disabled={serverState === 'running'} onclick={() => runStep('setup-server')}>
                  {serverState === 'done' ? 'Re-run' : serverState === 'failed' ? 'Retry' : serverState === 'running' ? 'Running…' : 'Run'}
                </Button>
              </div>
            </li>
            <li class="flex items-start gap-3 px-3 py-3 border border-border rounded-md">
              <span class="w-6 h-6 shrink-0 rounded-full border flex items-center justify-center text-[11px] font-semibold
                {appState === 'done' ? 'bg-ok text-background border-ok' :
                 appState === 'running' ? 'border-warn text-warn' :
                 appState === 'failed' ? 'border-err text-err' : 'border-border text-muted'}">
                {appState === 'done' ? '✓' : appState === 'failed' ? '!' : '2'}
              </span>
              <div class="flex-1">
                <div class="font-medium">Prepare your app on the server</div>
                <div class="text-xs text-muted mt-0.5">Creates its folder and settings file (.env).</div>
              </div>
              <div class="flex items-center gap-2">
                {#if appState === 'running' && appTaskId}
                  <button class="text-xs text-muted hover:text-foreground underline" onclick={() => tasks.show(appTaskId!)}>view</button>
                {/if}
                <Button size="sm" variant={appState === 'done' ? 'outline' : 'default'}
                        disabled={appState === 'running' || serverState !== 'done'} onclick={() => runStep('setup-app')}>
                  {appState === 'done' ? 'Re-run' : appState === 'failed' ? 'Retry' : appState === 'running' ? 'Running…' : 'Run'}
                </Button>
              </div>
            </li>
            <li class="flex items-start gap-3 px-3 py-3 border border-border rounded-md">
              <span class="w-6 h-6 shrink-0 rounded-full border border-border text-muted flex items-center justify-center text-[11px] font-semibold">3</span>
              <div class="flex-1">
                <div class="font-medium">First deploy</div>
                <div class="text-xs text-muted mt-0.5">Builds your app and publishes it. You can also do this later.</div>
              </div>
              <Button size="sm" disabled={serverState !== 'done' || appState !== 'done'} onclick={deployNow}>
                Deploy
              </Button>
            </li>
          </ol>
        {/if}
      </div>
    {/if}
  </div>

  {#snippet footer()}
    {#if step === 1}
      <Button size="sm" variant="ghost" onclick={onClose}>Skip for now</Button>
      <Button size="sm" onclick={next}>Let's go</Button>
    {:else if step < 5}
      <Button size="sm" variant="ghost" onclick={prev}>Back</Button>
      <Button size="sm" onclick={next} disabled={!canAdvance}>Continue</Button>
    {:else}
      <Button size="sm" variant="ghost" onclick={prev} disabled={creating}>Back</Button>
      {#if !projectCreated}
        <Button size="sm" variant="outline" onclick={cancel}>Close</Button>
      {:else}
        <Button size="sm" variant="outline" onclick={onClose}>Close wizard</Button>
      {/if}
    {/if}
  {/snippet}
</Modal>

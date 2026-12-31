<script lang="ts">
  import { hold } from '$lib/hold';
  import { fade } from 'svelte/transition';
  import { onMount, tick, untrack } from 'svelte';
  import {
    cancelComponentInstall,
    ensureConnectorComponents,
    formatBytes,
    getConnectorRequirements,
    getEmailSharedMailbox,
    onComponentInstallProgress, openExternal } from '$lib/api';
  import MailProviderIcon from '$lib/components/MailProviderIcon.svelte';
  import NetworkTile from '$lib/components/NetworkTile.svelte';
  import UiIcon, { type UiIconName } from '$lib/components/UiIcon.svelte';
  import { CONNECTOR_COLORS, type Account, type ConnectorInfo, type ConnectorRequirements } from '$lib/types';
  import type { UnlistenFn } from '@tauri-apps/api/event';
  import qrcode from 'qrcode-generator';

  interface Props {
    open: boolean;
    connectors: ConnectorInfo[];
    /** Accounts that already exist, so a second one of a network gets its own default name. */
    accounts?: Account[];
    onclose: () => void;
    oncreate: (connectorId: string, name: string, credentials: Record<string, string>, accentColor: string, mailSyncMonths?: number) => void;
    /** The name or colour changed after the login started. */
    onidentity?: (name: string, accentColor: string) => void;
    onsubmit?: (credentials: Record<string, string>) => void;
    /** The login was abandoned before it succeeded; the dialog stays open. */
    oncancel?: () => void;
    /** Log an existing account in again (QR code or phone) instead of adding a new one. */
    relogin?: { accountId: string; connectorId: string; name: string; mailProvider?: string } | null;
    onrelogin?: (accountId: string, credentials: Record<string, string>) => void;
    qrData?: string | null;
    /** Text to draw as a QR code, for logins that hand out a link (Telegram). */
    qrLink?: string | null;
    connecting?: boolean;
    errorMessage?: string | null;
    authMethod?: string | null;
    authMessage?: string | null;
    /** Full-screen solid backdrop (e.g. ?setup=1 screenshot route) */
    standalone?: boolean;
  }

  let {
    open,
    connectors,
    accounts = [],
    onclose,
    oncreate,
    onidentity,
    onsubmit,
    oncancel,
    relogin = null,
    onrelogin,
    qrData = null,
    qrLink = null,
    connecting = false,
    standalone = false,
    errorMessage = null,
    authMethod = null,
    authMessage = null,
  }: Props = $props();

  type Step = { title: string; detail: string };

  /** What each network's login looks like. `qr` steps are shown beside the code. */
  const NETWORKS: Record<string, { summary: string; hint?: string; facts?: [UiIconName, string][]; qr?: Step[] }> = {
    whatsapp: {
      summary: 'Scan a QR code',
      qr: [
        { title: 'Open WhatsApp on your phone', detail: 'Go to Settings, then Linked devices.' },
        { title: 'Tap Link a device', detail: 'Unlock your phone if it asks.' },
        { title: 'Point the camera at this code', detail: 'Fedchat connects as soon as it is scanned.' },
      ],
    },
    telegram: {
      summary: 'QR code or phone number',
      hint: 'Telegram sends a login code to the app on your other devices.',
      qr: [
        { title: 'Open Telegram on your phone', detail: 'Go to Settings, then Devices.' },
        { title: 'Tap Link Desktop Device', detail: 'Allow the camera if asked.' },
        { title: 'Scan this code', detail: 'With two-step verification on, you enter your Telegram password next.' },
      ],
    },
    signal: { summary: 'Phone number and SMS', hint: 'Signal sends a verification code to this number.' },
    messenger: { summary: 'Facebook login', facts: [
      ['integrations', 'Facebook’s sign-in page opens in its own window'],
      ['privacy', 'Your password goes only to Facebook. This app keeps the login it returns'],
      ['about', 'Your Messenger PIN opens older encrypted messages'],
    ] },
    zalo: {
      summary: 'Scan a QR code',
      hint: 'Opening Zalo Web or Zalo PC signs Fedchat out until you connect it again.',
      qr: [
        { title: 'Open Zalo on your phone', detail: 'Tap the QR icon at the top of the screen.' },
        { title: 'Scan this code', detail: 'Then confirm the login on the phone.' },
        { title: 'Allow message sync if asked', detail: 'Recent chats come from your phone. Without it, only new messages show.' },
      ],
    },
    instagram: { summary: 'Instagram login', facts: [
      ['integrations', 'Instagram’s sign-in page opens in its own window'],
      ['privacy', 'Your password goes only to Instagram. This app keeps the login it returns'],
      ['about', 'Message requests stay in Instagram until you accept them there'],
    ] },
    workai: {
      summary: 'Work account',
      facts: [
        ['integrations', 'WorkAI’s sign-in page opens in its own window'],
        ['privacy', 'Your password goes only to WorkAI. This app cannot read it'],
        ['about', 'Chats that WorkAI does not let you save show only their name'],
      ],
    },
    email: { summary: 'Gmail, Outlook or any IMAP' },
  };

  const UNOFFICIAL = ['whatsapp', 'signal', 'messenger', 'zalo', 'instagram', 'workai'];

  /** Said before a login starts. Email signs in the way its provider intends, so it has no such risk. */
  function accountRisk(connector: ConnectorInfo): string | null {
    if (connector.id === 'email') return null;
    const how = UNOFFICIAL.includes(connector.id)
      ? `Fedchat reaches ${connector.name} through an unofficial third-party connector.`
      : `Fedchat is a third-party app for ${connector.name}.`;
    return `${how} ${connector.name} may suspend or ban accounts that use third-party apps. You connect at your own risk, and Fedchat is not responsible if that happens.`;
  }

  const MAIL_PROVIDERS = [
    { id: 'gmail', label: 'Google', detail: 'Gmail, Workspace' },
    { id: 'graph', label: 'Microsoft', detail: 'Outlook, 365' },
    { id: 'imap', label: 'Other', detail: 'IMAP and SMTP' },
  ];

  const MAIL_SYNC_CHOICES = [
    { months: 1, label: 'Last month' },
    { months: 3, label: 'Last 3 months' },
    { months: 6, label: 'Last 6 months' },
    { months: 12, label: 'Last year' },
    { months: 24, label: 'Last 2 years' },
    { months: 60, label: 'Last 5 years' },
    { months: 0, label: 'All mail' },
  ];

  const emptyFields = () => ({
    phone: '',
    code: '',
    username: '',
    password: '',
    mailProvider: 'gmail',
    mailSyncMonths: 12,
    sharedMailbox: '',
    clientId: '',
    clientSecret: '',
    emailAddress: '',
    imapHost: '',
    imapPort: '',
    smtpHost: '',
    smtpPort: '',
    telegramMethod: 'qr' as 'qr' | 'phone',
    apiId: '',
    apiHash: '',
    signalAcknowledged: false,
  });

  let selected = $state<ConnectorInfo | null>(null);
  let accountName = $state('');
  let accentColor = $state('#888888');
  let fields = $state(emptyFields());
  /** The stored shared mailbox was read, so an emptied field means "clear it". */
  let sharedShown = false;
  let authStarted = $state(false);
  let requirements = $state<ConnectorRequirements | null>(null);
  let checking = $state(false);
  let downloading = $state(false);
  let downloadDone = $state(0);
  let downloadTotal = $state(0);
  let formError = $state<string | null>(null);
  let dialogEl = $state<HTMLElement | null>(null);
  /** Bumped whenever the setup on screen changes, so late answers for the old one are ignored. */
  let generation = 0;

  onMount(() => {
    let unlisten: UnlistenFn | null = null;
    let gone = false;
    void onComponentInstallProgress((progress) => {
      downloadDone = progress.bytes_done;
      downloadTotal = progress.bytes_total;
    }).then((stop) => {
      if (gone) stop();
      else unlisten = stop;
    });
    return () => {
      gone = true;
      unlisten?.();
    };
  });

  /** Telegram gives every app its own pair of codes. They are typed once and kept with the account. */
  let keysEntered = $state(false);
  const needsKeys = $derived(selected?.id === 'telegram' && !!selected.needs_api_keys && !relogin && !keysEntered);

  function submitKeys() {
    if (!/^\d{4,12}$/.test(fields.apiId.trim())) formError = 'api_id is a number, for example 12345678.';
    else if (!/^[0-9a-f]{32}$/i.test(fields.apiHash.trim())) formError = 'api_hash is exactly 32 letters and digits.';
    else {
      formError = null;
      keysEntered = true;
      if (usesQr) void beginAuth();
    }
  }

  function editKeys() {
    abandon();
    keysEntered = false;
  }

  const risk = $derived(selected ? accountRisk(selected) : null);
  const inProgress = $derived(authStarted || downloading);
  $effect(() => {
    hold('login', inProgress);
    return () => hold('login', false);
  });
  const usesQr = $derived(
    selected?.auth_type === 'qr' || (selected?.id === 'telegram' && fields.telegramMethod === 'qr')
  );
  const downloadBytes = $derived(requirements?.total_download_bytes ?? 0);
  const error = $derived(formError ?? (authStarted ? errorMessage : null));
  /** The network asked for something more: a code, a captcha or the two-step password. */
  const followUp = $derived.by(() => {
    if (!authStarted) return null;
    if (authMethod === 'code' || authMethod === 'captcha') return authMethod;
    return authMethod === 'password' && selected?.auth_type === 'phone' ? 'password' : null;
  });
  /** A failed login gives the form back, so what was typed can be corrected. */
  const formLocked = $derived(authStarted && !errorMessage);
  const displayQr = $derived(
    !authStarted ? null : authMethod === 'qr_link' && qrLink ? linkToQr(qrLink) : qrData ? qrSrc(qrData) : null
  );

  function defaultName(connector: ConnectorInfo): string {
    const taken = new Set(accounts.map((a) => a.name.trim().toLowerCase()));
    let name = connector.name;
    for (let n = 2; taken.has(name.toLowerCase()); n++) name = `${connector.name} ${n}`;
    return name;
  }

  const finalName = () => accountName.trim() || (selected ? defaultName(selected) : '');

  function identityChanged() {
    if (authStarted && !relogin) onidentity?.(finalName(), accentColor);
  }

  /** Drops whatever login or download is running, keeping the dialog open. */
  function abandon() {
    ++generation;
    if (downloading) cancelComponentInstall();
    downloading = false;
    // Logging in again keeps its account; only a new, unfinished one is thrown away.
    if (authStarted && !relogin) oncancel?.();
    authStarted = false;
    formError = null;
  }

  /** The apps this inbox is for come first; the rest stay reachable below them. */
  const MAIN = ['messenger', 'whatsapp', 'telegram', 'zalo', 'instagram', 'workai'];
  const groups = $derived([
    { label: 'Your apps', list: MAIN.flatMap((id) => connectors.filter((c) => c.id === id)) },
    { label: 'More', list: connectors.filter((c) => !MAIN.includes(c.id)) },
  ].filter((g) => g.list.length > 0));

  function backToApps() {
    abandon();
    reset();
    void tick().then(() => dialogEl?.focus());
  }

  function reset() {
    ++generation;
    selected = null;
    accountName = '';
    fields = emptyFields();
    sharedShown = false;
    authStarted = checking = downloading = false;
    requirements = null;
    formError = null;
  }

  async function choose(connector: ConnectorInfo) {
    if (selected?.id === connector.id) return;
    abandon();
    const run = generation;
    selected = connector;
    // The card that was clicked may be hidden now; keep the keyboard inside the dialog.
    void tick().then(() => dialogEl?.focus());
    accountName = defaultName(connector);
    accentColor = CONNECTOR_COLORS[connector.id] ?? '#888888';
    fields = emptyFields();
    keysEntered = false;
    requirements = null;
    checking = true;
    try {
      const needed = await getConnectorRequirements(connector.id);
      if (run !== generation) return;
      requirements = needed;
      checking = false;
      if (connector.id === 'email') await install(run);
      // A QR login needs nothing typed, so it starts at once unless it would download first.
      else if (usesQr && !needsKeys && needed.total_download_bytes === 0) await beginAuth();
    } catch (e) {
      if (run === generation) formError = e instanceof Error ? e.message : String(e);
    } finally {
      if (run === generation) checking = false;
    }
  }

  /** Fetches the connector's files if any are missing. False when the setup moved on meanwhile. */
  async function install(run: number): Promise<boolean> {
    if (!selected || (requirements && requirements.total_download_bytes === 0)) return run === generation;
    downloading = true;
    downloadDone = 0;
    downloadTotal = downloadBytes;
    try {
      await ensureConnectorComponents(selected.id);
      if (run !== generation) return false;
      requirements = { connector_id: selected.id, components: [], total_download_bytes: 0 } as ConnectorRequirements;
      return true;
    } finally {
      if (run === generation) downloading = false;
    }
  }

  function setTelegramMethod(method: 'qr' | 'phone') {
    if (fields.telegramMethod === method) return;
    abandon();
    fields.telegramMethod = method;
    if (method === 'qr' && requirements?.total_download_bytes === 0) void beginAuth();
  }

  function collectCredentials(): Record<string, string> {
    const out: Record<string, string> = {};
    const put = (key: string, value: string) => {
      if (value.trim()) out[key] = value.trim();
    };
    const kind = selected?.auth_type;
    if (kind === 'phone') {
      if (selected?.id === 'telegram') {
        out.login_method = fields.telegramMethod;
        put('api_id', fields.apiId);
        put('api_hash', fields.apiHash);
      }
      const phone = fields.phone.trim();
      if (phone && !usesQr) out.phone = phone.startsWith('+') ? phone : `+${phone}`;
    }
    if (kind === 'password') {
      put('username', fields.username);
      put('email', fields.username);
      if (fields.password) out.password = fields.password;
    }
    if (kind === 'email') {
      out.provider = fields.mailProvider;
      // Logging in again sends an empty field to clear it, but only once it showed what is stored:
      // a field left out keeps the stored mailbox.
      if (fields.mailProvider === 'graph' && (fields.sharedMailbox.trim() || (relogin && sharedShown))) {
        out.shared_mailbox = fields.sharedMailbox.trim();
      }
      if (fields.mailProvider !== 'imap') {
        put('client_id', fields.clientId);
        if (fields.mailProvider === 'gmail' && out.client_id && fields.clientSecret) out.client_secret = fields.clientSecret;
        return out;
      }
      put('username', fields.username);
      put('email', fields.emailAddress);
      if (fields.password) out.password = fields.password;
      put('imap_host', fields.imapHost);
      put('smtp_host', fields.smtpHost);
      put('imap_port', fields.imapPort);
      put('smtp_port', fields.smtpPort);
    }
    return out;
  }

  /** What is missing or wrong in the form, or null when the login can start. */
  function formProblem(): string | null {
    if (!selected || usesQr) return null;
    if (selected.auth_type === 'phone' && fields.phone.replace(/\D/g, '').length < 6) {
      return 'Enter the phone number with its country code, for example +44 7700 900123.';
    }
    if (selected.id === 'signal' && !fields.signalAcknowledged) return 'Tick the box about signal-cli to continue.';
    if (selected.auth_type === 'password' && (!fields.username.trim() || !fields.password)) {
      return 'Enter both the login and the password.';
    }
    if (selected.id === 'email' && fields.mailProvider === 'imap') {
      if (!/^[^@\s]+@[^@\s]+$/.test(fields.emailAddress.trim())) return 'Enter a full email address.';
      if (!fields.password) return 'Enter the password or app password.';
      if ([fields.imapPort, fields.smtpPort].some((port) => port.trim() && !(/^\d+$/.test(port.trim()) && +port >= 1 && +port <= 65535))) {
        return 'Ports must be between 1 and 65535.';
      }
    }
    return null;
  }

  /** Starts the login, or starts it over after a failure. */
  async function beginAuth() {
    if (!selected) return;
    if (authStarted) abandon();
    formError = formProblem();
    if (formError) return;
    const connector = selected;
    const run = generation;
    try {
      if (!(await install(run))) return;
    } catch (e) {
      if (run === generation) formError = e instanceof Error ? e.message : String(e);
      return;
    }
    authStarted = true;
    if (relogin) {
      onrelogin?.(relogin.accountId, collectCredentials());
    } else {
      oncreate(connector.id, finalName(), collectCredentials(), accentColor, connector.id === 'email' ? fields.mailSyncMonths : undefined);
    }
  }

  function submitFollowUp() {
    const next = collectCredentials();
    if (fields.code.trim()) next.code = fields.code.trim();
    if (followUp === 'password' && fields.password) next.two_factor_password = fields.password;
    onsubmit?.(next);
  }

  function close() {
    if (downloading) cancelComponentInstall();
    reset();
    onclose();
  }

  /** Clicking outside or pressing Escape never throws away a login that is under way. */
  function dismiss() {
    if (!inProgress && !standalone) close();
  }

  function onDialogKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === 'Escape') selected && !relogin && !inProgress ? backToApps() : dismiss();
    if (e.key !== 'Tab' || !dialogEl) return;
    const stops = [...dialogEl.querySelectorAll<HTMLElement>('button, input, select, summary, a[href]')].filter(
      (el) => !el.matches(':disabled') && el.offsetParent !== null
    );
    const edge = e.shiftKey ? stops[0] : stops[stops.length - 1];
    if (document.activeElement === edge || document.activeElement === dialogEl) {
      if (document.activeElement === dialogEl && !e.shiftKey) return;
      e.preventDefault();
      (e.shiftKey ? stops[stops.length - 1] : stops[0])?.focus();
    }
  }

  function qrSrc(data: string): string {
    return /^(data:|https?:\/\/)/.test(data) ? data : `data:image/png;base64,${data}`;
  }

  /** Draws a login link as an SVG QR code. */
  function linkToQr(link: string): string {
    const qr = qrcode(0, 'M');
    qr.addData(link);
    qr.make();
    return `data:image/svg+xml;base64,${btoa(qr.createSvgTag({ cellSize: 6, margin: 2, scalable: true }))}`;
  }

  $effect(() => {
    if (!open) {
      untrack(reset);
      return;
    }
    void tick().then(() => dialogEl?.focus());
  });

  // Logging an existing account in again opens straight on its login.
  $effect(() => {
    if (!open || !relogin || selected) return;
    const target = relogin;
    const connector = connectors.find((c) => c.id === target.connectorId);
    if (!connector) return;
    untrack(() => {
      void choose(connector);
      accountName = target.name;
      if (target.connectorId !== 'email') return;
      if (target.mailProvider) fields.mailProvider = target.mailProvider;
      const run = generation;
      void getEmailSharedMailbox(target.accountId)
        .then((stored) => {
          if (run !== generation) return;
          fields.sharedMailbox ||= stored ?? '';
          sharedShown = true;
        })
        .catch((e) => console.warn('Could not read the shared mailbox', e));
    });
  });

  const submitLabel = $derived.by(() => {
    if (downloading) return 'Downloading…';
    if (formLocked) return 'Connecting…';
    if (selected?.id === 'email' && fields.mailProvider === 'gmail') return 'Sign in with Google';
    if (selected?.id === 'email' && fields.mailProvider === 'graph') return 'Sign in with Microsoft';
    if (error && authStarted) return 'Try again';
    if (selected?.auth_type === 'phone') return 'Send code';
    if (selected?.auth_type === 'web') return 'Open sign-in page';
    return 'Connect';
  });
</script>

{#snippet problem(text: string)}
  <p class="problem" role="alert">{text}</p>
{/snippet}

{#snippet progress()}
  <div class="download" role="status">
    <div class="download-bar">
      <div class="download-fill" style:transform="scaleX({downloadTotal > 0 ? Math.min(1, downloadDone / downloadTotal) : 0.08})"></div>
    </div>
    <p class="note">
      Downloading {selected?.name} support{downloadTotal > 0 ? `, ${formatBytes(downloadDone)} of ${formatBytes(downloadTotal)}` : '…'}
    </p>
  </div>
{/snippet}

{#snippet identity()}
  {#if !relogin}
    <div class="field">
      <label for="account-name">Name in Fedchat</label>
      <div class="identity">
        <input id="account-name" bind:value={accountName} oninput={identityChanged} placeholder={selected ? defaultName(selected) : ''} maxlength="60" />
        <input type="color" aria-label="Account colour" title="Account colour" bind:value={accentColor} oninput={identityChanged} />
      </div>
    </div>
  {/if}
{/snippet}

{#if open}
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <div class="overlay" class:standalone role="presentation" onclick={(e) => e.target === e.currentTarget && dismiss()} transition:fade={{ duration: 120 }}>
    <div
      class="dialog"
      class:single={!!relogin}
      class:picked={!!selected}
      style:--net={selected ? (CONNECTOR_COLORS[selected.id] ?? '#5b7bb0') : null}
      bind:this={dialogEl}
      role="dialog"
      tabindex="-1"
      aria-modal="true"
      aria-labelledby="setup-title"
      onkeydown={onDialogKey}
    >
      <header>
        {#if selected && !relogin}
          <button type="button" class="close back" onclick={backToApps} aria-label="All apps" title="All apps">
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m15 18-6-6 6-6" /></svg>
          </button>
        {/if}
        <h2 id="setup-title">{relogin ? `Log in to ${relogin.name} again` : 'Add an account'}</h2>
        <button type="button" class="close" onclick={close} aria-label="Close">
          <UiIcon name="close" size={18} />
        </button>
      </header>

      <div class="columns">
        {#if !relogin}
          <nav class="networks" aria-label="Networks">
            {#each groups as group (group.label)}
            <p class="group-label">{group.label}</p>
            {#each group.list as c (c.id)}
              {@const linked = accounts.filter((a) => a.connector_id === c.id).length}
              <button type="button" class="network" class:main={MAIN.includes(c.id)} style:--c={CONNECTOR_COLORS[c.id] ?? '#5b7bb0'} class:active={selected?.id === c.id} aria-pressed={selected?.id === c.id} onclick={() => void choose(c)}>
                <NetworkTile connectorId={c.id} size={34} />
                <span class="network-text">
                  <span class="network-name">{c.name}</span>
                  <span class="network-summary">{linked ? `${linked} connected` : (NETWORKS[c.id]?.summary ?? 'Connect your account')}</span>
                </span>
              </button>
            {/each}
            {/each}
          </nav>
        {/if}

        <div class="pane">
          {#if !selected}
            <div class="blank">
              <p class="blank-title">Choose a network to connect</p>
              <p class="note">You can add several accounts of the same network. Messages and logins stay on this device.</p>
            </div>
          {:else}
            <div class="hero">
              <NetworkTile connectorId={selected.id} size={64} />
              <p class="hero-title">{selected.name}</p>
              <p class="hero-sub">{NETWORKS[selected.id]?.summary ?? 'Connect your account'}</p>
            </div>
            {#if risk && !relogin && !followUp}
              <p class="warning risk">
                {risk}
                <a href="https://smsheese.github.io/shuttle/terms.html#connectors" target="_blank" rel="noreferrer">Terms</a>
              </p>
            {/if}
            {#if selected.id === 'telegram' && !followUp && !needsKeys}
              <div class="segments" role="group" aria-label="Telegram login method">
                <button type="button" aria-pressed={fields.telegramMethod === 'qr'} onclick={() => setTelegramMethod('qr')}>QR code</button>
                <button type="button" aria-pressed={fields.telegramMethod === 'phone'} onclick={() => setTelegramMethod('phone')}>Phone number</button>
              </div>
            {/if}

            {#if needsKeys}
              <form class="fields" novalidate onsubmit={(e) => { e.preventDefault(); submitKeys(); }}>
                <p class="note">Telegram requires each app to have its own pair of codes. They are free and you only do this once.</p>
                <ol class="steps">
                  <li><span class="step-num" aria-hidden="true">1</span><div><strong>Sign in to my.telegram.org</strong><p>Enter your phone number as +84…. The confirmation code arrives in your Telegram app.</p>
                    <button type="button" class="link-open" onclick={() => void openExternal('https://my.telegram.org/apps')}>Open my.telegram.org</button></div></li>
                  <li><span class="step-num" aria-hidden="true">2</span><div><strong>Create an application</strong><p>Choose API development tools. Use any App title and Short name, pick Desktop as the platform, then click Create application.</p></div></li>
                  <li><span class="step-num" aria-hidden="true">3</span><div><strong>Copy both codes here</strong><p>They stay on this computer. Do not share them.</p></div></li>
                </ol>
                <div class="field">
                  <label for="tg-api-id">api_id</label>
                  <input id="tg-api-id" inputmode="numeric" autocomplete="off" spellcheck="false" bind:value={fields.apiId} placeholder="12345678" />
                </div>
                <div class="field">
                  <label for="tg-api-hash">api_hash</label>
                  <input id="tg-api-hash" autocomplete="off" spellcheck="false" bind:value={fields.apiHash} placeholder="32 characters" />
                </div>
                {#if error}{@render problem(error)}{/if}
                <button class="primary" disabled={!fields.apiId.trim() || !fields.apiHash.trim()}>Continue</button>
              </form>
            {:else if followUp}
              <form class="fields" onsubmit={(e) => { e.preventDefault(); submitFollowUp(); }}>
                {#if authMessage}<p class="note">{authMessage}</p>{/if}
                <div class="field">
                  {#if followUp === 'password'}
                    <label for="tfa">Two-step password</label>
                    <!-- svelte-ignore a11y_autofocus -->
                    <input id="tfa" type="password" autocomplete="current-password" autofocus bind:value={fields.password} />
                  {:else}
                    <label for="verify-code">{followUp === 'captcha' ? 'Captcha token' : 'Verification code'}</label>
                    <!-- svelte-ignore a11y_autofocus -->
                    <input id="verify-code" autocomplete="one-time-code" autofocus bind:value={fields.code} placeholder={followUp === 'captcha' ? 'signalcaptcha://…' : '12345'} />
                  {/if}
                </div>
                {#if error}{@render problem(error)}{/if}
                <button class="primary" disabled={followUp === 'password' ? !fields.password : !fields.code.trim()}>Continue</button>
              </form>
            {:else if usesQr}
              <div class="pairing">
                <div class="code" class:ready={!!displayQr && !error}>
                  {#if error}
                    {@render problem(error)}
                    <button type="button" class="primary" onclick={() => void beginAuth()}>
                      <UiIcon name="retry" size={15} /> Try again
                    </button>
                  {:else if displayQr}
                    <img src={displayQr} alt="{selected.name} login QR code" />
                  {:else if downloading}
                    {@render progress()}
                  {:else if downloadBytes > 0 && !authStarted}
                    <p class="note">{selected.name} needs a one-time download of {formatBytes(downloadBytes)}.</p>
                    <button type="button" class="primary" onclick={() => void beginAuth()}>Download</button>
                  {:else}
                    <div class="spinner"></div>
                    <p class="note" role="status">Getting the QR code…</p>
                  {/if}
                </div>
                <ol class="steps">
                  {#each NETWORKS[selected.id]?.qr ?? [] as step, i (step.title)}
                    <li>
                      <span class="step-num" aria-hidden="true">{i + 1}</span>
                      <div><strong>{step.title}</strong><p>{step.detail}</p></div>
                    </li>
                  {/each}
                </ol>
              </div>
              {#if authMessage && !error && !displayQr}<p class="note">{authMessage}</p>{/if}
              {#if keysEntered && error}<button type="button" class="link-open" onclick={editKeys}>Edit api_id and api_hash</button>{/if}
              {@render identity()}
            {:else}
              <form class="fields" novalidate onsubmit={(e) => { e.preventDefault(); void beginAuth(); }}>
                <fieldset disabled={formLocked}>
                  {#if NETWORKS[selected.id]?.facts}
                    <ul class="facts">
                      {#each NETWORKS[selected.id].facts ?? [] as [icon, text] (text)}
                        <li><span class="fact-icon"><UiIcon name={icon} size={16} /></span>{text}</li>
                      {/each}
                    </ul>
                  {/if}
                  {#if NETWORKS[selected.id]?.hint}<p class="note">{NETWORKS[selected.id].hint}</p>{/if}

                  {#if selected.auth_type === 'phone'}
                    <div class="field">
                      <label for="phone">Phone number</label>
                      <input id="phone" type="tel" autocomplete="tel" bind:value={fields.phone} placeholder="+44 7700 900123" />
                    </div>
                  {:else if selected.auth_type === 'password'}
                    <div class="field">
                      <label for="username">Username or email</label>
                      <input id="username" autocomplete="username" bind:value={fields.username} />
                    </div>
                    <div class="field">
                      <label for="password">Password</label>
                      <input id="password" type="password" autocomplete="current-password" bind:value={fields.password} />
                    </div>
                  {:else if selected.auth_type === 'email'}
                    <div class="providers" role="group" aria-label="Email service">
                      {#each MAIL_PROVIDERS as p (p.id)}
                        <button type="button" aria-pressed={fields.mailProvider === p.id} onclick={() => { fields.mailProvider = p.id; formError = null; }}>
                          <MailProviderIcon provider={p.id} size={22} />
                          <span class="provider-name">{p.label}</span>
                          <span class="provider-detail">{p.detail}</span>
                        </button>
                      {/each}
                    </div>
                    {#if fields.mailProvider === 'imap'}
                      <div class="field">
                        <label for="email-address">Email address</label>
                        <input id="email-address" type="email" autocomplete="email" bind:value={fields.emailAddress} placeholder="you@example.com" />
                      </div>
                      <div class="field">
                        <label for="email-password">Password or app password</label>
                        <input id="email-password" type="password" autocomplete="current-password" bind:value={fields.password} />
                      </div>
                    {:else}
                      <p class="note">Your browser opens so you can allow Fedchat to read, organise and send mail, and use your account name and photo.</p>
                    {/if}
                  {/if}

                  {#if selected.id === 'signal'}
                    <p class="warning">Connecting registers this number on this computer, which signs it out of Signal on your phone.</p>
                    <label class="tick">
                      <input type="checkbox" bind:checked={fields.signalAcknowledged} />
                      <span>
                        Download signal-cli to this device. It is separate software (about 350 MB) under the GPL-3.0.
                        <a href="https://github.com/AsamK/signal-cli" target="_blank" rel="noreferrer">Source code</a>
                      </span>
                    </label>
                  {/if}

                  {@render identity()}

                  {#if selected.auth_type === 'email'}
                    {#if !relogin}
                      <div class="field">
                        <label for="mail-months">Mail to sync</label>
                        <select id="mail-months" bind:value={fields.mailSyncMonths}>
                          {#each MAIL_SYNC_CHOICES as choice (choice.months)}<option value={choice.months}>{choice.label}</option>{/each}
                        </select>
                      </div>
                    {/if}
                    <details>
                      <summary>Advanced</summary>
                      <div class="advanced">
                        {#if fields.mailProvider === 'imap'}
                          <p class="note">Leave these empty to let Fedchat find the servers.</p>
                          <div class="field">
                            <label for="mail-user">Login name, if it is not the address</label>
                            <input id="mail-user" autocomplete="username" bind:value={fields.username} />
                          </div>
                          <div class="server">
                            <div class="field">
                              <label for="imap-host">IMAP server</label>
                              <input id="imap-host" bind:value={fields.imapHost} placeholder="imap.example.com" />
                            </div>
                            <div class="field">
                              <label for="imap-port">Port</label>
                              <input id="imap-port" inputmode="numeric" bind:value={fields.imapPort} placeholder="993" />
                            </div>
                            <div class="field">
                              <label for="smtp-host">SMTP server</label>
                              <input id="smtp-host" bind:value={fields.smtpHost} placeholder="smtp.example.com" />
                            </div>
                            <div class="field">
                              <label for="smtp-port">Port</label>
                              <input id="smtp-port" inputmode="numeric" bind:value={fields.smtpPort} placeholder="587" />
                            </div>
                          </div>
                        {:else}
                          {#if fields.mailProvider === 'graph'}
                            <div class="field">
                              <label for="mail-shared">Shared mailbox</label>
                              <input id="mail-shared" type="email" bind:value={fields.sharedMailbox} placeholder="team@example.com" />
                              <p class="note">{relogin ? 'Leave empty to open your own mailbox.' : 'Opens this mailbox instead of your own, using your sign-in.'}</p>
                            </div>
                          {/if}
                          <div class="field">
                            <label for="mail-client">Your own OAuth client ID</label>
                            <input id="mail-client" bind:value={fields.clientId} />
                          </div>
                          {#if fields.mailProvider === 'gmail'}
                            <div class="field">
                              <label for="mail-secret">Google client secret</label>
                              <input id="mail-secret" type="password" autocomplete="off" bind:value={fields.clientSecret} />
                            </div>
                          {/if}
                        {/if}
                      </div>
                    </details>
                  {/if}
                </fieldset>

                {#if downloading}
                  {@render progress()}
                {:else if downloadBytes > 0 && selected.id !== 'signal'}
                  <p class="note">The first {selected.name} account downloads {formatBytes(downloadBytes)} of support files.</p>
                {/if}
                {#if error}
                  {@render problem(error)}
                {:else if formLocked && authMessage}
                  <p class="note" role="status">{authMessage}</p>
                {/if}
                <div class="actions">
                  {#if formLocked}
                    <button type="button" class="secondary" onclick={abandon}>Cancel</button>
                  {/if}
                  <button class="primary" disabled={formLocked || downloading || checking}>{submitLabel}</button>
                </div>
              </form>
            {/if}
          {/if}
        </div>
      </div>
    </div>
  </div>
{/if}

<style>
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 100;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    background: rgba(0, 0, 0, 0.6);
  }
  .overlay.standalone {
    background: var(--bg-main);
  }
  .dialog {
    display: flex;
    flex-direction: column;
    width: 100%;
    max-width: 780px;
    height: min(560px, 100%);
    overflow: hidden;
    background: var(--bg-panel);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    box-shadow: 0 16px 48px rgba(0, 0, 0, 0.35);
    outline: none;
  }
  .dialog.single {
    max-width: 540px;
    height: auto;
    max-height: 100%;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 14px 14px 14px 20px;
    border-bottom: 1px solid var(--border-subtle);
  }
  h2 {
    min-width: 0;
    overflow: hidden;
    font-size: 17px;
    font-weight: 600;
    letter-spacing: -0.01em;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .close {
    display: flex;
    flex-shrink: 0;
    padding: 7px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
  }
  .close:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .columns {
    display: flex;
    flex: 1;
    min-height: 0;
  }

  .networks {
    display: flex;
    flex-direction: column;
    flex-shrink: 0;
    gap: 2px;
    width: 250px;
    padding: 10px;
    overflow-y: auto;
    border-right: 1px solid var(--border-subtle);
  }
  .network {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 9px 10px;
    border: none;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--text);
    text-align: left;
    cursor: pointer;
    transition: background 0.12s;
  }
  .network:hover {
    background: var(--bg-hover);
  }
  .network.active {
    background: color-mix(in srgb, var(--accent) 16%, transparent);
  }
  .network-text {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }
  .network-name {
    font-size: 14px;
    font-weight: 600;
  }
  .network-summary {
    overflow: hidden;
    font-size: 12px;
    color: var(--text-secondary);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .pane {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 18px;
    min-width: 0;
    padding: 20px 24px 24px;
    overflow-y: auto;
  }
  .blank {
    margin: auto;
    max-width: 300px;
    text-align: center;
  }
  .blank-title {
    margin-bottom: 6px;
    font-size: 15px;
    font-weight: 600;
  }
  .note {
    font-size: 12.5px;
    line-height: 1.5;
    color: var(--text-secondary);
  }

  .segments {
    display: flex;
    gap: 3px;
    padding: 3px;
    border-radius: var(--radius-md);
    background: var(--bg-input);
  }
  .segments button {
    flex: 1;
    padding: 7px 10px;
    border: none;
    border-radius: calc(var(--radius-md) - 3px);
    background: transparent;
    color: var(--text-secondary);
    font-size: 13px;
    cursor: pointer;
  }
  .segments button[aria-pressed='true'] {
    background: var(--bg-panel);
    color: var(--text);
    font-weight: 600;
    box-shadow: var(--shadow-sm);
  }

  .pairing {
    display: grid;
    grid-template-columns: 212px minmax(0, 1fr);
    gap: 24px;
    align-items: center;
  }
  .code {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 12px;
    width: 212px;
    height: 212px;
    padding: 14px;
    overflow: auto;
    border-radius: var(--radius-md);
    background: var(--bg-input);
    text-align: center;
  }
  .code.ready {
    padding: 10px;
    background: #fff;
    box-shadow: inset 0 0 0 1px rgba(0, 0, 0, 0.1);
  }
  .code img {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  .steps {
    display: flex;
    flex-direction: column;
    gap: 16px;
    list-style: none;
  }
  .steps li {
    display: flex;
    gap: 10px;
  }
  .step-num {
    display: flex;
    flex-shrink: 0;
    align-items: center;
    justify-content: center;
    width: 22px;
    height: 22px;
    border-radius: 50%;
    background: var(--bg-active);
    font-size: 12px;
    font-weight: 600;
  }
  .steps strong {
    display: block;
    font-size: 13px;
    font-weight: 600;
    line-height: 22px;
  }
  .steps p {
    font-size: 12.5px;
    line-height: 1.45;
    color: var(--text-secondary);
  }

  .fields,
  fieldset {
    display: flex;
    flex-direction: column;
    gap: 14px;
    min-width: 0;
    border: none;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }
  label,
  summary {
    font-size: 13px;
    font-weight: 500;
  }
  .field input:not([type='color']) {
    width: 100%;
    padding: 9px 11px;
    font-size: 14px;
  }
  .field input::placeholder {
    color: var(--text-muted);
  }
  select {
    width: 100%;
  }
  .identity {
    display: flex;
    gap: 8px;
  }
  .identity input[type='color'] {
    flex-shrink: 0;
    width: 44px;
    height: auto;
    padding: 4px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    cursor: pointer;
  }
  fieldset:disabled {
    opacity: 0.6;
  }

  .providers {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 8px;
  }
  .providers button {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 3px;
    padding: 14px 6px 11px;
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--text);
    cursor: pointer;
    transition: border-color 0.12s, background 0.12s;
  }
  .providers button:hover {
    background: var(--bg-hover);
  }
  .providers button[aria-pressed='true'] {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 16%, transparent);
  }
  .provider-name {
    margin-top: 5px;
    font-size: 13px;
    font-weight: 600;
  }
  .provider-detail {
    font-size: 11.5px;
    color: var(--text-secondary);
  }

  .warning {
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: color-mix(in srgb, var(--warning) 14%, transparent);
    font-size: 12.5px;
    line-height: 1.5;
  }
  .tick {
    display: flex;
    gap: 10px;
    font-size: 12.5px;
    font-weight: 400;
    line-height: 1.5;
    cursor: pointer;
  }
  .tick input {
    margin-top: 1px;
  }
  .warning a,
  .tick a {
    color: inherit;
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  summary {
    width: fit-content;
    color: var(--text-secondary);
    cursor: pointer;
  }
  summary:hover {
    color: var(--text);
  }
  .advanced {
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding-top: 12px;
  }
  .server {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 84px;
    gap: 14px 8px;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .primary,
  .secondary {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 7px;
    min-height: 38px;
    padding: 8px 18px;
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    font-size: 14px;
    font-weight: 600;
    cursor: pointer;
  }
  .primary {
    background: var(--accent);
    color: var(--text-on-accent);
  }
  .primary:hover:not(:disabled) {
    background: var(--accent-hover);
  }
  .primary:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .secondary {
    border-color: var(--border);
    background: transparent;
    color: var(--text);
  }
  .secondary:hover {
    background: var(--bg-hover);
  }
  button:focus-visible,
  summary:focus-visible,
  input[type='color']:focus-visible,
  a:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .problem {
    font-size: 12.5px;
    line-height: 1.5;
    color: color-mix(in srgb, var(--destructive) 72%, var(--text));
    overflow-wrap: anywhere;
  }
  .download {
    display: flex;
    flex-direction: column;
    gap: 8px;
    width: 100%;
  }
  .download-bar {
    height: 6px;
    overflow: hidden;
    border-radius: var(--radius-full);
    background: var(--bg-active);
  }
  .download-fill {
    height: 100%;
    background: var(--accent);
    transform-origin: left;
    transition: transform 0.2s ease-out;
  }
  .spinner {
    width: 22px;
    height: 22px;
    border: 2px solid var(--border);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.7s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .spinner {
      animation-duration: 2s;
    }
  }

  /* Phone width: the networks become a strip of logos above the login, still one page. */
  @media (max-width: 639px) {
    .overlay {
      padding: 0;
    }
    .dialog,
    .dialog.single {
      height: 100%;
      border: none;
      border-radius: 0;
    }
    .columns {
      flex-direction: column;
    }
    .networks {
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(92px, 1fr));
      width: 100%;
      border-right: none;
      border-bottom: 1px solid var(--border-subtle);
    }
    .network {
      flex-direction: column;
      gap: 6px;
      text-align: center;
    }
    .network-name {
      font-size: 12.5px;
    }
    .network-summary {
      display: none;
    }
    .pane {
      padding: 18px 16px 24px;
    }
    .pairing {
      grid-template-columns: minmax(0, 1fr);
      justify-items: center;
    }
  }
  .link-open { margin-top: 8px; padding: 7px 12px; border: 1px solid var(--border); border-radius: 10px; background: var(--bg-input); color: var(--text); font: 500 13px var(--font); cursor: pointer; }
  .link-open:hover { background: var(--bg-hover); }
  .link-open:focus-visible { outline: 2px solid var(--accent); outline-offset: 1px; }
  .back { margin-left: -8px; }
  .back + h2 { flex: 1; }
  .group-label { padding: 6px 10px 2px; font-size: 12.5px; font-weight: 600; color: var(--text-secondary); }
  .hero { display: grid; justify-items: center; gap: 4px; text-align: center; }
  .hero-title { margin-top: 10px; font-size: 21px; font-weight: 600; letter-spacing: -0.01em; }
  .hero-sub { font-size: 13.5px; color: var(--text-secondary); }
  .facts { display: grid; list-style: none; border-radius: var(--radius-md); background: #ffffff0a; box-shadow: inset 0 0 0 1px #ffffff0f; }
  .facts li { display: flex; align-items: center; gap: 12px; padding: 11px 14px; font-size: 13px; line-height: 1.45; }
  .facts li + li { box-shadow: 0 -1px 0 #ffffff0f; }
  .fact-icon { display: grid; place-items: center; flex: none; width: 32px; height: 32px; border-radius: 10px; background: color-mix(in oklab, var(--net) 26%, var(--raised)); color: color-mix(in oklab, var(--net) 35%, #fff); }
  .risk { background: none; padding: 0 4px; font-size: 12px; color: var(--text-secondary); }

  /* Phone width: pick an app from cards, then its own page in its own colour. */
  @media (max-width: 639px) {
    .dialog { background: radial-gradient(130% 380px at 50% -90px, color-mix(in oklab, var(--net, #4a62a0) 52%, var(--ink)) 0%, transparent 100%), linear-gradient(var(--deep-top), var(--deep-bottom)); }
    header { border-bottom: 0; }
    .picked .networks { display: none; }
    .networks { grid-template-columns: 1fr 1fr; gap: 10px; padding: 4px 16px 0; border-bottom: 0; overflow: visible; }
    .group-label { grid-column: 1 / -1; padding: 6px 2px 0; }
    .network { flex-direction: row; gap: 11px; padding: 11px 12px; border-radius: 16px; background: #ffffff0a; box-shadow: inset 0 0 0 1px #ffffff0f; text-align: left; }
    .network:hover { background: #ffffff14; }
    .network.main { flex-direction: column; align-items: flex-start; gap: 26px; padding: 14px; border-radius: 20px; background: linear-gradient(155deg, color-mix(in oklab, var(--c) 46%, var(--ink)), color-mix(in oklab, var(--c) 14%, var(--ink)) 78%); box-shadow: inset 0 1px 0 #ffffff1f, inset 0 0 0 1px #ffffff0f; }
    .network.main:hover { background: linear-gradient(155deg, color-mix(in oklab, var(--c) 58%, var(--ink)), color-mix(in oklab, var(--c) 24%, var(--ink)) 78%); }
    .network.main .network-name { font-size: 15px; }
    .network.main .network-summary { display: block; color: #d3dbec; }
    .blank { margin: 18px auto 0; }
    .blank-title { display: none; }
    .actions { flex-direction: row-reverse; }
    .actions .primary { flex: 1; }
    .primary { min-height: 46px; border-radius: 14px; }
    .secondary { min-height: 46px; border-radius: 14px; }
    .code { border-radius: 24px; }
  }
</style>

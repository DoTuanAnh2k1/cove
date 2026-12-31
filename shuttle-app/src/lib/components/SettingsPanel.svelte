<script lang="ts">
  import AccountSettings from '$lib/components/AccountSettings.svelte';
  import UiIcon, { type UiIconName } from '$lib/components/UiIcon.svelte';
  import { tick } from 'svelte';
  import NetworkTile from '$lib/components/NetworkTile.svelte';
  import NetworkIcon from '$lib/components/NetworkIcon.svelte';
  import { appInfo, checkForUpdate, clearMediaCache, componentsOverview, DATETIME_FORMATS, diagnosticsLogs as fetchDiagnosticsLogs, diagnosticsReport as fetchDiagnosticsReport, diagnosticsReportText as fetchDiagnosticsReportText, downloadUpdate, fetchTweakcnTheme, formatBytes, formatTime, mediaCacheInfo, onUpdateDownloadProgress, openExternal, restartApp, runUpdateInstaller, saveAppConfig, telemetryInstallationId } from '$lib/api';
  import { AUTO_DOWNLOAD_DEFAULTS } from '$lib/mediaSave';
  import { formatFileSize } from '$lib/messageMedia';
  import { isTauri } from '$lib/mock';
  import { save, open } from '@tauri-apps/plugin-dialog';
  import { searchSettings, type SettingEntry, type SettingsTab } from '$lib/settingsSearch';
  import PanelHotkey from '$lib/components/PanelHotkey.svelte';
  import { shortcutModKey } from '$lib/shortcuts';
  import {
    ATTRIBUTION_SECTIONS,
    SHUTTLE_LICENSE,
    TRADEMARK_NOTICE,
  } from '$lib/attributions';
  import {
    LEGACY_THEME_PRESETS,
    parseTweakcnId,
    themeDisplayName,
    themeToCss,
  } from '$lib/tweakcn';
  import { applyAppConfig } from '$lib/theme';
  import {
    CONNECTOR_COLORS,
    type Account,
    type AccountPatch,
    type AppConfig,
    type AutoDownloadGroup,
    type AppInfo,
    type ComponentsOverview,
    type DiagnosticsLogs,
    type DiagnosticsNetworkAccounts,
    type DiagnosticsReport,
    type UpdateCheck,
    type UpdateDownloadProgress,
    type MediaCacheInfo,
    type MediaConfig,
    type Conversation,
    type ConnectorInfo,
    type ForwardRule,
    type PriorityGroup,
    type ScheduledMessage,
    type Workspace,
  } from '$lib/types';


  interface Props {
    accounts: Account[];
    connectors: ConnectorInfo[];
    conversations: Conversation[];
    forwardRules: ForwardRule[];
    scheduledMessages: ScheduledMessage[];
    workspaces: Workspace[];
    priorityGroups: PriorityGroup[];
    config: AppConfig;
    onadd: () => void;
    onconfig: (cfg: AppConfig) => void;
    onapikey: (kind: 'openrouter' | 'giphy', value: string) => void;
    onaccount: (id: string, action: 'mute' | 'disable' | 'enable' | 'remove' | 'receipts' | 'workspace', extra?: string) => void;
    onaccountpatch?: (id: string, patch: AccountPatch) => void;
    onaccountmove?: (id: string, direction: -1 | 1) => void;
    onworkspace: (name: string) => void;
    ondeleteworkspace: (id: string) => void;
    oncreatepriority: (name: string) => void;
    ondeletepriority: (id: string) => void;
    oncreateforwardrule: (draft: {
      source_account_id?: string | null;
      source_conversation_id?: string | null;
      dest_account_id: string;
      dest_conversation_id: string;
      keyword?: string | null;
      prefix?: string | null;
      suffix?: string | null;
      delay_seconds?: number;
    }) => void;
    ontoggleforwardrule: (id: string, enabled: boolean) => void;
    ondeleteforwardrule: (id: string) => void;
    ondeletescheduled: (id: string) => void;
    onexportbackup: (
      path: string,
      password: string,
      includeMessages: boolean,
      includeMedia: boolean
    ) => Promise<void>;
    onrestorebackup: (path: string, password: string) => Promise<void>;
    onaccountmenu?: (account: Account, x: number, y: number) => void;
    onrelogin?: (account: Account) => void;
    /** Open "sign out everywhere" beside the button that asked for it. */
    onsignout?: (account: Account, anchor: HTMLElement) => void;
    /** Open the tab that holds `field` and focus it (a new `at` asks again). */
    focus?: { field: 'openrouter-key'; at: number } | null;
  }

  let {
    accounts,
    connectors,
    conversations,
    forwardRules,
    scheduledMessages,
    workspaces,
    priorityGroups,
    config,
    onadd,
    onconfig,
    onapikey,
    onaccount,
    onaccountpatch,
    onaccountmove,
    onworkspace,
    ondeleteworkspace,
    oncreatepriority,
    ondeletepriority,
    oncreateforwardrule,
    ontoggleforwardrule,
    ondeleteforwardrule,
    ondeletescheduled,
    onexportbackup,
    onrestorebackup,
    onaccountmenu,
    onrelogin,
    onsignout,
    focus = null,
  }: Props = $props();

  let activeTab = $state<SettingsTab>('accounts');
  let newWs = $state('');
  let newPriority = $state('');
  let tweakcnInput = $state('');
  let locationQuery = $state('');
  let locationLoading = $state(false);
  let locationStatus = $state('');
  let locations = $state<{name: string; country?: string; admin1?: string; latitude: number; longitude: number}[]>([]);

  async function searchLocation() {
    if (locationQuery.trim().length < 2) { locationStatus = 'Enter at least two characters.'; return; }
    locationLoading = true; locationStatus = ''; locations = [];
    try {
      const response = await fetch(`https://geocoding-api.open-meteo.com/v1/search?name=${encodeURIComponent(locationQuery.trim())}&count=8&language=en&format=json`);
      if (!response.ok) throw new Error('Location search failed.');
      const result = await response.json();
      locations = result.results ?? [];
      if (!locations.length) locationStatus = 'No locations found.';
    } catch { locationStatus = 'Could not search locations. Check your connection.'; }
    finally { locationLoading = false; }
  }


  let themeStatus = $state<string | null>(null);
  let themeLoading = $state(false);
  let ruleSourceConversationId = $state('');
  let ruleDestConversationId = $state('');
  let ruleKeyword = $state('');
  let rulePrefix = $state('Forwarded from Fedchat');
  let ruleSuffix = $state('');
  let ruleDelaySeconds = $state('0');
  let backupPath = $state('');
  let backupPassword = $state('');
  let includeMessages = $state(true);
  let includeMedia = $state(false);
  let restorePath = $state('');
  let restorePassword = $state('');
  let backupStatus = $state<string | null>(null);
  let restoreNeedsRestart = $state(false);

  async function browseExportPath() {
    if (!isTauri()) return;
    const picked = await save({
      defaultPath: 'shuttle-backup.age',
      filters: [{ name: 'Age backup', extensions: ['age'] }],
    });
    if (picked) backupPath = picked;
  }

  async function browseRestorePath() {
    if (!isTauri()) return;
    const picked = await open({
      filters: [{ name: 'Age backup', extensions: ['age'] }],
      multiple: false,
    });
    if (typeof picked === 'string') restorePath = picked;
  }

  const TAB_GROUPS: { label: string; tabs: { id: SettingsTab & UiIconName; label: string }[] }[] = [
    {
      label: 'Accounts',
      tabs: [
        { id: 'accounts', label: 'Accounts' },
        { id: 'workspaces', label: 'Workspaces & priorities' },
      ],
    },
    {
      label: 'App',
      tabs: [
        { id: 'appearance', label: 'Appearance' },
        { id: 'notifications', label: 'Notifications' },
        { id: 'keyboard', label: 'Keyboard' },
      ],
    },
    {
      label: 'Messages',
      tabs: [
        { id: 'email', label: 'Email' },
        { id: 'media', label: 'Media & storage' },
        { id: 'routing', label: 'Forwarding & scheduled' },
      ],
    },
    {
      label: 'Privacy & data',
      tabs: [
        { id: 'privacy', label: 'Privacy' },
        { id: 'integrations', label: 'AI & integrations' },
        { id: 'backup', label: 'Backup' },
      ],
    },
    {
      label: 'System',
      tabs: [
        { id: 'performance', label: 'Performance' },
        { id: 'diagnostics', label: 'Diagnostics' },
        { id: 'about', label: 'About' },
      ],
    },
  ];
  const tabs = TAB_GROUPS.flatMap((group) => group.tabs);

  // ---- Search --------------------------------------------------------------------------
  let query = $state('');
  let bodyEl = $state<HTMLElement | null>(null);
  const matches = $derived(searchSettings(query));

  async function openMatch(entry: SettingEntry) {
    activeTab = entry.tab;
    query = '';
    await tick();
    const wanted = entry.label.toLowerCase();
    const target = [...(bodyEl?.querySelectorAll<HTMLElement>('h2, h3, label, summary, .row') ?? [])].find((el) =>
      el.textContent?.trim().toLowerCase().startsWith(wanted)
    );
    if (!target) {
      bodyEl?.scrollTo({ top: 0 });
      return;
    }
    const folded = target.closest('details');
    if (folded) folded.open = true;
    target.scrollIntoView({ block: 'center' });
    target.classList.add('found');
    setTimeout(() => target.classList.remove('found'), 1600);
    target.querySelector<HTMLElement>('input, select, button')?.focus({ preventScroll: true });
  }

  const FEEDBACK_FORM_URL = 'https://github.com/DoTuanAnh2k1/fedchat/issues/new/choose';
  let installationId = $state('');

  // ---- About ---------------------------------------------------------------------------
  let appFacts = $state<AppInfo | null>(null);
  let overview = $state<ComponentsOverview | null>(null);
  let update = $state<UpdateCheck | null>(null);
  let updateError = $state<string | null>(null);
  let updateBusy = $state(false);
  let updateDownloadPath = $state<string | null>(null);
  let updateProgress = $state<UpdateDownloadProgress | null>(null);
  let aboutDiagnosticsCopied = $state(false);

  // ---- Diagnostics ---------------------------------------------------------------------
  let diagnosticsReport = $state<DiagnosticsReport | null>(null);
  let diagnosticsPreview = $state<DiagnosticsLogs | null>(null);
  let diagnosticsLoading = $state(false);
  let diagnosticsLogsLoading = $state(false);
  let diagnosticsError = $state<string | null>(null);
  let diagnosticsStatus = $state('');
  let diagnosticsCopyState = $state<'' | 'system' | 'logs30' | 'logs60'>('');
  let diagnosticsWindowMinutes = $state<30 | 60>(30);
  let diagnosticsLoaded = false;
  let diagnosticsStatusTimer: ReturnType<typeof setTimeout> | undefined;

  function setDiagnosticsStatus(message: string) {
    diagnosticsStatus = message;
    if (diagnosticsStatusTimer) clearTimeout(diagnosticsStatusTimer);
    diagnosticsStatusTimer = setTimeout(() => (diagnosticsStatus = ''), 4000);
  }

  async function loadDiagnostics() {
    diagnosticsLoading = true;
    diagnosticsError = null;
    try {
      const [report, logs] = await Promise.all([
        fetchDiagnosticsReport(),
        fetchDiagnosticsLogs(diagnosticsWindowMinutes, 400),
      ]);
      diagnosticsReport = report;
      diagnosticsPreview = logs;
    } catch (e) {
      diagnosticsError = e instanceof Error ? e.message : String(e);
    } finally {
      diagnosticsLoading = false;
    }
  }

  async function loadDiagnosticsLogs() {
    diagnosticsLogsLoading = true;
    diagnosticsError = null;
    try {
      diagnosticsPreview = await fetchDiagnosticsLogs(diagnosticsWindowMinutes, 400);
    } catch (e) {
      diagnosticsError = e instanceof Error ? e.message : String(e);
    } finally {
      diagnosticsLogsLoading = false;
    }
  }

  async function setDiagnosticsWindow(minutes: 30 | 60) {
    if (diagnosticsWindowMinutes === minutes) return;
    diagnosticsWindowMinutes = minutes;
    await loadDiagnosticsLogs();
  }

  $effect(() => {
    if (activeTab !== 'diagnostics') {
      diagnosticsLoaded = false;
      return;
    }
    if (diagnosticsLoaded) return;
    diagnosticsLoaded = true;
    void loadDiagnostics();
  });

  async function copyDiagnosticsReport(kind: 'system' | 'logs30' | 'logs60') {
    const minutes = kind === 'logs30' ? 30 : kind === 'logs60' ? 60 : 0;
    diagnosticsError = null;
    try {
      const text = await fetchDiagnosticsReportText(minutes);
      await navigator.clipboard.writeText(text);
      diagnosticsCopyState = kind;
      setDiagnosticsStatus(
        kind === 'system'
          ? 'System details copied.'
          : `Report with ${kind === 'logs30' ? '30 min' : '1 hour'} logs copied.`
      );
      setTimeout(() => (diagnosticsCopyState = ''), 2500);
    } catch (e) {
      diagnosticsError = e instanceof Error ? e.message : String(e);
    }
  }

  function formatUptime(totalSeconds: number): string {
    const seconds = Math.max(0, Math.floor(totalSeconds));
    const days = Math.floor(seconds / 86400);
    const hours = Math.floor((seconds % 86400) / 3600);
    const minutes = Math.floor((seconds % 3600) / 60);
    const secs = seconds % 60;
    const parts: string[] = [];
    if (days) parts.push(`${days}d`);
    if (hours || days) parts.push(`${hours}h`);
    if (minutes || hours || days) parts.push(`${minutes}m`);
    parts.push(`${secs}s`);
    return parts.join(' ');
  }

  function usedPercent(used: number, total: number): number {
    if (!Number.isFinite(used) || !Number.isFinite(total) || total <= 0) return 0;
    return Math.max(0, Math.min(100, (used / total) * 100));
  }

  function networkStatusText(network: DiagnosticsNetworkAccounts): string {
    if (network.total === 0) return 'No accounts';
    const parts: string[] = [];
    if (network.connected) parts.push(`${network.connected} connected`);
    if (network.awaiting_auth) parts.push(`${network.awaiting_auth} awaiting auth`);
    if (network.error) parts.push(`${network.error} error`);
    if (network.sleeping) parts.push(`${network.sleeping} sleeping`);
    if (network.disconnected) parts.push(`${network.disconnected} disconnected`);
    if (network.connecting) parts.push(`${network.connecting} connecting`);
    if (network.disabled) parts.push(`${network.disabled} disabled`);
    return parts.join(' · ') || `${network.total} total`;
  }

  const diagnosticsLogPreview = $derived(
    diagnosticsPreview
      ? diagnosticsPreview.entries
          .slice(-300)
          .map((entry) => `${entry.at}  ${entry.level.padEnd(5)}  ${entry.target}: ${entry.message}`)
          .join('\n')
      : ''
  );

  let aboutLoaded = false;
  $effect(() => {
    if (activeTab !== 'about') {
      aboutLoaded = false;
      return;
    }
    if (aboutLoaded) return;
    // Read again every time About opens: components can finish installing after the last look.
    aboutLoaded = true;
    void loadAbout();
  });

  /** Both the About facts and the Linux-only performance toggle need the OS name. */
  let appFactsRequested = false;
  $effect(() => {
    if (appFactsRequested || (activeTab !== 'about' && activeTab !== 'performance')) return;
    appFactsRequested = true;
    void appInfo().then((value) => (appFacts = value)).catch(() => (appFacts = null));
  });

  async function loadAbout() {
    void telemetryInstallationId().then((id) => (installationId = id));
    void componentsOverview()
      .then((value) => (overview = value))
      .catch(() => (overview = null));
    // The Rust side keeps this answer for an hour, so opening About twice is one request.
    await checkUpdates(false);
  }

  async function checkUpdates(force: boolean) {
    if (!isTauri() || updateBusy) return;
    updateBusy = true;
    updateError = null;
    try {
      update = await checkForUpdate(force);
    } catch (e) {
      updateError = e instanceof Error ? e.message : String(e);
    } finally {
      updateBusy = false;
    }
  }

  async function startUpdateDownload() {
    if (!isTauri() || updateBusy) return;
    updateBusy = true;
    updateError = null;
    updateDownloadPath = null;
    updateProgress = { bytes_done: 0, bytes_total: update?.asset?.size ?? 0 };
    const unlisten = await onUpdateDownloadProgress((progress) => (updateProgress = progress));
    try {
      updateDownloadPath = await downloadUpdate();
    } catch (e) {
      updateError = e instanceof Error ? e.message : String(e);
    } finally {
      unlisten();
      updateProgress = null;
      updateBusy = false;
    }
  }

  async function startUpdateInstaller() {
    updateError = null;
    try {
      await runUpdateInstaller();
    } catch (e) {
      updateError = e instanceof Error ? e.message : String(e);
    }
  }

  async function copyDiagnostics() {
    try {
      await navigator.clipboard.writeText(await fetchDiagnosticsReportText(0));
      aboutDiagnosticsCopied = true;
      setTimeout(() => (aboutDiagnosticsCopied = false), 2000);
    } catch {
      aboutDiagnosticsCopied = false;
    }
  }

  const modKey = shortcutModKey();

  function patchAppearance(partial: Partial<AppConfig['appearance']>) {
    onconfig({
      ...config,
      appearance: { ...config.appearance, ...partial },
    });
  }

  async function applyTweakcnTheme() {
    if (themeLoading) return;
    const id = parseTweakcnId(tweakcnInput || config.appearance.theme_id);
    if (!id) {
      themeStatus = 'Enter a tweakcn share URL or theme id.';
      return;
    }
    themeLoading = true;
    themeStatus = null;
    try {
      const theme = await fetchTweakcnTheme(id);
      const css = themeToCss(theme);
      const saved = await saveAppConfig({
        ...config,
        appearance: {
          ...config.appearance,
          theme_id: id,
          tweakcn_css: css,
        },
      });
      applyAppConfig(saved);
      window.location.reload();
    } catch (e) {
      themeStatus = e instanceof Error ? e.message : String(e);
    } finally {
      themeLoading = false;
    }
  }

  async function applyLegacyPreset(presetId: string) {
    const saved = await saveAppConfig({
      ...config,
      appearance: {
        ...config.appearance,
        theme_id: presetId,
        tweakcn_css: null,
      },
    });
    applyAppConfig(saved);
    window.location.reload();
  }

  function patchNotes(partial: Partial<AppConfig['notifications']>) {
    onconfig({
      ...config,
      notifications: { ...config.notifications, ...partial },
    });
  }

  const sleepDefaults = { enabled: false, after_minutes: 5, check_minutes: 15 };

  const sleepCfg = $derived(config.sleep ?? sleepDefaults);

  function patchSleep(partial: Partial<AppConfig['sleep']>) {
    onconfig({
      ...config,
      sleep: { ...(config.sleep ?? sleepDefaults), ...partial },
    });
  }

  let openrouterKeyEl = $state<HTMLInputElement | null>(null);

  $effect(() => {
    if (focus?.field !== 'openrouter-key') return;
    activeTab = 'integrations';
    void tick().then(() => openrouterKeyEl?.focus());
  });

  function patchAi(partial: Partial<NonNullable<AppConfig['ai']>>) {
    onconfig({
      ...config,
      ai: { openrouter_key_hint: '', model: '', ...config.ai, ...partial },
    });
  }

  function patchPrivacy(partial: Partial<AppConfig['privacy']>) {
    onconfig({
      ...config,
      privacy: { ...config.privacy, ...partial },
    });
  }

  /** The WebView tuning the Rust core reads; the panel's own copy of the defaults. */
  type PerformanceCfg = {
    low_memory_webview: boolean;
    unload_hidden_window: boolean;
    unload_hidden_after_secs: number;
  };
  const performanceDefaults: PerformanceCfg = {
    low_memory_webview: true,
    unload_hidden_window: true,
    unload_hidden_after_secs: 600,
  };

  function patchPerformance(partial: Partial<PerformanceCfg>) {
    onconfig({
      ...config,
      performance: { ...performanceCfg, ...partial } as AppConfig['performance'],
    });
  }

  const performanceCfg = $derived({ ...performanceDefaults, ...config.performance } as PerformanceCfg);

  /** The WebKit tuning below only exists on Linux; the unload works on every platform. */
  const lowMemorySupported = $derived((appFacts?.os ?? '').toLowerCase().includes('linux'));

  function setUnloadAfter(raw: string) {
    const secs = Math.floor(Number(raw));
    if (Number.isFinite(secs) && secs >= 5) patchPerformance({ unload_hidden_after_secs: Math.min(secs, 3600) });
  }

  // ---- Media & storage -------------------------------------------------------------------
  const mediaDefaults: MediaConfig = { save_dir: null, ask_each_time: false, keep_days: 60 };
  const mediaCfg = $derived(config.media ?? mediaDefaults);
  let cacheInfo = $state<MediaCacheInfo | null>(null);
  let cacheStatus = $state('');
  let clearingCache = $state(false);
  const AUTO_DOWNLOAD_GROUPS: { group: AutoDownloadGroup; label: string }[] = [
    { group: 'images', label: 'Images' },
    { group: 'videos', label: 'Videos' },
    { group: 'files', label: 'Files' },
  ];

  function patchMedia(partial: Partial<MediaConfig>) {
    onconfig({ ...config, media: { ...mediaCfg, ...partial } });
  }

  async function refreshCacheInfo() {
    try {
      cacheInfo = await mediaCacheInfo();
    } catch {
      cacheInfo = null;
    }
  }

  async function chooseSaveFolder() {
    if (!isTauri()) return;
    const picked = await open({
      directory: true,
      multiple: false,
      defaultPath: mediaCfg.save_dir || cacheInfo?.save_dir || undefined,
      title: 'Choose where saved media goes',
    });
    if (typeof picked === 'string' && picked) {
      patchMedia({ save_dir: picked });
      setTimeout(() => void refreshCacheInfo(), 300);
    }
  }

  function resetSaveFolder() {
    patchMedia({ save_dir: null });
    setTimeout(() => void refreshCacheInfo(), 300);
  }

  function setKeepDays(raw: string) {
    const n = Math.floor(Number(raw));
    if (Number.isFinite(n) && n >= 1) patchMedia({ keep_days: n });
  }

  async function clearCacheNow() {
    if (!confirm('Delete all downloaded media from Fedchat’s cache? Saved files are not touched, and anything still on WhatsApp can be downloaded again.')) return;
    clearingCache = true;
    cacheStatus = '';
    try {
      const done = await clearMediaCache();
      cacheStatus = done.files > 0 ? `Removed ${done.files} file${done.files === 1 ? '' : 's'} (${formatFileSize(done.bytes)}).` : 'Nothing to clear.';
    } catch (e) {
      cacheStatus = e instanceof Error ? e.message : String(e);
    } finally {
      clearingCache = false;
      void refreshCacheInfo();
    }
  }

  function accountAutoDownload(account: Account, group: AutoDownloadGroup): boolean {
    return account.auto_download?.[group] ?? AUTO_DOWNLOAD_DEFAULTS[group];
  }

  function setAccountAutoDownload(account: Account, group: AutoDownloadGroup, on: boolean) {
    onaccountpatch?.(account.id, { auto_download: { ...(account.auto_download ?? {}), [group]: on } });
  }

  $effect(() => {
    if (activeTab === 'media') void refreshCacheInfo();
  });

  function setChannelTag(id: string, tag: string) {
    onconfig({
      ...config,
      channel_styles: {
        ...config.channel_styles,
        [id]: { ...config.channel_styles[id], tag },
      },
    });
  }

  function conversationLabel(conversationId: string): string {
    const conv = conversations.find((c) => c.id === conversationId);
    if (!conv) return conversationId;
    const account = accounts.find((a) => a.id === conv.account_id);
    return account ? `${conv.title} (${account.name})` : conv.title;
  }

  async function openLink(url: string | undefined) {
    if (url) await openExternal(url);
  }
</script>

<div class="settings">
  <header class="settings-header">
    <h1>Settings</h1>
  </header>

  <div class="settings-layout">
    <nav class="settings-nav" aria-label="Settings sections">
      <div class="search">
        <UiIcon name="search" size={15} />
        <input
          type="search"
          placeholder="Search settings"
          aria-label="Search settings"
          bind:value={query}
          onkeydown={(e) => {
            if (e.key === 'Enter' && matches[0]) void openMatch(matches[0]);
            if (e.key === 'Escape') query = '';
          }}
        />
      </div>
      {#if query.trim()}
        <div class="nav-group results" role="group" aria-label="Search results">
          {#each matches as entry (entry.tab + entry.label)}
            <button type="button" class="nav-tab match" onclick={() => void openMatch(entry)}>
              <UiIcon name={entry.tab} />
              <span>{entry.label}<small>{tabs.find((tab) => tab.id === entry.tab)?.label}</small></span>
            </button>
          {:else}
            <p class="no-match">No setting matches “{query.trim()}”.</p>
          {/each}
        </div>
      {:else}
        <select class="tab-picker" aria-label="Settings section" bind:value={activeTab}>
          {#each TAB_GROUPS as group (group.label)}
            <optgroup label={group.label}>
              {#each group.tabs as tab (tab.id)}<option value={tab.id}>{tab.label}</option>{/each}
            </optgroup>
          {/each}
        </select>
        {#each TAB_GROUPS as group (group.label)}
          <div class="nav-group" role="group" aria-label={group.label}>
            {#each group.tabs as tab (tab.id)}
              <button
                type="button"
                class="nav-tab"
                class:active={activeTab === tab.id}
                onclick={() => (activeTab = tab.id)}
                aria-current={activeTab === tab.id ? 'page' : undefined}
              >
                <UiIcon name={tab.id} />
                <span>{tab.label}</span>
              </button>
            {/each}
          </div>
        {/each}
      {/if}
    </nav>

    <div class="settings-body" class:wide={activeTab === 'accounts' || activeTab === 'diagnostics' || activeTab === 'about'} bind:this={bodyEl}>
      {#if activeTab === 'appearance'}
        <section>
          <h2>Appearance</h2>
          <label>
            Dark mode
            <select value={config.appearance.dark_schedule ?? (config.appearance.color_scheme === 'dark' ? 'always' : config.appearance.color_scheme === 'light' ? 'off' : 'system')} onchange={(e) => patchAppearance({ dark_schedule: e.currentTarget.value as NonNullable<AppConfig['appearance']['dark_schedule']> })}>
              <option value="off">Off</option><option value="always">Always dark</option><option value="system">Follow system</option><option value="time">Custom times</option><option value="sun">Sunset to sunrise</option>
            </select>
          </label>
          {#if config.appearance.dark_schedule === 'time'}
            <label>Dark from <input type="time" value={config.appearance.dark_from ?? '18:00'} onchange={(e) => patchAppearance({ dark_from: e.currentTarget.value })} /></label>
            <label>Until <input type="time" value={config.appearance.dark_to ?? '06:00'} onchange={(e) => patchAppearance({ dark_to: e.currentTarget.value })} /></label>
            <p class="hint">Times use this device’s local time.</p>
          {:else if config.appearance.dark_schedule === 'sun'}
            <label>Search for a location <input bind:value={locationQuery} placeholder="City or town" onkeydown={(e) => { if (e.key === 'Enter') { e.preventDefault(); void searchLocation(); } }} /></label>
            <button type="button" class="apply-theme-btn" disabled={locationLoading} onclick={() => void searchLocation()}>{locationLoading ? 'Searching…' : 'Find location'}</button>
            <p class="hint" role="status">{locationStatus || (config.appearance.dark_location ? `Selected: ${config.appearance.dark_location}` : 'Choose a location for sunset and sunrise.')}</p>
            {#each locations as location}
              <button type="button" class="apply-theme-btn" onclick={() => { patchAppearance({ dark_location: [location.name, location.admin1, location.country].filter(Boolean).join(', '), dark_latitude: location.latitude, dark_longitude: location.longitude }); locations = []; }}>{[location.name, location.admin1, location.country].filter(Boolean).join(', ')}</button>
            {/each}
            <p class="hint">Location search uses Open-Meteo. Sunrise and sunset are calculated on this device.</p>
          {/if}
          <label>
            Chat list date and time
            <select
              value={config.appearance.datetime_format || '12h_full'}
              onchange={(e) => patchAppearance({ datetime_format: e.currentTarget.value })}
            >
              {#each DATETIME_FORMATS as fmt (fmt.id)}
                <option value={fmt.id}>{fmt.label} — {formatTime(new Date().toISOString(), fmt.id)}</option>
              {/each}
            </select>
          </label>
          <p class="hint">
            Last-message timestamp in the chat list. Preview uses the current time:
            <strong>{formatTime(new Date().toISOString(), config.appearance.datetime_format || '12h_full')}</strong>
          </p>
          <label>
            Text size
            <input
              type="range"
              min="0.85"
              max="1.35"
              step="0.05"
              value={config.appearance.font_scale ?? 1}
              oninput={(e) => patchAppearance({ font_scale: Number(e.currentTarget.value) })}
            />
          </label>
          <p class="hint">
            {#if (config.appearance.font_scale ?? 1) < 0.95}
              Smaller
            {:else if (config.appearance.font_scale ?? 1) > 1.05}
              Larger
            {:else}
              Default
            {/if}
            · {Math.round((config.appearance.font_scale ?? 1) * 100)}%
          </p>
          <h3 class="privacy-subhead">Network colours</h3>
          {#each connectors as c (c.id)}
            <label class="channel">
              <NetworkTile connectorId={c.id} size={22} />
              {c.name}
              <input
                type="color"
                value={config.channel_styles[c.id]?.tag ?? CONNECTOR_COLORS[c.id] ?? '#888888'}
                onchange={(e) => setChannelTag(c.id, e.currentTarget.value)}
              />
            </label>
          {/each}
          <details>
            <summary>Themes</summary>
          <p class="hint">
            Current theme: <strong>{themeDisplayName(config.appearance.theme_id)}</strong>
          </p>
          <label>
            Custom theme from tweakcn
            <input
              bind:value={tweakcnInput}
              placeholder="https://tweakcn.com/themes/… or theme id"
              disabled={themeLoading}
              onkeydown={(e) => {
                if (e.key === 'Enter') void applyTweakcnTheme();
              }}
            />
          </label>
          <div class="theme-actions">
            <button type="button" class="apply-theme-btn" disabled={themeLoading} onclick={() => void applyTweakcnTheme()}>
              {themeLoading ? 'Applying theme…' : 'Apply theme'}
            </button>
          </div>
          <p class:theme-status={!!themeStatus} class="hint" role="status" aria-live="polite">
            {themeLoading ? 'Fetching and applying theme…' : themeStatus ?? ''}
          </p>
          <p class="hint">
            Paste a
            <button type="button" class="linkish" onclick={() => openLink('https://github.com/jnsahaj/tweakcn')}>tweakcn</button>
            share link or id. Fedchat fetches colours and fonts, then reloads the app.
          </p>
          <label>
            Built-in theme
            <select
              value={LEGACY_THEME_PRESETS.includes(config.appearance.theme_id as typeof LEGACY_THEME_PRESETS[number])
                ? config.appearance.theme_id
                : ''}
              onchange={(e) => {
                const value = e.currentTarget.value;
                if (value) applyLegacyPreset(value);
              }}
            >
              <option value="">— tweakcn theme active —</option>
              {#each LEGACY_THEME_PRESETS as preset (preset)}
                <option value={preset}>{preset.charAt(0).toUpperCase() + preset.slice(1)}</option>
              {/each}
            </select>
          </label>
          </details>
        </section>
      {:else if activeTab === 'notifications'}
        <section>
          <h2>Notifications</h2>
          <label class="check">
            <input
              type="checkbox"
              checked={config.notifications.enabled}
              onchange={(e) => patchNotes({ enabled: e.currentTarget.checked })}
            />
            Desktop notifications
          </label>
          <label class="check">
            <input
              type="checkbox"
              checked={config.notifications.quiet_hours_enabled}
              onchange={(e) => patchNotes({ quiet_hours_enabled: e.currentTarget.checked })}
            />
            Quiet hours
          </label>
          {#if config.notifications.quiet_hours_enabled}
            <div class="row">
              <label>
                Start
                <input
                  type="time"
                  value={config.notifications.quiet_hours_start}
                  onchange={(e) => patchNotes({ quiet_hours_start: e.currentTarget.value })}
                />
              </label>
              <label>
                End
                <input
                  type="time"
                  value={config.notifications.quiet_hours_end}
                  onchange={(e) => patchNotes({ quiet_hours_end: e.currentTarget.value })}
                />
              </label>
            </div>
          {/if}
          <p class="hint">Muted chats and accounts never notify. Read receipts stay off until you opt in per account or chat.</p>
        </section>
      {:else if activeTab === 'privacy'}
        <section>
          <h2>Privacy</h2>
          <p class="hint">Anonymous diagnostics are off by default. No message content, contacts, or account identifiers are ever sent.</p>
          <h3 class="privacy-subhead">Anonymous diagnostics</h3>
          <label class="check">
            <input
              type="checkbox"
              checked={config.privacy?.crash_reports ?? false}
              onchange={(e) => patchPrivacy({ crash_reports: e.currentTarget.checked })}
            />
            Send anonymous crash reports
          </label>
          <label class="check">
            <input
              type="checkbox"
              checked={config.privacy?.usage_diagnostics ?? false}
              onchange={(e) => patchPrivacy({ usage_diagnostics: e.currentTarget.checked })}
            />
            Send anonymous usage and performance diagnostics
          </label>
          <p class="hint">Usage diagnostics include performance summaries and a monthly active-installation count. The count uses a new random ID each month.</p>
          <h3 class="privacy-subhead">Link and map previews</h3>
          <p class="hint">
            Fedchat fetches these itself, never the chat view. A website sees this device's IP address
            when a message with its link scrolls into view. OpenStreetMap sees roughly where a shared
            location is. Turn either off and the cards still show the name, coordinates and link.
          </p>
          <label class="check">
            <input
              type="checkbox"
              checked={config.privacy?.link_previews ?? true}
              onchange={(e) => patchPrivacy({ link_previews: e.currentTarget.checked })}
            />
            Show a preview card for the first link in a message
          </label>
          <label class="check">
            <input
              type="checkbox"
              checked={config.privacy?.map_tiles ?? true}
              onchange={(e) => patchPrivacy({ map_tiles: e.currentTarget.checked })}
            />
            Show a small map for shared locations
          </label>
        </section>
      {:else if activeTab === 'workspaces'}
        <section>
          <h2>Workspaces</h2>
          <p class="hint">Every account starts in the Default workspace. Add more workspaces to filter chats on the main page.</p>
          <ul>
            {#each workspaces as ws (ws.id)}
              <li>
                {ws.name}
                {#if !ws.builtin}
                  <button type="button" class="tiny" onclick={() => ondeleteworkspace(ws.id)}>Remove</button>
                {/if}
              </li>
            {/each}
          </ul>
          <div class="row">
            <input bind:value={newWs} placeholder="New workspace" />
            <button
              type="button" class="tiny"
              onclick={() => {
                if (newWs.trim()) {
                  onworkspace(newWs.trim());
                  newWs = '';
                }
              }}>Add workspace</button
            >
          </div>
        </section>

        <section>
          <h2>Priorities</h2>
          <p class="hint">Add priority labels to tag chats. The priority filter appears on the main page after you create at least one.</p>
          {#if priorityGroups.length === 0}
            <p class="hint">No priorities yet.</p>
          {:else}
            <ul>
              {#each priorityGroups as group (group.id)}
                <li>
                  {group.name}
                  <button type="button" class="tiny" onclick={() => ondeletepriority(group.id)}>Remove</button>
                </li>
              {/each}
            </ul>
          {/if}
          <div class="row">
            <input bind:value={newPriority} placeholder="New priority" />
            <button
              type="button" class="tiny"
              onclick={() => {
                if (newPriority.trim()) {
                  oncreatepriority(newPriority.trim());
                  newPriority = '';
                }
              }}>Add priority</button
            >
          </div>
        </section>
      {:else if activeTab === 'accounts'}
        <section>
          <h2>Accounts</h2>
          <AccountSettings
            {accounts}
            {connectors}
            {workspaces}
            {config}
            {onadd}
            {onaccount}
            {onaccountpatch}
            {onaccountmove}
            {onaccountmenu}
            {onrelogin}
            {onsignout}
          />
        </section>
      {:else if activeTab === 'email'}
        <section>
          <h2>Email</h2>
          <p class="hint">Signatures, From addresses and how far back to sync are set per account under Accounts.</p>
          <label>
            Undo send
            <select
              value={String(config.email_undo_send_seconds ?? 5)}
              onchange={(e) => onconfig({ ...config, email_undo_send_seconds: Number(e.currentTarget.value) })}
            >
              <option value="0">Off</option>
              <option value="5">5 seconds</option>
              <option value="10">10 seconds</option>
              <option value="20">20 seconds</option>
              <option value="30">30 seconds</option>
            </select>
          </label>
          <h3 class="privacy-subhead">Remote images</h3>
          <p class="hint">
            Remote images in HTML email can tell the sender when a message was opened and show
            this device's IP address. They are blocked unless you turn this on; each message
            offers a Show images button.
          </p>
          <label class="check">
            <input
              type="checkbox"
              checked={config.privacy?.email_remote_images ?? false}
              onchange={(e) => patchPrivacy({ email_remote_images: e.currentTarget.checked })}
            />
            Load remote images in emails
          </label>
          {#if config.privacy?.email_image_senders?.length}
            <p class="hint">Images always load from:</p>
            <ul class="image-senders">
              {#each config.privacy.email_image_senders as sender (sender)}
                <li>
                  <span>{sender}</span>
                  <button
                    type="button"
                    class="tiny"
                    onclick={() =>
                      patchPrivacy({
                        email_image_senders: config.privacy.email_image_senders?.filter((s) => s !== sender),
                      })}>Remove</button>
                </li>
              {/each}
            </ul>
          {/if}
        </section>
      {:else if activeTab === 'integrations'}
        <section>
          <h2>AI &amp; integrations</h2>
          <h3 class="privacy-subhead">AI and translation (OpenRouter)</h3>
          <p class="hint">
            Off until you add your own OpenRouter key. Translate sends only the message you pick to
            OpenRouter and the model you choose. Translations are not saved. The same key will power
            other AI features later. Get a key at openrouter.ai/keys.
          </p>
          <label>
            OpenRouter API key
            <input
              bind:this={openrouterKeyEl}
              type="password"
              autocomplete="off"
              placeholder={config.ai?.openrouter_key_hint
                ? `Saved: ${config.ai.openrouter_key_hint} (paste a new key to replace)`
                : 'sk-or-...'}
              onchange={(e) => {
                const v = e.currentTarget.value.trim();
                e.currentTarget.value = '';
                if (v) onapikey('openrouter', v);
              }}
            />
            {#if config.ai?.openrouter_key_hint}
              <span class="key-saved">
                Saved key: <code>{config.ai.openrouter_key_hint}</code>
                <button type="button" class="tiny" onclick={() => onapikey('openrouter', '')}>Remove</button>
              </span>
            {/if}
          </label>
          <label>
            Model id
            <input
              type="text"
              autocomplete="off"
              placeholder="google/gemini-2.5-flash"
              value={config.ai?.model ?? ''}
              onchange={(e) => patchAi({ model: e.currentTarget.value.trim() })}
            />
          </label>
          <h3 class="privacy-subhead">GIFs and stickers (Giphy)</h3>
          <p class="hint">
            Search needs your own free Giphy key from developers.giphy.com. Typed searches go to
            Giphy.
          </p>
          <label>
            Giphy API key
            <input
              type="password"
              autocomplete="off"
              placeholder={config.integrations?.giphy_key_hint
                ? `Saved: ${config.integrations.giphy_key_hint} (paste a new key to replace)`
                : ''}
              onchange={(e) => {
                const v = e.currentTarget.value.trim();
                e.currentTarget.value = '';
                if (v) onapikey('giphy', v);
              }}
            />
            {#if config.integrations?.giphy_key_hint}
              <span class="key-saved">
                Saved key: <code>{config.integrations.giphy_key_hint}</code>
                <button type="button" class="tiny" onclick={() => onapikey('giphy', '')}>Remove</button>
              </span>
            {/if}
          </label>
        </section>
      {:else if activeTab === 'media'}
        <section>
          <h2>Media &amp; storage</h2>
          <p class="hint">
            Downloaded media lives in a private cache inside Fedchat's data folder. A file only reaches
            your save folder when you save it.
          </p>

          <h3 class="privacy-subhead">Saving</h3>
          <label>
            Save folder
            <div class="path-row">
              <input readonly value={mediaCfg.save_dir || cacheInfo?.save_dir || 'Documents/shuttle'} />
              {#if isTauri()}
                <button type="button" class="tiny" onclick={() => void chooseSaveFolder()}>Choose…</button>
              {/if}
              {#if mediaCfg.save_dir}
                <button type="button" class="tiny" onclick={resetSaveFolder}>Default</button>
              {/if}
            </div>
          </label>
          <label class="check">
            <input
              type="checkbox"
              checked={mediaCfg.ask_each_time}
              onchange={(e) => patchMedia({ ask_each_time: e.currentTarget.checked })}
            />
            Ask where to save each time
          </label>
          <p class="hint">Saving never overwrites: a name that already exists becomes “name (1)”.</p>

          <h3 class="privacy-subhead">Downloaded media</h3>
          <label class="check">
            <input
              type="checkbox"
              checked={mediaCfg.keep_days === null}
              onchange={(e) => patchMedia({ keep_days: e.currentTarget.checked ? null : 60 })}
            />
            Keep downloaded media forever
          </label>
          {#if mediaCfg.keep_days !== null}
            <label>
              Keep downloaded media for (days)
              <input
                type="number"
                min="1"
                step="1"
                value={mediaCfg.keep_days}
                onchange={(e) => setKeepDays(e.currentTarget.value)}
              />
            </label>
          {/if}
          <p class="hint">
            Media you have not opened for this long is removed from the cache; the chat keeps its preview and a
            Download button. Anything you saved is never deleted.
          </p>
          <div class="path-row">
            <span>
              Cache size:
              {#if cacheInfo}
                {formatFileSize(cacheInfo.bytes) || '0 B'} · {cacheInfo.files} file{cacheInfo.files === 1 ? '' : 's'}
              {:else}
                …
              {/if}
            </span>
            <button type="button" class="tiny" onclick={() => void refreshCacheInfo()}>Refresh</button>
            <button type="button" class="tiny danger" disabled={clearingCache || !cacheInfo?.files} onclick={() => void clearCacheNow()}>
              Clear downloaded media now
            </button>
          </div>
          {#if cacheStatus}
            <p class="hint">{cacheStatus}</p>
          {/if}

          <h3 class="privacy-subhead">Auto-download</h3>
          <p class="hint">
            What each account downloads by itself. Stickers follow Images; voice notes and audio follow Files
            but always download when you press play. Right-click a chat in the list to override this per chat.
          </p>
          {#each accounts as account (account.id)}
            <div class="auto-dl-row">
              <span class="auto-dl-name">{account.name}</span>
              {#each AUTO_DOWNLOAD_GROUPS as g (g.group)}
                <label class="check">
                  <input
                    type="checkbox"
                    checked={accountAutoDownload(account, g.group)}
                    onchange={(e) => setAccountAutoDownload(account, g.group, e.currentTarget.checked)}
                  />
                  {g.label}
                </label>
              {/each}
            </div>
          {:else}
            <p class="hint">No accounts yet.</p>
          {/each}
        </section>
      {:else if activeTab === 'routing'}
        <section>
          <h2>Forwarding rules</h2>
          <div class="stack">
            <label>
              Source conversation
              <select bind:value={ruleSourceConversationId}>
                <option value="">Any conversation</option>
                {#each conversations as conv (conv.id)}
                  <option value={conv.id}>{conversationLabel(conv.id)}</option>
                {/each}
              </select>
            </label>
            <label>
              Destination conversation
              <select bind:value={ruleDestConversationId}>
                <option value="">Select destination</option>
                {#each conversations as conv (conv.id)}
                  <option value={conv.id}>{conversationLabel(conv.id)}</option>
                {/each}
              </select>
            </label>
            <label>
              Keyword filter
              <input bind:value={ruleKeyword} placeholder="Optional keyword" />
            </label>
            <div class="row">
              <label>
                Prefix
                <input bind:value={rulePrefix} placeholder="Optional prefix" />
              </label>
              <label>
                Delay seconds
                <input bind:value={ruleDelaySeconds} type="number" min="0" />
              </label>
            </div>
            <label>
              Suffix
              <input bind:value={ruleSuffix} placeholder="Optional suffix" />
            </label>
            <button
              type="button" class="tiny"
              onclick={() => {
                const dest = conversations.find((c) => c.id === ruleDestConversationId);
                if (!dest) return;
                oncreateforwardrule({
                  source_conversation_id: ruleSourceConversationId || null,
                  source_account_id:
                    conversations.find((c) => c.id === ruleSourceConversationId)?.account_id ?? null,
                  dest_account_id: dest.account_id,
                  dest_conversation_id: dest.id,
                  keyword: ruleKeyword.trim() || null,
                  prefix: rulePrefix.trim() || null,
                  suffix: ruleSuffix.trim() || null,
                  delay_seconds: Number(ruleDelaySeconds || '0'),
                });
                ruleKeyword = '';
                ruleSuffix = '';
              }}>Add forwarding rule</button
            >
          </div>
          <ul>
            {#each forwardRules as rule (rule.id)}
              <li class="rule-item">
                <div class="rule-copy">
                  <strong>{rule.source_conversation_id ? conversationLabel(rule.source_conversation_id) : 'Any chat'}</strong>
                  <span>→ {conversationLabel(rule.dest_conversation_id)}</span>
                  {#if rule.keyword}
                    <span class="account-identity">keyword: {rule.keyword}</span>
                  {/if}
                  {#if rule.delay_seconds}
                    <span class="account-identity">delay: {rule.delay_seconds}s</span>
                  {/if}
                </div>
                <div class="acct-actions">
                  <button type="button" class="tiny" onclick={() => ontoggleforwardrule(rule.id, !rule.enabled)}>
                    {rule.enabled ? 'Disable' : 'Enable'}
                  </button>
                  <button type="button" class="danger" onclick={() => ondeleteforwardrule(rule.id)}>Delete</button>
                </div>
              </li>
            {/each}
          </ul>
        </section>

        <section>
          <h2>Scheduled messages</h2>
          <ul>
            {#each scheduledMessages as msg (msg.id)}
              <li class="rule-item">
                <div class="rule-copy">
                  <strong>{conversationLabel(msg.dest_conversation_id)}</strong>
                  <span>{new Date(msg.send_at).toLocaleString()}</span>
                  <span class="account-identity">{msg.body}</span>
                  {#if msg.last_error}
                    <span class="account-identity">{msg.last_error}</span>
                  {/if}
                </div>
                <div class="acct-actions">
                  <button type="button" class="danger" onclick={() => ondeletescheduled(msg.id)}>Delete</button>
                </div>
              </li>
            {/each}
          </ul>
        </section>
      {:else if activeTab === 'backup'}
        <section>
          <h2>Backup</h2>
          <label>
            Export path
            <div class="path-row">
              <input bind:value={backupPath} placeholder="/path/to/shuttle-backup.age" />
              {#if isTauri()}
                <button type="button" class="tiny" onclick={() => void browseExportPath()}>Browse</button>
              {/if}
            </div>
          </label>
          <label>
            Password
            <input bind:value={backupPassword} type="password" placeholder="Backup password" autocomplete="new-password" />
          </label>
          <label class="check">
            <input type="checkbox" bind:checked={includeMessages} />
            Include inbox databases
          </label>
          <label class="check">
            <input type="checkbox" bind:checked={includeMedia} />
            Include downloaded media
          </label>
          <button
            type="button" class="tiny"
            disabled={!backupPath.trim() || !backupPassword}
            onclick={async () => {
              restoreNeedsRestart = false;
              try {
                await onexportbackup(backupPath, backupPassword, includeMessages, includeMedia);
                backupStatus = 'Backup exported.';
              } catch (e) {
                backupStatus = e instanceof Error ? e.message : String(e);
              }
            }}>Export backup</button
          >
          <label>
            Restore path
            <div class="path-row">
              <input bind:value={restorePath} placeholder="/path/to/shuttle-backup.age" />
              {#if isTauri()}
                <button type="button" class="tiny" onclick={() => void browseRestorePath()}>Browse</button>
              {/if}
            </div>
          </label>
          <label>
            Restore password
            <input bind:value={restorePassword} type="password" placeholder="Backup password" autocomplete="current-password" />
          </label>
          <button
            type="button" class="tiny"
            disabled={!restorePath.trim() || !restorePassword}
            onclick={async () => {
              restoreNeedsRestart = false;
              try {
                await onrestorebackup(restorePath, restorePassword);
                backupStatus = 'Backup unpacked. Restart Fedchat to finish applying it.';
                restoreNeedsRestart = true;
              } catch (e) {
                backupStatus = e instanceof Error ? e.message : String(e);
              }
            }}>Restore backup</button
          >
          {#if backupStatus}
            <p class="hint">{backupStatus}</p>
          {/if}
          {#if restoreNeedsRestart}
            <button type="button" class="restart-btn" onclick={() => void restartApp()}>Restart Fedchat now</button>
          {/if}
        </section>
      {:else if activeTab === 'keyboard'}
        <section>
          <h2>Keyboard shortcuts</h2>
          <PanelHotkey />
          <p class="hint">Shortcuts are disabled while typing in a text field, except quick switch and Escape.</p>
          <table class="shortcut-table">
            <thead>
              <tr>
                <th scope="col">Shortcut</th>
                <th scope="col">Action</th>
              </tr>
            </thead>
            <tbody>
              <tr><td><kbd>{modKey}+K</kbd></td><td>Open quick switch</td></tr>
              <tr><td><kbd>1</kbd> – <kbd>9</kbd></td><td>Open the chat at that place in the list</td></tr>
              <tr><td><kbd>/</kbd></td><td>Focus conversation search</td></tr>
              <tr><td><kbd>j</kbd> / <kbd>↓</kbd></td><td>Next conversation</td></tr>
              <tr><td><kbd>k</kbd> / <kbd>↑</kbd></td><td>Previous conversation</td></tr>
              <tr><td><kbd>Enter</kbd></td><td>Open highlighted conversation</td></tr>
              <tr><td><kbd>e</kbd></td><td>Archive or unarchive conversation</td></tr>
              <tr><td><kbd>m</kbd></td><td>Mute or unmute conversation</td></tr>
              <tr><td><kbd>u</kbd></td><td>Mark conversation unread</td></tr>
              <tr><td><kbd>Esc</kbd></td><td>Close quick switch, contact details, or chat panel</td></tr>
            </tbody>
          </table>
        </section>
      {:else if activeTab === 'performance'}
        <section>
          <h2>Performance</h2>
          <p class="hint">
            Fedchat lives in the tray most of the day. Unloading the hidden window hands back the memory its
            WebView takes; showing it again rebuilds it from where you left off. Messages, notifications,
            reminders and scheduled sends keep running either way.
          </p>
          <label class="check">
            <input
              type="checkbox"
              checked={performanceCfg.unload_hidden_window}
              onchange={(e) => patchPerformance({ unload_hidden_window: e.currentTarget.checked })}
            />
            Unload the window while hidden in the tray
          </label>
          <label>
            Wait before unloading (seconds)
            <input
              type="number"
              min="5"
              max="3600"
              value={performanceCfg.unload_hidden_after_secs}
              onchange={(e) => setUnloadAfter(e.currentTarget.value)}
              disabled={!performanceCfg.unload_hidden_window}
            />
          </label>
          <p class="hint">
            A window that is in a call, signing in, recording or holding unsent files is never unloaded. Drafts, the open chat and your filters
            come back with it.
          </p>
          {#if lowMemorySupported}
            <label class="check">
              <input
                type="checkbox"
                checked={performanceCfg.low_memory_webview}
                onchange={(e) => patchPerformance({ low_memory_webview: e.currentTarget.checked })}
              />
              Use WebKit's smallest caches and no WebGL (Linux)
            </label>
            <p class="hint">Takes effect the next time the window is built. Turn it off if something needs WebGL.</p>
          {/if}
          <h3 class="privacy-subhead">Account sleep</h3>
          <label class="check">
            <input
              type="checkbox"
              checked={sleepCfg.enabled}
              onchange={(e) => patchSleep({ enabled: e.currentTarget.checked })}
            />
            Sleep idle accounts
          </label>
          {#if sleepCfg.enabled}
            <label>
              Idle timeout
              <select
                value={sleepCfg.after_minutes}
                onchange={(e) => patchSleep({ after_minutes: Number(e.currentTarget.value) })}
              >
                <option value={5}>5 minutes</option>
                <option value={15}>15 minutes</option>
                <option value={30}>30 minutes</option>
              </select>
            </label>
          {/if}
          <label>
            Check while asleep
            <select
              value={sleepCfg.check_minutes}
              onchange={(e) => patchSleep({ check_minutes: Number(e.currentTarget.value) })}
            >
              <option value={0}>Never</option>
              <option value={15}>Every 15 minutes</option>
              <option value={30}>Every 30 minutes</option>
            </select>
          </label>
          <p class="hint">
            Sleeping accounts stop their connector to save memory. Each account can override this under Accounts.
          </p>
        </section>
      {:else if activeTab === 'diagnostics'}
        <section>
          <h2>Diagnostics</h2>
          <p class="about-lead">
            A local snapshot of Fedchat and this computer for bug reports. Nothing is uploaded. Use the copy buttons,
            then paste the report into your GitHub issue so we can see what Fedchat is running on.
          </p>
          <div class="diag-actions">
            <button
              type="button"
              class="apply-theme-btn"
              onclick={() => void loadDiagnostics()}
              disabled={diagnosticsLoading}
            >
              {diagnosticsLoading ? 'Reading…' : 'Refresh'}
            </button>
            <button
              type="button"
              class="tiny"
              onclick={() => void copyDiagnosticsReport('system')}
              disabled={diagnosticsLoading}
            >
              {diagnosticsCopyState === 'system' ? 'Copied' : 'Copy system details'}
            </button>
            <button
              type="button"
              class="tiny"
              onclick={() => void copyDiagnosticsReport('logs30')}
              disabled={diagnosticsLoading}
            >
              {diagnosticsCopyState === 'logs30' ? 'Copied' : 'Copy report + 30 min logs'}
            </button>
            <button
              type="button"
              class="tiny"
              onclick={() => void copyDiagnosticsReport('logs60')}
              disabled={diagnosticsLoading}
            >
              {diagnosticsCopyState === 'logs60' ? 'Copied' : 'Copy report + 1 h logs'}
            </button>
            <button type="button" class="linkish" onclick={() => void openLink(FEEDBACK_FORM_URL)}>
              Open feedback form
            </button>
          </div>
          <p class="hint diag-privacy">
            The report covers the app version and build, OS, CPU, memory, disk space, account counts per network,
            installed components and recent logs. Message content, contacts, account names, phone numbers, email
            addresses, JIDs, URLs, tokens and usernames are removed before copying. Logs cover this run.
          </p>
          {#if diagnosticsStatus}
            <p class="hint diag-status" role="status" aria-live="polite">{diagnosticsStatus}</p>
          {/if}
          {#if diagnosticsError}
            <p class="update-error">{diagnosticsError}</p>
          {/if}
          {#if diagnosticsReport}
            {@const report = diagnosticsReport}
            <p class="hint">Snapshot generated {formatTime(report.generated_at, '12h_full')}.</p>
            <div class="diag-grid">
              <div class="diag-card">
                <h3>Application</h3>
                <dl>
                  <dt>Version</dt>
                  <dd>v{report.app.version}</dd>
                  <dt>Build</dt>
                  <dd>
                    {report.app.build_channel}{#if report.app.git_commit} · {report.app.git_commit}{/if}
                  </dd>
                  <dt>Platform</dt>
                  <dd>{report.app.platform}</dd>
                  <dt>Uptime</dt>
                  <dd>{formatUptime(report.app.uptime_seconds)}</dd>
                  <dt>Fedchat process</dt>
                  <dd>
                    {report.app.process_cpu_percent.toFixed(1)}% CPU · {formatBytes(report.app.process_memory_bytes)}
                  </dd>
                  <dt>Sidecars</dt>
                  <dd>
                    {report.app.sidecar_count} · {report.app.sidecar_cpu_percent.toFixed(1)}% CPU · {formatBytes(report.app.sidecar_memory_bytes)}
                  </dd>
                </dl>
              </div>

              <div class="diag-card">
                <h3>Operating system</h3>
                <dl>
                  <dt>OS</dt>
                  <dd>{report.os.name}</dd>
                  {#if report.os.version}
                    <dt>Version</dt>
                    <dd>{report.os.version}</dd>
                  {/if}
                  {#if report.os.kernel}
                    <dt>Kernel</dt>
                    <dd>{report.os.kernel}</dd>
                  {/if}
                  <dt>Architecture</dt>
                  <dd>{report.os.architecture}</dd>
                  {#if report.os.distribution}
                    <dt>Distribution</dt>
                    <dd>{report.os.distribution}</dd>
                  {/if}
                  {#if report.os.session_type}
                    <dt>Session</dt>
                    <dd>{report.os.session_type}</dd>
                  {/if}
                </dl>
              </div>

              <div class="diag-card">
                <h3>Processor</h3>
                <dl>
                  <dt>Model</dt>
                  <dd>{report.cpu.brand}</dd>
                  {#if report.cpu.vendor}
                    <dt>Vendor</dt>
                    <dd>{report.cpu.vendor}</dd>
                  {/if}
                  <dt>Cores</dt>
                  <dd>
                    {report.cpu.physical_cores ?? '?'} physical · {report.cpu.logical_cores} logical
                  </dd>
                  {#if report.cpu.frequency_mhz}
                    <dt>Frequency</dt>
                    <dd>{report.cpu.frequency_mhz} MHz</dd>
                  {/if}
                  <dt>Usage</dt>
                  <dd>{report.cpu.usage_percent.toFixed(1)}%</dd>
                </dl>
                <div
                  class="diag-meter"
                  role="img"
                  aria-label={`CPU usage ${report.cpu.usage_percent.toFixed(1)}%`}
                >
                  <span style={`width: ${usedPercent(report.cpu.usage_percent, 100)}%`}></span>
                </div>
                {#if report.cpu.per_core_percent.length}
                  <p class="diag-note">
                    Per core: {report.cpu.per_core_percent.map((value) => `${value.toFixed(0)}%`).join(' · ')}
                  </p>
                {/if}
              </div>

              <div class="diag-card">
                <h3>Memory</h3>
                <dl>
                  <dt>RAM used</dt>
                  <dd>{formatBytes(report.memory.used_bytes)} / {formatBytes(report.memory.total_bytes)}</dd>
                  <dt>Available</dt>
                  <dd>{formatBytes(report.memory.available_bytes)}</dd>
                  <dt>Free</dt>
                  <dd>{formatBytes(report.memory.free_bytes)}</dd>
                  <dt>Swap</dt>
                  <dd>
                    {#if report.memory.swap_total_bytes > 0}
                      {formatBytes(report.memory.swap_used_bytes)} / {formatBytes(report.memory.swap_total_bytes)}
                    {:else}
                      None
                    {/if}
                  </dd>
                </dl>
                <div
                  class="diag-meter"
                  role="img"
                  aria-label={`RAM usage ${usedPercent(report.memory.used_bytes, report.memory.total_bytes).toFixed(0)}%`}
                >
                  <span
                    style={`width: ${usedPercent(report.memory.used_bytes, report.memory.total_bytes)}%`}
                  ></span>
                </div>
                {#if report.memory.swap_total_bytes > 0}
                  <div
                    class="diag-meter"
                    role="img"
                    aria-label={`Swap usage ${usedPercent(report.memory.swap_used_bytes, report.memory.swap_total_bytes).toFixed(0)}%`}
                  >
                    <span
                      style={`width: ${usedPercent(report.memory.swap_used_bytes, report.memory.swap_total_bytes)}%`}
                    ></span>
                  </div>
                {/if}
              </div>

              <div class="diag-card">
                <h3>Storage</h3>
                <p class="diag-note">
                  Fedchat data: {formatBytes(report.storage.app_data_bytes)} · Media cache:
                  {formatBytes(report.storage.media_cache_bytes)} ({report.storage.media_cache_files} files)
                </p>
                {#each report.storage.disks as disk (disk.mount + disk.name)}
                  <div class="diag-disk">
                    <div class="diag-disk-head">
                      <span class="diag-disk-name">{disk.mount || disk.name}</span>
                      <span class="diag-disk-meta">{disk.file_system}</span>
                    </div>
                    <div class="diag-meter" role="img" aria-label={`Disk usage at ${disk.mount}`}>
                      <span style={`width: ${usedPercent(disk.used_bytes, disk.total_bytes)}%`}></span>
                    </div>
                    <div class="diag-disk-meta">
                      {formatBytes(disk.available_bytes)} free of {formatBytes(disk.total_bytes)} ·
                      {formatBytes(disk.used_bytes)} used{#if disk.removable} · removable{/if}
                    </div>
                  </div>
                {:else}
                  <p class="diag-note">No local disks reported.</p>
                {/each}
              </div>

              <div class="diag-card">
                <h3>Accounts</h3>
                <p class="diag-note">
                  {report.accounts.total} total · {report.accounts.connected} connected ·
                  {report.accounts.awaiting_auth} awaiting auth · {report.accounts.error} errors ·
                  {report.accounts.sleeping} sleeping · {report.accounts.connecting} connecting ·
                  {report.accounts.disconnected} disconnected{#if report.accounts.disabled} ·
                  {report.accounts.disabled} disabled{/if}
                </p>
                <div class="diag-networks">
                  {#each report.accounts.networks as network (network.connector_id)}
                    <div class="diag-network">
                      <span class="diag-network-name">
                        <NetworkIcon connectorId={network.connector_id} size={15} />
                        {network.label}
                      </span>
                      <strong>{network.total}</strong>
                      <span class="diag-network-count">{networkStatusText(network)}</span>
                    </div>
                  {/each}
                </div>
              </div>

              <div class="diag-card">
                <h3>Data</h3>
                <dl>
                  <dt>Conversations</dt>
                  <dd>{report.data.conversations}</dd>
                  <dt>Messages</dt>
                  <dd>{report.data.messages}</dd>
                </dl>
              </div>

              <div class="diag-card">
                <h3>Installed components</h3>
                {#if report.components.length === 0}
                  <p class="diag-note">No components installed yet.</p>
                {:else}
                  <ul class="diag-component-list">
                    {#each report.components as component (component.id)}
                      <li>
                        <span>{component.id}</span>
                        <span class="diag-disk-meta">
                          {component.version ?? 'unknown'}{component.source ? ` · ${component.source}` : ''}
                        </span>
                      </li>
                    {/each}
                  </ul>
                {/if}
              </div>
            </div>
          {:else if diagnosticsLoading}
            <p class="hint">Reading system details…</p>
          {/if}
        </section>

        <section>
          <h2>Recent logs</h2>
          <p class="hint">
            App and connector logs from this run. Diagnostics keeps only the last hour and redacts private values as
            it records them.
          </p>
          <div class="diag-actions">
            <div class="diag-window-toggle" role="group" aria-label="Log window">
              <button
                type="button"
                class:active={diagnosticsWindowMinutes === 30}
                onclick={() => void setDiagnosticsWindow(30)}
                disabled={diagnosticsLogsLoading}
              >
                Last 30 min
              </button>
              <button
                type="button"
                class:active={diagnosticsWindowMinutes === 60}
                onclick={() => void setDiagnosticsWindow(60)}
                disabled={diagnosticsLogsLoading}
              >
                Last 1 hour
              </button>
            </div>
            {#if diagnosticsPreview}
              <span class="hint">
                {diagnosticsPreview.total} log line{diagnosticsPreview.total === 1 ? '' : 's'} in the last
                {diagnosticsPreview.window_minutes === 30 ? '30 minutes' : 'hour'}{#if diagnosticsPreview.total > diagnosticsPreview.entries.length},
                  newest {diagnosticsPreview.entries.length} loaded{/if}.
              </span>
            {/if}
            {#if diagnosticsLogsLoading}
              <span class="hint">Reading logs…</span>
            {/if}
          </div>
          {#if diagnosticsPreview && diagnosticsPreview.entries.length > 0}
            <p class="hint">
              Showing up to 300 lines in this preview; copied reports include every line in the selected window.
            </p>
            <pre class="diag-logs">{diagnosticsLogPreview}</pre>
          {:else if diagnosticsPreview && !diagnosticsLogsLoading}
            <p class="hint">No log lines in this window yet.</p>
          {:else if !diagnosticsPreview && !diagnosticsLogsLoading}
            <p class="hint">Open Diagnostics to load recent logs.</p>
          {/if}
        </section>
      {:else if activeTab === 'about'}
        <section>
          <h2>About Fedchat</h2>
          <p class="about-lead">
            Fedchat is a local-first unified messaging desktop app. One inbox for Messenger, WhatsApp, Telegram, Zalo,
            Instagram and WorkAI, on your machine and not in the cloud.
          </p>
          <p class="hint about-license">{SHUTTLE_LICENSE.summary}</p>
          <p class="hint">
            Fedchat is a modified version of
            <button type="button" class="linkish" onclick={() => openLink('https://github.com/smsheese/shuttle')}>Shuttle</button>, created by
            <button type="button" class="linkish" onclick={() => openLink('https://shee.se')}>Sheese Sheikh</button>.
            <button type="button" class="linkish" onclick={() => openLink(SHUTTLE_LICENSE.sourceUrl)}>Fedchat source code</button>
          </p>

          <div class="about-card version-card">
            <span class="about-card-label">Fedchat</span>
            <span class="about-card-value">v{appFacts?.version ?? '…'}</span>
            <button type="button" class="tiny" onclick={() => void checkUpdates(true)} disabled={updateBusy}>
              {updateBusy && !updateProgress ? 'Checking…' : 'Check for updates'}
            </button>
          </div>

          {#if update?.available}
            <p class="update-available">Update available: v{update.latest}</p>
            <div class="feedback-actions">
              {#if updateDownloadPath}
                <button type="button" class="apply-theme-btn" onclick={() => void startUpdateInstaller()}>
                  Run installer
                </button>
              {:else if !update.asset}
                <button type="button" class="apply-theme-btn" onclick={() => openLink(update?.notes_url)}>
                  Open the download page
                </button>
              {:else}
                <button
                  type="button"
                  class="apply-theme-btn"
                  onclick={() => void startUpdateDownload()}
                  disabled={updateBusy}
                >
                  Download update
                </button>
              {/if}
              {#if update.notes_url && update.asset}
                <button type="button" class="linkish" onclick={() => openLink(update?.notes_url)}>Release notes</button>
              {/if}
            </div>
            {#if updateProgress}
              <p class="hint">
                Downloading {formatBytes(updateProgress.bytes_done)} of {formatBytes(updateProgress.bytes_total)}
              </p>
            {/if}
            {#if updateDownloadPath}
              <p class="hint">Saved to <code>{updateDownloadPath}</code>. Run it when you are ready.</p>
            {/if}
          {:else if update}
            <p class="hint">You have the newest version.</p>
          {/if}
          {#if updateError}
            <p class="update-error">{updateError}</p>
          {/if}

          {#if installationId}
            <p class="hint">
              Legacy diagnostics ID <code>{installationId}</code>. Use it to request deletion of diagnostics sent by older versions.
              <button type="button" class="linkish" onclick={() => openLink('https://github.com/smsheese/shuttle/blob/main/PRIVACY.md')}>Privacy policy</button>
            </p>
          {/if}
        </section>

        <section>
          <h2>Feedback</h2>
          <p class="hint">
            Found a bug or have an idea? Tell us on GitHub. The page opens in your browser, everyone can read what you
            write there, and nothing about your chats goes with it.
          </p>
          <div class="feedback-actions">
            <button type="button" class="apply-theme-btn" onclick={() => void openLink(FEEDBACK_FORM_URL)}>
              Open GitHub
            </button>
            <button type="button" class="tiny" onclick={() => void copyDiagnostics()}>
              {aboutDiagnosticsCopied ? 'Copied' : 'Copy system details'}
            </button>
            <button type="button" class="linkish" onclick={() => (activeTab = 'diagnostics')}>
              Open Diagnostics
            </button>
          </div>
          <p class="hint">
            Copies the system report from <strong>Settings → Diagnostics</strong>: app version, OS, hardware, storage,
            account counts and installed components, without private data. Paste it into the report so we know what to
            reproduce.
          </p>
        </section>

        <section>
          <h2>Components</h2>
          <p class="hint">
            A network's components install only when you add or use an account on it. Nothing installs on its own.
          </p>
          {#if overview}
            <p class="hint">
              {overview.platform} · manifest v{overview.manifest_version ?? overview.expected_version}
              {#if !overview.manifest_available}(unreachable, so sizes show as unknown){/if}
            </p>
            <div class="grid4">
              {#each overview.connectors as connector (connector.connector_id)}
                {@const ready = connector.components.filter((c) => c.installed).length}
                <div class="info-card">
                  <div class="info-card-head">
                    <NetworkIcon connectorId={connector.connector_id} size={16} />
                    <span class="info-card-title">{connector.connector_label}</span>
                    <span class="info-card-badge" class:ok={ready === connector.components.length}>
                      {ready}/{connector.components.length}
                    </span>
                  </div>
                  <ul class="component-list">
                    {#each connector.components as component (component.id)}
                      <li class="component-row" class:missing={!component.installed}>
                        <span class="component-line">
                          <span class="status-dot" class:on={component.installed} class:optional={!component.installed && component.optional}></span>
                          <span class="component-name">{component.label}{component.optional ? ' (optional)' : ''}</span>
                        </span>
                        <span class="reveal">
                          <span class="reveal-inner">
                            {component.installed ? (component.version ?? (component.source === 'system' ? 'System Python' : 'Installed')) : 'Not installed'}
                            · {component.size ? formatBytes(component.size) : 'size unknown'}
                          </span>
                        </span>
                      </li>
                    {/each}
                  </ul>
                </div>
              {/each}
            </div>
          {:else}
            <p class="hint">Reading components…</p>
          {/if}
        </section>

        <section>
          <h2>Attributions</h2>
          <div class="grid4">
            <div class="info-card">
              <div class="info-card-head">
                <span class="info-card-title">{SHUTTLE_LICENSE.name}</span>
                <span class="info-card-badge">{SHUTTLE_LICENSE.license}</span>
              </div>
              <span class="reveal">
                <span class="reveal-inner">
                  <button type="button" class="linkish" onclick={() => openLink(SHUTTLE_LICENSE.url)}>License</button>
                  ·
                  <button type="button" class="linkish" onclick={() => openLink(SHUTTLE_LICENSE.sourceUrl)}>Source</button>
                </span>
              </span>
            </div>
          </div>

          {#each ATTRIBUTION_SECTIONS as section (section.title)}
            <h3 class="section-sub">{section.title}</h3>
            <div class="grid4">
              {#each section.entries as entry (entry.name)}
                <div class="info-card">
                  <div class="info-card-head">
                    {#if entry.url}
                      <button type="button" class="linkish info-card-title" onclick={() => openLink(entry.url)}>{entry.name}</button>
                    {:else}
                      <span class="info-card-title">{entry.name}</span>
                    {/if}
                    <span class="info-card-badge">{entry.license}</span>
                  </div>
                  <span class="reveal">
                    <span class="reveal-inner">{entry.role}{entry.notes ? ` — ${entry.notes}` : ''}</span>
                  </span>
                </div>
              {/each}
            </div>
          {/each}

          <p class="hint trademark">{TRADEMARK_NOTICE}</p>
          <p class="hint">Full license texts ship with release builds under <code>licenses/</code> in the app bundle.</p>
        </section>
      {/if}
    </div>
  </div>
</div>

<style>
  .image-senders {
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .image-senders li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 2px 0;
    overflow-wrap: anywhere;
  }

  .settings {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--bg-panel);
    min-width: 0;
    flex: 1;
  }
  .settings-header {
    padding: 20px 16px 14px;
    border-bottom: 1px solid var(--border-subtle);
    flex-shrink: 0;
  }
  h1 {
    font-size: 22px;
    font-weight: 700;
    letter-spacing: -0.03em;
  }
  .settings-layout {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .settings-nav {
    width: 224px;
    flex-shrink: 0;
    border-right: 1px solid var(--border-subtle);
    padding: 12px 10px 20px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    overflow-y: auto;
  }
  .nav-group {
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .search {
    position: relative;
    flex-shrink: 0;
    color: var(--text-secondary);
  }
  .search > :global(svg) {
    position: absolute;
    top: 50%;
    left: 10px;
    transform: translateY(-50%);
    pointer-events: none;
  }
  .settings-nav .search input[type='search']:not([type='checkbox']):not([type='color']):not([type='range']) {
    width: 100%;
    padding: 7px 10px 7px 32px;
    font-size: 13px;
  }
  .search input::placeholder {
    color: var(--text-secondary);
  }
  .nav-tab {
    display: flex;
    align-items: center;
    gap: 10px;
    border: none;
    background: transparent;
    color: var(--text-secondary);
    text-align: left;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    cursor: pointer;
    font: inherit;
    font-size: 13px;
  }
  .nav-tab:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  .nav-tab.active {
    background: color-mix(in srgb, var(--accent) 16%, transparent);
    color: var(--text);
    font-weight: 600;
  }
  .nav-tab:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .match small {
    display: block;
    font-size: 11.5px;
    opacity: 0.8;
  }
  .no-match {
    padding: 8px 10px;
    font-size: 13px;
    color: var(--text-secondary);
    overflow-wrap: anywhere;
  }
  .settings-body {
    container: settings-body / inline-size;
    flex: 1;
    overflow-y: auto;
    padding: 22px 28px 32px;
    min-width: 0;
  }
  .settings-body > section {
    max-width: 640px;
  }
  .settings-body.wide > section {
    max-width: 1100px;
  }
  .settings-body :global(.found) {
    border-radius: var(--radius-sm);
    background: color-mix(in srgb, var(--accent) 16%, transparent);
    box-shadow: 0 0 0 6px color-mix(in srgb, var(--accent) 16%, transparent);
  }
  section + section {
    margin-top: 28px;
  }
  h2 {
    font-size: 18px;
    font-weight: 600;
    letter-spacing: -0.015em;
    margin-bottom: 14px;
  }
  details {
    margin-top: 18px;
  }
  summary {
    width: fit-content;
    margin-bottom: 12px;
    font-size: 14px;
    font-weight: 600;
    cursor: pointer;
  }
  label, input, button {
    font: inherit;
    color: inherit;
  }
  select {
    font: inherit;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 13px;
    margin-bottom: 10px;
  }
  .check {
    flex-direction: row;
    align-items: center;
    justify-content: space-between;
    gap: 20px;
    min-height: 34px;
    cursor: pointer;
  }
  /* The switch sits at the right edge, after its label. */
  .check input {
    order: 1;
  }
  .auto-dl-row .check {
    justify-content: flex-start;
    gap: 10px;
  }
  .theme-actions {
    margin: 4px 0 8px;
  }
  .apply-theme-btn {
    border: 1px solid var(--border);
    background: color-mix(in srgb, var(--accent) 16%, transparent);
    color: var(--text);
    border-radius: var(--radius-sm);
    padding: 8px 14px;
    cursor: pointer;
    font-size: 13px;
  }
  .apply-theme-btn:disabled {
    opacity: 0.6;
    cursor: wait;
  }
  .theme-status {
    color: #ef4444;
  }
  .channel {
    flex-direction: row;
    align-items: center;
    gap: 8px;
  }
  select, input:not([type='checkbox']):not([type='color']):not([type='range']) {
    padding: 8px;
  }
  input[type='range'] {
    width: 100%;
    padding: 8px 0;
    accent-color: var(--accent);
  }
  select {
    width: 100%;
  }
  input[type='color'] {
    width: 36px;
    height: 28px;
    border: none;
    background: transparent;
    margin-left: auto;
    cursor: pointer;
  }
  .row {
    display: flex;
    gap: 8px;
  }
  .stack {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .settings .row > * {
    flex: 1;
  }
  .settings .row > button {
    flex: none;
    padding-inline: 14px;
  }
  .hint, .about-lead {
    font-size: 13px;
    color: var(--text-secondary);
    margin-bottom: 10px;
    line-height: 1.5;
  }
  .about-lead {
    color: var(--text-secondary);
    margin-bottom: 10px;
  }
  ul {
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .rule-item {
    display: flex;
    justify-content: space-between;
    gap: 12px;
    align-items: flex-start;
    padding: 12px;
    background: var(--bg-input);
    border-radius: var(--radius-md);
  }
  .rule-copy {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .tiny, .stack > button {
    border: 1px solid var(--border);
    background: transparent;
    border-radius: var(--radius-sm);
    padding: 6px 10px;
    cursor: pointer;
    font-size: 12px;
  }
  .danger {
    color: #ef4444;
  }
  .about-card {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
    padding: 10px 12px;
    margin-bottom: 12px;
    background: var(--bg-input);
    border-radius: var(--radius-md);
  }
  .about-card-label {
    font-size: 11px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--text-muted);
  }
  .about-card-value {
    font-size: 15px;
    font-weight: 600;
    margin-right: auto;
  }
  .update-available {
    font-size: 13px;
    font-weight: 600;
    color: var(--accent);
    margin-bottom: 6px;
  }
  .update-error {
    font-size: 13px;
    color: #ef4444;
    line-height: 1.5;
  }
  /* Up to four cards per row; extra detail opens on hover or keyboard focus. */
  .grid4 {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(max(200px, calc((100% - 30px) / 4)), 1fr));
    gap: 10px;
    align-items: start;
    margin-bottom: 14px;
  }
  .info-card {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 12px;
    background: var(--bg-input);
    border: 1px solid transparent;
    border-radius: var(--radius-md);
    transition: border-color 0.15s, box-shadow 0.15s;
    outline: none;
  }
  .info-card:hover,
  .info-card:focus-within {
    border-color: var(--border);
    box-shadow: 0 2px 10px rgba(0, 0, 0, 0.12);
  }
  .info-card-head {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .info-card-title {
    flex: 1;
    min-width: 0;
    font-size: 13px;
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .info-card-badge {
    font-size: 10.5px;
    padding: 1px 7px;
    border-radius: 999px;
    background: var(--bg-active, rgba(128, 128, 128, 0.18));
    color: var(--text-muted);
    white-space: nowrap;
  }
  .info-card-badge.ok {
    color: var(--accent);
  }
  .component-list {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 0;
    margin: 0;
    list-style: none;
  }
  .component-line {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 12px;
  }
  .component-name {
    min-width: 0;
  }
  .status-dot {
    flex: none;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: #f59e0b; /* not installed */
  }
  .status-dot.on {
    background: #22c55e; /* installed */
  }
  .status-dot.optional {
    background: #9ca3af; /* optional, not installed */
  }
  .reveal {
    display: grid;
    grid-template-rows: 0fr;
    transition: grid-template-rows 0.18s ease;
    font-size: 11px;
    color: var(--text-muted);
    line-height: 1.4;
  }
  .reveal-inner {
    overflow: hidden;
    min-height: 0;
    padding-left: 14px;
  }
  .info-card:hover .reveal,
  .info-card:focus-within .reveal {
    grid-template-rows: 1fr;
  }
  @media (hover: none) {
    .reveal {
      grid-template-rows: 1fr;
    }
  }
  .section-sub {
    font-size: 12px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--text-muted);
    margin: 14px 0 8px;
  }
  .about-license {
    margin-top: -4px;
  }
  .feedback-actions {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 12px;
    margin-top: 12px;
  }
  .diag-actions {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    margin: 10px 0;
  }
  .diag-privacy {
    max-width: 860px;
  }
  .diag-status {
    color: var(--accent);
  }
  .diag-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(250px, 1fr));
    gap: 10px;
    align-items: start;
    margin-top: 12px;
  }
  .diag-card {
    min-width: 0;
    padding: 12px;
    background: var(--bg-input);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
  }
  .diag-card h3 {
    margin: 0 0 8px;
    font-size: 13px;
    font-weight: 600;
    color: var(--text);
  }
  .diag-card dl {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: 4px 12px;
    margin: 0;
    font-size: 12px;
  }
  .diag-card dt {
    color: var(--text-muted);
  }
  .diag-card dd {
    margin: 0;
    text-align: right;
    overflow-wrap: anywhere;
    font-variant-numeric: tabular-nums;
  }
  .diag-note {
    margin: 8px 0 0;
    font-size: 11.5px;
    line-height: 1.45;
    color: var(--text-muted);
  }
  .diag-meter {
    height: 6px;
    margin-top: 8px;
    overflow: hidden;
    border-radius: 999px;
    background: var(--bg-active, rgba(128, 128, 128, 0.18));
  }
  .diag-meter > span {
    display: block;
    height: 100%;
    border-radius: inherit;
    background: var(--accent);
  }
  .diag-disk {
    padding: 8px 0;
    border-top: 1px solid var(--border-subtle);
  }
  .diag-disk:first-of-type {
    border-top: none;
    padding-top: 2px;
  }
  .diag-disk-head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 8px;
    font-size: 12px;
  }
  .diag-disk-name {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .diag-disk-meta {
    font-size: 11px;
    line-height: 1.4;
    color: var(--text-muted);
  }
  .diag-networks {
    display: flex;
    flex-direction: column;
    gap: 2px;
    margin-top: 4px;
  }
  .diag-network {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 1px 8px;
    align-items: center;
    padding: 6px 0;
    border-top: 1px solid var(--border-subtle);
    font-size: 12px;
  }
  .diag-network:first-child {
    border-top: none;
  }
  .diag-network-name {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    font-weight: 600;
  }
  .diag-network-count {
    grid-column: 1 / -1;
    font-size: 11px;
    color: var(--text-muted);
  }
  .diag-component-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: 12px;
  }
  .diag-component-list li {
    display: flex;
    justify-content: space-between;
    gap: 10px;
    min-width: 0;
  }
  .diag-component-list li > span:first-child {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .diag-component-list .diag-disk-meta {
    flex-shrink: 0;
    text-align: right;
  }
  .diag-window-toggle {
    display: inline-flex;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }
  .diag-window-toggle button {
    border: none;
    background: transparent;
    padding: 6px 10px;
    font-size: 12px;
    color: inherit;
    cursor: pointer;
  }
  .diag-window-toggle button + button {
    border-left: 1px solid var(--border);
  }
  .diag-window-toggle button.active {
    background: var(--bg-active);
    font-weight: 600;
  }
  .diag-window-toggle button:disabled {
    opacity: 0.6;
    cursor: wait;
  }
  .diag-logs {
    max-height: 360px;
    margin: 10px 0 0;
    padding: 10px 12px;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    background: var(--bg-input);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    font-size: 11.5px;
    line-height: 1.5;
  }

  .privacy-subhead {
    font-size: 14px;
    font-weight: 600;
    margin: 24px 0 8px;
    color: inherit;
    text-transform: none;
    letter-spacing: normal;
  }
  .linkish {
    border: none;
    background: none;
    padding: 0;
    color: var(--accent);
    cursor: pointer;
    font: inherit;
    text-align: left;
  }
  .linkish:hover {
    text-decoration: underline;
  }
  .auto-dl-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 16px;
  }
  .auto-dl-name {
    min-width: 140px;
    font-weight: 600;
  }
  .path-row {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .path-row input {
    flex: 1;
    min-width: 0;
  }
  .restart-btn {
    margin-top: 8px;
  }
  .trademark {
    margin-top: 4px;
  }
  code {
    font-size: 0.92em;
  }
  .shortcut-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 13px;
  }
  .shortcut-table th,
  .shortcut-table td {
    text-align: left;
    padding: 8px 10px;
    border-bottom: 1px solid var(--border-subtle);
    vertical-align: top;
  }
  .shortcut-table th {
    font-size: 11px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--text-muted);
  }
  .shortcut-table kbd {
    display: inline-block;
    padding: 2px 6px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    font-family: inherit;
    font-size: 12px;
    line-height: 1.3;
  }

  .tab-picker {
    display: none;
  }

  /* Narrow windows keep two card columns: a slimmer nav and tighter body padding buy the room. */
  @media (max-width: 900px) {
    .settings-nav {
      width: 184px;
    }
    .settings-body {
      padding: 16px 18px 24px;
    }
  }

  @media (max-width: 639px) {
    .settings-layout {
      flex-direction: column;
    }
    .settings-nav {
      width: 100%;
      border-right: none;
      border-bottom: 1px solid var(--border-subtle);
      gap: 8px;
      padding: 12px 16px;
    }
    /* The panel has no room for fifteen tabs in a row. */
    .nav-group:not(.results) {
      display: none;
    }
    .tab-picker {
      display: block;
      width: 100%;
    }
  }
  .key-saved { display: flex; align-items: center; gap: 0.5rem; font-size: 0.85em; opacity: 0.8; margin-top: 0.25rem; }
  @media (max-width: 639px) {
    .settings { background: radial-gradient(130% 300px at 20% -70px, #34447a 0%, transparent 100%), linear-gradient(var(--deep-top), var(--deep-bottom)); }
    .settings-header, .settings-nav { border-bottom: 0; background: none; }
    .settings-header { padding: 48px 18px 2px; }
    .settings-nav { padding-top: 8px; }
    .settings-body { background: none; }
  }
</style>

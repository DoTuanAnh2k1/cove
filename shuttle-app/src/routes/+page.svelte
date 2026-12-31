<script lang="ts">
  import { jidUser } from '$lib/mentions';
  import { formatPhone, senderLabel } from '$lib/senderIdentity';
  import { contactTitle } from '$lib/contactPicker';
  import { messageSnippet } from '$lib/messageSnippet';
  import { MessageCache } from '$lib/messageCache';
  import {
    appendNewer,
    emptyWindow,
    mergeNewest,
    openWindow,
    prependOlder,
    reReadSpan,
    type MessageWindow,
    keepUnchanged,
  } from '$lib/messageWindow';
  import { mergeHits } from '$lib/inboxSearch';
  import { setWindowTitleUnread } from '$lib/windowTitle';
  import { page } from '$app/state';
  import { onMount, tick, untrack } from 'svelte';
  import {
    addNote,
    addTodo,
    applyMailAction,
    applyMessageOp,
    connectAccount,
    createAccount,
    createPriorityGroup,
    createWorkspace,
    createForwardRule,
    deleteAccount,
    discardEmailCompose,
    getEmailAccountSettings,
    loadComposeDrafts,
    saveComposeDrafts,
    setAsideComposeDrafts,
    findSentMessage,
    discardPendingAccount,
    deleteForwardRule,
    deletePriorityGroup,
    deleteScheduledMessage,
    deleteWorkspace,
    downloadStatusMedia,
    exportBackup,
    fetchConversationAvatar,
    fetchContactProfile,
    getAppConfig, hidePanel,
    getMessagePage,
    MESSAGE_PAGE_ROWS,
    listAccounts,
    reorderAccounts,
    listConnectors,
    countConversations,
    checkForUpdate,
    currentCall,
    listConversations,
    listForwardRules,
    listPriorityGroups,
    listScheduledMessages,
    listWorkspaces,
    markRead,
    markUnread,
    onShuttleEvent,
    openExternal,
    pinMessage,
    readMessageMedia,
    restoreBackup,
    saveAppConfig,
    setApiKey,
    scheduleMessage,
    translateText,
    searchInbox,
    stopInboxSearch,
    senderContact,
    sendMessage,
    sendEmailMessage,
    sendAttachment,
    retryMessage,
    starMessage,
    startCall,
    acceptCall,
    startConversation,
    openWhatsAppCall,
    submitAuth,
    syncConversation,
    totalUnread,
    unreadByAccount,
    updateAccount,
    updateTrayUnread,
    wakeAccount,
    setActiveAccount,
    setChatBackground,
    updateConversation,
    updateForwardRule,
    conversationAvatar,
  } from '$lib/api';
  import AccountSetup from '$lib/components/AccountSetup.svelte';
  import CallPanel from '$lib/components/CallPanel.svelte';
  import IncomingCallCard from '$lib/components/IncomingCallCard.svelte';
  import ChatPanel from '$lib/components/ChatPanel.svelte';
  import { primeCallAudio } from '$lib/callMedia';
  import {
    NO_CALL,
    applyCallEvent,
    callRequested,
    dismissCall,
    takeIncoming,
    type CallSession,
  } from '$lib/callSession';
  import { callToneKind, setCallTone } from '$lib/callTones';
  import ContactDetails from '$lib/components/ContactDetails.svelte';
  import SenderProfile from '$lib/components/SenderProfile.svelte';
  import ContextMenu from '$lib/components/ContextMenu.svelte';
  import DeleteMessagesDialog from '$lib/components/DeleteMessagesDialog.svelte';
  import NicknameDialog from '$lib/components/NicknameDialog.svelte';
  import ChatBackgroundDialog from '$lib/components/ChatBackgroundDialog.svelte';
  import { chatLook, ownLook } from '$lib/chatBackground';
  import { hold } from '$lib/hold';
  import EditMessageDialog from '$lib/components/EditMessageDialog.svelte';
  import EmojiPickerPop from '$lib/components/EmojiPickerPop.svelte';
  import ForwardModal from '$lib/components/ForwardModal.svelte';
  import {
    QUICK_REACTIONS,
    isRevoked,
    offeredActions,
    toggledReaction,
    withMyReaction,
    type SelectionAction,
    type TranslationView,
  } from '$lib/messageActions';
  import { SvelteSet } from 'svelte/reactivity';
  import { toast } from '$lib/toast.svelte';
  import { phoneDigitsFromRemoteId } from '$lib/whatsappLinks';
  import ConversationList from '$lib/components/ConversationList.svelte';
  import RemindModal from '$lib/components/RemindModal.svelte';
  import QuickSwitch from '$lib/components/QuickSwitch.svelte';
  import SettingsPanel from '$lib/components/SettingsPanel.svelte';
  import Sidebar from '$lib/components/Sidebar.svelte';
  import StatusViewer from '$lib/components/StatusViewer.svelte';
  import ThreadView from '$lib/components/ThreadView.svelte';
  import { isTauri } from '$lib/mock';
  import UpdateNotice from '$lib/components/UpdateNotice.svelte';
  import UpdatesHome from '$lib/components/UpdatesHome.svelte';
  import SignOutEverywhere from '$lib/components/SignOutEverywhere.svelte';
  import { RELOGIN_EVENT } from '$lib/relogin';
  import { isModKey, isTypingTarget } from '$lib/shortcuts';
  import { dropRepeatedCommit } from '$lib/composition';
  import { normalizeRichText } from '$lib/richText';
  import {
    forwardEmailDraft,
    isOnlyGenerated,
    messageSnapshot,
    quoteCore,
    replyEmailDraft,
    withSignature,
  } from '$lib/email';
  import { emailDraftPreview, plainTextToEmailHtml, sanitizeComposeHtml } from '$lib/emailHtml';
  import {
    createDraftStore,
    hasRecipients,
    mergeDrafts,
    RESTORED,
    sentForm,
    settleDraft,
    type ComposeDraft,
    type EmailCompose,
    type RecipientFields,
  } from '$lib/composeDrafts';
  import type { PendingAttachment } from '$lib/attachments';
  import { createOutbox, type Outgoing } from '$lib/outbox';
  import { imagesAllowed, mailPrefs } from '$lib/mailPrefs.svelte';
  import { pendingFiles, pendingFor, setPending } from '$lib/pendingFiles.svelte';
  import { providerSaver } from '$lib/providerSaver';
  import { captionText, isDownloadableMedia, resolveThumbUrl } from '$lib/messageMedia';
  import { inlineSrc, orderedPosts } from '$lib/statusPreview';
  import { viewerIsWide } from '$lib/viewerWidth';
  import { copyMessageMediaToClipboard, effectiveAutoDownload, mediaNameOwner, saveMessageMediaFile } from '$lib/mediaSave';
  import { applyAppConfig } from '$lib/theme';
  import { initTelemetry, markAppReady } from '$lib/telemetry';
  import { selectionContext, urlsIn } from '$lib/structuredText';
  import { compareConversations, convTime } from '$lib/conversationOrder';
  import { clearLegacyDrafts, legacyDrafts, loadUiState, saveUiPlace } from '$lib/uiState';
  import {
    CONNECTOR_COLORS,
    type Account,
    type AppConfig,
    type AutoDownloadGroup,
    type AttachmentPayload,
    type EmailSendPayload,
    type CallState,
    type ConnectorInfo,
    type Conversation,
    type ContactProfile,
    type SenderContact,
    type UpdateCheck,
    type ForwardRule,
    type ForwardRuleDraft,
    type EmailAccountSettings,
    type MenuItem,
    type MailAction,
    type MailFolder,
    type Message,
    type MessageOp,
    type TranslateError,
    type PriorityGroup,
    type ReactionGroup,
    type ScheduledMessage,
    type SearchMessageHit,
    type SearchNameHit,
    type SearchEvent,
    type SessionAlert,
    type StatusItem,
    type Workspace,
  } from '$lib/types';

  let accounts = $state<Account[]>([]);
  let connectors = $state<ConnectorInfo[]>([]);
  const LIST_PAGE_SIZE = 30;
  const INBOX_RELOAD_DEBOUNCE_MS = 400;
  let conversations = $state.raw<Conversation[]>([]);
  let listOffset = $state(0);
  let listTotal = $state(0);
  let listHasMore = $state(false);
  let listLoadingMore = $state(false);
  let statusFeed = $state<StatusItem[]>([]);
  let statusViewerOpen = $state(false);
  let statusViewerStartId = $state('');
  let statusViewerAccountId = $state<string | undefined>();
  const statusMediaCache = new Map<string, string>();
  // Media URLs already resolved by the status viewer; the Updates cards reuse them as thumbnails
  // (nothing is downloaded just to draw a card).
  let statusThumbs = $state<Record<string, string>>({});
  const statusMediaWaiters = new Map<string, Array<(url: string | null) => void>>();
  let messages = $state.raw<Message[]>([]);
  /**
   * The open chat holds one contiguous run of its messages, not the whole history: 50 rows on
   * open, another page each time the reader scrolls to either end, and a page around the message
   * a search hit or a quote jumps to. `hasOlder` and `hasNewer` say which ends have more.
   */
  let hasOlder = $state(false);
  let hasNewer = $state(false);
  /** True while a page of older history or of the live end is in flight. */
  let loadingOlder = $state(false);
  let loadingNewer = $state(false);
  /** True while the open chat has nothing to show yet and its first read is in flight. */
  let messagesLoading = $state(false);
  let openingRequest = 0;
  /** Chats whose network holds messages older than the ones stored here. */
  const remoteOlder = new SvelteSet<string>();
  /** The chat whose next older page was asked from its network by scrolling up. */
  let awaitingOlder: { chat: string; timer: number } | null = null;
  /** Per account, whether the backup of its encrypted chats is open. */
  let histories = $state<Record<string, { state: string; error?: string }>>({});
  const encryptedChats = new SvelteSet<string>();
  const historyLock = $derived.by(() => {
    const conv = selectedConversation;
    if (!conv || !encryptedChats.has(`${conv.account_id}:${conv.remote_id}`)) return null;
    const history = histories[conv.account_id];
    return history?.state === 'locked' ? history : null;
  });
  let unreadStart = $state.raw<{ messageId: string } | null>(null);
  const MESSAGE_CACHE_CHATS = 30;
  const MESSAGE_CACHE_ROWS = 100;
  /** A chat nobody opened for this long gives its cached rows back. */
  const MESSAGE_CACHE_TTL_MS = 5 * 60_000;
  /**
   * Recent messages by conversation id, so opening a chat paints at once. Every open still
   * re-reads the database and replaces the cached rows, so a stale entry is only ever shown briefly.
   */
  const messageCache = new MessageCache(MESSAGE_CACHE_CHATS, MESSAGE_CACHE_ROWS, MESSAGE_CACHE_TTL_MS);
  $effect(() => {
    const timer = setInterval(() => messageCache.sweep(), 60_000);
    return () => clearInterval(timer);
  });
  const PREFILL_CHATS_PER_ACCOUNT = 5;
  const PREFILL_MESSAGES = 15;
  /** One prefill per session: later inbox reloads open chats from the database as usual. */
  let prefillStarted = false;

  async function prefillMessageCache() {
    for (const account of accounts) {
      if (account.disabled) continue;
      let chats: Conversation[];
      try {
        chats = await listConversations(account.id, undefined, undefined, false, 0, PREFILL_CHATS_PER_ACCOUNT);
      } catch {
        continue;
      }
      for (const chat of chats) {
        if (messageCache.has(chat.id)) continue;
        try {
          const rows = await getMessagePage(chat.id, { kind: 'newest' }, PREFILL_MESSAGES);
          if (!messageCache.has(chat.id)) messageCache.set(chat.id, rows.messages);
        } catch {
          /* the chat reads from the database when opened */
        }
      }
    }
  }
  let workspaces = $state<Workspace[]>([]);
  let priorityGroups = $state<PriorityGroup[]>([]);
  let forwardRules = $state<ForwardRule[]>([]);
  let scheduledMessages = $state<ScheduledMessage[]>([]);
  let appConfig = $state<AppConfig>({
    appearance: { color_scheme: 'dark', theme_id: 'shuttle', datetime_format: '24h_full', font_scale: 1, tweakcn_css: null },
    notifications: {
      enabled: true,
      quiet_hours_enabled: false,
      quiet_hours_start: '22:00',
      quiet_hours_end: '08:00',
    },
    privacy: {
      crash_reports: false,
      usage_diagnostics: false,
      email_remote_images: false,
    },
    sleep: {
      enabled: false,
      after_minutes: 5,
      check_minutes: 15,
    },
    channel_styles: {},
    media: { save_dir: null, ask_each_time: false, keep_days: 60 },
  });
  let selectedAccountId = $state<string | null>(null);
  /** Networks (connector ids) ticked in the filter row. Empty means every network. */
  let selectedNetworks = $state<string[]>([]);
  const networkAccountIds = $derived(
    selectedNetworks.length
      ? new Set(accounts.filter((a) => selectedNetworks.includes(a.connector_id)).map((a) => a.id))
      : null
  );
  const visibleStatuses = $derived(
    selectedAccountId
      ? statusFeed.filter((s) => s.account_id === selectedAccountId)
      : networkAccountIds
        ? statusFeed.filter((s) => !!s.account_id && networkAccountIds.has(s.account_id))
        : statusFeed
  );
  let selectedConversationId = $state<string | null>(null);
  let showArchived = $state(false);
  let selectedWorkspace = $state<string | null>(null);
  let selectedPriority = $state<string | null>(null);
  /** Telegram folder or email folder shown in the chat list (null = every chat / All mail). */
  let selectedFolderId = $state<string | null>(null);
  /** True once the person picked a folder (including All mail); false lets mail default to Inbox. */
  let folderExplicit = false;
  let searchQuery = $state('');
  // Channels (WhatsApp newsletters) live in the Updates home instead of the chat list.
  const channelConversations = $derived(
    searchQuery ? [] : conversations.filter((c) => c.conversation_type === 'channel' && !c.archived && !(c.remote_id || '').toLowerCase().startsWith('status@'))
  );
  const hasUpdates = $derived(visibleStatuses.length > 0 || channelConversations.length > 0);
  /** Search every account although the sidebar or the filters narrow the list. */
  let searchAll = $state(false);
  /** The accounts the list is narrowed to, which search follows; null means every account. */
  const listAccountIds = $derived(
    selectedAccountId
      ? [selectedAccountId]
      : selectedNetworks.length
        ? accounts.filter((a) => selectedNetworks.includes(a.connector_id)).map((a) => a.id)
        : null
  );
  const searchAccountIds = $derived<string[] | null>(null); // search always covers every app;
  let searchNameHits = $state<SearchNameHit[]>([]);
  let searchGeneration = 0;
  /** Settles once the running search has a result to open, or has found nothing here. */
  let searchFirstHit: Promise<void> | undefined;
  let searchStage = $state<'idle' | 'local' | 'mail'>('idle');
  let searchError = $state('');
  let searchMessageHits = $state<SearchMessageHit[]>([]);
  let callSession = $state.raw<CallSession>(NO_CALL);
  const activeCall = $derived(callSession.active);
  /** An incoming call waits here until it is answered or rejected. */
  const incomingCall = $derived(callSession.incoming);
  const CALL_SUMMARY_MS = 10_000;

  function dismissCallSummary(): void {
    callSession = dismissCall(callSession);
  }

  $effect(() => {
    if (callSession.endedAt === null) return;
    const timer = setTimeout(dismissCallSummary, CALL_SUMMARY_MS);
    return () => clearTimeout(timer);
  });

  /** Whether the active call's connector carries video (calls:video). */
  const activeCallCarriesVideo = $derived.by(() => {
    const current = activeCall;
    if (!current) return false;
    const caps = connectors.find((c) => c.id === connectorForAccount(current.account_id))?.capabilities ?? [];
    return caps.includes('calls:video');
  });
  /** Audible ring for a ringing incoming call or a calling outbound call. */
  $effect(() => {
    setCallTone(incomingCall ? callToneKind(incomingCall) : callToneKind(activeCall));
  });
  let draft = $state('');
  /** Subject draft for the email being written (separate from the message list's body drafts). */
  let draftSubject = $state('');
  /** The generated quote for the current reply, so typing and discarding can find it again. */
  let autoReplyQuote = $state('');
  /** A newly opened email compose conversation returns here when discarded. */
  let emailComposeReturnId: string | null = null;
  let emailComposeOpening = $state(false);
  /** Bumped a moment after a draft changes, so typing never recomputes the list's "Draft:" lines. */
  let draftsTick = $state(0);
  let draftsReady = $state(false);
  let draftNotice: string | null = null;
  const draftStore = createDraftStore({
    load: loadComposeDrafts,
    save: saveComposeDrafts,
    setAside: setAsideComposeDrafts,
    legacy: legacyDrafts,
    clearLegacy: clearLegacyDrafts,
    onRestored: claimRestored,
    onNotice: (message) => {
      if (message && message !== draftNotice) toast.error(message);
      draftNotice = message;
    },
  });
  const draftPreviews = new Map<string, { body: string; subject: string; email: boolean; line: string; shown: boolean }>();
  const listDrafts = $derived.by(() => {
    void draftsTick;
    const lines: Record<string, string> = {};
    for (const [id, entry] of draftStore.entries()) {
      const subject = entry.subject?.trim() ?? '';
      if (!entry.body.trim() && !subject) continue;
      let hit = draftPreviews.get(id);
      if (!hit || hit.body !== entry.body || hit.subject !== subject || hit.email !== !!entry.email) {
        const line = entry.email
          ? emailDraftPreview(entry.body) || subject
          : entry.body.replace(/\s+/g, ' ').trim();
        // A signature on its own is not something the person wrote.
        hit = { body: entry.body, subject, email: !!entry.email, line, shown: !!subject || !isOnlyGenerated(entry.body) };
        draftPreviews.set(id, hit);
      }
      if (hit.shown) lines[id] = hit.line;
    }
    return lines;
  });
  let draftsTickTimer: number | undefined;
  function refreshDraftLines() {
    window.clearTimeout(draftsTickTimer);
    draftsTickTimer = window.setTimeout(() => draftsTick++, 400);
  }
  /**
   * What the previous window had open. Restored once the first list load has rows to find it in,
   * which is what makes a window rebuilt from the tray come back looking like the one that left.
   */
  let restoreConversationId: string | null = null;
  /** Effects only write the saved view after the restore, never over it with the empty defaults. */
  let hydrated = $state(false);
  /** The message the next send answers; cleared on send and Esc, restored with an email draft. */
  let replyingTo = $state<Message | null>(null);
  let replyingToAll = $state(false);
  /** The rest of the open email draft: forward, recipients, sender and send errors. */
  let extra = $state.raw<Pick<EmailCompose, 'forward' | 'fields' | 'from' | 'under' | 'lost' | 'error' | 'uncertain' | 'sendId' | 'notSent' | 'sentAs'>>({});
  /** Files that went out with a send, so they can go once it turns out to have arrived. */
  const sentFiles = new Map<string, Set<string>>();
  /** Chats merged while one of them was sending: their drafts move once it is done. */
  const movedChats = new Map<string, string>();
  /** Bumped when a whole draft is swapped in under the same chat, to remount the composer. */
  let composeEpoch = $state(0);
  let outgoing = $state.raw<Record<string, Outgoing>>({});
  const outbox = createOutbox((items) => (outgoing = items));
  $effect(() => hold('unsent', Object.keys(outgoing).length > 0 || Object.keys(pendingFiles.byChat).length > 0));
  /** The last discarded draft, for as long as it can be brought back. */
  let discarded = $state.raw<{
    id: string;
    entry: ComposeDraft;
    files: PendingAttachment[];
    /** What the discard put in its place. */
    left: ComposeDraft | null;
    timer: number;
    finalize: () => void;
  } | null>(null);
  const UNDO_DISCARD_MS = 8000;
  let emailSettings = $state.raw<Record<string, EmailAccountSettings>>({});
  let unreadTotal = $state(0);
  let unreadCounts = $state<Record<string, number>>({});
  let editingAccount = $state<Account | null>(null);
  let namingChat = $state<Conversation | null>(null);
  let paintingChat = $state<Conversation | null>(null);
  let editAccountName = $state('');
  let editAccountColor = $state('#888888');
  let showSetup = $state(false);
  let connecting = $state(false);
  let setupError = $state<string | null>(null);
  /** Bumped when a setup starts or is dropped, so a slow one cannot act on the next. */
  let setupRun = 0;
  /** Name and colour changed while the login was running; saved once it succeeds. */
  let setupIdentity: { name: string; accent_color: string } | null = null;
  let sendError = $state<string | null>(null);
  let qrData = $state<string | null>(null);
  let authMethod = $state<string | null>(null);
  /** Text to draw as a QR code (Telegram login link); changes about every 30 s. */
  let qrLink = $state<string | null>(null);
  let authMessage = $state<string | null>(null);
  let pendingAccountId = $state<string | null>(null);
  /** Set while an existing account is being logged in again (not added). */
  let relogin = $state<{ accountId: string; connectorId: string; name: string; mailProvider?: string } | null>(null);
  let mobileView = $state<'list' | 'thread'>('list');
  let mobileTab = $state<'inbox' | 'settings'>('inbox');
  // Newer release found by the launch check or the 6-hourly check. The popover opens only for
  // the launch check; a later find while the app runs shows just the dot on the settings button.
  let availableUpdate = $state<UpdateCheck | null>(null);
  let updateNoticeOpen = $state(false);
  async function checkForNewRelease(atLaunch: boolean) {
    if (!isTauri()) return;
    try {
      const result = await checkForUpdate(false);
      availableUpdate = result.available ? result : null;
      if (atLaunch && result.available) updateNoticeOpen = true;
    } catch {
      // Offline or rate-limited: try again at the next interval.
    }
  }
  let panelOpen = $state(false);
  let contactView = $state(false);
  let senderView = $state<{
    groupId: string;
    accountId: string;
    senderId: string;
    phoneJid: string | null;
    label: string;
    anchor: HTMLElement | null;
    rect: { left: number; top: number; bottom: number };
  } | null>(null);
  let senderDetails = $state<SenderContact | null>(null);
  let refreshedSenderProfile = $state<ContactProfile | null>(null);
  let senderBusy = $state(false);
  let senderError = $state('');
  let senderRequest = 0;
  const senderChat = $derived(senderDetails?.conversation);
  const senderAddress = $derived(senderDetails?.contact);
  const senderProfile = $derived(
    refreshedSenderProfile ?? (senderChat?.metadata?.contact_profile ?? senderAddress?.metadata?.contact_profile ?? {}) as ContactProfile
  );
  const senderTitle = $derived(senderAddress ? contactTitle(senderAddress) : senderChat?.title || senderView?.label || '');
  const senderAvatar = $derived((senderChat && conversationAvatar(senderChat)) ?? senderAddress?.avatar_url ?? null);
  const senderPhone = $derived.by(() => {
    if (senderProfile.phone) return senderProfile.phone;
    if (accounts.find((account) => account.id === senderView?.accountId)?.connector_id !== 'whatsapp') return '';
    const aliases = senderChat?.metadata?.alt_remote_ids;
    const ids = [senderChat?.remote_id, senderAddress?.remote_id, senderView?.phoneJid, senderView?.senderId,
      ...(Array.isArray(aliases) ? aliases.filter((id): id is string => typeof id === 'string') : [])];
    const digits = ids.map(phoneDigitsFromRemoteId).find(Boolean);
    return digits ? formatPhone(digits) : '';
  });
  let narrowWidth = $state(false);
  let isPhone = $state(false);
  let menuOpen = $state(false);
  let menuX = $state(0);
  let menuY = $state(0);
  let menuItems = $state<MenuItem[]>([]);
  let menuAction = $state<(id: string) => void>(() => {});
  /** The account whose "sign out everywhere" popover is open, and what launched it. */
  let signOutAccount = $state<Account | null>(null);
  let signOutAnchor = $state<HTMLElement | null>(null);
  /** The last "sign out everywhere" answer, shown as a banner on its account. */
  let sessionAlerts = $state<SessionAlert[]>([]);
  /** Messages the forward dialog sends, in chat order; empty when it is closed. */
  let forwardSources = $state<Message[]>([]);
  /** Messages the delete dialog asks about. */
  let deleteTargets = $state<Message[]>([]);
  let editingMessage = $state<Message | null>(null);
  let reactPicker = $state<{ msg: Message; x: number; y: number } | null>(null);
  /** Translations shown under messages, by message id. */
  let translations = $state<Record<string, TranslationView>>({});
  let settingsFocus = $state<{ field: 'openrouter-key'; at: number } | null>(null);
  let remindOpen = $state(false);
  let remindNoteSeed = $state('');
  /** Message a new chat-panel note should quote (set by the message menu's "Add note"). */
  let noteDraftRef = $state<{ id: string; snippet: string } | null>(null);
  let threadView = $state<ReturnType<typeof ThreadView> | null>(null);
  let quickSwitchOpen = $state(false);
  let focusSearchNonce = $state(0);
  let listFocusId = $state<string | null>(null);

  const setupOnly = $derived(page.url.searchParams.get('setup') === '1');
  const settingsOpen = $derived(mobileTab === 'settings');
  /** Settings or the calendar takes the whole area beside the rail. */
  const chatsHidden = $derived(settingsOpen);
  const showWorkspaceFilter = $derived(workspaces.some((w) => !w.builtin));
  const showPriorityFilter = $derived(priorityGroups.length > 0);
  /**
   * A chat just started from New > Contact. It has no messages yet, so it sorts last and sits
   * outside the loaded page of the list; it still has to open.
   */
  let startedChat = $state<Conversation | null>(null);
  const selectedConversation = $derived(
    conversations.find((c) => c.id === selectedConversationId) ??
      (startedChat && startedChat.id === selectedConversationId ? startedChat : null)
  );
  const extrasTop = $derived(narrowWidth && panelOpen);

  /** Prefer stored account avatar; fall back to “(You)” / identity chat photo. */
  /** The selected account when it needs a new login (session ended or never finished). */
  const signedOutAccount = $derived.by(() => {
    const account = accounts.find((a) => a.id === selectedAccountId);
    if (!account || account.disabled) return null;
    return ['awaiting_auth', 'disconnected', 'error'].includes(account.status) ? account : null;
  });
  /** Folders of the selected Telegram account, for the row above its chat list. */
  const accountFolders = $derived.by(() => {
    const account = accounts.find((a) => a.id === selectedAccountId);
    const raw = account?.metadata?.folders;
    if (!Array.isArray(raw)) return [];
    return raw
      .filter((f): f is { id: string; title: string } => !!f && typeof f.id === 'string' && typeof f.title === 'string')
      .map((f) => ({ id: f.id, title: f.title }));
  });

  /** Mail folder/label catalogue of the selected email account. */
  const mailFolders = $derived.by<MailFolder[]>(() => {
    const account = accounts.find((a) => a.id === selectedAccountId);
    if (account?.connector_id !== 'email') return [];
    const raw = account.metadata?.mail_folders;
    if (!Array.isArray(raw)) return [];
    return raw
      .filter((f): f is Record<string, unknown> => !!f && typeof f === 'object')
      .filter((f) => typeof f.id === 'string' && typeof f.role === 'string')
      .map((f) => ({
        id: String(f.id),
        name: typeof f.name === 'string' ? f.name : String(f.id),
        role: String(f.role),
        parent_id: typeof f.parent_id === 'string' ? f.parent_id : null,
        selectable: f.selectable !== false,
        unread: typeof f.unread === 'number' ? f.unread : 0,
        total: typeof f.total === 'number' ? f.total : 0,
      }));
  });

  /** The folder id that represents an email account's Inbox, when known. */
  function mailInboxFolderId(account: Account | null | undefined): string | null {
    if (!account || account.connector_id !== 'email') return null;
    const folders = account.metadata?.mail_folders;
    if (Array.isArray(folders)) {
      for (const raw of folders) {
        if (!raw || typeof raw !== 'object') continue;
        const folder = raw as Record<string, unknown>;
        if (
          folder.role === 'inbox' &&
          typeof folder.id === 'string' &&
          folder.id.trim()
        ) {
          return folder.id;
        }
      }
    }
    const provider = account.metadata?.mail_provider;
    return provider === 'gmail' || provider === 'imap' ? 'INBOX' : null;
  }

  /** A selected email account opens on Inbox unless the person chose another folder. */
  function applyDefaultMailFolder() {
    if (folderExplicit) return;
    if (!selectedAccountId) {
      selectedFolderId = null;
      return;
    }
    const account = accounts.find((a) => a.id === selectedAccountId);
    if (account?.connector_id === 'email') {
      selectedFolderId = mailInboxFolderId(account);
    }
  }

  // A folder that was deleted (or belongs to another account) no longer filters the list.
  $effect(() => {
    if (!selectedFolderId) return;
    if (!accountFolders.some((f) => f.id === selectedFolderId) && !mailFolders.some((f) => f.id === selectedFolderId)) {
      selectedFolderId = null;
      void reloadConversationList();
    }
  });

  async function selectFolder(id: string | null) {
    folderExplicit = true;
    selectedFolderId = id;
    listFocusId = null;
    await reloadConversationList();
  }

  const accountsForRail = $derived(
    accounts.map((account) => {
      const existing = account.metadata?.avatar_data;
      if (typeof existing === 'string' && existing.length > 8) return account;
      const identity = (account.identity || '').replace(/@.*/, '');
      const selfConv = conversations.find((c) => {
        if (c.account_id !== account.id) return false;
        if (/\(you\)/i.test(c.title || '')) return true;
        if (!identity) return false;
        return (c.remote_id || '').includes(identity);
      });
      const photo = selfConv ? conversationAvatar(selfConv) : null;
      if (!photo) return account;
      return { ...account, metadata: { ...account.metadata, avatar_data: photo } };
    })
  );

  function channelColor(connectorId: string): string {
    return appConfig.channel_styles[connectorId]?.tag ?? CONNECTOR_COLORS[connectorId] ?? '#888';
  }

  function statusMediaKey(accountId: string, messageId: string): string {
    return `${accountId}::${messageId}`;
  }

  function resolveStatusMediaWaiters(key: string, url: string | null) {
    const waiters = statusMediaWaiters.get(key);
    if (!waiters?.length) return;
    statusMediaWaiters.delete(key);
    for (const resolve of waiters) resolve(url);
  }

  async function requestStatusMedia(accountId: string, messageId: string): Promise<string | null> {
    const key = statusMediaKey(accountId, messageId);
    const cached = statusMediaCache.get(key);
    if (cached) return cached;
    return new Promise((resolve) => {
      const list = statusMediaWaiters.get(key) ?? [];
      list.push(resolve);
      statusMediaWaiters.set(key, list);
      if (list.length > 1) return;
      downloadStatusMedia(accountId, messageId).catch(() => {
        resolveStatusMediaWaiters(key, null);
      });
      window.setTimeout(() => {
        if (statusMediaWaiters.has(key)) resolveStatusMediaWaiters(key, null);
      }, 25000);
    });
  }

  // WhatsApp's own tiny preview of a status post, when the connector knows it (fact, no download).
  let statusPreviews = $state<Record<string, string>>({});

  /**
   * Picture behind a status card: the first slide that has one, oldest first, so a card shows the
   * start of the status rather than its newest post.
   */
  function statusThumb(item: StatusItem): string | null {
    if (!item.account_id) return null;
    for (const post of orderedPosts(item)) {
      if (!post.id) continue;
      const key = statusMediaKey(item.account_id, post.id);
      const url = statusThumbs[key] ?? statusPreviews[key];
      if (url) return url;
    }
    return null;
  }

  /** A status preview the webview can draw: inline data, else a cached file through the core. */
  async function resolveStatusThumb(path: string | null | undefined): Promise<string | null> {
    return inlineSrc(path) ?? (await resolveThumbUrl(path));
  }

  async function loadStatusPreviews(accountId: string | undefined, items: StatusItem[]) {
    for (const item of items) {
      const acct = item.account_id ?? accountId;
      if (!acct) continue;
      if (item.avatar_path) {
        void resolveStatusThumb(item.avatar_path).then((url) => {
          if (!url) return;
          statusFeed = statusFeed.map((s) =>
            s.account_id === acct && s.sender_id === item.sender_id ? { ...s, avatar_url: url } : s
          );
        });
      }
      for (const post of item.posts ?? []) {
        if (!post.id) continue;
        const key = statusMediaKey(acct, post.id);
        if (statusPreviews[key]) continue;
        const path = post.thumbnail_path ?? post.link_preview?.thumbnail_path;
        const url = await resolveStatusThumb(path);
        if (url) statusPreviews = { ...statusPreviews, [key]: url };
      }
    }
  }

  function openStatusViewer(item: StatusItem) {
    statusViewerStartId = item.sender_id;
    statusViewerAccountId = item.account_id;
    statusViewerOpen = true;
  }

  function connectorForAccount(accountId: string | null | undefined): string {
    return accounts.find((a) => a.id === accountId)?.connector_id ?? '';
  }

  function openMenu(x: number, y: number, items: MenuItem[], action: (id: string) => void) {
    menuX = x;
    menuY = y;
    menuItems = items;
    menuAction = action;
    menuOpen = true;
  }

  function conversationVisible(conv: Conversation): boolean {
    if (searchQuery) return false;
    if (showArchived !== Boolean(conv.archived)) return false;
    if (selectedAccountId && conv.account_id !== selectedAccountId) return false;
    if (!selectedAccountId && networkAccountIds && !networkAccountIds.has(conv.account_id)) return false;
    if (selectedWorkspace && (conv.workspace_id ?? null) !== selectedWorkspace) return false;
    if (selectedPriority && (conv.priority_group ?? null) !== selectedPriority) return false;
    if (selectedFolderId) {
      const chatFolders = conv.metadata?.folder_ids;
      const mailFolders = conv.metadata?.mail_folders;
      const inTelegramFolder = Array.isArray(chatFolders) && chatFolders.includes(selectedFolderId);
      const inMailFolder = Array.isArray(mailFolders) && mailFolders.includes(selectedFolderId);
      const account = accounts.find((a) => a.id === conv.account_id);
      const localCompose =
        account?.connector_id === 'email' &&
        (conv.remote_id || '').startsWith('compose:') &&
        selectedFolderId === mailInboxFolderId(account);
      if (!inTelegramFolder && !inMailFolder && !localCompose) return false;
    } else if (!selectedAccountId && !showArchived) {
      // All Chats keeps email to Inbox only until a mail account is opened to pick another folder.
      const account = accounts.find((a) => a.id === conv.account_id);
      if (
        account?.connector_id === 'email' &&
        !(conv.remote_id || '').startsWith('compose:')
      ) {
        const inbox = mailInboxFolderId(account);
        if (inbox) {
          const mailFolders = conv.metadata?.mail_folders;
          if (!Array.isArray(mailFolders) || !mailFolders.includes(inbox)) return false;
        }
      }
    }
    return true;
  }

  function sortConversations(list: Conversation[]): Conversation[] {
    return [...list]
      .filter((c) => !(c.remote_id || '').toLowerCase().startsWith('status@'))
      .sort(compareConversations);
  }

  /**
   * A chat that sorts after everything loaded, while more pages exist, belongs to a later page.
   * Adding it would grow the list without end while a large account syncs older chats.
   */
  function belowLoadedPages(conv: Conversation): boolean {
    const last = conversations.at(-1);
    return listHasMore && !!last && compareConversations(conv, last) > 0;
  }

  function patchConversation(conv: Conversation) {
    const idx = conversations.findIndex((c) => c.id === conv.id);
    let next: Conversation[];
    if (idx >= 0) {
      next = conversations.map((c, i) => (i === idx ? conv : c));
    } else if (conversationVisible(conv) && !belowLoadedPages(conv)) {
      next = [conv, ...conversations];
    } else {
      return;
    }
    conversations = sortConversations(next);
    noteLocalListChange();
  }

  /** Replace the loaded message with the same id (or remote id), or append it when it is new. */
  function upsertMessage(msg: Message) {
    const idx = messages.findIndex(
      (m) => m.id === msg.id || (!!msg.remote_id && m.remote_id === msg.remote_id)
    );
    // A run that stops short of the live end has nothing to append to: the row is stored, and
    // scrolling down reads it with the page it belongs to.
    if (idx < 0 && hasNewer) return;
    // An edit or receipt for a row above the loaded page belongs up there, not under the newest.
    const newest = messages.at(-1);
    if (idx < 0 && newest && new Date(msg.timestamp).getTime() < new Date(newest.timestamp).getTime()) return;
    // An updated row from the core carries no reactions of its own: keep the ones shown.
    messages =
      idx >= 0
        ? messages.map((m, i) => (i === idx ? { ...msg, reactions: msg.reactions ?? m.reactions } : m))
        : [...messages, msg];
  }

  /** `message.reactions`: swap in the new reaction groups of the named messages (by remote id). */
  function applyReactionUpdates(payload: Record<string, unknown>) {
    if (payload.conversation_id !== selectedConversationId) return;
    const updates = payload.updates;
    if (!Array.isArray(updates)) return;
    const byRemote = new Map<string, ReactionGroup[]>();
    for (const u of updates as { remote_id?: string; reactions?: ReactionGroup[] }[]) {
      if (u && typeof u.remote_id === 'string') byRemote.set(u.remote_id, u.reactions ?? []);
    }
    if (byRemote.size === 0) return;
    messages = messages.map((m) =>
      m.remote_id && byRemote.has(m.remote_id) ? { ...m, reactions: byRemote.get(m.remote_id) } : m
    );
  }

  function applyPushedMessage(payload: Record<string, unknown>) {
    let conv = payload.conversation as Conversation | undefined;
    const msg = payload.message as Message | undefined;
    if (conv && msg?.timestamp) {
      const msgT = new Date(msg.timestamp).getTime();
      if (Number.isFinite(msgT) && msgT > convTime(conv)) {
        conv = {
          ...conv,
          last_message_at: msg.timestamp,
          last_message_preview: msg.body || conv.last_message_preview,
          last_message_from_me: msg.direction === 'outbound',
          last_message_sender_id: msg.direction === 'outbound' ? null : (msg.sender_id ?? null),
          last_message_sender_name: msg.direction === 'outbound' ? null : (msg.sender_name ?? null),
        };
      }
    }
    if (conv) patchConversation(conv);
    if (typeof payload.unread_total === 'number') unreadTotal = payload.unread_total;
    if (msg && selectedConversationId === msg.conversation_id) upsertMessage(msg);
    else if (msg) {
      const cached = messageCache.get(msg.conversation_id);
      if (cached && !cached.some((m) => m.id === msg.id)) messageCache.set(msg.conversation_id, [...cached, msg]);
    }
  }

  function listFilterArgs() {
    return {
      accountId: selectedAccountId ?? undefined,
      workspaceId: selectedWorkspace ?? undefined,
      priorityGroup: selectedPriority ?? undefined,
      folderId: selectedFolderId ?? undefined,
      connectorIds: selectedAccountId ? undefined : selectedNetworks.length ? [...selectedNetworks] : undefined,
      archivedOnly: showArchived,
    };
  }

  /** Identifies what the list shows (account, workspace, priority, archived). */
  function listScopeKey(): string {
    const f = listFilterArgs();
    return [f.accountId ?? '', f.workspaceId ?? '', f.priorityGroup ?? '', f.folderId ?? '', (f.connectorIds ?? []).join(','), f.archivedOnly ? 'archived' : 'inbox'].join('|');
  }

  // List loading. `listGeneration` moves on every request and every local change to the list;
  // a response only assigns if its generation is still the latest. At most one reset runs at a
  // time, and requests that arrive meanwhile share exactly one follow-up run.
  let listGeneration = 0;
  let listScope: string | null = null;
  let listRunning: Promise<void> | null = null;
  let listQueued: Promise<void> | null = null;
  let inboxReloadTimer: number | undefined;
  let unreadCountsTimer: number | undefined;
  function scheduleUnreadCounts() {
    window.clearTimeout(unreadCountsTimer);
    unreadCountsTimer = window.setTimeout(() => { void unreadByAccount().then((counts) => { unreadCounts = counts; }).catch(console.error); }, INBOX_RELOAD_DEBOUNCE_MS);
  }

  async function resetConversationList(): Promise<void> {
    if (searchQuery) return;
    const gen = listGeneration;
    const scope = listScopeKey();
    const filters = listFilterArgs();
    // Same scope: keep every row already loaded, in one call from the top. New scope: first page.
    const limit = listScope === scope ? Math.max(LIST_PAGE_SIZE, listOffset) : LIST_PAGE_SIZE;
    const [rows, total] = await Promise.all([
      listConversations(
        filters.accountId,
        filters.workspaceId,
        filters.priorityGroup,
        filters.archivedOnly,
        0,
        limit,
        filters.folderId,
        filters.connectorIds
      ),
      countConversations(
        filters.accountId,
        filters.workspaceId,
        filters.priorityGroup,
        filters.archivedOnly,
        filters.folderId,
        filters.connectorIds
      ),
    ]);
    if (gen !== listGeneration || searchQuery) return;
    listScope = scope;
    listTotal = total;
    conversations = sortConversations(rows);
    listOffset = rows.length;
    listHasMore = listOffset < listTotal;
    queueAvatarFetches(rows);
  }

  function startListReset(): Promise<void> {
    const run: Promise<void> = resetConversationList()
      .catch((e) => console.error('Conversation list reload failed', e))
      .finally(() => {
        if (listRunning === run) listRunning = null;
      });
    listRunning = run;
    return run;
  }

  /** Reload the conversation list from the top. Joins the single queued follow-up if one is running. */
  function reloadConversationList(): Promise<void> {
    listGeneration += 1;
    if (listQueued) return listQueued;
    if (listRunning) {
      listQueued = listRunning.then(() => {
        listQueued = null;
        return startListReset();
      });
      return listQueued;
    }
    return startListReset();
  }

  /**
   * A live event changed the list while a reset was reading it. That reset may hold older rows,
   * so drop its result and read again shortly after.
   */
  function noteLocalListChange() {
    if (!listRunning) return;
    listGeneration += 1;
    scheduleInboxReload();
  }

  /** Light reload for bursts of inbox events: the list and the unread total only. */
  async function reloadInbox() {
    const [total, counts] = await Promise.all([totalUnread(), unreadByAccount(), reloadConversationList()]);
    unreadTotal = total;
    unreadCounts = counts;
  }

  function scheduleInboxReload() {
    if (inboxReloadTimer !== undefined) window.clearTimeout(inboxReloadTimer);
    inboxReloadTimer = window.setTimeout(() => {
      inboxReloadTimer = undefined;
      reloadInbox().catch((e) => console.error('Inbox reload failed', e));
    }, INBOX_RELOAD_DEBOUNCE_MS);
  }

  async function loadMoreConversations() {
    if (searchQuery || listLoadingMore) return;
    listLoadingMore = true;
    try {
      for (;;) {
        // Read the offset only after a running reset has left its rows behind.
        while (listRunning) await listRunning;
        if (searchQuery || !listHasMore) return;
        const gen = listGeneration;
        const filters = listFilterArgs();
        const rows = await listConversations(
          filters.accountId,
          filters.workspaceId,
          filters.priorityGroup,
          filters.archivedOnly,
          listOffset,
          LIST_PAGE_SIZE,
          filters.folderId,
          filters.connectorIds
        );
        // The list changed while this page loaded, so its offset may be stale: read it again.
        if (gen !== listGeneration) continue;
        if (searchQuery) return;
        const seen = new Set(conversations.map((c) => c.id));
        const fresh = rows.filter((c) => !seen.has(c.id));
        conversations = sortConversations([...conversations, ...fresh]);
        listOffset += rows.length;
        listHasMore = listOffset < listTotal;
        queueAvatarFetches(rows);
        return;
      }
    } finally {
      listLoadingMore = false;
    }
  }

  async function refresh() {
    accounts = await listAccounts();
    if (draftsReady) draftStore.prune(accounts.map((a) => a.id));
    applyDefaultMailFolder();
    unreadTotal = await totalUnread();
    unreadCounts = await unreadByAccount();
    workspaces = await listWorkspaces();
    priorityGroups = await listPriorityGroups();
    forwardRules = await listForwardRules();
    scheduledMessages = await listScheduledMessages();
    if (searchQuery) {
      await handleSearch(searchQuery);
    } else {
      await reloadConversationList();
      searchMessageHits = [];
    }
    const pending = restoreConversationId;
    if (pending) {
      restoreConversationId = null;
      if (conversations.some((c) => c.id === pending)) await selectConversation(pending);
    }
    if (!prefillStarted) {
      prefillStarted = true;
      void prefillMessageCache();
    }
  }

  const profileQueued = new Set<string>();
  const profileQueue: Conversation[] = [];
  let profileTimer: number | undefined;
  function queueUnknownProfiles(list: Conversation[]) {
    for (const conv of list) {
      const account = accounts.find((a) => a.id === conv.account_id);
      const names = conv.metadata?.names as Record<string, string> | undefined;
      if (account?.connector_id !== 'whatsapp' || account.status !== 'connected' || conv.conversation_type !== 'direct' || conv.metadata?.is_self || names?.contact || names?.verified || profileQueued.has(conv.id)) continue;
      profileQueued.add(conv.id);
      profileQueue.push(conv);
    }
    if (profileTimer !== undefined || !profileQueue.length) return;
    const next = () => {
      const conv = profileQueue.shift();
      if (!conv) { profileTimer = undefined; return; }
      void fetchContactProfile(conv.account_id, conv.id).catch(() => { profileQueued.delete(conv.id); });
      profileTimer = window.setTimeout(next, 1000);
    };
    profileTimer = window.setTimeout(next, 1000);
  }

  const avatarQueued = new Set<string>();
  function queueAvatarFetches(list: Conversation[]) {
    queueUnknownProfiles(list);
    for (const conv of list.slice(0, 48)) {
      if (typeof conv.metadata?.avatar_data === 'string') continue;
      if (avatarQueued.has(conv.id)) continue;
      avatarQueued.add(conv.id);
      fetchConversationAvatar(conv.account_id, conv.id).catch(() => {
        avatarQueued.delete(conv.id);
      });
    }
  }

  /** Replace the open run with a page the backend just read, flags included. */
  function applyWindow(next: MessageWindow) {
    messages = keepUnchanged(messages, next.messages);
    hasOlder = next.hasOlder;
    hasNewer = next.hasNewer;
  }

  /** The run as the window helpers see it. */
  function currentWindow(): MessageWindow {
    return { messages, hasOlder, hasNewer };
  }

  /** Drop the run when no chat is open. */
  function clearMessages() {
    stopAwaitingOlder();
    unreadStart = null;
    applyWindow(emptyWindow());
    loadingOlder = false;
    loadingNewer = false;
  }

  /** An email chat opens on its first unread mail; every other chat opens on its newest message. */
  function isEmailChat(convId: string): boolean {
    const conv = conversations.find((c) => c.id === convId) ?? selectedConversation;
    return !!conv && connectorForAccount(conv.account_id) === 'email';
  }

  async function loadMessages(convId: string, request?: number) {
    const opening = request !== undefined;
    const page = await getMessagePage(convId, { kind: opening && isEmailChat(convId) ? 'open' : 'newest' });
    if (opening && (request !== openingRequest || selectedConversationId !== convId)) return;
    if (!page.has_newer) messageCache.set(convId, page.messages);
    if (selectedConversationId === convId) {
      if (opening) {
        unreadStart = page.first_unread_message_id ? { messageId: page.first_unread_message_id } : null;
      }
      applyWindow(openWindow(page));
      messagesLoading = false;
    }
    const conv = selectedConversationId === convId ? selectedConversation : conversations.find((c) => c.id === convId);
    if (conv) {
      syncConversation(conv.account_id, conv.id).catch(() => {});
    }
    await markRead(convId);
    unreadTotal = await totalUnread();
    unreadCounts = await unreadByAccount();
    conversations = conversations.map((c) =>
      c.id === convId ? { ...c, unread_count: 0 } : c
    );
    noteLocalListChange();
  }

  /**
   * Re-read what the open chat holds, for an event that may have changed stored rows the reader
   * already sees. A run that reaches the newest message takes the newest page; a run stopped short
   * of the live end (a jump into history) re-reads its own span, so no page is thrown away.
   */
  async function refreshWindow(convId: string) {
    if (selectedConversationId !== convId || messagesLoading) return;
    const request = openingRequest;
    const held = currentWindow();
    const newest = held.messages[held.messages.length - 1];
    const deepInHistory = held.hasNewer && !!newest;
    const limit = Math.max(held.messages.length, MESSAGE_PAGE_ROWS);
    const page = await getMessagePage(
      convId,
      deepInHistory ? { kind: 'from', message_id: newest.id } : { kind: 'newest' },
      limit
    );
    if (selectedConversationId !== convId || request !== openingRequest || messagesLoading) return;
    if (held.hasNewer !== hasNewer) return;
    if (deepInHistory && newest.id !== messages.at(-1)?.id) return;
    const current = currentWindow();
    applyWindow(deepInHistory ? reReadSpan(current, page) : mergeNewest(current, page));
    if (!hasNewer) messageCache.set(convId, messages);
  }

  /** The page of history above the run, read when the reader scrolls to the top. */
  async function loadOlder(fromNetwork = false) {
    const convId = selectedConversationId;
    const oldest = messages[0];
    if (!convId || loadingOlder) return;
    if (!oldest || !hasOlder) {
      if (!fromNetwork) askForOlder(convId);
      return;
    }
    const request = openingRequest;
    loadingOlder = true;
    try {
      const page = await getMessagePage(convId, { kind: 'before', message_id: oldest.id });
      if (selectedConversationId !== convId || request !== openingRequest) return;
      applyWindow(prependOlder(currentWindow(), page));
      if (!page.messages.length && !fromNetwork) {
        loadingOlder = false;
        askForOlder(convId);
      }
    } catch (e) {
      // The row the page keyed on is gone; start the run again instead of leaving it stuck.
      console.error('older page failed', e);
      if (selectedConversationId === convId && request === openingRequest) {
        await loadMessages(convId).catch(() => {});
      }
    } finally {
      if (request === openingRequest && !awaitingOlder) loadingOlder = false;
    }
  }

  /** Nothing older is stored: have the network send its next page. `chat.synced` ends the wait. */
  function askForOlder(convId: string) {
    const conv = conversations.find((c) => c.id === convId) ?? selectedConversation;
    if (!conv || conv.id !== convId || !remoteOlder.has(convId) || awaitingOlder) return;
    loadingOlder = true;
    awaitingOlder = { chat: convId, timer: window.setTimeout(stopAwaitingOlder, 60_000) };
    syncConversation(conv.account_id, convId).catch(stopAwaitingOlder);
  }

  function stopAwaitingOlder() {
    if (!awaitingOlder) return;
    clearTimeout(awaitingOlder.timer);
    awaitingOlder = null;
    loadingOlder = false;
  }

  /** The page below a run the reader jumped into history from, read at the bottom. */
  async function loadNewer() {
    const convId = selectedConversationId;
    const newest = messages[messages.length - 1];
    if (!convId || !newest || loadingNewer || !hasNewer) return;
    const request = openingRequest;
    loadingNewer = true;
    try {
      const page = await getMessagePage(convId, { kind: 'after', message_id: newest.id });
      if (selectedConversationId !== convId || request !== openingRequest) return;
      applyWindow(appendNewer(currentWindow(), page));
    } catch (e) {
      console.error('newer page failed', e);
    } finally {
      if (request === openingRequest) loadingNewer = false;
    }
  }

  async function activateAccount(accountId: string | null) {
    await setActiveAccount(accountId);
    if (!accountId) return;
    const account = accounts.find((a) => a.id === accountId);
    if (!account || account.disabled || account.status !== 'sleeping') return;
    try {
      await wakeAccount(accountId);
    } catch (e) {
      console.error('wake account failed', e);
    }
  }

  function isEmailAccount(accountId: string | null | undefined): boolean {
    return accounts.find((a) => a.id === accountId)?.connector_id === 'email';
  }

  /** The open chat's draft, as it is stored. */
  function snapshotDraft(id: string): ComposeDraft {
    const conv = selectedConversation?.id === id ? selectedConversation : conversations.find((c) => c.id === id);
    const accountId = conv?.account_id ?? draftStore.get(id)?.account_id;
    if (!isEmailAccount(accountId)) return { account_id: accountId, body: draft };
    const files = pendingFor(id);
    return {
      account_id: accountId,
      email: true,
      body: draft,
      subject: draftSubject || undefined,
      replyTo: replyingTo ? messageSnapshot(replyingTo) : undefined,
      replyAll: replyingToAll || undefined,
      quote: autoReplyQuote || undefined,
      ...extra,
      lost: files.length ? files.map((f) => f.filename) : extra.lost,
    };
  }

  /** A held or running send owns the stored draft; the editor is locked meanwhile. */
  function saveOpenDraft() {
    const id = selectedConversationId;
    if (!hydrated || !id || outbox.busy(id)) return;
    draftStore.set(id, snapshotDraft(id));
    refreshDraftLines();
  }

  /** Before leaving a chat: take what is in the editor and store it. */
  function parkDraft() {
    threadView?.flushCompose();
    saveOpenDraft();
  }

  function showDraft(id: string | null) {
    const entry = draftStore.get(id);
    let files = pendingFor(id ?? undefined);
    if (id && !files.length && entry?.attachments?.length && !outbox.busy(id)) {
      setPending(id, entry.attachments);
      files = entry.attachments;
    }
    draft = entry?.body ?? '';
    draftSubject = entry?.subject ?? '';
    replyingTo = entry?.replyTo ?? null;
    replyingToAll = entry?.replyAll ?? false;
    autoReplyQuote = entry?.quote ?? '';
    extra = entry?.email
      ? {
          forward: entry.forward,
          fields: entry.fields,
          from: entry.from,
          under: entry.under,
          lost: files.length || entry.attachments?.length ? undefined : entry.lost,
          error: entry.error,
          uncertain: entry.uncertain,
          sendId: entry.sendId,
          notSent: entry.notSent,
          sentAs: entry.sentAs,
        }
      : {};
  }

  function swapDraft(nextId: string) {
    if (selectedConversationId === nextId) return;
    parkDraft();
    showDraft(nextId);
  }

  /** Swap a whole draft in under the open chat. */
  function replaceDraft(id: string, entry: ComposeDraft | null) {
    draftStore.set(id, entry);
    refreshDraftLines();
    if (selectedConversationId !== id) return;
    showDraft(id);
    composeEpoch++;
  }

  async function selectConversation(id: string, result?: Conversation) {
    if (result) startedChat = result;
    if (selectedConversationId && !messagesLoading && !hasNewer) {
      messageCache.set(selectedConversationId, messages);
    }
    swapDraft(id);
    const request = ++openingRequest;
    stopAwaitingOlder();
    unreadStart = null;
    selectedConversationId = id;
    listFocusId = id;
    mobileView = 'thread';
    contactView = false;
    closeSender();
    const conv = selectedConversation;
    const cached = conv?.unread_count ? undefined : messageCache.get(id);
    messages = cached ?? [];
    hasOlder = false;
    hasNewer = false;
    loadingOlder = false;
    loadingNewer = false;
    messagesLoading = !cached;
    const load = loadMessages(id, request).catch((e) => {
      if (selectedConversationId === id && request === openingRequest) messagesLoading = false;
      throw e;
    });
    if (conv) await activateAccount(conv.account_id);
    await load;
  }

  /** Open a chat and put the cursor in its message box, so a number key leads straight to typing. */
  async function openFromList(id: string) {
    mobileTab = 'inbox';
    showSetup = false;
    void selectConversation(id);
    await tick();
    document.querySelector<HTMLTextAreaElement>('.composer textarea')?.focus();
  }

  async function openStartedChat(conv: Conversation) {
    clearSearch();
    await selectConversation(conv.id, conv);
    reloadConversationList().catch(() => {});
  }

  async function selectAccount(id: string | null) {
    closeSender();
    parkDraft();
    folderExplicit = false;
    selectedAccountId = id;
    selectedNetworks = [];
    searchAll = false;
    selectedFolderId = id ? mailInboxFolderId(accounts.find((a) => a.id === id)) : null;
    selectedConversationId = null;
    listFocusId = null;
    showArchived = false;
    clearMessages();
    mobileView = 'list';
    mobileTab = 'inbox';
    await activateAccount(id);
    await refresh();
  }

  /** Shows one network's chats; picking the one already shown goes back to all of them. */
  async function toggleNetwork(connectorId: string, keep = false) {
    closeSender();
    parkDraft();
    folderExplicit = false;
    selectedNetworks = !keep && selectedNetworks.includes(connectorId) ? [] : [connectorId];
    selectedAccountId = null;
    searchAll = false;
    selectedFolderId = null;
    selectedConversationId = null;
    listFocusId = null;
    showArchived = false;
    clearMessages();
    mobileView = 'list';
    mobileTab = 'inbox';
    await activateAccount(null);
    await refresh();
  }


  function selectMobileTab(tab: 'inbox' | 'settings') {
    closeSender();
    parkDraft();
    mobileTab = tab;
    mobileView = 'list';
    selectedConversationId = null;
    clearMessages();
  }


  function clearSearch() {
    if (searchQuery) stopInboxSearch().catch(() => {});
    searchGeneration++;
    searchFirstHit = undefined;
    searchStage = 'idle';
    searchError = '';
    searchQuery = '';
    searchNameHits = [];
    searchMessageHits = [];
  }

  function handleSearch(q: string) {
    if (!q.trim()) {
      clearSearch();
      searchQuery = q;
      return q ? undefined : reloadConversationList();
    }
    const generation = ++searchGeneration;
    const current = () => generation === searchGeneration;
    searchQuery = q;
    searchError = '';
    searchStage = 'local';
    // The previous results stay until the first new ones, so the list does not blink while typing.
    let fresh = false;
    searchFirstHit = new Promise((found) => {
      const show = (event: SearchEvent) => {
        if (!current()) return;
        if (event.kind === 'local_done') {
          searchStage = event.mail ? 'mail' : 'idle';
          found();
          return;
        }
        if (!fresh) {
          fresh = true;
          searchNameHits = event.names;
          searchMessageHits = [];
        }
        searchMessageHits = mergeHits(searchMessageHits, event.messages);
        if (searchNameHits.length || searchMessageHits.length) found();
      };
      window.setTimeout(() => {
        if (!current()) return found();
        searchInbox(q, searchAccountIds, show)
          .catch((error) => {
            if (!current()) return;
            if (!fresh) searchNameHits = searchMessageHits = [];
            searchError = 'Could not search. Try again.';
            console.error('Search failed', error);
          })
          .finally(() => {
            if (current()) searchStage = 'idle';
            found();
          });
      }, 120);
    });
  }

  function toggleSearchAll() {
    searchAll = !searchAll;
    if (searchQuery) void handleSearch(searchQuery);
  }

  async function openSearchName(hit: SearchNameHit) {
    const generation = searchGeneration;
    let conv: Conversation;
    try {
      conv = 'conversation' in hit
        ? hit.conversation
        : await startConversation(hit.contact.account_id, hit.contact.remote_id, contactTitle(hit.contact));
    } catch (error) {
      if (generation !== searchGeneration) return;
      searchError = 'Could not open this contact.';
      console.error('Could not open search result', error);
      return;
    }
    if (generation !== searchGeneration) return;
    await openSearchedConversation(conv);
  }

  async function submitSearch() {
    const generation = searchGeneration;
    await searchFirstHit;
    if (generation !== searchGeneration) return;
    const [name] = searchNameHits;
    const [message] = searchMessageHits;
    if (name) await openSearchName(name);
    else if (message) await jumpToSearchHit(message);
  }

  /**
   * Scroll the open thread to a message and flash it (todo and note quotes use this). A message
   * outside the loaded run is read around instead of widening the run a page at a time.
   */
  async function jumpToMessage(messageId: string) {
    const convId = selectedConversationId;
    if (!convId) return;
    const show = async () => {
      await tick();
      return threadView?.scrollToMessage(messageId) ?? false;
    };
    if (messages.some((m) => m.id === messageId) && (await show())) return;
    const page = await getMessagePage(convId, { kind: 'around', message_id: messageId });
    if (selectedConversationId !== convId) return;
    if (!page.messages.some((m) => m.id === messageId)) return; // deleted since the jump started
    applyWindow(openWindow(page));
    await show();
  }

  async function openSearchedConversation(conv: Conversation) {
    clearSearch();
    const opened = selectConversation(conv.id, conv);
    await tick();
    if (!searchQuery && selectedConversationId === conv.id) threadView?.focusComposer();
    void reloadConversationList();
    await opened;
  }

  async function jumpToSearchHit(hit: SearchMessageHit) {
    await openSearchedConversation(hit.conversation);
    if (selectedConversationId === hit.conversation.id && !searchQuery) await jumpToMessage(hit.message.id);
  }

  async function handleStartCall(mode: 'audio' | 'video') {
    if (!selectedConversation) return;
    // Create/resume the shared call AudioContext inside this click gesture so
    // browser echo cancellation and playback are allowed when media connects.
    primeCallAudio();
    try {
      const started = await startCall(selectedConversation.account_id, selectedConversation.id, mode);
      callSession = callRequested(callSession, started, Date.now());
      contactView = false;
    } catch (e) {
      console.error(e);
    }
  }

  /**
   * Join an inbound call. A connector that carries calls itself accepts it and the call panel
   * takes over; legacy WhatsApp accounts without `calls:` keep the old web window fallback.
   */
  async function answerIncomingCall(call: CallState) {
    callSession = takeIncoming(callSession, call);
    const caps = connectors.find((c) => c.id === connectorForAccount(call.account_id))?.capabilities ?? [];
    if (caps.some((cap) => cap.startsWith('calls:'))) {
      primeCallAudio();
      try {
        await acceptCall(call.account_id, call.call_id);
        callSession = callRequested(callSession, { ...call, status: 'connecting' }, Date.now());
      } catch (e) {
        toast.error(e instanceof Error ? e.message : String(e));
      }
      return;
    }
    const digits = phoneDigitsFromRemoteId(call.remote_id ?? call.conversation_id) ?? '';
    try {
      await openWhatsAppCall(call.account_id, digits, 'none');
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    }
  }

  async function toggleArchived() {
    parkDraft();
    showArchived = !showArchived;
    selectedConversationId = null;
    clearMessages();
    mobileView = 'list';
    await refresh();
  }

  async function loadEmailSettings(accountId: string): Promise<EmailAccountSettings | null> {
    try {
      const settings = await getEmailAccountSettings(accountId);
      emailSettings = { ...emailSettings, [accountId]: settings };
      return settings;
    } catch (e) {
      console.warn('Could not read the email account settings', e);
      return emailSettings[accountId] ?? null;
    }
  }

  /** The signature for a reply or forward in this account, empty when it is not wanted on them. */
  async function replySignature(accountId: string): Promise<string> {
    // Read each time, so a change made in Settings applies to the next reply.
    const settings = await loadEmailSettings(accountId);
    return settings?.signature_on_reply ? settings.signature_html : '';
  }

  function sendInProgress(id: string): boolean {
    if (!outbox.busy(id)) return false;
    toast.error('Wait for this message to send, or press Undo first');
    return true;
  }

  async function applyReplyQuote(msg: Message, all: boolean) {
    const conv = selectedConversation;
    if (!conv || sendInProgress(conv.id)) return;
    const signature = await replySignature(conv.account_id);
    if (selectedConversationId !== conv.id) return;
    threadView?.flushCompose();
    if (extra.forward) {
      // Replying instead of forwarding: the forward can be brought back.
      discardTo(conv.id, extra.under ?? null);
    }
    replyingTo = msg;
    replyingToAll = all;
    const quote = replyEmailDraft(msg, conv.title, !imagesAllowed(msg)).html;
    const oldCore = autoReplyQuote ? quoteCore(autoReplyQuote) : '';
    let next: string;
    if (!draft.trim() || draft === autoReplyQuote) next = quote;
    else if (oldCore && draft.includes(oldCore)) next = draft.replace(oldCore, quoteCore(quote));
    else next = `${draft}${quote}`;
    draft = withSignature(next, signature, quote);
    autoReplyQuote = quote;
    // An unanswered send stays in doubt whatever is written next.
    extra = { ...extra, fields: null, error: extra.uncertain ? extra.error : undefined };
    saveOpenDraft();
    void tick().then(() => threadView?.focusComposer());
  }

  function replyMessage(msg: Message) {
    const conv = selectedConversation;
    const account = conv ? accounts.find((a) => a.id === conv.account_id) : null;
    if (account?.connector_id === 'email') {
      void applyReplyQuote(msg, false);
      return;
    }
    replyingTo = msg;
    replyingToAll = false;
    autoReplyQuote = '';
    void tick().then(() => threadView?.focusComposer());
  }

  function replyEmail(msg: Message) {
    if (connectorForAccount(selectedConversation?.account_id) !== 'email') {
      replyMessage(msg);
      return;
    }
    void applyReplyQuote(msg, false);
  }

  function replyAllEmail(msg: Message) {
    if (connectorForAccount(selectedConversation?.account_id) !== 'email') {
      replyMessage(msg);
      return;
    }
    void applyReplyQuote(msg, true);
  }

  function finishDiscard() {
    const last = discarded;
    if (!last) return;
    window.clearTimeout(last.timer);
    discarded = null;
    last.finalize();
  }

  function undoDiscard() {
    const last = discarded;
    if (!last) return;
    window.clearTimeout(last.timer);
    discarded = null;
    if (selectedConversationId === last.id) {
      threadView?.flushCompose();
      saveOpenDraft();
    }
    // What was written since the discard is kept beside what comes back.
    const now = draftStore.get(last.id);
    const typed = !!now && worthKeeping(now, []) && (!last.left || sentForm(now) !== sentForm(last.left));
    const added = pendingFor(last.id).filter((f) => !last.left?.attachments?.some((l) => l.id === f.id));
    setPending(last.id, [...last.files, ...added.filter((f) => !last.files.some((l) => l.id === f.id))]);
    replaceDraft(last.id, typed ? { ...mergeDrafts(now!, last.entry), attachments: undefined, lost: undefined } : last.entry);
  }

  /** Whether dropping this draft would lose something the person did. */
  function worthKeeping(entry: ComposeDraft, files: PendingAttachment[]): boolean {
    const body = entry.quote ? entry.body.replace(quoteCore(entry.quote), '') : entry.body;
    return (
      !isOnlyGenerated(body) ||
      files.length > 0 ||
      hasRecipients(entry.fields) ||
      (!!entry.subject && !entry.forward)
    );
  }

  /**
   * Put `next` where the open draft is, keeping the old one recoverable for a moment.
   * `finalize` runs once it can no longer come back.
   */
  function discardTo(id: string, next: ComposeDraft | null, finalize: () => void = () => {}) {
    const entry = snapshotDraft(id);
    const files = pendingFor(id);
    void providerSaver.cancel(id);
    finishDiscard();
    setPending(id, next?.attachments ?? []);
    replaceDraft(id, next && { ...next, attachments: undefined });
    if (!worthKeeping(entry, files)) {
      finalize();
      return;
    }
    discarded = { id, entry, files, left: next, finalize, timer: window.setTimeout(finishDiscard, UNDO_DISCARD_MS) };
  }

  /** Delete the provider draft, unless something new has been written since the discard left `left`. */
  async function removeProviderDraft(accountId: string, id: string, left = ''): Promise<boolean> {
    if ((draftStore.get(id)?.body ?? '') !== left) return false;
    await providerSaver.cancel(id);
    providerSaver.forget(id);
    try {
      return await discardEmailCompose(accountId, id);
    } catch (e) {
      console.error('discard email compose failed', e);
      return false;
    }
  }

  function cancelReplyEmail() {
    const conv = selectedConversation;
    if (!conv || sendInProgress(conv.id)) return;
    threadView?.flushCompose();
    const quote = autoReplyQuote;
    let body = draft;
    if (quote) {
      const core = quoteCore(quote);
      if (body === quote) body = '';
      else if (core && body.includes(core)) body = body.replace(core, '');
      if (isOnlyGenerated(body)) body = '';
    }
    sendError = null;
    if (!isEmailAccount(conv.account_id)) {
      replyingTo = null;
      replyingToAll = false;
      return;
    }
    const kept = snapshotDraft(conv.id);
    const next: ComposeDraft | null = body || pendingFor(conv.id).length
      ? { ...kept, body, replyTo: undefined, replyAll: undefined, quote: undefined, fields: undefined, attachments: pendingFor(conv.id) }
      : null;
    discardTo(conv.id, next, () => {
      if (!body) void removeProviderDraft(conv.account_id, conv.id);
    });
  }

  async function newEmail(accountId?: string) {
    if (emailComposeOpening) return;
    const account = accounts.find(
      (a) =>
        !a.disabled &&
        a.connector_id === 'email' &&
        (!accountId || a.id === accountId)
    );
    if (!account) {
      toast.error('Add an email account first');
      return;
    }
    emailComposeOpening = true;
    try {
      const previous = selectedConversationId;
      const created = await startConversation(
        account.id,
        `compose:${crypto.randomUUID()}:`,
        'New email'
      );
      emailComposeReturnId = previous && previous !== created.id ? previous : null;
      const signature = (await loadEmailSettings(account.id))?.signature_html;
      await selectConversation(created.id, created);
      replaceDraft(created.id, { account_id: account.id, email: true, body: withSignature('', signature) });
      await tick();
      threadView?.focusComposer();
      reloadConversationList().catch(() => {});
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
    } finally {
      emailComposeOpening = false;
    }
  }

  async function discardEmail() {
    const conv = selectedConversation;
    if (!conv || sendInProgress(conv.id)) return;
    threadView?.flushCompose();
    sendError = null;
    const under = extra.forward ? (extra.under ?? null) : null;
    const forwarding = !!extra.forward;
    discardTo(conv.id, under, () => {
      void removeProviderDraft(conv.account_id, conv.id, under?.body).then((removed) => {
        if (removed && !forwarding) void leaveRemovedCompose(conv.id);
      });
    });
  }

  async function leaveRemovedCompose(id: string) {
    const returnId = emailComposeReturnId;
    emailComposeReturnId = null;
    conversations = conversations.filter((c) => c.id !== id);
    if (startedChat?.id === id) startedChat = null;
    if (selectedConversationId !== id) return;
    selectedConversationId = null;
    messages = [];
    if (returnId && conversations.some((c) => c.id === returnId)) await selectConversation(returnId);
    else mobileView = 'list';
  }

  async function forwardEmail(msg: Message) {
    const conv = selectedConversation;
    if (!conv || !isEmailAccount(conv.account_id) || sendInProgress(conv.id)) return;
    const signature = await replySignature(conv.account_id);
    if (selectedConversationId !== conv.id) return;
    threadView?.flushCompose();
    const current = snapshotDraft(conv.id);
    const files = pendingFor(conv.id);
    // A forward opened over an unsent reply parks it, to come back after sending or discarding.
    let under = current.forward ? (current.under ?? null) : null;
    if (current.forward) {
      discardTo(conv.id, under);
      if (under) under = { ...under, attachments: pendingFor(conv.id) };
    } else if (current.body || current.replyTo || files.length) {
      under = { ...current, lost: undefined, attachments: files };
    }
    setPending(conv.id, []);
    const forward = forwardEmailDraft(msg, conv.title, !imagesAllowed(msg));
    replaceDraft(conv.id, {
      account_id: conv.account_id,
      email: true,
      body: withSignature(forward.html, signature, forward.html),
      subject: forward.subject,
      forward: { source: messageSnapshot(msg), skip: [] },
      from: current.from,
      under,
    });
    sendError = null;
    void tick().then(() => threadView?.focusComposer());
  }

  const emailCompose = $derived.by(() => {
    const id = selectedConversationId ?? '';
    const accountId = selectedConversation?.account_id ?? '';
    return {
      epoch: composeEpoch,
      forward: extra.forward ?? null,
      fields: extra.fields ?? null,
      from: extra.from ?? '',
      aliases: emailSettings[accountId]?.aliases ?? [],
      busy: outgoing[id] ?? null,
      error: extra.error ?? '',
      uncertain: extra.uncertain ?? false,
      lost: extra.lost ?? [],
      // Late events from a composer that is going away must not land in the next chat.
      onfields: (fields: RecipientFields) => {
        if (id === selectedConversationId) extra = { ...extra, fields };
      },
      onfrom: (from: string) => (extra = { ...extra, from }),
      onskip: (skip: number[]) => {
        if (extra.forward) extra = { ...extra, forward: { ...extra.forward, skip } };
      },
      onundo: () => outbox.undo(id),
      ondismisslost: () => (extra = { ...extra, lost: undefined }),
    };
  });

  async function handleSend(expanded?: string) {
    if (!draft.trim() || !selectedConversation) return;
    const conversation = selectedConversation;
    const text = normalizeRichText((typeof expanded === 'string' ? expanded : draft).trim(), connectorForAccount(conversation.account_id));
    const replyTarget = replyingTo?.conversation_id === conversation.id ? replyingTo : null;
    draft = '';
    replyingTo = null;
    replyingToAll = false;
    autoReplyQuote = '';
    sendError = null;
    try {
      const sent = await sendMessage(conversation.account_id, conversation.id, text, replyTarget?.id);
      if (selectedConversationId === conversation.id) {
        const exists = messages.some((m) => m.id === sent.id);
        // Sending from a run that stops short of the live end returns to the newest page, where
        // the new message is, instead of leaving a hole under the rows on screen.
        if (!exists && hasNewer) applyWindow(openWindow(await getMessagePage(conversation.id)));
        else if (!exists) messages = [...messages, sent];
      }
      patchConversation({
        ...conversation,
        last_message_at: sent.timestamp,
        last_message_preview: sent.body,
        last_message_from_me: true,
        last_message_sender_id: null,
        last_message_sender_name: null,
      });
      const latestMessages = await getMessagePage(conversation.id);
      if (selectedConversationId === conversation.id) {
        applyWindow(mergeNewest(currentWindow(), latestMessages));
      }
    } catch (e) {
      sendError = e instanceof Error ? e.message : String(e);
      await loadMessages(conversation.id);
      const saved = messages.some(
        (m) =>
          m.direction === 'outbound' &&
          m.body === text &&
          (m.status === 'failed' || m.status === 'pending')
      );
      if (!saved) {
        if (selectedConversationId === conversation.id) {
          draft = text;
          replyingTo = replyTarget;
        } else {
          draftStore.set(conversation.id, { account_id: conversation.account_id, body: text });
          refreshDraftLines();
        }
      }
      return;
    }
  }

  async function handleSendEmail(payload: EmailSendPayload) {
    const conversation = selectedConversation;
    if (!conversation || outbox.busy(conversation.id)) return;
    const id = conversation.id;
    const files = [...pendingFor(id)];
    const names = files.map((f) => f.filename);
    const before = snapshotDraft(id);
    // A send the core never took keeps its id, so it cannot go out twice if it was taken after all.
    const sendId = before.notSent && before.sendId ? before.sendId : crypto.randomUUID();
    const entry: ComposeDraft = {
      ...before,
      attachments: files,
      lost: undefined,
      error: undefined,
      uncertain: false,
      sendId,
      notSent: undefined,
      sentAs: sentForm(before),
    };
    sentFiles.set(sendId, new Set(files.map((f) => f.id)));
    const replyTargetId =
      payload.reply_to_message_id ?? entry.replyTo?.id ?? entry.forward?.source.id ?? null;
    const bodyText = payload.text.trim();
    sendError = null;
    extra = { ...extra, error: undefined, uncertain: false, sendId, notSent: undefined, sentAs: entry.sentAs };
    let sent: Message | null = null;
    const delivery = outbox.submit(id, mailPrefs.undoSeconds, async () => {
      // Not for long: the core orders the send after a save that is on its way.
      await Promise.race([providerSaver.cancel(id), new Promise((resolve) => setTimeout(resolve, 2000))]);
      // Stored before the core has it, so quitting now comes back as "may have been sent".
      draftStore.set(id, { ...entry, sending: true });
      await draftStore.flush();
      sent = await sendEmailMessage(conversation.account_id, id, { ...payload, reply_to_message_id: replyTargetId, client_message_id: sendId });
    });
    draftStore.set(id, mailPrefs.undoSeconds > 0 ? { ...entry, held: true } : entry);
    void draftStore.flush();
    try {
      if (!(await delivery)) {
        draftStore.set(id, {
          ...entry,
          attachments: undefined,
          lost: names.length ? names : undefined,
          notSent: before.notSent,
          sendId: before.sendId,
          sentAs: before.sentAs,
          uncertain: before.uncertain,
          error: before.error,
        });
        extra = selectedConversationId === id ? { ...extra, sendId: before.sendId, notSent: before.notSent, sentAs: before.sentAs, uncertain: before.uncertain, error: before.error } : extra;
        moveDrafts();
        return;
      }
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      const uncertain = message.startsWith('send_uncertain:');
      const error = message.replace(/^send_uncertain:\s*/, '');
      draftStore.set(id, { ...entry, attachments: undefined, lost: names.length ? names : undefined, error, uncertain });
      refreshDraftLines();
      if (selectedConversationId === id) {
        extra = { ...extra, error, uncertain };
        moveDrafts();
        await loadMessages(id);
      } else {
        moveDrafts();
        toast.error(uncertain
          ? 'An email may or may not have been sent. Check your Sent folder before sending it again.'
          : `An email was not sent: ${error}`);
      }
      return;
    }
    providerSaver.forget(id);
    const sentIds = new Set(files.map((f) => f.id));
    setPending(id, pendingFor(id).filter((f) => !sentIds.has(f.id)));
    const under = entry.under ?? null;
    if (under?.attachments?.length) setPending(id, [...under.attachments, ...pendingFor(id)]);
    replaceDraft(id, under && { ...under, attachments: undefined });
    sentFiles.delete(sendId);
    const merged = movedChats.has(id);
    moveDrafts();
    if (merged) return;
    if (conversation.remote_id.startsWith('compose:')) emailComposeReturnId = null;
    const row = sent as Message | null;
    if (!row) return;
    if (selectedConversationId === id) {
      const exists = messages.some((m) => m.id === row.id);
      if (!exists && hasNewer) applyWindow(openWindow(await getMessagePage(id)));
      else if (!exists) messages = [...messages, row];
    }
    const subject = payload.subject?.trim();
    const title = subject
      ? subject.replace(/^\s*(?:(?:re|fwd|fw)\s*:\s*)+/i, '').trim() || subject
      : conversation.title;
    const account = accounts.find((a) => a.id === conversation.account_id);
    const sender = account ? [{ name: account.name, email: account.identity ?? '' }] : [];
    const recipients = (payload.to ?? []).map((email) => ({ name: '', email }));
    patchConversation({
      ...conversation,
      title,
      last_message_at: row.timestamp,
      last_message_preview: bodyText || row.body || 'Attachment',
      last_message_from_me: true,
      last_message_sender_id: null,
      last_message_sender_name: null,
      metadata: {
        ...(conversation.metadata ?? {}),
        ...(sender.length ? { email_last_from: sender } : {}),
        ...(recipients.length ? { email_last_to: recipients } : {}),
        ...(subject ? { email_last_subject: subject } : {}),
      },
    });
    const latestMessages = await getMessagePage(id);
    if (selectedConversationId === id) {
      applyWindow(mergeNewest(currentWindow(), latestMessages));
    }
  }

  /** The row a draft was sent as is now known (null: there is none). */
  function settleSend(id: string, row: Message | null) {
    if (outbox.busy(id)) return;
    if (selectedConversationId === id) {
      threadView?.flushCompose();
      saveOpenDraft();
    }
    const entry = draftStore.get(id);
    if (!entry?.sendId) return;
    const next = settleDraft(entry, row);
    if (next === 'sent') {
      const gone = sentFiles.get(entry.sendId);
      const under = entry.under ?? null;
      setPending(id, [...(under?.attachments ?? []), ...pendingFor(id).filter((f) => !gone?.has(f.id))]);
      sentFiles.delete(entry.sendId);
      providerSaver.forget(id);
      replaceDraft(id, under && { ...under, attachments: undefined });
    } else if (JSON.stringify(next) !== JSON.stringify(entry)) {
      replaceDraft(id, next);
    }
    void draftStore.flush();
  }

  function settleRow(row: Message) {
    for (const [id, entry] of draftStore.entries()) {
      if (entry.sendId && (entry.sendId === row.id || entry.sendId === row.metadata?.client_message_id)) {
        settleSend(id, row);
      }
    }
  }

  async function lookUpSend(id: string) {
    const entry = draftStore.get(id);
    if (!entry?.sendId || !entry.account_id || entry.notSent) return;
    try {
      const row = await findSentMessage(entry.account_id, entry.sendId);
      if (draftStore.get(id)?.sendId === entry.sendId) settleSend(id, row);
    } catch (e) {
      console.warn('Could not look up a sent mail', e);
    }
  }

  /** Drafts of chats that were merged away join the chat that took them in. */
  function moveDrafts() {
    for (const [from, into] of movedChats) {
      if (outbox.busy(from) || outbox.busy(into)) continue;
      movedChats.delete(from);
      moveDraft(from, into);
    }
  }

  /** Drafts that were read late join what was written meanwhile. */
  function claimRestored() {
    for (const [id] of draftStore.entries()) {
      if (id.startsWith(RESTORED)) movedChats.set(id, id.slice(RESTORED.length));
    }
    moveDrafts();
  }

  function moveDraft(from: string, into: string) {
    if (selectedConversationId === from || selectedConversationId === into) {
      threadView?.flushCompose();
      saveOpenDraft();
    }
    const orphan = draftStore.get(from);
    const files = pendingFor(from);
    setPending(from, []);
    draftStore.set(from, null);
    if (!orphan) return;
    const target = draftStore.get(into);
    const both = target ? mergeDrafts(target, orphan) : orphan;
    if (files.length) setPending(into, [...pendingFor(into), ...files]);
    replaceDraft(into, { ...both, lost: pendingFor(into).length ? undefined : both.lost });
    void draftStore.flush();
  }

  async function handleRetryMessage(message: Message) {
    if (!selectedConversation) return;
    sendError = null;
    try {
      const row = await retryMessage(
        selectedConversation.account_id,
        selectedConversation.id,
        message.id,
        message.metadata?.email_send_uncertain === true
      );
      settleRow(row);
    } catch (e) {
      sendError = (e instanceof Error ? e.message : String(e)).replace(/^send_uncertain:\s*/, '');
    }
    await loadMessages(selectedConversation.id);
  }

  /**
   * Returns false when the file did not go out. `target` is the chat it was picked in: several
   * pictures go one after another, and the person may open another chat meanwhile.
   */
  async function handleSendAttachment(attachment: AttachmentPayload, target?: Conversation): Promise<boolean> {
    const conv = target ?? selectedConversation;
    if (!conv) return false;
    sendError = null;
    const here = () => selectedConversationId === conv.id;
    const replyTarget = replyingTo?.conversation_id === conv.id ? replyingTo : null;
    const wasReplyAll = replyingToAll;
    if (replyTarget) {
      replyingTo = null;
      replyingToAll = false;
      autoReplyQuote = '';
    }
    let sent = true;
    try {
      await sendAttachment(conv.account_id, conv.id, { ...attachment, reply_to_message_id: replyTarget?.id });
    } catch (e) {
      sent = false;
      sendError = e instanceof Error ? e.message : String(e);
      if (replyTarget && here()) {
        replyingTo = replyTarget;
        replyingToAll = wasReplyAll;
      }
    }
    if (here()) await loadMessages(conv.id);
    return sent;
  }

  async function handleSendLater(sendAt: string) {
    if (!draft.trim() || !selectedConversation) return;
    await scheduleMessage({
      dest_account_id: selectedConversation.account_id,
      dest_conversation_id: selectedConversation.id,
      body: normalizeRichText(draft.trim(), connectorForAccount(selectedConversation.account_id)),
      send_at: sendAt,
    });
    draft = '';
    scheduledMessages = await listScheduledMessages();
    panelOpen = true;
  }

  async function handleCreateAccount(connectorId: string, name: string, credentials: Record<string, string>, accentColor: string, mailSyncMonths?: number) {
    connecting = true;
    setupError = null;
    qrData = null;
    qrLink = null;
    authMethod = null;
    authMessage = null;
    const run = ++setupRun;
    setupIdentity = null;
    let id: string | null = null;
    try {
      id = (await createAccount(connectorId, name)).id;
      if (run === setupRun) {
        pendingAccountId = id;
        await updateAccount(id, { accent_color: accentColor, mail_sync_months: mailSyncMonths });
        accounts = await listAccounts();
      }
      if (run === setupRun) await connectAccount(id, credentials);
    } catch (e) {
      if (run === setupRun) {
        setupError = e instanceof Error ? e.message : String(e);
        connecting = false;
      }
    }
    // Another network was picked, or the dialog closed, while this account was being made.
    if (run !== setupRun && id && pendingAccountId !== id) {
      if (await discardPendingAccount(id).catch(() => false)) accounts = await listAccounts();
    }
  }

  /** Setup was cancelled, closed or failed: drop an account whose login never succeeded. */
  async function discardPendingSetup() {
    ++setupRun;
    const id = pendingAccountId;
    const wasRelogin = relogin !== null;
    pendingAccountId = null;
    relogin = null;
    connecting = false;
    qrData = null;
    qrLink = null;
    authMethod = null;
    authMessage = null;
    setupError = null;
    if (!id || wasRelogin) return;
    try {
      if (await discardPendingAccount(id)) accounts = await listAccounts();
    } catch (e) {
      console.error('discard pending account failed', e);
    }
  }

  function startRelogin(account: Account) {
    const mailProvider = typeof account.metadata?.mail_provider === 'string' ? account.metadata.mail_provider : undefined;
    relogin = { accountId: account.id, connectorId: account.connector_id, name: account.name, mailProvider };
    showSetup = true;
  }

  // Raised by a component deep in a chat whose request needs a new login.
  $effect(() => {
    function ask(event: Event) {
      const account = accounts.find((a) => a.id === (event as CustomEvent<string>).detail);
      if (account) startRelogin(account);
    }
    window.addEventListener(RELOGIN_EVENT, ask);
    return () => window.removeEventListener(RELOGIN_EVENT, ask);
  });

  async function handleRelogin(accountId: string, credentials: Record<string, string>) {
    connecting = true;
    setupError = null;
    qrData = null;
    qrLink = null;
    authMethod = null;
    authMessage = null;
    pendingAccountId = accountId;
    try {
      await connectAccount(accountId, credentials);
    } catch (e) {
      setupError = e instanceof Error ? e.message : String(e);
      connecting = false;
    }
  }

  async function handleSubmitAuth(credentials: Record<string, string>) {
    if (!pendingAccountId) return;
    connecting = true;
    setupError = null;
    try {
      await submitAuth(pendingAccountId, credentials);
    } catch (e) {
      setupError = e instanceof Error ? e.message : String(e);
      connecting = false;
    }
  }

  async function persistApiKey(kind: 'openrouter' | 'giphy', value: string) {
    appConfig = await setApiKey(kind, value);
    applyAppConfig(appConfig);
  }

  async function persistConfig(cfg: AppConfig) {
    appConfig = await saveAppConfig(cfg);
    applyAppConfig(appConfig);
  }

  const AUTO_DOWNLOAD_LABELS: [AutoDownloadGroup, string][] = [
    ['images', 'images'],
    ['videos', 'videos'],
    ['files', 'files'],
  ];

  /** One toggle per media group showing the effective choice, plus a reset to the account default. */
  function autoDownloadMenuItems(conv: Conversation): MenuItem[] {
    const account = accounts.find((a) => a.id === conv.account_id);
    const overrides = conv.auto_download ?? {};
    const hasOverride = AUTO_DOWNLOAD_LABELS.some(([g]) => overrides[g] != null);
    return [
      ...AUTO_DOWNLOAD_LABELS.map(([group, label]) => {
        const on = effectiveAutoDownload(group, overrides, account?.auto_download);
        return {
          id: `adl-${group}`,
          label: `Auto-download ${label}: ${on ? 'on' : 'off'}${overrides[group] != null ? ' (this chat)' : ''}`,
        };
      }),
      { id: 'adl-inherit', label: 'Auto-download: use account default', disabled: !hasOverride },
    ];
  }

  function convMenu(conv: Conversation, x: number, y: number) {
    const account = accounts.find((a) => a.id === conv.account_id);
    const shown = conv.send_receipts ?? account?.send_receipts ?? false;
    openMenu(
      x,
      y,
      [
        { id: 'open', label: 'Open' },
        { id: 'pin', label: conv.pinned ? 'Unpin' : 'Pin to top' },
        { id: 'mute', label: conv.muted ? 'Unmute' : 'Mute' },
        { id: 'archive', label: conv.archived ? 'Unarchive' : 'Archive' },
        { id: 'unread', label: 'Mark as unread' },
        ...(account?.connector_id === 'email' ? [] : [
          { id: 'nickname', label: conv.nickname ? 'Change nickname…' : 'Set nickname…' },
          { id: 'background', label: 'Chat background…' },
          { id: shown ? 'receipts-off' : 'receipts-on', label: shown ? 'Stop showing when I read' : 'Show when I read' },
        ]),
      ],
      async (id) => {
        if (id === 'nickname') {
          namingChat = conv;
          return;
        }
        if (id === 'background') {
          paintingChat = conv;
          return;
        }
        if (id === 'open') {
          if (searchQuery) await openSearchName({ conversation: conv });
          else await selectConversation(conv.id);
        }
        else if (id === 'pin') await updateConversation(conv.id, { pinned: !conv.pinned });
        else if (id === 'mute') await updateConversation(conv.id, { muted: !conv.muted });
        else if (id === 'archive') await updateConversation(conv.id, { archived: !conv.archived });
        else if (id === 'notes') {
          if (selectedConversation?.id !== conv.id) await selectConversation(conv.id, conv);
          panelOpen = true;
        } else if (id === 'remind') {
          await selectConversation(conv.id, conv);
          remindNoteSeed = conv.title ?? '';
          remindOpen = true;
        } else if (id === 'unread') await markUnread(conv.id);
        else if (id.startsWith('ws:')) await updateConversation(conv.id, { workspace_id: id.slice(3) });
        else if (id.startsWith('pg:')) await updateConversation(conv.id, { priority_group: id.slice(3) });
        else if (id === 'clear-pg') await updateConversation(conv.id, { clear_priority: true });
        else if (id === 'notify-on') await updateConversation(conv.id, { notify_enabled: true });
        else if (id === 'notify-off') await updateConversation(conv.id, { notify_enabled: false });
        else if (id === 'notify-inherit') await updateConversation(conv.id, { clear_notify: true });
        else if (id === 'receipts-on') await updateConversation(conv.id, { send_receipts: true });
        else if (id === 'receipts-off') await updateConversation(conv.id, { send_receipts: false });
        else if (id === 'receipts-inherit') await updateConversation(conv.id, { clear_receipts: true });
        else if (id === 'adl-inherit') await updateConversation(conv.id, { auto_download: {} });
        else if (id.startsWith('adl-')) {
          const group = id.slice(4) as AutoDownloadGroup;
          const account = accounts.find((a) => a.id === conv.account_id);
          const now = effectiveAutoDownload(group, conv.auto_download, account?.auto_download);
          await updateConversation(conv.id, {
            auto_download: { ...(conv.auto_download ?? {}), [group]: !now },
          });
        }
        await refresh();
      }
    );
  }

  const mutedNetworks = $derived([...new Set(accounts.map((a) => a.connector_id))].filter((id) => accounts.every((a) => a.connector_id !== id || a.muted)));

  /** Right-click on an app: silence everything from it, whichever accounts it has. */
  function networkMenu(connectorId: string, x: number, y: number) {
    const name = connectors.find((c) => c.id === connectorId)?.name ?? connectorId;
    const muted = !mutedNetworks.includes(connectorId);
    openMenu(x, y, [{ id: 'mute', label: `${muted ? 'Mute' : 'Unmute'} ${name}` }], async () => {
      for (const account of accounts.filter((a) => a.connector_id === connectorId && a.muted !== muted)) await updateAccount(account.id, { muted });
      await refresh();
    });
  }

  function accountMenu(account: Account, x: number, y: number) {
    // The menu closes on select, so the account row that opened it is captured here for the
    // "sign out everywhere" popover, which must appear beside that row rather than centred.
    const anchor =
      (document.elementFromPoint(x, y) as HTMLElement | null) ?? document.body;
    openMenu(
      x,
      y,
      [
        { id: 'edit', label: 'Edit account' },
        ...(!account.disabled && ['awaiting_auth', 'disconnected', 'error'].includes(account.status)
          ? [{ id: 'relogin', label: 'Log in again' }]
          : []),
        { id: 'mute', label: account.muted ? 'Unmute account' : 'Mute account' },
        { id: 'disable', label: account.disabled ? 'Enable account' : 'Disable account' },
        ...(account.status === 'sleeping' && !account.disabled
          ? [{ id: 'wake', label: 'Wake account' }]
          : []),
        { id: 'receipts', label: account.send_receipts ? 'Disable read receipts' : 'Enable read receipts' },
        { id: 'sep-ws', label: '', separator: true },
        ...workspaces.map((w) => ({ id: `ws:${w.id}`, label: `Workspace: ${w.name}` })),
        { id: 'sep', label: '', separator: true },
        { id: 'signout', label: 'Sign out everywhere…', danger: true },
        { id: 'remove', label: 'Remove account', danger: true },
      ],
      async (id) => {
        if (id === 'edit') {
          editingAccount = account;
          editAccountName = account.name;
          editAccountColor = typeof account.metadata?.accent_color === 'string' ? account.metadata.accent_color : CONNECTOR_COLORS[account.connector_id] ?? '#888888';
        } else if (id === 'relogin') {
          startRelogin(account);
        } else if (id === 'disable') {
          await handleAccount(account.id, account.disabled ? 'enable' : 'disable');
        } else if (id === 'wake') {
          if (account.disabled || account.status !== 'sleeping') return;
          try {
            await wakeAccount(account.id);
            await refresh();
          } catch (e) {
            console.error('wake account failed', e);
          }
        } else if (id === 'signout') {
          signOutAnchor = anchor;
          signOutAccount = account;
        } else if (id.startsWith('ws:')) {
          await handleAccount(account.id, 'workspace', id.slice(3));
        } else {
          await handleAccount(account.id, id as 'mute' | 'remove' | 'receipts');
        }
      }
    );
  }

  /** Re-read the account list after a sign-out, and drop its now-stale warning banner. */
  async function finishedSignOut(accountId: string) {
    dismissSessionAlert(accountId);
    await refresh();
  }

  function dismissSessionAlert(accountId: string) {
    sessionAlerts = sessionAlerts.filter((a) => a.accountId !== accountId);
  }

  function accountName(accountId: string): string {
    return accounts.find((a) => a.id === accountId)?.name ?? 'This account';
  }

  async function handleAccount(
    id: string,
    action: 'mute' | 'disable' | 'enable' | 'remove' | 'receipts' | 'workspace',
    extra?: string
  ) {
    const account = accounts.find((a) => a.id === id);
    if (!account) return;
    if (action === 'remove') {
      if (!confirm(`Remove ${account.name}? Local history and the login session will be deleted.`)) return;
      await deleteAccount(id);
      if (selectedAccountId === id) {
        selectedAccountId = null;
        selectedFolderId = null;
        folderExplicit = false;
      }
    } else if (action === 'mute') {
      await updateAccount(id, { muted: !account.muted });
    } else if (action === 'disable' || action === 'enable') {
      await updateAccount(id, { disabled: action === 'disable' ? true : false });
    } else if (action === 'receipts') {
      await updateAccount(id, { send_receipts: !account.send_receipts });
    } else if (action === 'workspace' && extra) {
      await updateAccount(id, { workspace_id: extra });
    }
    await refresh();
  }

  async function saveMessageMedia(msg: Message) {
    if (!selectedConversation || !isDownloadableMedia(msg)) return;
    await saveMessageMediaFile(
      selectedConversation.account_id,
      selectedConversation.id,
      msg,
      mediaNameOwner(selectedConversation, accounts)
    );
  }

  function actionsFor(conv: Conversation | null) {
    return connectors.find((c) => c.id === connectorForAccount(conv?.account_id))?.actions;
  }

  /** Apply one op to messages of the open chat; failures become one toast. True when all applied. */
  async function runMessageOp(msgs: Message[], op: MessageOp): Promise<boolean> {
    if (!selectedConversation || msgs.length === 0) return false;
    try {
      const results = await applyMessageOp(
        selectedConversation.id,
        msgs.map((m) => m.id),
        op
      );
      const failed = results.filter((r) => r.error);
      if (failed.length === 1) toast.error(failed[0].error ?? 'That did not work');
      else if (failed.length > 1) toast.error(`${failed.length} messages failed: ${failed[0].error}`);
      return failed.length === 0;
    } catch (e) {
      toast.error(String(e));
      return false;
    }
  }

  /** Shown at once; the `message.reactions` event that follows is the truth. */
  async function react(msg: Message, emoji: string) {
    const current = messages.find((m) => m.id === msg.id) ?? msg;
    const before = current.reactions;
    const next = toggledReaction(before, emoji);
    const optimistic = withMyReaction(before, next);
    messages = messages.map((m) => (m.id === msg.id ? { ...m, reactions: optimistic } : m));
    if (!(await runMessageOp([current], { kind: 'react', emoji: next }))) {
      messages = messages.map((m) =>
        m.id === msg.id && m.reactions === optimistic ? { ...m, reactions: before } : m
      );
    }
  }

  async function chooseDelete(kind: 'delete_for_me' | 'delete_for_everyone') {
    const all = deleteTargets;
    deleteTargets = [];
    threadView?.cancelSelection();
    const actions = actionsFor(selectedConversation);
    const targets = kind === 'delete_for_everyone' ? all.filter((m) => offeredActions(actions, m).deleteForEveryone) : all;
    const skipped = all.length - targets.length;
    if (skipped) toast.info(`Skipped ${skipped} ${skipped === 1 ? 'message' : 'messages'}: only your own recent messages can be deleted for everyone`);
    await runMessageOp(targets, { kind });
  }

  async function runMailAction(
    action: MailAction,
    msgs: Message[],
    folderId?: string | null
  ): Promise<boolean> {
    const conv = selectedConversation;
    if (!conv || !msgs.length) return false;
    const targets = msgs.filter((m) => m.remote_id);
    if (!targets.length) {
      toast.error('Wait for the messages to finish syncing first');
      return false;
    }
    try {
      const results = await applyMailAction(
        conv.id,
        targets.map((m) => m.id),
        action,
        folderId ?? null
      );
      const failed = results.filter((r) => r.error);
      if (failed.length) toast.error(failed[0].error ?? 'That mail action failed');
      const done = new Set(results.filter((r) => !r.error).map((r) => r.message_id));
      if (done.size) {
        if (action === 'delete') {
          messages = messages.filter((m) => !done.has(m.id));
        } else if (action === 'star' || action === 'unstar') {
          messages = messages.map((m) =>
            done.has(m.id) ? { ...m, starred: action === 'star' } : m
          );
        }
        if (
          action === 'archive' ||
          action === 'trash' ||
          action === 'delete' ||
          action === 'spam' ||
          action === 'move' ||
          action === 'add_label' ||
          action === 'remove_label'
        ) {
          await reloadConversationList();
        }
        scheduleUnreadCounts();
      }
      return failed.length < results.length;
    } catch (e) {
      toast.error(e instanceof Error ? e.message : String(e));
      return false;
    }
  }

  function mailFolderName(folder: MailFolder): string {
    if (folder.role === 'category') {
      const category = folder.name.replace(/^CATEGORY_/i, '').replace(/_/g, ' ').toLowerCase();
      if (category) return category.replace(/^./, (c) => c.toUpperCase());
    }
    return folder.name || folder.role;
  }

  async function runSelectionAction(action: SelectionAction, msgs: Message[]) {
    const email = connectorForAccount(selectedConversation?.account_id) === 'email';
    if (action === 'forward') {
      forwardSources = msgs;
      return;
    }
    if (action === 'delete') {
      if (email) {
        threadView?.cancelSelection();
        await runMailAction('trash', msgs);
        return;
      }
      deleteTargets = msgs;
      return;
    }
    threadView?.cancelSelection();
    if (action === 'copy') {
      await navigator.clipboard.writeText(msgs.map(captionText).filter(Boolean).join('\n\n'));
      toast.copied(msgs.length === 1 ? 'Copied 1 message' : `Copied ${msgs.length} messages`);
    } else if (action === 'star') {
      const star = !msgs.every((m) => m.starred);
      if (email) {
        await runMailAction(star ? 'star' : 'unstar', msgs);
      } else {
        const updated = new Map((await Promise.all(msgs.map((m) => starMessage(m.id, star)))).map((m) => [m.id, m]));
        messages = messages.map((m) => updated.get(m.id) ?? m);
      }
    } else if (action === 'translate') {
      const withText = msgs.filter((m) => captionText(m));
      const skipped = msgs.length - withText.length;
      if (skipped) toast.info(`Skipped ${skipped} ${skipped === 1 ? 'message' : 'messages'} without text`);
      await translateMessages(withText);
    }
  }

  function closeSender(restoreFocus = false) {
    if (restoreFocus) senderView?.anchor?.focus({ preventScroll: true });
    senderView = null;
    senderRequest++;
  }

  async function viewSender(msg: Message, anchor: HTMLElement | null, rect: { left: number; top: number; bottom: number }) {
    const conv = selectedConversation;
    const senderId = msg.sender_id?.trim();
    if (conv?.conversation_type !== 'group' || msg.direction !== 'inbound' || msg.conversation_id !== conv.id ||
        !senderId || senderId === conv.remote_id || /@(g\.us|newsletter|broadcast)$/i.test(senderId)) return;
    if (anchor && senderView?.anchor === anchor) {
      closeSender(true);
      return;
    }
    const request = ++senderRequest;
    const roster = (conv.metadata?.contact_profile as ContactProfile | undefined)?.members;
    const lid = senderId.endsWith('@lid') ? jidUser(senderId) : '';
    // The roster uses the phone digits as its user when the connector knows both IDs.
    const member = lid && roster?.find((entry) => entry.user !== lid && entry.ids.includes(lid));
    const phoneJid = member && /^\d{7,15}$/.test(member.user) ? `${member.user}@s.whatsapp.net` : null;
    senderView = { groupId: conv.id, accountId: conv.account_id, senderId, phoneJid, label: senderLabel(msg), anchor, rect };
    senderDetails = null;
    refreshedSenderProfile = null;
    senderError = '';
    senderBusy = true;
    try {
      const found = await senderContact(conv.account_id, senderId);
      if (request !== senderRequest || selectedConversationId !== conv.id) return;
      if (!found.conversation && phoneJid) {
        const byPhone = await senderContact(conv.account_id, phoneJid);
        if (request !== senderRequest || selectedConversationId !== conv.id) return;
        senderDetails = { conversation: byPhone.conversation, contact: byPhone.contact ?? found.contact };
      } else {
        senderDetails = found;
      }
      if (senderDetails.conversation) {
        void fetchContactProfile(conv.account_id, senderDetails.conversation.id).catch(() => {});
      }
    } catch (error) {
      if (request === senderRequest) {
        // Preserve the message's sender identity when the profile lookup fails.
        senderDetails = { conversation: null, contact: null };
        senderError = 'Could not load additional profile details.';
        console.error('Could not load sender profile', error);
      }
    } finally {
      if (request === senderRequest) senderBusy = false;
    }
  }

  async function messageSender() {
    const view = senderView;
    if (!view || senderBusy) return;
    const request = senderRequest;
    senderBusy = true;
    senderError = '';
    try {
      const chat = senderChat ?? await startConversation(view.accountId, view.phoneJid ?? senderAddress?.remote_id ?? view.senderId, senderTitle);
      if (request !== senderRequest || selectedConversationId !== view.groupId) return;
      await openStartedChat(chat);
    } catch (error) {
      if (request === senderRequest) senderError = 'Could not open a direct chat.';
      else toast.error('Could not open a direct chat.');
      console.error('Could not open direct chat with sender', error);
    } finally {
      if (request === senderRequest) senderBusy = false;
    }
  }

  async function saveEdit(text: string) {
    const msg = editingMessage;
    editingMessage = null;
    if (msg) await runMessageOp([msg], { kind: 'edit', text });
  }

  function openTranslateSettings() {
    toast.info('Add a translation server to translate messages');
    settingsFocus = { field: 'openrouter-key', at: Date.now() };
    mobileTab = 'settings';
  }

  async function translateMessages(msgs: Message[]) {
    const conv = selectedConversation;
    if (!conv || msgs.length === 0) return;
    if (!appConfig.ai?.openrouter_key_hint) return openTranslateSettings();
    const target = (navigator.language || 'en').split('-')[0];
    const ids = msgs.map((m) => m.id);
    translations = { ...translations, ...Object.fromEntries(ids.map((id) => [id, { state: 'loading' as const }])) };
    try {
      const out = await translateText(conv.id, ids, target);
      const views = out.map((t): [string, TranslationView] => [
        t.message_id,
        t.text != null ? { state: 'done', text: t.text } : { state: 'error', message: t.error ?? 'Translation failed' },
      ]);
      translations = { ...translations, ...Object.fromEntries(views) };
    } catch (e) {
      translations = Object.fromEntries(Object.entries(translations).filter(([id]) => !ids.includes(id)));
      const err = e as TranslateError;
      if (err?.kind === 'not_configured') openTranslateSettings();
      else toast.error(err?.kind === 'failed' ? err.message : String(e));
    }
  }

  $effect(() => {
    if (!reactPicker) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') reactPicker = null;
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  function msgMenu(msg: Message, x: number, y: number) {
    const urls = urlsIn(msg.body);
    const offered = offeredActions(actionsFor(selectedConversation), msg);
    const mine = msg.reactions?.find((g) => g.mine)?.emoji;
    const account = accounts.find((a) => a.id === selectedConversation?.account_id);
    const emailAccount = account?.connector_id === 'email';
    const gmail = emailAccount && account?.metadata?.mail_provider === 'gmail';
    const selectedMailFolders: string[] = Array.isArray(selectedConversation?.metadata?.mail_folders)
      ? (selectedConversation!.metadata.mail_folders as string[])
      : [];
    const trashFolder = mailFolders.find((f) => f.role === 'trash');
    const inTrash = !!trashFolder && selectedMailFolders.includes(trashFolder.id);
    const moveFolders = emailAccount
      ? mailFolders.filter(
          (f) =>
            f.selectable !== false &&
            !f.id.startsWith('__') &&
            ['inbox', 'archive', 'folder'].includes(f.role)
        )
      : [];
    const labelFolders = gmail
      ? mailFolders.filter(
          (f) => f.selectable !== false && ['folder', 'category'].includes(f.role)
        )
      : [];
    const emailItems: MenuItem[] =
      emailAccount && msg.remote_id
        ? [
            { id: 'sep-mail', label: '', separator: true },
            { id: 'mail:archive', label: 'Archive' },
            { id: 'mail:spam', label: 'Mark as spam' },
            { id: 'mail:trash', label: 'Move to trash' },
            ...(inTrash
              ? gmail
                ? [{ id: 'mail:gmail-trash', label: 'Trash empties itself after 30 days', disabled: true }]
                : [{ id: 'mail:delete', label: 'Delete permanently', danger: true }]
              : []),
            ...moveFolders.map((f) => ({
              id: `mail:move:${f.id}`,
              label: `Move to ${mailFolderName(f)}`,
            })),
            ...labelFolders.map((f) => {
              const has = selectedMailFolders.includes(f.id);
              return {
                id: `mail:${has ? 'remove_label' : 'add_label'}:${f.id}`,
                label: `${has ? 'Remove' : 'Add'} label: ${mailFolderName(f)}`,
              };
            }),
          ]
        : [];
    const deleteItems: MenuItem[] =
      offered.deleteForMe || offered.deleteForEveryone
        ? [
            { id: 'sep-delete', label: '', separator: true },
            { id: 'delete', label: 'Delete…', danger: true },
          ]
        : [];
    const items: MenuItem[] = isRevoked(msg)
      ? deleteItems.slice(1)
      : [
          ...(offered.react
            ? [
                {
                  id: 'react-bar',
                  label: 'React',
                  row: [
                    ...QUICK_REACTIONS.map((e) => ({ id: `react:${e}`, label: e, title: `React with ${e}`, active: mine === e })),
                    { id: 'react-more', label: '+', title: 'More reactions' },
                  ],
                },
              ]
            : []),
          { id: 'copy', label: 'Copy' },
          // A message that is still sending has no WhatsApp id to answer yet.
          ...(msg.remote_id
            ? [
                { id: 'reply', label: 'Reply' },
                ...(connectorForAccount(selectedConversation?.account_id) === 'email'
                  ? [
                      { id: 'reply-all', label: 'Reply all' },
                      { id: 'forward-email', label: 'Forward email…' },
                    ]
                  : []),
              ]
            : []),
          ...(offered.edit ? [{ id: 'edit', label: 'Edit' }] : []),
          { id: 'forward', label: 'Forward…' },
          ...emailItems,
          { id: 'select', label: 'Select' },
          ...(selectedConversation?.conversation_type === 'group' && msg.direction === 'inbound' && msg.sender_id
            ? [{ id: 'view-contact', label: 'View contact' }]
            : []),
          { id: msg.starred ? 'unstar' : 'star', label: msg.starred ? 'Unstar' : 'Star' },
          { id: msg.pinned ? 'unpin' : 'pin', label: msg.pinned ? 'Unpin' : 'Pin' },
          { id: 'todo', label: 'Add to todo list' },
          { id: 'note', label: 'Add note' },
          ...(captionText(msg) ? [{ id: 'translate', label: 'Translate' }] : []),
          ...(isDownloadableMedia(msg)
            ? [
                { id: 'copy-media', label: 'Copy media' },
                { id: 'save-media', label: 'Save media' },
              ]
            : []),
          ...urls.map((u, i) => ({ id: `url:${i}`, label: `Open ${u.slice(0, 40)}` })),
          ...deleteItems,
        ];
    openMenu(
      x,
      y,
      items,
      async (id) => {
        if (id.startsWith('react:')) await react(msg, id.slice('react:'.length));
        else if (id === 'react-more') reactPicker = { msg, x, y };
        else if (id === 'edit') editingMessage = msg;
        else if (id === 'delete') deleteTargets = [msg];
        else if (id === 'translate') await translateMessages([msg]);
        else if (id === 'copy') {
          // A caption-less media message's body is a placeholder like `[image]`, so the file
          // itself is what the user means by Copy.
          if (selectedConversation && isDownloadableMedia(msg)) {
            await copyMessageMediaToClipboard(
              selectedConversation.account_id,
              selectedConversation.id,
              msg,
              mediaNameOwner(selectedConversation, accounts)
            );
          } else {
            await navigator.clipboard.writeText(msg.body);
          }
        } else if (id === 'reply') replyMessage(msg);
        else if (id === 'reply-all') replyAllEmail(msg);
        else if (id === 'forward-email') await forwardEmail(msg);
        else if (id === 'forward') forwardSources = [msg];
        else if (id === 'select') threadView?.startSelection(msg);
        else if (id === 'view-contact') await viewSender(msg, null, { left: x, top: y, bottom: y });
        else if (id === 'star' || id === 'unstar') {
          if (emailAccount) {
            await runMailAction(id === 'star' ? 'star' : 'unstar', [msg]);
          } else {
            const updated = await starMessage(msg.id, id === 'star');
            messages = messages.map((m) => (m.id === msg.id ? updated : m));
          }
        } else if (id.startsWith('mail:')) {
          const rest = id.slice(5);
          if (rest === 'archive') await runMailAction('archive', [msg]);
          else if (rest === 'spam') await runMailAction('spam', [msg]);
          else if (rest === 'trash') await runMailAction('trash', [msg]);
          else if (rest === 'delete') await runMailAction('delete', [msg]);
          else if (rest.startsWith('move:')) await runMailAction('move', [msg], rest.slice(5));
          else if (rest.startsWith('add_label:'))
            await runMailAction('add_label', [msg], rest.slice(10));
          else if (rest.startsWith('remove_label:'))
            await runMailAction('remove_label', [msg], rest.slice(13));
        } else if (id === 'pin' || id === 'unpin') {
          const updated = await pinMessage(msg.id, id === 'pin');
          messages = messages.map((m) => (m.id === msg.id ? updated : m));
        } else if (id === 'todo' && selectedConversation) {
          const snippet = messageSnippet(msg);
          await addTodo(
            selectedConversation.id,
            selectedConversation.account_id,
            snippet || 'Follow up on message',
            undefined,
            { id: msg.id, snippet }
          );
          panelOpen = true;
        } else if (id === 'note' && selectedConversation) {
          noteDraftRef = { id: msg.id, snippet: messageSnippet(msg) };
          panelOpen = true;
        } else if (id === 'copy-media' && selectedConversation) {
          await copyMessageMediaToClipboard(
            selectedConversation.account_id,
            selectedConversation.id,
            msg,
            mediaNameOwner(selectedConversation, accounts)
          );
        } else if (id === 'save-media') {
          await saveMessageMedia(msg);
        } else if (id.startsWith('url:')) {
          const u = urls[Number(id.slice(4))];
          if (u) await openExternal(u);
        }
      }
    );
  }

  async function submitReminder(fireAt: string, note: string) {
    if (!selectedConversation) return;
    await addNote(selectedConversation.id, selectedConversation.account_id, note || 'Reminder', {
      schedule: { alarm_at: fireAt },
    });
    remindOpen = false;
    remindNoteSeed = '';
    panelOpen = true;
  }

  function textMenu(text: string, x: number, y: number) {
    const { selected, inner } = selectionContext();
    const value = selected || text;
    const urls = urlsIn(value);
    const items: MenuItem[] = [
      { id: 'copy', label: 'Copy' },
      ...(inner ? [{ id: 'copy-inner', label: 'Copy inner text' }] : []),
      ...urls.map((_, i) => ({ id: `url:${i}`, label: `Open URL` })),
    ];
    openMenu(x, y, items, async (id) => {
      if (id === 'copy') await navigator.clipboard.writeText(value);
      else if (id === 'copy-inner' && inner) await navigator.clipboard.writeText(inner);
      else if (id.startsWith('url:') && urls[0]) await openExternal(urls[0]);
    });
  }

  function focusedConversation(): Conversation | null {
    const id = listFocusId ?? selectedConversationId;
    if (!id) return null;
    return conversations.find((c) => c.id === id) ?? null;
  }

  function moveListFocus(delta: number) {
    if (conversations.length === 0) return;
    const currentId = listFocusId ?? selectedConversationId;
    let idx = currentId ? conversations.findIndex((c) => c.id === currentId) : -1;
    if (idx < 0) idx = delta > 0 ? -1 : conversations.length;
    const next = (idx + delta + conversations.length) % conversations.length;
    listFocusId = conversations[next]?.id ?? null;
  }

  async function toggleFocusedArchive() {
    const conv = focusedConversation();
    if (!conv) return;
    await updateConversation(conv.id, { archived: !conv.archived });
    await refresh();
  }

  async function toggleFocusedMute() {
    const conv = focusedConversation();
    if (!conv) return;
    await updateConversation(conv.id, { muted: !conv.muted });
    await refresh();
  }

  async function markFocusedUnread() {
    const conv = focusedConversation();
    if (!conv) return;
    await markUnread(conv.id);
    await refresh();
  }

  function handleGlobalKeydown(e: KeyboardEvent) {
    const typing = isTypingTarget(e.target);
    const key = e.key.toLowerCase();

    if (isModKey(e) && key === 'k') {
      e.preventDefault();
      quickSwitchOpen = true;
      return;
    }

    if (key === 'escape') {
      if (senderView) {
        e.preventDefault();
        closeSender(true);
        return;
      }
      if (quickSwitchOpen) {
        e.preventDefault();
        quickSwitchOpen = false;
        return;
      }
      if (contactView) {
        e.preventDefault();
        contactView = false;
        return;
      }
      if (threadView?.cancelSelection()) {
        e.preventDefault();
        return;
      }
      if (panelOpen) {
        e.preventDefault();
        panelOpen = false;
        return;
      }
      if (e.defaultPrevented || showSetup || menuOpen) return;
      if (settingsOpen) selectMobileTab('inbox');
      else if (searchQuery) {
        clearSearch();
        void reloadConversationList();
      } else if (mobileView === 'thread') {
        closeSender();
        mobileView = 'list';
        (document.activeElement as HTMLElement | null)?.blur();
      } else void hidePanel();
      return;
    }

    if (isModKey(e) && key === 'f') {
      e.preventDefault();
      if (settingsOpen) selectMobileTab('inbox');
      mobileView = 'list';
      focusSearchNonce += 1;
      return;
    }

    if (typing || senderView || quickSwitchOpen || chatsHidden || showSetup) return;

    if (key === '/') {
      e.preventDefault();
      focusSearchNonce += 1;
      return;
    }

    if (key === 'j' || e.key === 'ArrowDown') {
      e.preventDefault();
      moveListFocus(1);
      return;
    }

    if (key === 'k' || e.key === 'ArrowUp') {
      e.preventDefault();
      moveListFocus(-1);
      return;
    }

    if (e.key === 'Enter') {
      const id = listFocusId ?? selectedConversationId;
      if (id && id !== selectedConversationId) {
        e.preventDefault();
        void selectConversation(id);
      }
      return;
    }

    if (key === 'e') {
      e.preventDefault();
      void toggleFocusedArchive();
      return;
    }

    if (key === 'm') {
      e.preventDefault();
      void toggleFocusedMute();
      return;
    }

    if (key === 'u') {
      e.preventDefault();
      void markFocusedUnread();
    }
  }

  $effect(() => {
    setWindowTitleUnread(unreadTotal);
    void updateTrayUnread(unreadTotal);
  });

  // The open filters, chat and half-written replies outlive the window, so the tray can rebuild
  // it without the user losing their place.
  $effect(() => {
    if (!hydrated) return;
    saveUiPlace({
      workspaceId: selectedWorkspace,
      accountId: selectedAccountId,
      conversationId: selectedConversationId,
    });
  });

  $effect(() => {
    const id = selectedConversationId;
    const entry = id && draftsReady ? snapshotDraft(id) : null;
    if (!hydrated || !id || !entry) return;
    untrack(() => {
      if (outbox.busy(id)) return;
      draftStore.set(id, entry);
      refreshDraftLines();
    });
  });

  // Drafts from an older version do not say whose they are until their chat is known.
  $effect(() => {
    const list = conversations;
    if (!draftsReady || !list.length || !accounts.length) return;
    untrack(() => {
      const found = draftStore.identify((id) => {
        const account = accounts.find((a) => a.id === list.find((c) => c.id === id)?.account_id);
        return account && { account_id: account.id, ...(account.connector_id === 'email' ? { email: true } : {}) };
      });
      if (found) refreshDraftLines();
    });
  });

  // Settings are read again for each mail account opened, so a change in Settings applies.
  $effect(() => {
    const accountId = selectedConversation?.account_id;
    if (!accountId || !isEmailAccount(accountId)) return;
    untrack(() => void loadEmailSettings(accountId));
  });

  $effect(() => {
    mailPrefs.remoteImages = appConfig.privacy?.email_remote_images ?? false;
    mailPrefs.imageSenders = appConfig.privacy?.email_image_senders ?? [];
    mailPrefs.undoSeconds = appConfig.email_undo_send_seconds ?? 5;
  });

  $effect(() => {
    if (selectedConversationId && !listFocusId) {
      listFocusId = selectedConversationId;
    }
  });

  onMount(() => {
    const startedAt = performance.now();
    void initTelemetry();
    const measureExtras = () => {
      if (viewerIsWide()) return;
      const screenW = window.screen?.width || window.innerWidth;
      narrowWidth = window.innerWidth < Math.min(900, screenW * 0.6);
    };
    measureExtras();
    const phoneQuery = window.matchMedia('(max-width: 639px)');
    const syncPhone = () => {
      if (!viewerIsWide()) isPhone = phoneQuery.matches;
    };
    syncPhone();
    phoneQuery.addEventListener('change', syncPhone);
    window.addEventListener('resize', measureExtras);
    window.addEventListener('keydown', handleGlobalKeydown);
    const stopRepeatedCommits = dropRepeatedCommit(window);
    mailPrefs.onallowsender = () => {
      const next = {
        ...appConfig,
        privacy: { ...appConfig.privacy, email_image_senders: [...mailPrefs.imageSenders] },
      };
      void saveAppConfig(next).then((saved) => (appConfig = saved)).catch((e) => toast.error(String(e)));
    };
    // The window can be hidden or torn down at any moment: write what is pending first.
    const flushDrafts = () => {
      if (document.visibilityState === 'visible') return;
      parkDraft();
      void draftStore.flush();
    };
    document.addEventListener('visibilitychange', flushDrafts);
    window.addEventListener('pagehide', flushDrafts);
    listConnectors().then((c) => (connectors = c));
    void checkForNewRelease(true);
    const updateTimer = setInterval(() => void checkForNewRelease(false), 6 * 60 * 60 * 1000);
    getAppConfig().then((cfg) => {
      appConfig = cfg;
      applyAppConfig(cfg);
    });

    if (setupOnly) {
      showSetup = true;
    } else {
      const saved = loadUiState();
      selectedWorkspace = saved.workspaceId;
      selectedAccountId = saved.accountId;
      restoreConversationId = saved.conversationId;
      void currentCall()
        .then((call) => {
          if (!call) return;
          const kind = call.status === 'connected' ? 'call.connected' : 'call.ringing';
          // When it connected is not known here, and a wrong duration is worse than none.
          callSession = { ...applyCallEvent(callSession, kind, call, Date.now()), connectedAt: null };
        })
        .catch(() => {});
      // Drafts come first, so restoring the open chat restores what was being written.
      void draftStore.load().then(() => {
        hydrated = true;
        draftsReady = true;
        draftsTick++;
        claimRestored();
        for (const [id, entry] of draftStore.entries()) {
          if (entry.notSent && entry.error) {
            toast.error(`An email was not sent${entry.subject ? `: ${entry.subject}` : ''}. It is still in your drafts.`);
          } else void lookUpSend(id);
        }
        return refresh();
      });
    }
    void markAppReady(Math.round(performance.now() - startedAt));

    const unsub = onShuttleEvent(async (event) => {
      // Login prompts only matter for the account being set up or logged in again right now.
      if (
        event.kind === 'auth.required' &&
        pendingAccountId &&
        (typeof event.payload.account_id !== 'string' || event.payload.account_id === pendingAccountId)
      ) {
        const data = event.payload.qr_data;
        if (typeof data === 'string' && data.length > 0) qrData = data;
        if (typeof event.payload.method === 'string') authMethod = event.payload.method;
        if (event.payload.method === 'qr_link' && typeof event.payload.url === 'string') qrLink = event.payload.url;
        authMessage = typeof event.payload.message === 'string' ? event.payload.message : null;
        connecting = true;
      }
      const forPendingSetup = !!pendingAccountId && event.payload.account_id === pendingAccountId;
      if (event.kind === 'account.error' && forPendingSetup) {
        setupError = typeof event.payload.message === 'string' ? event.payload.message : 'Connection failed';
        connecting = false;
      }
      if (event.kind === 'account.session.alert') {
        // Another client used this account's keys, or the network ended the login. Keep one
        // banner per account: a fighting duplicate session can fire the same warning repeatedly.
        const accountId = typeof event.payload.account_id === 'string' ? event.payload.account_id : '';
        const message = typeof event.payload.message === 'string' ? event.payload.message : '';
        const alert = typeof event.payload.alert === 'string' ? event.payload.alert : 'session';
        if (accountId) {
          sessionAlerts = [
            { accountId, alert, message },
            ...sessionAlerts.filter((a) => a.accountId !== accountId),
          ];
        }
      }
      if (event.kind === 'media.downloaded' || event.kind === 'media.social') {
        const msg = event.payload.message as Message | undefined;
        if (msg && selectedConversationId === msg.conversation_id) {
          messages = messages.map((m) => (m.id === msg.id ? msg : m));
        }
      }
      if (event.kind === 'media.purged' || event.kind === 'media.thumbnails') {
        // Retention reset some messages' media (or previews arrived): reload the open thread.
        const accountsHit = event.payload.accounts as string[] | undefined;
        const open = selectedConversation;
        const touched =
          event.kind === 'media.thumbnails'
            ? event.payload.account_id === open?.account_id
            : !!open && (accountsHit ?? []).includes(open.account_id);
        if (open && touched) {
          refreshWindow(open.id).catch(() => {});
        }
      }
      if (event.kind === 'avatar.updated') {
        const convId = event.payload.conversation_id;
        const data = event.payload.avatar_data;
        if (typeof convId === 'string') {
          conversations = conversations.map((c) =>
            c.id === convId
              ? { ...c, metadata: { ...c.metadata, avatar_data: data } }
              : c
          );
          noteLocalListChange();
        }
      }
      if (event.kind === 'status.feed') {
        const accountId =
          typeof event.payload.account_id === 'string' ? event.payload.account_id : undefined;
        const items = event.payload.items as StatusItem[] | undefined;
        const upsert = event.payload.upsert as StatusItem | undefined;
        // A successful empty snapshot clears expired statuses for this account.
        if (Array.isArray(items)) {
          const stamped = items.map((item) => ({
            ...item,
            account_id: item.account_id ?? accountId,
          }));
          if (accountId) {
            statusFeed = [
              ...stamped,
              ...statusFeed.filter((s) => s.account_id && s.account_id !== accountId),
            ];
          } else {
            statusFeed = stamped;
          }
        }
        if (Array.isArray(items)) void loadStatusPreviews(accountId, items);
        if (upsert?.sender_id) {
          void loadStatusPreviews(accountId, [upsert]);
          const upsertAccountId = upsert.account_id ?? accountId;
          const prev = statusFeed.find((s) => s.sender_id === upsert.sender_id && s.account_id === upsertAccountId);
          const incomingId = upsert.posts?.[0]?.id;
          const nextCount = (prev?.count ?? 0) + (incomingId && prev?.posts?.some((p) => p.id === incomingId) ? 0 : 1);
          const posts = [...(prev?.posts ?? [])];
          if (upsert.posts?.[0]) {
            const p = upsert.posts[0];
            if (p.id && !posts.some((x) => x.id === p.id)) posts.push(p);
          } else if (upsert.media_type || upsert.preview) {
            posts.push({
              id: '',
              media_type: upsert.media_type || 'text',
              text: upsert.preview || '',
              timestamp: upsert.timestamp,
            });
          }
          statusFeed = [
            {
              ...upsert,
              account_id: upsert.account_id ?? accountId ?? prev?.account_id,
              count: nextCount,
              posts: posts.length ? posts : prev?.posts,
            },
            ...statusFeed.filter((s) => s.sender_id !== upsert.sender_id || s.account_id !== upsertAccountId),
          ];
        }
      }
      if (event.kind === 'status.media') {
        const accountId = event.payload.account_id;
        const messageId = event.payload.message_id;
        const path = event.payload.media_path;
        const err = event.payload.error;
        if (typeof accountId !== 'string' || typeof messageId !== 'string') {
          // ignore
        } else {
          const key = statusMediaKey(accountId, messageId);
          if (typeof err === 'string' && err) {
            resolveStatusMediaWaiters(key, null);
          } else if (typeof path === 'string' && path) {
            try {
              const url = await readMessageMedia(path);
              statusMediaCache.set(key, url);
              statusThumbs[key] = url;
              resolveStatusMediaWaiters(key, url);
            } catch {
              resolveStatusMediaWaiters(key, null);
            }
          } else {
            resolveStatusMediaWaiters(key, null);
          }
        }
      }
      if (event.kind === 'account.mail_folders') {
        const accountId = event.payload.account_id;
        const folders = event.payload.folders;
        if (typeof accountId === 'string' && Array.isArray(folders)) {
          accounts = accounts.map((a) =>
            a.id === accountId ? { ...a, metadata: { ...a.metadata, mail_folders: folders } } : a
          );
          if (!folderExplicit && (!selectedAccountId || accountId === selectedAccountId)) {
            if (selectedAccountId === accountId) {
              selectedFolderId = mailInboxFolderId(accounts.find((a) => a.id === accountId));
            }
            scheduleInboxReload();
          }
        }
      }
      if (event.kind === 'account.folders') {
        const accountId = event.payload.account_id;
        const folders = event.payload.folders;
        if (typeof accountId === 'string' && Array.isArray(folders)) {
          accounts = accounts.map((a) => (a.id === accountId ? { ...a, metadata: { ...a.metadata, folders } } : a));
        }
      }
      if (event.kind === 'folder.synced' && selectedFolderId) {
        if (event.payload.folder_id === selectedFolderId) scheduleInboxReload();
      }
      if (event.kind === 'account.avatar') {
        const accountId = event.payload.account_id;
        const data = event.payload.avatar_data;
        if (typeof accountId === 'string' && typeof data === 'string' && data.length > 8) {
          accounts = accounts.map((a) =>
            a.id === accountId ? { ...a, metadata: { ...a.metadata, avatar_data: data } } : a
          );
        }
      }
      if (event.kind === 'message.received' || event.kind === 'message.sent') {
        scheduleUnreadCounts();
        applyPushedMessage(event.payload);
      }
      if (event.kind === 'message.updated') {
        const msg = event.payload.message as Message | undefined;
        const convId = event.payload.conversation_id ?? msg?.conversation_id;
        if (msg?.direction === 'outbound') settleRow(msg);
        if (msg && convId === selectedConversationId) {
          upsertMessage(msg);
          if (
            msg.status === 'failed' &&
            msg.direction === 'outbound' &&
            msg.conversation_id === selectedConversationId &&
            connectorForAccount(selectedConversation?.account_id) === 'email' &&
            !outgoing[msg.conversation_id] &&
            !draft.trim()
          ) {
            const html = msg.metadata?.email_html;
            draft =
              typeof html === 'string' && html.trim()
                ? sanitizeComposeHtml(html, !imagesAllowed(msg))
                : plainTextToEmailHtml(msg.body);
            const subject = msg.metadata?.email_subject;
            if (typeof subject === 'string' && subject.trim()) draftSubject = subject;
            extra = {
              ...extra,
              sendId: msg.id,
              notSent: undefined,
              sentAs: sentForm({ body: draft, subject: draftSubject }),
              uncertain: msg.metadata?.email_send_uncertain === true,
            };
          }
        }
      }
      if (event.kind === 'message.reactions') {
        applyReactionUpdates(event.payload);
      }
      if (event.kind === 'message.removed') {
        const messageId = event.payload.message_id;
        // The sent copy that already synced took the place of the row a draft points at.
        for (const [id, entry] of draftStore.entries()) if (entry.sendId === messageId) void lookUpSend(id);
        if (
          typeof messageId === 'string' &&
          event.payload.conversation_id === selectedConversationId &&
          messages.some((m) => m.id === messageId)
        ) {
          messages = messages.filter((m) => m.id !== messageId);
        }
      }
      if (event.kind === 'conversation.updated') {
        scheduleUnreadCounts();
        const conv = event.payload.conversation as Conversation | undefined;
        if (conv) {
          patchConversation(conv);
          if (senderDetails?.conversation?.id === conv.id) senderDetails = { ...senderDetails, conversation: conv };
        }
        if (typeof event.payload.unread_total === 'number') unreadTotal = event.payload.unread_total;
      }
      if (event.kind === 'conversation.removed') {
        scheduleUnreadCounts();
        const convId = event.payload.conversation_id;
        const intoId = event.payload.into_conversation_id;
        if (typeof convId === 'string') {
          // Before the list forgets the chat, while its draft can still be read.
          if (typeof intoId === 'string' && intoId) {
            movedChats.set(convId, intoId);
            moveDrafts();
          } else {
            draftStore.set(convId, null);
          }
          conversations = conversations.filter((c) => c.id !== convId);
          noteLocalListChange();
          if (listFocusId === convId) listFocusId = null;
          if (selectedConversationId === convId) {
            if (typeof intoId === 'string' && intoId) {
              selectedConversationId = null;
              await selectConversation(intoId);
            } else {
              selectedConversationId = null;
              messages = [];
              mobileView = 'list';
            }
          }
        }
      }
      if (event.kind === 'contact.profile') {
        if (senderView && event.payload.account_id === senderView.accountId &&
            (event.payload.remote_id === senderChat?.remote_id || event.payload.remote_id === senderView.senderId ||
             event.payload.remote_id === senderView.phoneJid)) {
          refreshedSenderProfile = event.payload.profile as ContactProfile;
        }
        await refresh();
      }
      if (event.kind.startsWith('call.')) {
        const call = event.payload as unknown as CallState;
        if (event.kind === 'call.error' && call?.message) toast.error(call.message);
        if (call) callSession = applyCallEvent(callSession, event.kind, call, Date.now());
      }
      if (event.kind === 'chat.synced') {
        const remote = event.payload.remote_id;
        const accountId = event.payload.account_id;
        const from = conversations.find((c) => c.account_id === accountId && c.remote_id === remote);
        if (from) {
          if (event.payload.has_more === true) remoteOlder.add(from.id);
          else remoteOlder.delete(from.id);
        }
        const conv = conversations.find((c) => c.id === selectedConversationId);
        if (
          selectedConversationId &&
          conv &&
          (typeof accountId !== 'string' || conv.account_id === accountId) &&
          (typeof remote !== 'string' || !remote || conv.remote_id === remote)
        ) {
          const asked = awaitingOlder?.chat === conv.id;
          if (asked) stopAwaitingOlder();
          await refreshWindow(conv.id);
          // What arrived may lie above the rows on screen, which the refresh does not reach.
          if (selectedConversationId === conv.id && messages.length) {
            hasOlder = true;
            if (asked) await loadOlder(true);
          }
        }
      }
      if (event.kind === 'history.state') {
        const { account_id: accountId, remote_id: remote, state, error } = event.payload as Record<string, unknown>;
        if (typeof accountId === 'string') {
          if (typeof remote === 'string') encryptedChats.add(`${accountId}:${remote}`);
          const before = histories[accountId]?.state;
          const next = typeof state === 'string' ? state : '';
          if (before !== next || typeof error === 'string') {
            histories[accountId] = { state: next, error: typeof error === 'string' ? error : undefined };
          }
          const conv = selectedConversation;
          if (before === 'locked' && next === 'open' && conv?.account_id === accountId) {
            toast.info('Older messages unlocked');
            syncConversation(accountId, conv.id).catch(() => {});
          }
        }
      }
      if (
        event.kind === 'history.sync.completed' ||
        event.kind === 'inbox.catchup' ||
        event.kind === 'contacts.synced'
      ) {
        scheduleInboxReload();
      }
      if (event.kind === 'reminder.fired' || event.kind === 'scheduled_message.sent') {
        await refresh();
      }
      if (event.kind === 'account.connected' || event.kind === 'account.status') {
        const connected = event.kind === 'account.connected' || event.payload.status === 'connected';
        // Only the account being set up may finish the dialog; others connect in the background.
        if (connected && forPendingSetup && pendingAccountId) {
          const id = pendingAccountId;
          const identity = setupIdentity;
          connecting = false;
          showSetup = false;
          pendingAccountId = null;
          relogin = null;
          setupIdentity = null;
          qrData = null;
          qrLink = null;
          try {
            if (identity) await updateAccount(id, identity);
          } catch (e) {
            toast.error(e instanceof Error ? e.message : String(e));
          }
          accounts = await listAccounts();
          toast.info(`${accounts.find((a) => a.id === id)?.name ?? 'Account'} is connected`);
        } else {
          accounts = await listAccounts();
        }
        if (connected) await refresh();
      }
    });

    return () => {
      phoneQuery.removeEventListener('change', syncPhone);
      window.removeEventListener('resize', measureExtras);
      window.removeEventListener('keydown', handleGlobalKeydown);
      stopRepeatedCommits();
      clearInterval(updateTimer);
      window.clearTimeout(inboxReloadTimer);
      window.clearTimeout(unreadCountsTimer);
      window.clearTimeout(profileTimer);
      window.clearTimeout(draftsTickTimer);
      document.removeEventListener('visibilitychange', flushDrafts);
      window.removeEventListener('pagehide', flushDrafts);
      mailPrefs.onallowsender = null;
      void draftStore.flush();
      unsub.then((fn) => fn());
    };
  });
</script>

{#snippet updatesHome()}
  <UpdatesHome
    statuses={visibleStatuses}
    channels={channelConversations}
    {conversations}
    {accounts}
    showNetwork={!selectedAccountId}
    datetimeFormat={appConfig.appearance.datetime_format || '12h_full'}
    {channelColor}
    {statusThumb}
    onstatus={openStatusViewer}
    onselect={selectConversation}
    oncontext={convMenu}
    showHint={!isPhone}
  />
{/snippet}

<div class="app" class:hidden={setupOnly}>
  {#if sendError}
    <div class="send-error" role="alert">
      <span>Couldn’t send: {sendError}</span>
      <button type="button" onclick={() => (sendError = null)} aria-label="Dismiss">×</button>
    </div>
  {/if}
  {#if updateNoticeOpen && availableUpdate}
    <UpdateNotice
      update={availableUpdate}
      onview={() => {
        updateNoticeOpen = false;
        selectMobileTab('settings');
      }}
      onclose={() => (updateNoticeOpen = false)}
    />
  {/if}
  <div class="sidebar-wrap" class:hidden-mobile={mobileView === 'thread'}>
    <Sidebar
      accounts={accountsForRail}
      selected={selectedAccountId}
      onselect={selectAccount}
      onadd={() => (showSetup = true)}
      {unreadTotal}
      {unreadCounts}
      {mobileTab}
      settingsActive={settingsOpen}
      updateAvailable={!!availableUpdate}
      ontabchange={selectMobileTab}
      onsettings={() => {
        updateNoticeOpen = false;
        selectMobileTab('settings');
      }}
      onaccountmenu={accountMenu}
    />
  </div>

  <main class="main" class:mobile-thread={mobileView === 'thread'}>
    <div class="list-pane" class:hidden-mobile={mobileView === 'thread' || chatsHidden} class:hidden={chatsHidden}>
      <div class="org-filters" class:has-filters={showWorkspaceFilter || showPriorityFilter}>
        {#if showWorkspaceFilter}
          <select
            value={selectedWorkspace ?? ''}
            onchange={(e) => {
              selectedWorkspace = e.currentTarget.value || null;
              refresh();
            }}
          >
            <option value="">All workspaces</option>
            {#each workspaces as ws (ws.id)}
              <option value={ws.id}>{ws.name}</option>
            {/each}
          </select>
        {/if}
        {#if showPriorityFilter}
          <select
            value={selectedPriority ?? ''}
            onchange={(e) => {
              selectedPriority = e.currentTarget.value || null;
              refresh();
            }}
          >
            <option value="">All priorities</option>
            {#each priorityGroups as g (g.id)}
              <option value={g.id}>{g.name}</option>
            {/each}
          </select>
        {/if}
      </div>
      {#if signedOutAccount}
        <div class="relogin-banner" role="status">
          <span>{signedOutAccount.name} is signed out.</span>
          <button type="button" onclick={() => startRelogin(signedOutAccount)}>Log in again</button>
        </div>
      {/if}
      {#each sessionAlerts as alert (alert.accountId)}
        <div class="session-alert" role="alert">
          <span>
            <strong>{accountName(alert.accountId)}</strong>
            {alert.message}
          </span>
          <div class="session-alert-actions">
            <button
              type="button"
              onclick={(e) => {
                // The popover opens beside this button, the element that launched it.
                signOutAnchor = e.currentTarget;
                signOutAccount = accounts.find((a) => a.id === alert.accountId) ?? null;
              }}
            >
              Sign out everywhere
            </button>
            <button type="button" class="dismiss" onclick={() => dismissSessionAlert(alert.accountId)}>
              Dismiss
            </button>
          </div>
        </div>
      {/each}
      <ConversationList
        {conversations}
        drafts={listDrafts}
        {accounts}
        {unreadCounts}
        selectedAccountId={selectedAccountId}
        {selectedNetworks}
        ontogglenetwork={toggleNetwork}
        onpicknetwork={(id) => void toggleNetwork(id, true)}
        onnetworkmenu={networkMenu}
        {mutedNetworks}
        notificationsOn={appConfig.notifications.enabled}
        onnotifications={(enabled) => void persistConfig({ ...appConfig, notifications: { ...appConfig.notifications, enabled } })}
        selectedId={selectedConversationId}
        {searchQuery}
        searchFiltered={!!listAccountIds}
        {searchAll}
        {searchNameHits}
        {searchStage}
        {searchError}
        {searchMessageHits}
        onsearchname={openSearchName}
        onsearchsubmit={submitSearch}
        hasMore={listHasMore}
        loadingMore={listLoadingMore}
        onloadmore={loadMoreConversations}
        onsearch={handleSearch}
        onsearchall={toggleSearchAll}
        onsearchhit={jumpToSearchHit}
        onselect={(id) => void openFromList(id)}
        onsettings={() => selectMobileTab('settings')}
        onaddaccount={() => (showSetup = true)}
        onstartchat={openStartedChat}
        onaccountselect={selectAccount}
        showArchived={showArchived}
        onarchivedtoggle={toggleArchived}
        onrefresh={refresh}
        oncompose={() => {}}
        oncomposeemail={(accountId) => void newEmail(accountId)}
        oncontext={convMenu}
        {channelColor}
        datetimeFormat={appConfig.appearance.datetime_format || '12h_full'}
        {focusSearchNonce}
        highlightId={listFocusId}
        updates={isPhone && hasUpdates ? updatesHome : undefined}
        folders={accountFolders}
        {mailFolders}
        selectedFolderId={selectedFolderId}
        onfolderselect={selectFolder}
      />
    </div>

    {#if settingsOpen}
      <button class="settings-back" type="button" onclick={() => selectMobileTab('inbox')}>
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="m15 18-6-6 6-6"/></svg>
        Messages
      </button>
    {/if}
    <div class="settings-pane" class:visible={settingsOpen} class:hidden-mobile={!settingsOpen || mobileView === 'thread'}>
      <SettingsPanel
        {accounts}
        {connectors}
        {conversations}
        {forwardRules}
        {scheduledMessages}
        {workspaces}
        {priorityGroups}
        config={appConfig}
        focus={settingsFocus}
        onadd={() => (showSetup = true)}
        onconfig={persistConfig}
        onapikey={persistApiKey}
        onaccount={handleAccount}
        onaccountmove={async (id, direction) => {
          const ids = accounts.map((a) => a.id);
          const from = ids.indexOf(id);
          const to = from + direction;
          if (from < 0 || to < 0 || to >= ids.length) return;
          [ids[from], ids[to]] = [ids[to], ids[from]];
          await reorderAccounts(ids);
          await refresh();
        }}
        onaccountpatch={async (id, patch) => {
          await updateAccount(id, patch);
          await refresh();
        }}
        onworkspace={async (name: string) => {
          await createWorkspace(name);
          workspaces = await listWorkspaces();
        }}
        ondeleteworkspace={async (id: string) => {
          await deleteWorkspace(id);
          workspaces = await listWorkspaces();
          await refresh();
        }}
        oncreatepriority={async (name: string) => {
          await createPriorityGroup(name);
          priorityGroups = await listPriorityGroups();
        }}
        ondeletepriority={async (id: string) => {
          await deletePriorityGroup(id);
          priorityGroups = await listPriorityGroups();
          if (selectedPriority === id) {
            selectedPriority = null;
            await refresh();
          }
        }}
        oncreateforwardrule={async (draft: ForwardRuleDraft) => {
          await createForwardRule(draft);
          forwardRules = await listForwardRules();
        }}
        ontoggleforwardrule={async (id: string, enabled: boolean) => {
          await updateForwardRule(id, { enabled });
          forwardRules = await listForwardRules();
        }}
        ondeleteforwardrule={async (id: string) => {
          await deleteForwardRule(id);
          forwardRules = await listForwardRules();
        }}
        ondeletescheduled={async (id: string) => {
          await deleteScheduledMessage(id);
          scheduledMessages = await listScheduledMessages();
        }}
        onexportbackup={async (
          path: string,
          password: string,
          includeMessages: boolean,
          includeMedia: boolean
        ) => {
          if (!path.trim() || !password) throw new Error('Export path and password are required.');
          await exportBackup(path.trim(), password, includeMessages, includeMedia);
        }}
        onrestorebackup={async (path: string, password: string) => {
          if (!path.trim() || !password) throw new Error('Restore path and password are required.');
          await restoreBackup(path.trim(), password);
        }}
        onaccountmenu={accountMenu}
        onrelogin={startRelogin}
        onsignout={(account, anchor) => {
          signOutAnchor = anchor;
          signOutAccount = account;
        }}
      />
    </div>


    <div class="thread-pane" class:hidden-mobile={mobileView === 'list' || chatsHidden} class:hidden={chatsHidden} class:extras-top={extrasTop}>
      {#if !selectedConversation && !isPhone && hasUpdates}
        {@render updatesHome()}
      {:else}
      <ThreadView
        bind:this={threadView}
        conversation={selectedConversation}
        {messages}
        {unreadStart}
        loading={messagesLoading}
        hasolder={hasOlder || (!!selectedConversationId && remoteOlder.has(selectedConversationId))}
        historylock={historyLock}
        hasnewer={hasNewer}
        loadingolder={loadingOlder}
        onloadolder={() => void loadOlder()}
        onloadnewer={loadNewer}
        {accounts}
        {draft}
        {draftSubject}
        ondraft={(v) => (draft = v)}
        ondraftsubject={(v) => (draftSubject = v)}
        onsend={handleSend}
        onsendemail={handleSendEmail}
        onsendattachment={handleSendAttachment}
        onretry={handleRetryMessage}
        onsendlater={handleSendLater}
        {replyingTo}
        {replyingToAll}
        {emailCompose}
        onundodiscard={discarded && discarded.id === selectedConversationId ? undoDiscard : null}
        oncancelreply={cancelReplyEmail}
        ondiscardemail={discardEmail}
        onreplyemail={replyEmail}
        onreplyallemail={replyAllEmail}
        onforwardemail={forwardEmail}
        onjumptomessage={jumpToMessage}
        showBack={mobileView === 'thread'}
        onback={() => { closeSender(); mobileView = 'list'; }}
        onviewsender={(msg, anchor) => void viewSender(msg, anchor, anchor.getBoundingClientRect())}
        onheaderclick={() => (contactView = true)}
        onstartcall={handleStartCall}
        {connectors}
        onmsgmenu={msgMenu}
        {translations}
        onstartchat={openStartedChat}
        ondismisstranslation={(id) => (translations = Object.fromEntries(Object.entries(translations).filter(([k]) => k !== id)))}
        onselectionaction={runSelectionAction}
        ontextmenu={textMenu}
        ontogglepanel={() => (panelOpen = !panelOpen)}
        {panelOpen}
        channelColor={selectedConversation
          ? channelColor(accounts.find((a) => a.id === selectedConversation.account_id)?.connector_id ?? '')
          : undefined}
      />
      {/if}
      {#if panelOpen && selectedConversation}
        <ChatPanel
          conversation={selectedConversation}
          {scheduledMessages}
          placement={extrasTop ? 'top' : 'side'}
          {noteDraftRef}
          onnotedraftdone={() => (noteDraftRef = null)}
          onjumptomessage={jumpToMessage}
          onupdated={refresh}
        />
      {/if}
    </div>
  </main>
</div>

{#if signOutAccount && signOutAnchor}
  <SignOutEverywhere
    anchor={signOutAnchor}
    account={signOutAccount}
    onclose={() => {
      signOutAccount = null;
      signOutAnchor = null;
    }}
    ondone={() => {
      const id = signOutAccount?.id;
      if (id) void finishedSignOut(id);
    }}
  />
{/if}

<ContextMenu
  open={menuOpen}
  x={menuX}
  y={menuY}
  items={menuItems}
  onclose={() => (menuOpen = false)}
  onselect={(id) => menuAction(id)}
/>

<StatusViewer
  open={statusViewerOpen}
  feed={visibleStatuses}
  startSenderId={statusViewerStartId}
  startAccountId={statusViewerAccountId}
  {conversations}
  onclose={() => (statusViewerOpen = false)}
  requestMedia={requestStatusMedia}
  resolveThumb={resolveStatusThumb}
/>

{#if forwardSources.length && selectedConversation}
  <ForwardModal
    sources={forwardSources}
    sourceConversationId={selectedConversation.id}
    {accounts}
    onclose={() => (forwardSources = [])}
    onsent={async () => {
      forwardSources = [];
      threadView?.cancelSelection();
      await refresh();
      if (selectedConversation) await loadMessages(selectedConversation.id);
    }}
  />
{/if}

{#if deleteTargets.length}
  {@const actions = actionsFor(selectedConversation)}
  <DeleteMessagesDialog
    count={deleteTargets.length}
    everyone={deleteTargets.some((m) => offeredActions(actions, m).deleteForEveryone)}
    onchoose={chooseDelete}
    oncancel={() => (deleteTargets = [])}
  />
{/if}

{#if editingMessage}
  <EditMessageDialog original={editingMessage.body} onsave={saveEdit} oncancel={() => (editingMessage = null)} />
{/if}

{#if reactPicker}
  {@const target = reactPicker}
  <div class="react-picker-backdrop" onclick={() => (reactPicker = null)} role="presentation">
    <div
      class="react-picker"
      style="left:{Math.max(8, Math.min(target.x, window.innerWidth - 316))}px;top:{Math.max(8, Math.min(target.y, window.innerHeight - 336))}px"
      role="dialog"
      tabindex="-1"
      aria-label="Choose a reaction"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => e.key === 'Escape' && (reactPicker = null)}
    >
      <EmojiPickerPop
        onpick={(emoji) => {
          const msg = target.msg;
          reactPicker = null;
          void react(msg, emoji);
        }}
      />
    </div>
  </div>
{/if}

<RemindModal
  open={remindOpen}
  initialNote={remindNoteSeed}
  onclose={() => {
    remindOpen = false;
    remindNoteSeed = '';
  }}
  onsubmit={submitReminder}
/>

<ContactDetails
  open={contactView}
  conversation={selectedConversation}
  {accounts}
  {connectors}
  {workspaces}
  {priorityGroups}
  onclose={() => (contactView = false)}
  onupdated={refresh}
  onstartcall={handleStartCall}
/>

{#if senderView && senderView.groupId === selectedConversationId}
  <SenderProfile
    anchor={senderView.anchor}
    rect={senderView.rect}
    name={senderTitle}
    avatar={senderAvatar}
    phone={senderPhone}
    profile={senderProfile}
    busy={senderBusy}
    error={senderError}
    onmessage={messageSender}
    onclose={closeSender}
  />
{/if}

<CallPanel
  call={activeCall}
  carriesVideo={activeCallCarriesVideo}
  connectedAt={callSession.connectedAt}
  endedAt={callSession.endedAt}
  ended={callSession.endedAt !== null}
  endedStatus={callSession.endedStatus}
  onclose={dismissCallSummary}
/>

<IncomingCallCard
  call={incomingCall}
  onanswer={answerIncomingCall}
  onclose={(closed) => {
    callSession = takeIncoming(callSession, closed);
  }}
/>

<QuickSwitch
  open={quickSwitchOpen}
  {conversations}
  {accounts}
  {workspaces}
  onclose={() => (quickSwitchOpen = false)}
  onpickConversation={async (id) => {
    quickSwitchOpen = false;
    await selectConversation(id);
  }}
  onpickAccount={async (id) => {
    quickSwitchOpen = false;
    await selectAccount(id);
  }}
  onpickWorkspace={async (id) => {
    quickSwitchOpen = false;
    selectedWorkspace = id;
    await refresh();
  }}
/>

{#if paintingChat}
  {@const chat = paintingChat}
  {@const network = accounts.find((a) => a.id === chat.account_id)?.connector_id ?? ''}
  <ChatBackgroundDialog
    current={ownLook(chat.metadata)}
    fallback={chatLook({ theme: chat.metadata?.theme })}
    netColor={CONNECTOR_COLORS[network] ?? '#5b7bb0'}
    app={connectors.find((k) => k.id === network)?.name ?? 'the app'}
    resolve={async (path) => (path.startsWith('data:') ? path : resolveThumbUrl(path))}
    oncancel={() => (paintingChat = null)}
    onsave={async (choice) => {
      await setChatBackground(chat.id, choice);
      paintingChat = null;
      await refresh();
    }}
  />
{/if}
{#if namingChat}
  {@const chat = namingChat}
  <NicknameDialog
    original={chat.network_title ?? chat.title}
    nickname={chat.nickname ?? ''}
    app={connectors.find((k) => k.id === accounts.find((a) => a.id === chat.account_id)?.connector_id)?.name ?? 'the app'}
    oncancel={() => (namingChat = null)}
    onsave={async (nickname) => {
      const id = chat.id;
      namingChat = null;
      await updateConversation(id, { nickname });
      await refresh();
    }}
  />
{/if}
{#if editingAccount}
  <div class="account-edit-backdrop" role="presentation">
    <form class="account-edit" onsubmit={async (e) => { e.preventDefault(); if (!editingAccount || !editAccountName.trim()) return; await updateAccount(editingAccount.id, { name: editAccountName.trim(), accent_color: editAccountColor }); editingAccount = null; await refresh(); }}>
      <h2>Edit account</h2>
      <label>Account name <input bind:value={editAccountName} required /></label>
      <label>Account accent colour <input type="color" bind:value={editAccountColor} /></label>
      <div><button type="button" onclick={() => editingAccount = null}>Cancel</button> <button type="submit">Save</button></div>
    </form>
  </div>
{/if}

<AccountSetup
  open={showSetup || setupOnly}
  standalone={setupOnly}
  {connectors}
  {connecting}
  {qrData}
  {qrLink}
  {authMethod}
  {authMessage}
  errorMessage={setupError}
  onclose={() => {
    if (!setupOnly) {
      showSetup = false;
      void discardPendingSetup();
    }
  }}
  oncancel={() => void discardPendingSetup()}
  {accounts}
  onidentity={(name, accent_color) => (setupIdentity = { name, accent_color })}
  {relogin}
  onrelogin={handleRelogin}
  oncreate={handleCreateAccount}
  onsubmit={handleSubmitAuth}
/>

<style>
  .account-edit-backdrop { position: fixed; inset: 0; z-index: 100; background: #0008; display: grid; place-items: center; }
  .account-edit { background: var(--bg-panel); color: var(--text); padding: 24px; border-radius: 12px; display: grid; gap: 14px; min-width: 280px; }
  .account-edit label { display: grid; gap: 6px; }
  .account-edit input:not([type="color"]) { padding: 8px; }
  .app {
    display: flex;
    flex: 1 1 auto;
    flex-direction: row;
    flex-wrap: nowrap;
    align-items: stretch;
    width: 100%;
    height: 100%;
    min-height: 0;
    overflow: hidden;
    background: var(--bg-main);
    position: relative;
  }
  .send-error {
    position: absolute;
    top: 10px;
    left: 50%;
    transform: translateX(-50%);
    z-index: 50;
    display: flex;
    align-items: center;
    gap: 10px;
    max-width: min(520px, calc(100vw - 24px));
    padding: 8px 10px 8px 12px;
    border-radius: var(--radius-md);
    background: color-mix(in oklch, var(--destructive, #ef4444) 16%, var(--bg-panel));
    border: 1px solid color-mix(in oklch, var(--destructive, #ef4444) 45%, var(--border));
    color: var(--text);
    box-shadow: var(--shadow-md);
    font-size: 13px;
  }
  .send-error button {
    border: none;
    background: transparent;
    color: var(--text-muted);
    font-size: 18px;
    line-height: 1;
    cursor: pointer;
    padding: 0 4px;
  }
  .app.hidden {
    visibility: hidden;
    pointer-events: none;
    position: absolute;
    width: 0;
    height: 0;
    overflow: hidden;
  }
  .main {
    flex: 1 1 0;
    display: flex;
    flex-direction: row;
    align-items: stretch;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  .list-pane {
    display: flex;
    flex-direction: column;
    flex: 0 0 var(--list-width);
    width: var(--list-width);
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  .list-pane :global(.conv-list) {
    flex: 1 1 auto;
    width: 100%;
    min-width: 0;
    max-width: none;
    min-height: 0;
    height: auto;
  }
  .thread-pane, .settings-pane {
    display: flex;
    flex-direction: column;
    flex: 1 1 0;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  .thread-pane { flex-direction: row; }
  .thread-pane :global(.thread) {
    flex: 1;
    min-width: 0;
    min-height: 0;
  }
  .sidebar-wrap :global(.sidebar) {
    width: 100%;
    min-width: 0;
    height: 100%;
    max-height: 100%;
  }
  .thread-pane.extras-top { flex-direction: column; }
  .thread-pane.extras-top :global(.thread) {
    flex: 1;
    min-height: 0;
  }
  .thread-pane.extras-top :global(.panel) {
    order: -1;
  }
  .list-pane.hidden, .thread-pane.hidden { display: none; }
  .settings-pane {
    display: none;
    flex: 1;
    background: var(--bg-panel);
    border-right: 1px solid var(--border-subtle);
  }
  .settings-pane.visible { display: flex; }
  .calendar-pane {
    display: flex;
    flex: 1 1 0;
    grid-column: 1 / -1;
    grid-row: 1;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  .relogin-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    margin: 10px 12px 0;
    padding: 8px 10px;
    border-radius: 10px;
    font-size: 13px;
    background: color-mix(in srgb, var(--accent, #c8643f) 14%, transparent);
  }
  .relogin-banner button {
    flex-shrink: 0;
    border: 0;
    border-radius: 8px;
    padding: 5px 10px;
    font: inherit;
    font-weight: 600;
    color: #fff;
    background: var(--accent, #c8643f);
    cursor: pointer;
  }
  .session-alert {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin: 10px 12px 0;
    padding: 8px 10px;
    border-radius: 10px;
    border-left: 3px solid #f59e0b;
    font-size: 13px;
    line-height: 1.4;
    background: color-mix(in srgb, #f59e0b 14%, transparent);
  }
  .session-alert-actions {
    display: flex;
    gap: 6px;
    justify-content: flex-end;
  }
  .session-alert button {
    flex-shrink: 0;
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 5px 10px;
    font: inherit;
    color: inherit;
    background: transparent;
    cursor: pointer;
  }
  .session-alert button.dismiss {
    border-color: transparent;
    opacity: 0.7;
  }

  .org-filters {
    display: none;
    gap: 8px;
    padding: 10px 12px 0;
    background: var(--bg-panel);
  }
  .org-filters.has-filters {
    display: flex;
  }
  .org-filters select {
    flex: 1;
    padding: 6px 28px 6px 8px;
    font: inherit;
  }
  .sidebar-wrap {
    display: flex;
    flex: 0 0 var(--rail-width);
    width: var(--rail-width);
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  .react-picker-backdrop {
    position: fixed;
    inset: 0;
    z-index: 82;
  }
  .react-picker {
    position: fixed;
    background: var(--bg-panel);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-md);
    overflow: hidden;
  }
  @media (min-width: 640px) {
    .app {
      display: grid;
      grid-template-columns: var(--rail-width) minmax(0, 1fr);
      grid-template-rows: minmax(0, 1fr);
      height: 100%;
      min-height: 0;
    }
    .sidebar-wrap {
      grid-column: 1;
      grid-row: 1;
      order: 0;
      flex: none;
      width: var(--rail-width);
      height: 100%;
      min-height: 0;
      max-height: 100%;
    }
    .main {
      grid-column: 2;
      grid-row: 1;
      display: grid;
      grid-template-columns: var(--list-width) minmax(0, 1fr);
      grid-template-rows: minmax(0, 1fr);
      flex: none;
      width: auto;
      height: 100%;
      min-width: 0;
      min-height: 0;
    }
    .list-pane {
      grid-column: 1;
      grid-row: 1;
      flex: none;
      width: auto;
      height: 100%;
      min-height: 0;
    }
    .thread-pane {
      grid-column: 2;
      grid-row: 1;
      flex: none;
      width: auto;
      height: 100%;
      min-height: 0;
      flex-direction: row;
    }
    .settings-pane.visible {
      grid-column: 1 / -1;
      grid-row: 1;
      height: 100%;
      min-height: 0;
    }
  }

  @media (max-width: 639px) {
    .app { flex-direction: column; }
    .sidebar-wrap {
      order: 2;
      flex: 0 0 auto;
      width: 100%;
    }
    .main {
      order: 1;
      flex: 1 1 0;
      min-height: 0;
      width: 100%;
    }
    .list-pane, .thread-pane, .settings-pane {
      flex: 1 1 0;
      width: 100%;
      min-height: 0;
    }
    .thread-pane { flex-direction: column; }
    .settings-pane { max-width: none; border-right: none; }
    .hidden-mobile { display: none !important; }
    .sidebar-wrap.hidden-mobile { display: none; }
  }

  .settings-back { display: flex; align-items: center; gap: 6px; flex: none; padding: 12px 14px; border: 0; position: relative; z-index: 3; align-self: flex-start; margin-bottom: -44px; height: 44px; background: none; color: var(--text); font: inherit; font-weight: 600; cursor: pointer; }
  .settings-back:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
  @media (max-width: 639px) {
    .sidebar-wrap { display: none; }
    .main { flex-direction: column; }
  }
</style>

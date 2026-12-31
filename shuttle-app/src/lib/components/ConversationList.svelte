<script lang="ts">
  import {
    avatarColor,
    checkWhatsappNumber,
    conversationAvatar,
    createGroup,
    formatTime,
    getInitials,
    listContacts,
    startConversation,
  } from '$lib/api';
  import { listPreview } from '$lib/messageMedia';
  import {
    CONTACT_ROW_LIMIT,
    contactSecondary,
    contactTitle,
    filterContacts,
    looksLikePhoneQuery,
    normalizePhoneInput,
  } from '$lib/contactPicker';
  import { formatPhone } from '$lib/senderIdentity';
  import { previewSenderPrefix, senderHue } from '$lib/senderIdentity';
  import { matchSnippet } from '$lib/inboxSearch';
  import { compareConversations } from '$lib/conversationOrder';
  import { isTypingTarget } from '$lib/shortcuts';
  import { displayName } from '$lib/displayName';
  import { legacySubjectFromTitle } from '$lib/email';
  import NetworkIcon from '$lib/components/NetworkIcon.svelte';
  import FolderBar from '$lib/components/FolderBar.svelte';
  import MailFolderBar from '$lib/components/MailFolderBar.svelte';
  import { dragScroll } from '$lib/dragScroll';
  import type { Snippet } from 'svelte';
  import { CONNECTOR_COLORS, type Account, type Contact, type Conversation, type MailFolder, type SearchMessageHit, type SearchNameHit } from '$lib/types';

  interface Props {
    conversations: Conversation[];
    accounts: Account[];
    /** Unread messages per account id, for the counts on the app filter. */
    unreadCounts?: Record<string, number>;
    selectedAccountId: string | null;
    selectedId: string | null;
    /** A one-line preview of the unsent text per conversation id; a non-empty one shows as "Draft: ..." in place of the preview. */
    drafts?: Record<string, string>;
    searchQuery: string;
    /** The list is narrowed to some accounts, so search covers only those unless `searchAll`. */
    searchFiltered?: boolean;
    searchAll?: boolean;
    /** `mail`: this device is done and mail servers are still answering. */
    searchStage?: 'idle' | 'local' | 'mail';
    searchError?: string;
    searchNameHits?: SearchNameHit[];
    onsearchname?: (hit: SearchNameHit) => void;
    onsearchsubmit?: () => void;
    searchMessageHits?: SearchMessageHit[];
    showArchived?: boolean;
    onsearch: (q: string) => void;
    onsearchall?: () => void;
    onsearchhit?: (hit: SearchMessageHit) => void;
    onselect: (id: string) => void;
    onsettings?: () => void;
    /** Like `ontogglenetwork`, but never goes back to every app. */
    onpicknetwork?: (connectorId: string) => void;
    onnetworkmenu?: (connectorId: string, x: number, y: number) => void;
    mutedNetworks?: string[];
    notificationsOn?: boolean;
    onnotifications?: (on: boolean) => void;
    onaddaccount?: () => void;
    /** A chat was just started from New > Contact; it may have no messages yet. */
    onstartchat?: (conv: Conversation) => void;
    onaccountselect?: (id: string | null) => void;
    /** The network picked in the filter row, empty for all of them. */
    selectedNetworks?: string[];
    ontogglenetwork?: (connectorId: string) => void;
    oncompose?: () => void;
    /** Per-network New menu: start an email compose for this email account. */
    oncomposeemail?: (accountId: string) => void | Promise<void>;
    /** Per-network New menu: open the calendar's new-event form. */
    onnewevent?: () => void;
    onarchivedtoggle?: () => void;
    onrefresh?: () => void;
    onloadmore?: () => void;
    hasMore?: boolean;
    loadingMore?: boolean;
    oncontext?: (conv: Conversation, x: number, y: number) => void;
    channelColor?: (connectorId: string) => string;
    datetimeFormat?: string;
    focusSearchNonce?: number;
    highlightId?: string | null;
    /** Phone widths only: the Updates home (statuses, channels) rendered above the chat list. */
    updates?: Snippet;
    /** Telegram folders of the selected account, shown as a row between the search and the pinned chats. */
    folders?: { id: string; title: string }[];
    /** Structured mail folders/labels of the selected email account. */
    mailFolders?: MailFolder[];
    selectedFolderId?: string | null;
    onfolderselect?: (id: string | null) => void;
  }

  let {
    conversations,
    accounts,
    unreadCounts = {},
    selectedAccountId,
    selectedId,
    searchQuery,
    searchFiltered = false,
    searchAll = false,
    searchStage = 'idle',
    searchError = '',
    searchNameHits = [],
    onsearchname,
    onsearchsubmit,
    searchMessageHits = [],
    showArchived = false,
    onsearch,
    onsearchall,
    onsearchhit,
    onselect,
    onsettings,
    onpicknetwork,
    onnetworkmenu,
    mutedNetworks = [],
    notificationsOn = true,
    onnotifications,
    onaddaccount,
    onstartchat,
    onaccountselect,
    selectedNetworks = [],
    ontogglenetwork,
    oncompose,
    oncomposeemail,
    onnewevent,
    onarchivedtoggle,
    onrefresh,
    onloadmore,
    hasMore = false,
    loadingMore = false,
    drafts = {},
    oncontext,
    channelColor,
    datetimeFormat = '12h_full',
    focusSearchNonce = 0,
    highlightId = null,
    updates,
    folders = [],
    mailFolders = [],
    selectedFolderId = null,
    onfolderselect,
  }: Props = $props();

  let toastMessage = $state<string | null>(null);
  let searchInputEl = $state<HTMLInputElement | undefined>();
  let newMenuOpen = $state(false);
  let composeModal = $state<null | 'contact' | 'group'>(null);
  let contacts = $state<Contact[]>([]);
  let contactQuery = $state('');
  let groupTitle = $state('');
  let groupPicked = $state<string[]>([]);
  let composeBusy = $state(false);
  let composeError = $state<string | null>(null);
  let composeAccountId = $state<string | null>(null);
  let contactsLoading = $state(false);
  const UNKNOWN_KEY = 'shuttle.newChat.includeUnknown';
  function readIncludeUnknown(): boolean {
    try {
      return localStorage.getItem(UNKNOWN_KEY) === '1';
    } catch {
      return false;
    }
  }
  let includeUnknown = $state(readIncludeUnknown());
  function setIncludeUnknown(on: boolean) {
    includeUnknown = on;
    try {
      localStorage.setItem(UNKNOWN_KEY, on ? '1' : '0');
    } catch {
      /* per-session only */
    }
  }
  let listEl = $state<HTMLDivElement | undefined>();
  let loadSentinel = $state<HTMLDivElement | undefined>();

  const CONNECTOR_LABELS: Record<string, string> = {
    whatsapp: 'WhatsApp',
    telegram: 'Telegram',
    signal: 'Signal',
    messenger: 'Messenger',
    zalo: 'Zalo',
    workai: 'WorkAI',
    instagram: 'Instagram',
    slack: 'Slack',
    discord: 'Discord',
    email: 'Email',
  };

  const networkFilters = $derived.by(() => {
    const seen = new Set<string>();
    const filters: { connectorId: string; label: string; accountId: string }[] = [];
    for (const account of accounts) {
      if (seen.has(account.connector_id)) continue;
      seen.add(account.connector_id);
      filters.push({
        connectorId: account.connector_id,
        label: CONNECTOR_LABELS[account.connector_id] ?? account.name,
        accountId: account.id,
      });
    }
    return filters;
  });

  const pickedNetwork = $derived(
    networkFilters.find(
      (f) =>
        selectedNetworks.includes(f.connectorId) ||
        accounts.find((a) => a.id === selectedAccountId)?.connector_id === f.connectorId
    )
  );
  function unreadIn(connectorId: string): number {
    return accounts.reduce((sum, a) => sum + (a.connector_id === connectorId ? (unreadCounts[a.id] ?? 0) : 0), 0);
  }
  const searchLabel = $derived(pickedNetwork ? `Search ${pickedNetwork.label}` : 'Search all apps');

  function isStatusRemote(remoteId: string | null | undefined): boolean {
    const id = (remoteId || '').toLowerCase();
    return id.startsWith('status@');
  }

  const mailView = $derived(accounts.find(a => a.id === selectedAccountId)?.connector_id === 'email');
  function conversationFolderIds(c: Conversation): string[] {
    return Array.isArray(c.metadata?.mail_folders) ? c.metadata.mail_folders : [];
  }
  const hiddenMailFolderIds = $derived(
    new Set(
      mailView && !selectedFolderId
        ? mailFolders.filter((f) => f.role === 'spam' || f.role === 'trash').map((f) => f.id)
        : []
    )
  );
  const sortedConversations = $derived(
    [...conversations]
      .filter((c) => !isStatusRemote(c.remote_id))
      .filter((c) =>
        hiddenMailFolderIds.size === 0 ||
        !conversationFolderIds(c).some((id) => hiddenMailFolderIds.has(id))
      )
      .sort(compareConversations)
  );

  // Pinned chats live in the horizontal row and channels in the Updates home, but only in the
  // plain inbox view. Search results and the archive keep every chat in the vertical list so
  // nothing becomes unreachable.
  const groupedView = $derived(!searchQuery && !showArchived);
  // Pinned chats stay in the one list, sorted first, so every chat has one place and one number.
  const listConversations = $derived(
    groupedView
      ? sortedConversations.filter((c) => c.conversation_type !== 'channel')
      : sortedConversations
  );
  // Search can mix accounts. A result only earns an account label when it is not limited to one.
  const searchAcrossAccounts = $derived(!!searchQuery && (searchAll || !selectedAccountId));
  const searchPlaceholder = $derived.by(() => {
    if (!searchFiltered) return 'Search conversations';
    if (searchAll) return 'Search all networks';
    const account = accounts.find((a) => a.id === selectedAccountId);
    return account ? `Search ${account.name}` : 'Search selected networks';
  });

  const headerTitle = $derived(
    showArchived
      ? selectedAccountId
        ? `${accounts.find((a) => a.id === selectedAccountId)?.name ?? 'Chats'} · Archived`
        : 'Archived'
      : selectedAccountId
        ? (accounts.find((a) => a.id === selectedAccountId)?.name ?? 'Chats')
        : 'All Chats'
  );

  const unreadInView = $derived(conversations.reduce((s, c) => s + c.unread_count, 0));
  // New/Archived stay available with no network filter: New then asks which account to use.
  const accountActions = $derived(accounts.some((a) => !a.disabled));
  const composeAccounts = $derived(accounts.filter((a) => !a.disabled));
  const composeAccount = $derived(accounts.find((a) => a.id === composeAccountId));
  /** New actions follow the selected network: email gets Mail/Event, chat gets Chat/Group. */
  const newMenuMode = $derived.by<'email' | 'chat' | 'general'>(() => {
    if (selectedAccountId) {
      const selected = accounts.find((a) => a.id === selectedAccountId);
      return selected?.connector_id === 'email' ? 'email' : 'chat';
    }
    if (selectedNetworks.length) {
      const hasEmail = selectedNetworks.includes('email');
      const hasChat = selectedNetworks.some((id) => id !== 'email');
      if (hasEmail && !hasChat) return 'email';
      if (hasChat && !hasEmail) return 'chat';
      return 'general';
    }
    const connectors = [...new Set(composeAccounts.map((a) => a.connector_id))];
    if (connectors.length && connectors.every((id) => id === 'email')) return 'email';
    return 'general';
  });

  const matchingContacts = $derived(filterContacts(contacts, contactQuery, includeUnknown));
  const filteredContacts = $derived(matchingContacts.slice(0, CONTACT_ROW_LIMIT));
  const typedDigits = $derived(normalizePhoneInput(contactQuery));
  const queryIsPhone = $derived(looksLikePhoneQuery(contactQuery));

  function accountFor(accountId: string): Account | undefined {
    return accounts.find((a) => a.id === accountId);
  }

  function emailAvatarLabel(conv: Conversation): string {
    const sender = (conv.last_message_sender_name || '').trim();
    if (sender && !/^you$/i.test(sender)) return sender;
    return conv.title || 'Email';
  }

  /** One sender/recipient rendered as `Name (address)` for the conversation list. */
  function emailListParty(raw: unknown): string {
    if (!Array.isArray(raw)) return '';
    for (const item of raw) {
      if (!item || typeof item !== 'object') continue;
      const rec = item as Record<string, unknown>;
      const name = typeof rec.name === 'string' ? rec.name.trim() : '';
      const email = typeof rec.email === 'string' ? rec.email.trim() : '';
      if (!name && !email) continue;
      if (!email) return name;
      if (!name || name.toLowerCase() === email.toLowerCase() || /^you$/i.test(name)) {
        return email;
      }
      return `${name} (${email})`;
    }
    return '';
  }

  function emailListTitle(conv: Conversation): string {
    const meta = conv.metadata ?? {};
    const from = emailListParty(meta.email_last_from);
    const to = emailListParty(meta.email_last_to);
    return (conv.last_message_from_me ? to || from : from || to) || displayTitle(conv);
  }

  function emailListSubject(conv: Conversation): string {
    const raw = conv.metadata?.email_last_subject;
    const subject = typeof raw === 'string' ? raw.trim() : '';
    if (subject) return subject;
    return (legacySubjectFromTitle(conv.title) || conv.title || '').trim() || '(no subject)';
  }

  function listTitle(conv: Conversation): string {
    return accountFor(conv.account_id)?.connector_id === 'email'
      ? emailListTitle(conv)
      : displayTitle(conv);
  }

  function emailPreviewText(text: string): string {
    return text
      .replace(/\[(?:image|cid):[^\]]*\]\s*/gi, '')
      .replace(/\s+/g, ' ')
      .trim();
  }

  function showToast(msg: string) {
    toastMessage = msg;
    setTimeout(() => {
      toastMessage = null;
    }, 2500);
  }

  function handleComposeClick() {
    newMenuOpen = !newMenuOpen;
  }

  async function openNewEmail() {
    newMenuOpen = false;
    const targetId =
      selectedAccountId ??
      composeAccounts.find((a) => a.connector_id === 'email')?.id;
    if (!targetId) return;
    if (oncomposeemail) await oncomposeemail(targetId);
    else oncompose?.();
  }

  function openNewEvent() {
    newMenuOpen = false;
    onnewevent?.();
  }

  async function loadContacts(accountId: string | null) {
    contacts = [];
    if (!accountId) return;
    contactsLoading = true;
    try {
      const rows = await listContacts(accountId);
      if (composeAccountId === accountId) contacts = rows;
    } catch {
      if (composeAccountId === accountId) contacts = [];
    } finally {
      if (composeAccountId === accountId) contactsLoading = false;
    }
  }

  async function openCompose(kind: 'contact' | 'group') {
    newMenuOpen = false;
    composeAccountId = selectedAccountId ?? composeAccounts[0]?.id ?? null;
    if (!composeAccountId) return;
    composeBusy = false;
    composeError = null;
    contactQuery = '';
    groupTitle = '';
    groupPicked = [];
    composeModal = kind;
    await loadContacts(composeAccountId);
  }

  function closeCompose() {
    composeModal = null;
    composeBusy = false;
    composeError = null;
  }

  function onComposeAccountChange(id: string) {
    composeAccountId = id;
    groupPicked = [];
    composeError = null;
    void loadContacts(id);
  }

  function toggleParticipant(remoteId: string) {
    if (groupPicked.includes(remoteId)) {
      groupPicked = groupPicked.filter((id) => id !== remoteId);
    } else {
      groupPicked = [...groupPicked, remoteId];
    }
  }

  /** Create or fetch the direct chat, then open it and close the dialog. Errors stay inline. */
  async function openChat(remoteId: string, title: string) {
    if (!composeAccountId) return;
    composeBusy = true;
    composeError = null;
    try {
      const conv = await startConversation(composeAccountId, remoteId, title);
      closeCompose();
      if (onstartchat) onstartchat(conv);
      else {
        onrefresh?.();
        onselect(conv.id);
      }
    } catch (e) {
      composeError = typeof e === 'string' ? e : e instanceof Error ? e.message : 'Could not open the chat';
      composeBusy = false;
    }
  }

  function startChatWith(contact: Contact) {
    return openChat(contact.remote_id, contactTitle(contact));
  }

  async function startChatFromQuery() {
    if (!composeAccountId || composeBusy) return;
    if (composeAccount?.connector_id === 'email') {
      const address = contactQuery.trim();
      if (!/^[^@\s,<>]+@[^@\s,<>]+$/.test(address)) { composeError = 'Enter a single email address.'; return; }
      return openChat(`compose:${crypto.randomUUID()}:${address}`, address);
    }
    const digits = typedDigits;
    if (!digits) {
      composeError = 'Enter the full number with country code, e.g. +974 8899 8899';
      return;
    }
    const jid = `${digits}@s.whatsapp.net`;
    const known = contacts.find((c) => c.remote_id === jid);
    if (!known && composeAccount?.connector_id === 'whatsapp') {
      composeBusy = true;
      composeError = null;
      const onWhatsapp = await checkWhatsappNumber(composeAccountId, digits);
      if (onWhatsapp === false) {
        composeError = `${formatPhone(digits)} is not on WhatsApp.`;
        composeBusy = false;
        return;
      }
    }
    await openChat(jid, known ? contactTitle(known) : formatPhone(digits));
  }

  function onSearchKey(e: KeyboardEvent) {
    if (e.key !== 'Enter' || composeModal !== 'contact' || composeBusy) return;
    e.preventDefault();
    if (composeAccount?.connector_id === 'email' || (queryIsPhone && typedDigits)) void startChatFromQuery();
    else if (filteredContacts.length === 1) void startChatWith(filteredContacts[0]);
  }

  function onWindowKey(e: KeyboardEvent) {
    if (e.key === 'Escape' && composeModal) {
      e.preventDefault();
      closeCompose();
    }
  }

  /** The preview cut at every place the search words appear, so they can be highlighted. */
  function markMatch(text: string): { text: string; hit: boolean }[] {
    const words = searchQuery.trim().split(/\s+/).filter(Boolean).map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
    if (!words.length) return [{ text, hit: false }];
    return text
      .split(new RegExp(`(${words.join('|')})`, 'giu'))
      .map((part, i) => ({ text: part, hit: i % 2 === 1 }))
      .filter((part) => part.text);
  }

  const DAY = 86_400_000;
  /** Time today, weekday this week, date before that. */
  function shortTime(iso: string | null): string {
    if (!iso) return '';
    const d = new Date(iso);
    const midnight = new Date().setHours(0, 0, 0, 0);
    if (d.getTime() >= midnight) return d.toLocaleTimeString('en-GB', { hour: '2-digit', minute: '2-digit' });
    if (d.getTime() >= midnight - DAY) return 'Yesterday';
    return `${String(d.getDate()).padStart(2, '0')}/${String(d.getMonth() + 1).padStart(2, '0')}`;
  }

  /** The heading a chat is listed under. The list is sorted pinned first, then newest first. */
  function sectionOf(conv: Conversation): string {
    if (conv.pinned) return 'Pinned';
    const at = conv.last_message_at ? new Date(conv.last_message_at).getTime() : 0;
    return at >= new Date().setHours(0, 0, 0, 0) ? 'Today' : 'Earlier';
  }

  /** The chats a number key opens, in the order shown. */
  const numbered = $derived(searchQuery ? [] : listConversations.slice(0, 9));

  /** The window just came up and nothing was pressed or clicked in it yet. */
  let justShown = true; // a page that just loaded was opened to be used
  const isEmptyField = (target: EventTarget | null) =>
    (target instanceof HTMLTextAreaElement || target instanceof HTMLInputElement) && !target.value;

  /** 1-9 opens a chat while the list shows, and Alt with the digit while typing too. Right after
   *  the window came up the digit also works from an empty field, because the last chat may still
   *  be open with the cursor in its reply box. Ctrl with the digit picks an app in the order of
   *  the row above the list, from anywhere. */
  function onNumberKey(e: KeyboardEvent) {
    const first = justShown;
    if (!e.ctrlKey && !['Alt', 'Control', 'Meta', 'Shift'].includes(e.key)) justShown = false;
    const digit = /^(?:Digit|Numpad)([1-9])$/.exec(e.code)?.[1];
    if (!digit || e.shiftKey || e.metaKey || e.repeat || composeModal) return;
    if (e.ctrlKey) {
      const app = networkFilters[Number(digit) - 2];
      if (e.altKey || networkFilters.length < 2 || (digit !== '1' && !app)) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (!app) onaccountselect?.(null);
      else if (pickedNetwork !== app || !listEl?.offsetParent) onpicknetwork?.(app.connectorId);
      return;
    }
    const free = first ? !isTypingTarget(e.target) || isEmptyField(e.target) : !isTypingTarget(e.target) && listEl?.offsetParent;
    if (!e.altKey && !free) return;
    const conv = numbered[Number(digit) - 1];
    if (!conv) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    onselect(conv.id);
  }
  $effect(() => {
    const shown = () => (justShown = true);
    const used = () => (justShown = false);
    window.addEventListener('focus', shown);
    window.addEventListener('pointerdown', used, true);
    window.addEventListener('keydown', onNumberKey, true);
    return () => {
      window.removeEventListener('focus', shown);
      window.removeEventListener('pointerdown', used, true);
      window.removeEventListener('keydown', onNumberKey, true);
    };
  });

  function focusOnMount(node: HTMLElement, enabled = true) {
    if (enabled) node.focus();
  }

  async function submitGroup() {
    if (!composeAccountId) return;
    const title = groupTitle.trim();
    if (!title || groupPicked.length === 0) {
      composeError = 'Add a name and at least one contact';
      return;
    }
    composeBusy = true;
    composeError = null;
    try {
      await createGroup(composeAccountId, title, groupPicked);
      closeCompose();
      showToast('Creating group…');
      onrefresh?.();
    } catch (e) {
      composeError = typeof e === 'string' ? e : e instanceof Error ? e.message : 'Could not create the group';
      composeBusy = false;
    }
  }

  function accountColor(account: Account | undefined): string {
    const color = account?.metadata?.accent_color;
    return typeof color === 'string' && /^#[0-9a-f]{6}$/i.test(color) ? color : CONNECTOR_COLORS[account?.connector_id ?? ''] ?? '#888888';
  }

  function displayTitle(conv: Conversation): string {
    const names = conv.metadata?.names as Record<string, string> | undefined;
    if (conv.nickname || conv.conversation_type !== 'direct' || conv.metadata?.is_self || names?.contact || names?.verified || !names?.push || !/^[0-9]+@s\.whatsapp\.net$/.test(conv.remote_id)) return displayName(conv);
    return `+${conv.remote_id.split('@')[0]} · ${names.push}`;
  }

  function marquee(node: HTMLElement) {
    const text = node.firstElementChild as HTMLElement;
    const update = () => {
      const distance = Math.max(0, text.scrollWidth - node.clientWidth);
      node.style.setProperty('--marquee-distance', `${distance}px`);
      node.style.setProperty('--marquee-duration', `${Math.max(5, distance / 28 + 3)}s`);
      node.classList.toggle('overflowing', distance > 1);
    };
    const observer = new ResizeObserver(update);
    observer.observe(node);
    observer.observe(text);
    update();
    return { destroy: () => observer.disconnect() };
  }

  function matchPreview(hit: SearchMessageHit): string {
    return matchSnippet(hit.matched_filename ?? hit.message.body, searchQuery);
  }

  function submitSearchKey(event: KeyboardEvent) {
    if (event.key !== 'Enter' || event.isComposing) return;
    event.preventDefault();
    onsearchsubmit?.();
  }

  function openSearch() {
    requestAnimationFrame(() => searchInputEl?.focus());
  }

  function closeSearch() {
    if (searchQuery) onsearch('');
  }

  $effect(() => {
    void focusSearchNonce;
    if (!focusSearchNonce) return;
    openSearch();
    requestAnimationFrame(() => {
      const el = searchInputEl;
      el?.focus();
      el?.select();
    });
  });

  $effect(() => {
    if (!loadSentinel || !onloadmore || !hasMore || loadingMore || searchQuery) return;
    const root = listEl;
    const obs = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) onloadmore?.();
      },
      { root, rootMargin: '160px', threshold: 0 }
    );
    obs.observe(loadSentinel);
    return () => obs.disconnect();
  });
</script>





{#snippet convRow(conv: Conversation, open = () => onselect(conv.id), slot = 0)}
  {@const account = accountFor(conv.account_id)}
  {@const isEmail = account?.connector_id === 'email'}
  {@const accountLabel = searchAcrossAccounts ? account?.name : undefined}
  {@const rawPreviewText = listPreview(conv.last_message_preview)}
  {@const previewText = isEmail ? emailPreviewText(rawPreviewText) || rawPreviewText : rawPreviewText}
  {@const titleText = isEmail ? emailListTitle(conv) : displayTitle(conv)}
  {@const emailSubject = isEmail ? emailListSubject(conv) : ''}
  {@const draftDisplay = drafts[conv.id] ?? ''}
  {@const previewLine = isEmail
    ? emailSubject
    : previewText
      ? (conv.last_message_from_me ? 'You: ' : previewSenderPrefix(conv)) + previewText
      : ''}
  {@const avatarLabel = isEmail ? emailAvatarLabel(conv) : titleText}
  <button
    class="conv-item"
    class:selected={selectedId === conv.id}
    class:keyboard-focus={highlightId === conv.id && selectedId !== conv.id}
    class:unread={conv.unread_count > 0}
    class:pinned={conv.pinned}
    class:muted={conv.muted}
    class:account-stripe={!selectedAccountId && !!account}
    style="--account-color: {accountColor(account)}"
    onclick={open}
    oncontextmenu={(e) => {
      e.preventDefault();
      oncontext?.(conv, e.clientX, e.clientY);
    }}
  >
    <span class="slot" aria-hidden="true">{#if slot}<kbd>{slot}</kbd>{/if}</span>
    <div class="avatar-wrap">
      <div class="avatar" class:group={conv.conversation_type === 'group'} style="--h: {senderHue(titleText)}">
        {#if conversationAvatar(conv)}
          <img class="avatar-img" src={conversationAvatar(conv) ?? ''} alt="" />
        {:else}
          {getInitials(avatarLabel)}
        {/if}
      </div>

      {#if account && !selectedAccountId}
        <span
          class="network-badge"
          style="background: {channelColor?.(account.connector_id) ?? CONNECTOR_COLORS[account.connector_id] ?? '#888'}"
          title={account.name}
        >
          <NetworkIcon connectorId={account.connector_id} size={10} />
        </span>
      {/if}
    </div>
    <div class="content">
      <div class="row">
        <span class="title-row">
          <span class="title" use:marquee title={titleText}><span>{titleText}</span></span>
          {#if conv.conversation_type === 'direct' && (conv.metadata?.names as Record<string, string> | undefined)?.verified}
            <span class="business-icon" title="WhatsApp business account" aria-label="WhatsApp business account">▣</span>
          {/if}
          {#if accountLabel}
            <span class="account-chip" title={accountLabel}>{accountLabel}</span>
          {/if}
        </span>
        {#if conv.pinned}
        <span class="pin-icon" title="Pinned" aria-label="Pinned"><svg width="11" height="11" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M16 9V4h1a1 1 0 0 0 0-2H7a1 1 0 0 0 0 2h1v5c0 1.66-1.34 3-3 3v2h5v6l1-1 1 1v-6h5v-2c-1.66 0-3-1.34-3-3z"/></svg></span>
      {/if}
        <span class="time">{shortTime(conv.last_message_at)}</span>
      </div>
      <div class="row preview-row">
        {#if drafts[conv.id] !== undefined}
          <span class="preview" use:marquee title={draftDisplay}><span><span class="draft-label">Draft:</span> {draftDisplay || (isEmail ? 'Email draft' : '…')}</span></span>
        {:else}
          <span class="preview" use:marquee title={previewLine}><span>{previewLine}</span></span>
        {/if}
        {#if conv.unread_count > 0}
          <span class="unread-badge" aria-label="{conv.unread_count} unread">{conv.unread_count > 99 ? '99+' : conv.unread_count}</span>
        {/if}
      </div>
    </div>
  </button>
{/snippet}



{#snippet bellOff(size: number)}
  <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><path d="M10 20a2 2 0 0 0 4 0M8 5.5A6 6 0 0 1 18 10c0 3 .8 4.7 1.5 5.8M6 10c0 4.5-2 6-2 6h12M3 3l18 18"/></svg>
{/snippet}

<svelte:window onkeydown={onWindowKey} />

<div class="conv-list" style={pickedNetwork ? `--net: ${CONNECTOR_COLORS[pickedNetwork.connectorId] ?? '#5b7bb0'}` : undefined}>
  <header class="bar">
    <label class="search" class:has-value={searchQuery.length > 0}>
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
        <circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/>
      </svg>
      <input
        bind:this={searchInputEl}
        type="text"
        placeholder={searchLabel}
        value={searchQuery}
        oninput={(e) => onsearch(e.currentTarget.value)}
        onkeydown={submitSearchKey}
        aria-label={searchLabel}
        data-inbox-search
      />
      {#if searchQuery}
        <button class="clear-search" onclick={closeSearch} aria-label="Clear search" type="button">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12"/></svg>
        </button>
      {/if}
    </label>
    <div class="new-wrap">
      <button class="bar-btn" onclick={handleComposeClick} aria-label="More" title="More" aria-expanded={newMenuOpen} type="button">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" aria-hidden="true"><path d="M5 7h14M5 12h14M5 17h14"/></svg>
        {#if !notificationsOn}<span class="bar-muted" title="Notifications are off">{@render bellOff(11)}</span>{/if}
      </button>
      {#if newMenuOpen}
        <div class="new-menu" role="menu">
          {#if accountActions}
            <button type="button" role="menuitem" onclick={() => openCompose('contact')}>New chat</button>
            <button type="button" role="menuitem" onclick={() => openCompose('group')}>New group</button>
          {/if}
          <button type="button" role="menuitem" onclick={() => { newMenuOpen = false; onarchivedtoggle?.(); }}>{showArchived ? 'All chats' : 'Archived'}</button>
          <button type="button" role="menuitem" onclick={() => { newMenuOpen = false; onnotifications?.(!notificationsOn); }}>{notificationsOn ? 'Turn off notifications' : 'Turn on notifications'}</button>
          <button type="button" role="menuitem" onclick={() => { newMenuOpen = false; onsettings?.(); }}>Settings</button>
        </div>
      {/if}
    </div>
  </header>
  {#if networkFilters.length > 1}
    <div class="apps" class:tight={networkFilters.length > 5} role="group" aria-label="Filter by app">
      <button type="button" class:on={!pickedNetwork} aria-pressed={!pickedNetwork} title="All apps (Ctrl+1)" onclick={() => pickedNetwork && onaccountselect?.(null)}>
        <span class="app-tile all" aria-hidden="true"><svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor"><rect x="3" y="3" width="8" height="8" rx="2.5"/><rect x="13" y="3" width="8" height="8" rx="2.5"/><rect x="3" y="13" width="8" height="8" rx="2.5"/><rect x="13" y="13" width="8" height="8" rx="2.5"/></svg></span>
        <span class="app-name">All</span>
      </button>
      {#each networkFilters as app, i (app.connectorId)}
        {@const muted = mutedNetworks.includes(app.connectorId)}
        {@const on = pickedNetwork === app}
        {@const count = unreadIn(app.connectorId)}
        <button type="button" class:on aria-pressed={on} aria-label={app.label} title={`${app.label}${i < 8 ? ` (Ctrl+${i + 2})` : ''}${count ? `, ${count} unread` : ''}${muted ? ', muted' : ''}`} oncontextmenu={(e) => { e.preventDefault(); onnetworkmenu?.(app.connectorId, e.clientX, e.clientY); }} style="--net: {CONNECTOR_COLORS[app.connectorId] ?? '#5b7bb0'}" onclick={() => (on ? onaccountselect?.(null) : ontogglenetwork?.(app.connectorId))}>
          <span class="app-tile"><NetworkIcon connectorId={app.connectorId} size={19} />{#if count}<span class="app-count" aria-hidden="true">{count > 99 ? '99+' : count}</span>{/if}{#if muted}<span class="app-muted" aria-hidden="true">{@render bellOff(11)}</span>{/if}</span>
          <span class="app-name">{app.label}</span>
        </button>
      {/each}
    </div>
  {/if}
  {#if showArchived}
    <button class="archive-strip" type="button" onclick={() => onarchivedtoggle?.()}>Showing archived chats. Click to go back.</button>
  {/if}

  {#if toastMessage}
    <div class="toast" role="status" aria-live="polite">{toastMessage}</div>
  {/if}

  {#if newMenuOpen}
    <button class="menu-dismiss" type="button" aria-label="Close menu" onclick={() => (newMenuOpen = false)}></button>
  {/if}

  {#if composeModal}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div
      class="compose-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={composeModal === 'group' ? 'New group' : 'New chat'}
      tabindex="-1"
      onclick={(e) => {
        if (e.target === e.currentTarget) closeCompose();
      }}
    >
      <div class="compose-card">
        <div class="compose-head">
          <h2>{composeModal === 'group' ? 'New group' : 'New chat'}</h2>
          <button type="button" class="compose-close" onclick={closeCompose} aria-label="Close">×</button>
        </div>
        {#if !selectedAccountId && composeAccounts.length > 1}
          <select
            class="compose-account"
            aria-label="Account"
            value={composeAccountId}
            onchange={(e) => onComposeAccountChange(e.currentTarget.value)}
            disabled={composeBusy}
          >
            {#each composeAccounts as account (account.id)}
              <option value={account.id}>{account.name}</option>
            {/each}
          </select>
        {/if}
        {#if composeModal === 'group'}
          <input
            class="compose-input"
            type="text"
            placeholder="Group name"
            bind:value={groupTitle}
            disabled={composeBusy}
            use:focusOnMount
          />
          <p class="compose-hint">Pick at least one contact</p>
        {/if}
        <div class="compose-search-row">
          <input
            class="compose-input compose-search"
            type="text"
            placeholder={composeModal === 'group' ? 'Search contacts' : composeAccount?.connector_id === 'email' ? 'Recipient email address' : 'Search contacts or enter a number'}
            aria-label="Search contacts"
            bind:value={contactQuery}
            oninput={() => (composeError = null)}
            onkeydown={onSearchKey}
            disabled={composeBusy}
            use:focusOnMount={composeModal === 'contact'}
          />
          {#if composeAccount?.connector_id !== 'email'}
          <label class="compose-toggle"  title="Also list people you only share a group with">
            <input
              type="checkbox"
              checked={includeUnknown}
              onchange={(e) => setIncludeUnknown(e.currentTarget.checked)}
            />
            <span>Include unknown group members</span>
          </label>
          {/if}
        </div>
        {#if composeAccount?.connector_id === 'email'}
          <p class="compose-hint">Write the subject on the first line and the message below it.</p>
        {:else}
        <div class="compose-list">
          {#each filteredContacts as contact (contact.id)}
            {@const title = contactTitle(contact)}
            {@const secondary = contactSecondary(contact)}
            {@const avatar = conversationAvatar({ metadata: { avatar_url: contact.avatar_url } })}
            <button
              type="button"
              class="compose-row"
              class:picked={composeModal === 'group' && groupPicked.includes(contact.remote_id)}
              onclick={() => (composeModal === 'group' ? toggleParticipant(contact.remote_id) : startChatWith(contact))}
              disabled={composeBusy}
            >
              <span class="compose-avatar" style="background: {avatarColor(title)}">
                {#if avatar}
                  <img class="avatar-img" src={avatar} alt="" loading="lazy" decoding="async" />
                {:else}
                  {getInitials(title).slice(0, 2)}
                {/if}
              </span>
              <span class="compose-text">
                <span class="compose-name">{title}</span>
                {#if secondary}<span class="compose-jid">{secondary}</span>{/if}
              </span>
            </button>
          {/each}
          {#if contactsLoading && filteredContacts.length === 0}
            <p class="compose-empty">Loading contacts…</p>
          {:else if filteredContacts.length === 0}
            <p class="compose-empty">
              {#if contacts.length === 0}
                No contacts yet. Sync the account, or type a phone number.
              {:else if !includeUnknown && filterContacts(contacts, contactQuery, true).length > 0}
                No saved contacts match. Turn on “Include unknown group members” to see more.
              {:else}
                No contacts match. Type a full phone number to start a new chat.
              {/if}
            </p>
          {:else if matchingContacts.length > filteredContacts.length}
            <p class="compose-empty">Showing {filteredContacts.length} of {matchingContacts.length}. Keep typing to narrow the list.</p>
          {/if}
        </div>
        {/if}
        {#if composeError}
          <p class="compose-error" role="alert">{composeError}</p>
        {/if}
        <div class="compose-footer">
          {#if composeModal === 'group'}
            <button type="button" class="compose-submit" onclick={submitGroup} disabled={composeBusy}>
              Create group
            </button>
          {:else if composeAccount?.connector_id === 'email'}
            <button type="button" class="compose-submit" onclick={startChatFromQuery} disabled={composeBusy}>Write email</button>
          {:else if queryIsPhone}
            <button
              type="button"
              class="compose-submit"
              onclick={startChatFromQuery}
              disabled={composeBusy || !typedDigits}
            >
              {typedDigits ? `Chat with ${formatPhone(typedDigits)}` : 'Enter the full number with country code'}
            </button>
          {/if}
        </div>
      </div>
    </div>
  {/if}

  {#if mailView && mailFolders.length > 0}
    <MailFolderBar
      folders={mailFolders}
      selectedId={selectedFolderId}
      onselect={(id) => onfolderselect?.(id)}
    />
  {/if}
  {#if folders.length > 0}
    <FolderBar {folders} selectedId={selectedFolderId} onselect={(id) => onfolderselect?.(id)} />
  {/if}

  <div class="list" role="list" bind:this={listEl}>
    {#if updates && groupedView}
      {@render updates()}
    {/if}

    {#if searchQuery}
      {#if searchNameHits.length > 0}
        <div class="section-label section-label-desktop">Chats and contacts</div>
      {/if}
      {#each searchNameHits as hit ('conversation' in hit ? hit.conversation.id : hit.contact.id)}
        {#if 'conversation' in hit}
          {@render convRow(hit.conversation, () => onsearchname?.(hit))}
        {:else}
          {@const account = accountFor(hit.contact.account_id)}
          <button type="button" class="search-hit-row" onclick={() => onsearchname?.(hit)}>
            <span class="search-hit-head">
              <span class="search-hit-title">{contactTitle(hit.contact)}</span>
              {#if account}
                <span class="account-chip">{account.name}</span>
              {/if}
            </span>
          </button>
        {/if}
      {/each}
    {:else}
      {#each listConversations as conv, at (conv.id)}
        {#if groupedView && (at === 0 || sectionOf(conv) !== sectionOf(listConversations[at - 1]))}
          <div class="section-label section-label-desktop">{sectionOf(conv)}</div>
        {/if}
        {@render convRow(conv, undefined, at < 9 ? at + 1 : 0)}
      {/each}
    {/if}

    {#if hasMore && !searchQuery}
      <div class="list-sentinel" bind:this={loadSentinel} aria-hidden="true">
        {#if loadingMore}
          <span class="list-loading">Loading more…</span>
        {/if}
      </div>
    {/if}

    {#if searchMessageHits.length > 0}
      {#each searchMessageHits as hit, index (hit.message.id)}
        {#if index === 0 || hit.typo !== searchMessageHits[index - 1].typo}
          <div class="section-label section-label-desktop">{hit.typo ? 'Similar' : 'Messages'}</div>
        {/if}
        {@const account = accountFor(hit.conversation.account_id)}
        {@const accountLabel = searchAcrossAccounts ? account?.name : undefined}
        <button
          type="button"
          class="search-hit-row"
          class:account-stripe={!!accountLabel}
          style="--account-color: {accountColor(account)}"
          onclick={() => onsearchhit?.(hit)}
        >
          <span class="avatar-wrap">
            <span class="avatar" class:group={hit.conversation.conversation_type === 'group'} style="--h: {senderHue(displayTitle(hit.conversation))}">
              {#if conversationAvatar(hit.conversation)}
                <img class="avatar-img" src={conversationAvatar(hit.conversation) ?? ''} alt="" />
              {:else}
                {getInitials(displayTitle(hit.conversation))}
              {/if}
            </span>
            {#if account}
              <span class="network-badge" style="background: {channelColor?.(account.connector_id) ?? CONNECTOR_COLORS[account.connector_id] ?? '#888'}">
                <NetworkIcon connectorId={account.connector_id} size={10} />
              </span>
            {/if}
          </span>
          <span class="search-hit-text">
          <span class="search-hit-head">
            <span class="search-hit-title">{listTitle(hit.conversation)}</span>
            {#if accountLabel}
              <span class="account-chip" title={accountLabel}>{accountLabel}</span>
            {/if}
            <span class="search-hit-time">{shortTime(hit.message.timestamp)}</span>
          </span>
          <span class="search-hit-body">{hit.matched_filename ? '📎 ' : ''}{#each markMatch(matchPreview(hit)) as part}{#if part.hit}<mark>{part.text}</mark>{:else}{part.text}{/if}{/each}</span>
          </span>
        </button>
      {/each}
    {/if}

    {#if searchError}
      <div class="list-loading" role="alert">{searchError}</div>
    {:else if searchStage !== 'idle'}
      <div class="list-loading" role="status">{searchStage === 'mail' ? 'Searching the mail server…' : 'Searching…'}</div>
    {:else if searchQuery.trim() ? searchNameHits.length === 0 && searchMessageHits.length === 0 : !searchQuery && conversations.length === 0}
      <div class="empty">
        {#if !searchQuery && !showArchived && accounts.length === 0}
          <div class="welcome">
            <div class="orbit" aria-hidden="true">
              {#each ['messenger', 'whatsapp', 'telegram', 'zalo', 'instagram', 'workai'] as id (id)}
                <span style="--c: {CONNECTOR_COLORS[id]}"><NetworkIcon connectorId={id} size={24} /></span>
              {/each}
            </div>
            <h2>All your messages in one place</h2>
            <p>Connect the apps you use. Messages stay on this computer.</p>
            <button type="button" onclick={() => onaddaccount?.()}>Connect an account</button>
          </div>
        {:else}
        <div class="empty-icon">
          <svg width="32" height="32" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5">
            <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>
          </svg>
        </div>
        {#if searchQuery}
          <p>Nothing found. Try a shorter word.</p>
        {:else}
          <p>{showArchived ? 'No archived chats' : 'No chats yet'}</p>
          <p class="hint">{showArchived ? 'Right-click a chat to archive it' : 'Connect an account in Settings'}</p>
        {/if}
        {/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .conv-list {
    width: 100%;
    min-width: 0;
    max-width: none;
    min-height: 0;
    background: var(--bg-panel);
    border-right: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    flex: 1 1 auto;
    position: relative;
    overflow: hidden;
  }

  .search-all {
    flex-shrink: 0;
    border: 1px solid var(--border-subtle);
    background: transparent;
    border-radius: 999px;
    padding: 3px 10px;
    font-size: 11px;
    font-weight: 600;
    cursor: pointer;
    color: var(--text-muted);
    touch-action: manipulation;
  }

  .search-all:hover {
    background: var(--bg-hover);
    color: var(--text);
  }

  .search-all.active {
    background: var(--accent);
    color: var(--text-on-accent, var(--primary-foreground, #ffffff));
    border-color: transparent;
  }

  .search-hit-time {
    flex-shrink: 0;
    margin-left: auto;
    font-size: 10px;
    color: var(--text-muted);
  }

  .search-hit-head .account-chip + .search-hit-time {
    margin-left: 0;
  }

  .search-hit-row {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    width: 100%;
    padding: 10px 14px;
    border: none;
    border-bottom: 1px solid var(--border-subtle);
    background: transparent;
    cursor: pointer;
    text-align: left;
  }

  .search-hit-row:hover {
    background: var(--bg-hover);
  }

  .search-hit-head {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    min-width: 0;
  }

  .search-hit-title {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-primary);
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .account-chip {
    margin-left: auto;
    flex: 0 1 auto;
    min-width: 0;
    max-width: 45%;
    padding: 1px 5px;
    border-radius: 999px;
    background: var(--bg-hover);
    font-size: 9px;
    font-weight: 600;
    line-height: 1.4;
    color: var(--text-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .search-hit-body {
    font-size: 12px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 100%;
  }

  .header {
    padding: 20px 16px 14px;
    border-bottom: 1px solid var(--border-subtle);
    flex-shrink: 0;
  }

  .header-mobile-bar,
  .header-mobile-search {
    display: none;
  }

  .header-desktop {
    display: block;
  }

  .header-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-bottom: 14px;
  }

  .header-title-row {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }

  .header-actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .header-text-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 32px;
    padding: 0 10px;
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--bg-hover);
    color: var(--text-secondary);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
  }

  .header-text-btn.active {
    background: var(--accent);
    color: white;
    border-color: transparent;
  }

  .header-text-btn.new-btn {
    background: var(--accent);
    color: white;
    border-color: transparent;
  }

  .new-wrap {
    position: relative;
  }

  .new-menu {
    position: absolute;
    top: calc(100% + 6px);
    right: 0;
    z-index: 20;
    min-width: 140px;
    background: var(--bg-panel);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.12);
    padding: 4px;
    display: flex;
    flex-direction: column;
  }

  .new-menu button {
    text-align: left;
    border: none;
    background: transparent;
    color: var(--text-primary);
    padding: 8px 10px;
    border-radius: 6px;
    font-size: 13px;
    cursor: pointer;
  }

  .new-menu button:hover {
    background: var(--bg-hover);
  }

  .menu-dismiss {
    position: fixed;
    inset: 0;
    z-index: 15;
    border: none;
    background: transparent;
    cursor: default;
  }

  .compose-overlay {
    position: absolute;
    inset: 0;
    z-index: 30;
    background: color-mix(in srgb, var(--bg-app, #111) 45%, transparent);
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding: 48px 16px 16px;
  }

  .compose-card {
    width: 100%;
    max-width: 360px;
    background: var(--bg-panel);
    border: 1px solid var(--border-subtle);
    border-radius: 12px;
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    max-height: calc(100% - 24px);
  }

  .compose-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .compose-head h2 {
    margin: 0;
    font-size: 16px;
  }

  .compose-close {
    border: none;
    background: transparent;
    font-size: 22px;
    line-height: 1;
    cursor: pointer;
    color: var(--text-muted);
  }

  .compose-input {
    width: 100%;
    height: 38px;
    border: 1px solid var(--border-subtle);
    border-radius: 8px;
    padding: 0 10px;
    background: var(--bg-app, var(--bg-panel));
    color: var(--text-primary);
  }

  .compose-search {
    height: 40px;
    padding: 0 12px;
    font-size: 14px;
  }

  .compose-account {
    height: 36px;
    width: 100%;
  }

  .compose-search-row {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .compose-toggle {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 12px;
    color: var(--text-muted);
    cursor: pointer;
    user-select: none;
  }

  .compose-hint,
  .compose-empty {
    margin: 0;
    font-size: 12px;
    color: var(--text-muted);
  }

  .compose-error {
    margin: 0;
    font-size: 12px;
    color: var(--destructive, #e5484d);
  }

  .compose-list {
    overflow-y: auto;
    flex: 1;
    min-height: 120px;
    display: flex;
    flex-direction: column;
  }

  .compose-row {
    display: flex;
    flex-direction: row;
    align-items: center;
    gap: 10px;
    border: none;
    background: transparent;
    padding: 6px;
    border-radius: 8px;
    cursor: pointer;
    text-align: left;
    color: inherit;
    flex-shrink: 0;
  }

  .compose-row:hover,
  .compose-row.picked {
    background: var(--bg-hover);
  }

  .compose-avatar {
    width: 32px;
    height: 32px;
    border-radius: 50%;
    flex-shrink: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 12px;
    font-weight: 600;
    color: white;
    overflow: hidden;
  }

  .compose-text {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
  }

  .compose-name {
    font-size: 13px;
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .compose-jid {
    font-size: 11px;
    color: var(--text-muted);
  }

  .compose-submit {
    height: 36px;
    border: none;
    border-radius: 8px;
    background: var(--accent);
    color: white;
    font-weight: 600;
    cursor: pointer;
  }

  .avatar-img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }

  .compose-btn,
  .search-toggle {
    display: flex;
    align-items: center;
    justify-content: center;
    border: none;
    cursor: pointer;
    flex-shrink: 0;
    touch-action: manipulation;
    -webkit-tap-highlight-color: transparent;
    transition: background 0.15s ease, transform 0.1s ease;
  }

  .compose-btn {
    width: 48px;
    height: 48px;
    min-width: 48px;
    min-height: 48px;
    border-radius: var(--radius-full);
    background: var(--accent);
    color: white;
  }

  .compose-btn:active {
    transform: scale(0.94);
    background: var(--accent-hover);
  }

  .search-toggle {
    width: 44px;
    height: 44px;
    min-width: 44px;
    min-height: 44px;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--text-secondary);
  }

  .search-toggle:active {
    background: var(--bg-hover);
  }

  .filters {
    display: none;
    gap: 8px;
    overflow-x: auto;
    -webkit-overflow-scrolling: touch;
    scrollbar-width: none;
    padding-bottom: 2px;
  }

  .filters-desktop {
    display: none;
    margin-bottom: 12px;
  }

  .filters::-webkit-scrollbar {
    display: none;
  }

  .filter-chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 36px;
    min-height: 36px;
    padding: 0 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius-full);
    background: transparent;
    color: var(--text-secondary);
    font-size: 13px;
    font-weight: 500;
    white-space: nowrap;
    cursor: pointer;
    flex-shrink: 0;
    touch-action: manipulation;
    -webkit-tap-highlight-color: transparent;
    transition: background 0.15s ease, border-color 0.15s ease, color 0.15s ease;
  }

  .filter-chip:active {
    background: var(--bg-hover);
  }

  .filter-chip.icon-only {
    padding: 0;
    width: 36px;
    justify-content: center;
  }

  .filter-chip.active {
    background: color-mix(in srgb, var(--chip-color, var(--accent)) 15%, transparent);
    border-color: color-mix(in srgb, var(--chip-color, var(--accent)) 45%, transparent);
    color: var(--text);
  }

  .filter-chip:not(.active):hover {
    background: var(--bg-hover);
    border-color: var(--text-muted);
  }

  h1 {
    font-size: 22px;
    font-weight: 700;
    letter-spacing: -0.03em;
    line-height: 1.2;
  }

  .header-badge {
    min-width: 22px;
    height: 22px;
    padding: 0 7px;
    background: var(--accent-muted);
    color: var(--accent);
    font-size: 12px;
    font-weight: 600;
    border-radius: var(--radius-full);
    display: flex;
    align-items: center;
    justify-content: center;
  }

  @keyframes unread-breathe {
    0%,
    100% {
      transform: scale(1);
      opacity: 1;
    }
    50% {
      transform: scale(1.12);
      opacity: 0.88;
    }
  }

  .conv-item.muted .unread-badge {
    opacity: 0.72;
  }

  .search {
    display: flex;
    align-items: center;
    gap: 8px;
    background: var(--bg-input);
    border: 1px solid transparent;
    border-radius: var(--radius-md);
    padding: 0 12px;
    height: 40px;
    color: var(--text-muted);
    cursor: text;
    transition: background 0.15s ease;
  }

  /* The pill carries the focus state; the input inside has no border or ring of its own. */
  .search:focus-within {
    background: color-mix(in srgb, var(--bg-input) 86%, var(--text) 14%);
  }

  .search.has-value {
    padding-right: 8px;
  }

  /* `!important`: app.css styles every text input with a border, background and focus ring
     through a long :not() selector that would otherwise outrank this rule. */
  .search input {
    flex: 1;
    align-self: stretch;
    width: 100%;
    height: 100%;
    min-width: 0;
    margin: 0;
    padding: 0;
    border: none !important;
    border-radius: 0 !important;
    background: transparent !important;
    box-shadow: none !important;
    outline: none !important;
    color: var(--text);
    font-size: 14px;
    font-weight: 400;
  }

  .search input::placeholder {
    color: var(--text-muted);
  }

  .clear-search,
  .search-close {
    display: flex;
    align-items: center;
    justify-content: center;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    flex-shrink: 0;
    touch-action: manipulation;
    -webkit-tap-highlight-color: transparent;
  }

  .clear-search {
    width: 22px;
    height: 22px;
  }

  .clear-search:hover {
    background: var(--bg-hover);
    color: var(--text);
  }

  .search-close {
    width: 36px;
    height: 36px;
    min-width: 36px;
    min-height: 36px;
  }

  .search-close:active {
    background: var(--bg-hover);
    color: var(--text);
  }

  .toast {
    position: absolute;
    left: 50%;
    bottom: calc(16px + var(--safe-bottom, 0px));
    transform: translateX(-50%);
    z-index: 50;
    padding: 10px 18px;
    background: var(--text);
    color: var(--bg-main);
    font-size: 14px;
    font-weight: 500;
    border-radius: var(--radius-full);
    box-shadow: var(--shadow-md, 0 4px 16px rgba(0, 0, 0, 0.2));
    white-space: nowrap;
    pointer-events: none;
    animation: toast-in 0.2s ease;
  }

  @keyframes toast-in {
    from {
      opacity: 0;
      transform: translateX(-50%) translateY(8px);
    }
    to {
      opacity: 1;
      transform: translateX(-50%) translateY(0);
    }
  }

  .section-label {
    padding: 10px 16px 4px;
    font-size: 11px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--text-muted);
  }

  .conv-row-desktop {
    display: block;
  }

  .list {
    flex: 1 1 auto;
    min-height: 0;
    overflow-y: auto;
    overflow-x: hidden;
    overscroll-behavior: contain;
    padding: 4px 0;
    display: flex;
    flex-direction: column;
    position: relative;
    z-index: 0;
    background: var(--bg-panel);
  }

  .list-sentinel {
    flex-shrink: 0;
    min-height: 1px;
    padding: 8px 16px 12px;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .list-loading {
    font-size: 12px;
    color: var(--text-muted);
  }

  .pinned-row {
    display: flex;
    flex: 0 0 auto;
    align-self: stretch;
    gap: 5px;
    overflow-x: auto;
    overflow-y: hidden;
    padding: 8px 10px 6px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-panel);
    scrollbar-width: none;
    touch-action: pan-x;
    overscroll-behavior-x: contain;
    position: relative;
    z-index: 2;
    isolation: isolate;
  }

  .pinned-row::-webkit-scrollbar {
    display: none;
  }

  .pin-item {
    flex: 0 0 auto;
    width: 52px;
    border: none;
    background: transparent;
    padding: 3px 0 1px;
    border-radius: var(--radius-md);
    cursor: pointer;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 3px;
    color: var(--text);
    touch-action: manipulation;
    -webkit-tap-highlight-color: transparent;
    transition: background 0.12s ease;
  }

  .pin-item:hover {
    background: var(--bg-hover);
  }

  .pin-item:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }

  .pin-avatar {
    width: 36px;
    height: 36px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 12px;
    font-weight: 600;
    color: white;
    letter-spacing: -0.02em;
    overflow: hidden;
    transition: transform 0.1s ease, box-shadow 0.12s ease;
  }

  .pin-item:active .pin-avatar {
    transform: scale(0.94);
  }

  .pin-item.selected .pin-avatar {
    box-shadow: 0 0 0 2px var(--bg-panel), 0 0 0 4px var(--accent);
  }

  .pin-item.muted .pin-avatar {
    opacity: 0.75;
  }

  /* Sized here, not on .unread-badge alone: that rule comes later and would win the tie. */
  .pin-item .pin-badge {
    position: absolute;
    top: -2px;
    right: -4px;
    min-width: 16px;
    height: 16px;
    padding: 0 3px;
    font-size: 9px;
    border: 2px solid var(--bg-panel);
    box-sizing: content-box;
  }

  .pin-name {
    display: block;
    width: calc(100% - 6px);
    margin: 0 3px;
    overflow: hidden;
    white-space: nowrap;
    text-align: center;
    font-size: 10px;
    line-height: 1.2;
    color: var(--text-muted);
  }

  .pin-accent {
    display: block;
    width: 22px;
    height: 3px;
    margin-top: 1px;
    border-radius: 3px;
    background: var(--account-color);
  }

  .pin-item.unread .pin-name,
  .pin-item.selected .pin-name {
    color: var(--text-secondary);
    font-weight: 500;
  }

  .pin-name > span {
    display: inline-block;
    min-width: max-content;
  }

  /* Long names fade out at the edge and scroll (transform only) while hovered or focused. */
  .pin-name:global(.overflowing) {
    text-align: start;
    -webkit-mask-image: linear-gradient(90deg, #000 78%, transparent);
    mask-image: linear-gradient(90deg, #000 78%, transparent);
  }

  .pin-item:hover .pin-name:global(.overflowing),
  .pin-item:focus-visible .pin-name:global(.overflowing) {
    -webkit-mask-image: none;
    mask-image: none;
  }

  .pin-item:hover .pin-name:global(.overflowing) > span,
  .pin-item:focus-visible .pin-name:global(.overflowing) > span {
    animation: marquee var(--marquee-duration) linear infinite;
  }

  /* No hover on touch screens: let the selected chat's long name scroll instead. */
  @media (hover: none) {
    .pin-item.selected .pin-name:global(.overflowing) {
      -webkit-mask-image: none;
      mask-image: none;
    }

    .pin-item.selected .pin-name:global(.overflowing) > span {
      animation: marquee var(--marquee-duration) linear infinite;
    }
  }

  .conv-item {
    width: calc(100% - 12px);
    margin: 0 6px;
    display: flex;
    flex-shrink: 0;
    align-items: center;
    gap: 11px;
    padding: 9px 10px;
    min-height: 62px;
    /* Rows below the fold skip layout and paint until they scroll into view. */
    content-visibility: auto;
    contain-intrinsic-size: auto 64px;
    border: none;
    border-radius: var(--radius-md);
    background: transparent;
    cursor: pointer;
    text-align: left;
    color: inherit;
    transition: background 0.12s ease;
  }

  .conv-item.account-stripe,
  .search-hit-row.account-stripe { position: relative; }
  .conv-item.account-stripe::before,
  .search-hit-row.account-stripe::before { content: ""; position: absolute; left: 0; top: 6px; bottom: 6px; width: 3px; border-radius: 3px; background: var(--account-color); }

  .conv-item:hover {
    background: var(--bg-hover);
  }

  .conv-item.selected {
    background: var(--bg-active);
    box-shadow: inset 0 0 0 1px var(--border-subtle);
  }

  .conv-item.keyboard-focus {
    background: var(--bg-hover);
    box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 35%, transparent);
  }

  .conv-item.unread {
    background: color-mix(in srgb, var(--accent-muted) 22%, transparent);
  }

  .conv-item.unread.selected {
    background: color-mix(in srgb, var(--accent-muted) 18%, var(--bg-active));
    box-shadow: inset 0 0 0 1px var(--border-subtle);
  }

  .avatar-wrap {
    position: relative;
    flex-shrink: 0;
  }

  .avatar {
    width: 44px;
    height: 44px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 15px;
    font-weight: 600;
    color: white;
    letter-spacing: -0.02em;
    overflow: hidden;
  }

  .network-badge {
    position: absolute;
    bottom: -1px;
    right: -2px;
    width: 17px;
    height: 17px;
    border-radius: 50%;
    color: white;
    display: flex;
    align-items: center;
    justify-content: center;
    border: 2px solid var(--bg-panel);
    box-shadow: var(--shadow-sm);
  }

  .content {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 3px;
    padding-top: 1px;
  }

  .row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
  }

  .title-row {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    flex: 1;
  }

  .pin-icon { position: absolute; top: -3px; left: -3px; z-index: 1; width: 16px; height: 16px; display: grid; place-items: center; border-radius: 50%; color: var(--text-muted); background: var(--bg-panel); }
  .business-icon { color: var(--accent); font-size: 12px; flex-shrink: 0; }

  .title {
    font-size: 1rem;
    font-weight: 500;
    color: var(--text);
    white-space: nowrap;
    overflow: hidden;
    letter-spacing: -0.01em;
    min-width: 0;
  }

  .title > span {
    display: inline-block;
    min-width: max-content;
  }

  .conv-item.unread .title {
    font-weight: 600;
    color: var(--text);
  }

  .time {
    font-size: 9px;
    font-weight: 500;
    color: color-mix(in srgb, var(--accent) 65%, var(--text-muted));
    flex-shrink: 0;
    letter-spacing: 0.01em;
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }

  .conv-item.unread .time {
    color: var(--accent);
  }

  .preview-row {
    align-items: center;
    gap: 4px;
  }

  .preview-row :global(.dir) { font-size: 0.93rem; }

  .preview {
    font-size: 0.93rem;
    color: var(--text-muted);
    white-space: nowrap;
    overflow: hidden;
    flex: 1;
    min-width: 0;
    line-height: 1.35;
  }

  .preview > span { display: inline-block; min-width: max-content; }
  .draft-label { color: var(--danger, #e5484d); font-weight: 600; }

  /* The title and preview scroll only while their row is hovered or focused, so no marquee
     runs at rest. */
  .conv-item:hover .preview:global(.overflowing) > span,
  .conv-item:focus-visible .preview:global(.overflowing) > span,
  .conv-item:hover .title:global(.overflowing) > span,
  .conv-item:focus-visible .title:global(.overflowing) > span {
    animation: marquee var(--marquee-duration) linear infinite;
  }

  /* No hover on touch screens: let the selected chat's long title and preview scroll instead. */
  @media (hover: none) {
    .conv-item.selected .preview:global(.overflowing) > span,
    .conv-item.selected .title:global(.overflowing) > span {
      animation: marquee var(--marquee-duration) linear infinite;
    }
  }
  @keyframes marquee { 0%, 20% { transform: translateX(0); } 95%, 100% { transform: translateX(calc(-1 * var(--marquee-distance))); } }

  .conv-item.unread .preview {
    color: var(--text-secondary);
    font-weight: 500;
  }

  .conv-item.muted .preview {
    opacity: 0.75;
  }

  .unread-badge {
    min-width: 19px;
    height: 19px;
    padding: 0 5px;
    background: var(--accent);
    color: white;
    font-size: 10px;
    font-weight: 700;
    letter-spacing: -0.02em;
    border-radius: var(--radius-full);
    display: flex;
    align-items: center;
    justify-content: center;
    flex: 0 0 auto;
    box-shadow: 0 0 0 0 color-mix(in srgb, var(--accent) 40%, transparent);
  }

  .empty {
    padding: 56px 24px;
    text-align: center;
    color: var(--text-muted);
  }

  .empty-icon {
    opacity: 0.25;
    margin-bottom: 12px;
    display: flex;
    justify-content: center;
  }

  .empty p {
    font-size: 14px;
    font-weight: 500;
    color: var(--text-secondary);
  }

  .hint {
    font-size: 13px;
    margin-top: 4px;
    color: var(--text-muted);
    font-weight: 400;
  }

  @media (max-width: 639px) {
    .conv-list {
      width: 100%;
      min-width: 0;
      max-width: none;
      border-right: none;
      flex: 1;
    }

    .header {
      padding: calc(12px + var(--safe-top)) 16px 12px;
    }

    .header-desktop {
      display: none;
    }

    .header-mobile-bar {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 8px;
    }

    .section-label-desktop,
    .conv-row-desktop {
      display: block;
    }

    .header-mobile-search {
      display: none;
    }

    .header.search-open .header-mobile-bar {
      display: none;
    }

    .header.search-open .header-mobile-search {
      display: block;
    }

    .header.search-open {
      padding-bottom: 10px;
    }

    .filters-mobile {
      display: flex;
      gap: 8px;
      margin-top: 10px;
    }

    .search-expanded {
      height: 44px;
      padding: 0 6px 0 14px;
    }

    .filter-chip {
      height: 44px;
      min-height: 44px;
    }

    .filter-chip.icon-only {
      width: 44px;
    }

    .list {
      padding: 2px 0 8px;
    }

    .conv-item {
      width: 100%;
      margin: 0;
      padding: 12px 16px;
      min-height: 72px;
      gap: 12px;
      border-radius: 0;
      touch-action: manipulation;
      -webkit-tap-highlight-color: transparent;
    }

    .conv-item:active {
      background: var(--bg-hover);
    }

    .avatar {
      width: 48px;
      height: 48px;
      font-size: 16px;
    }

    .network-badge {
      width: 18px;
      height: 18px;
    }

    .title {
      font-size: 15px;
    }

    .preview {
      font-size: 14px;
    }

    .empty {
      padding: 48px 24px calc(24px + var(--safe-bottom));
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .preview:global(.overflowing) > span { animation: none; }
    .title:global(.overflowing) > span { animation: none; }
    .pin-item:hover .pin-name:global(.overflowing) > span,
    .pin-item:focus-visible .pin-name:global(.overflowing) > span,
    .pin-item.selected .pin-name:global(.overflowing) > span {
      animation: none;
    }
  }

  @media (min-width: 640px) {
    .filters-desktop {
      display: flex;
    }
  }

  /* ---- Panel look: people carry the colour, the chrome stays quiet ---- */
  .conv-list { background: radial-gradient(130% 260px at 20% -60px, #2c3858 0%, transparent 100%) var(--bg-panel); }
  .bar { display: flex; align-items: center; gap: 6px; padding: 14px 12px 12px 14px; position: relative; z-index: 40; background: none; }
  .bar .search { flex: 1; min-width: 0; height: 42px; border-radius: 14px; background: color-mix(in oklab, var(--bg-input) 80%, transparent); box-shadow: inset 0 0 0 1px var(--border-subtle); transition: box-shadow .15s, background .15s; }
  .bar .search:focus-within { background: var(--bg-input); box-shadow: inset 0 0 0 1.5px var(--accent); }
  .bar-btn { display: grid; place-items: center; width: 42px; height: 42px; border: 0; border-radius: 14px; background: transparent; color: var(--text-secondary); cursor: pointer; transition: background .15s, color .15s; }
  .bar-btn:hover, .bar-btn[aria-expanded='true'] { background: var(--bg-hover); color: var(--text); }
  .bar-btn:focus-visible, .archive-strip:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
  .apps { display: flex; flex-wrap: wrap; gap: 6px; padding: 0 14px 10px; }
  .apps button { display: inline-flex; align-items: center; justify-content: center; gap: 7px; min-width: 44px; height: 34px; padding: 0 13px; border: 0; border-radius: 12px; background: var(--bg-hover); color: var(--text-secondary); font: inherit; font-size: 13px; font-weight: 600; cursor: pointer; transition: background .15s, color .15s; }
  .apps button:hover { color: var(--text); background: var(--bg-active); }
  .apps button.on { background: color-mix(in oklab, var(--net, var(--accent)) 62%, #18203a); color: #fff; }
  .apps button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .archive-strip { margin: 0 14px 8px; padding: 9px 13px; border: 0; border-radius: 12px; background: var(--bg-hover); color: var(--text-secondary); font: inherit; font-size: 13px; text-align: left; cursor: pointer; }
  .conv-list .list { padding: 0 8px 12px; background: none; }
  .list .conv-item { width: 100%; margin: 0 0 2px; padding: 10px 12px 10px 4px; min-height: 68px; gap: 11px; border-radius: 16px; transition: background .15s; }
  .list .conv-item.unread { background: none; }
  .list .conv-item:hover { background: var(--bg-hover); }
  .list .conv-item:active { background: var(--bg-active); }
  .list .conv-item.account-stripe::before, .list .search-hit-row.account-stripe::before { display: none; }
  .list .conv-item:focus-visible, .list .search-hit-row:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
  .list .conv-item.selected { background: var(--bg-active); box-shadow: none; }
  .slot { flex: 0 0 20px; display: grid; place-items: center; }
  .slot kbd { border: 0; background: none; font: 500 12px/1 var(--font); font-variant-numeric: tabular-nums; color: var(--text-muted); }
  .conv-item:hover .slot kbd { color: var(--text); }
  .list .avatar { display: grid; place-items: center; width: 46px; height: 46px; font-size: 15px; font-weight: 600; border-radius: 50%; color: #fff; background: linear-gradient(150deg, oklch(0.62 0.115 var(--h, 260)), oklch(0.44 0.105 calc(var(--h, 260) + 28))); overflow: hidden; }
  .list .avatar.group { border-radius: 15px; }
  .list .network-badge { width: 19px; height: 19px; right: -4px; bottom: -4px; border: 2.5px solid var(--bg-panel); box-sizing: content-box; width: 17px; height: 17px; }
  .list .conv-item:hover .network-badge { border-color: var(--bg-hover); }
  .list .title { font-size: 15px; font-weight: 500; color: var(--text-secondary); }
  .list .unread .title { font-weight: 600; color: var(--text); }
  .list .preview { font-size: 13px; color: var(--text-muted); font-weight: 400; }
  .list .unread .preview { color: var(--text-secondary); }
  .list .time { font-size: 12px; color: var(--text-muted); font-weight: 400; font-variant-numeric: tabular-nums; }
  .list .unread .time { color: var(--accent); }
  .list .unread.muted .time { color: var(--text-muted); }
  .list .pin-icon { position: static; display: inline-flex; width: auto; height: auto; padding: 0; margin-left: auto; background: none; border: 0; box-shadow: none; color: var(--text-muted); }
  .list .pin-icon + .time { margin-left: 0; }
  .list .unread-badge { display: grid; place-items: center; min-width: 20px; height: 20px; padding: 0 6px; border-radius: 10px; background: var(--accent); color: var(--text-on-accent); font-size: 12px; font-weight: 600; font-variant-numeric: tabular-nums; animation: none; box-shadow: none; }
  .list .muted .unread-badge { background: var(--bg-active); color: var(--text-secondary); }
  .list .search-hit-row { display: flex; flex-direction: row; align-items: center; gap: 13px; padding: 9px 12px; border: 0; border-radius: 16px; }
  .list .search-hit-row:hover { background: var(--bg-hover); }
  .search-hit-text { flex: 1; min-width: 0; display: grid; gap: 3px; }
  .list .search-hit-title { font-size: 14.5px; font-weight: 600; }
  .list .search-hit-body { font-size: 13px; color: var(--text-secondary); }
  .search-hit-body mark { padding: 0 2px; border-radius: 4px; background: var(--accent-muted); color: var(--accent-hover); }
  .list .account-chip { display: none; }
  .list .search-hit-time { margin-left: auto; font-size: 12px; font-variant-numeric: tabular-nums; }
  .list .title, .list .preview { letter-spacing: 0; }
  .list .section-label { padding: 10px 12px 6px; text-transform: none; letter-spacing: 0; font-size: 13px; font-weight: 500; color: var(--text-muted); }
  .new-menu { border-radius: 14px; box-shadow: 0 16px 40px #0008; }

  .welcome { display: grid; justify-items: center; gap: 10px; padding: 64px 24px 0; text-align: center; }
  .orbit { display: flex; margin-bottom: 18px; }
  .orbit span { display: grid; place-items: center; width: 60px; height: 60px; margin: 0 -5px; border-radius: 20px; background: var(--c); color: #fff; box-shadow: 0 0 0 4px var(--bg-panel), 0 14px 30px -10px var(--c); }
  .orbit span:nth-child(odd) { transform: translateY(8px) rotate(-5deg); }
  .orbit span:nth-child(even) { transform: translateY(-6px) rotate(4deg); }
  .welcome h2 { font-size: 21px; font-weight: 600; color: var(--text); letter-spacing: -0.01em; }
  .welcome p { max-width: 30ch; font-size: 14px; line-height: 1.6; color: var(--text-secondary); }
  .welcome button { margin-top: 12px; min-height: 44px; padding: 0 22px; border: 0; border-radius: 14px; background: var(--accent); color: var(--text-on-accent); font: 600 14.5px var(--font); cursor: pointer; transition: background .15s; }
  .welcome button:hover { background: var(--accent-hover); }
  .welcome button:focus-visible { outline: 2px solid var(--text); outline-offset: 2px; }
  /* ---- Depth: the panel takes the colour of the picked app, unread chats stand on their own ---- */
  .conv-list { background: radial-gradient(130% 300px at 20% -70px, color-mix(in oklab, var(--net, #4a62a0) 48%, var(--ink)) 0%, transparent 100%), linear-gradient(var(--deep-top), var(--deep-bottom)); }
  .bar .search { box-shadow: inset 0 0 0 1px #ffffff12, var(--edge, none); }
  .bar, .archive-strip { flex: none; }
  .apps { flex: none; flex-wrap: nowrap; gap: 2px; margin: 0 12px 8px; padding: 5px; border-radius: 20px; background: #0d111c66; box-shadow: inset 0 0 0 1px #ffffff0f; overflow-x: auto; scrollbar-width: none; }
  .apps button { flex: 1 0 auto; flex-direction: column; gap: 5px; min-width: 44px; height: auto; padding: 8px 2px 7px; border-radius: 16px; background: none; }
  .apps button:hover { background: #ffffff0d; }
  .apps button.on { background: color-mix(in oklab, var(--net, #7f94c4) 30%, var(--ink)); box-shadow: inset 0 0 0 1px color-mix(in oklab, var(--net, #7f94c4) 55%, transparent); }
  .app-tile { position: relative; display: grid; place-items: center; width: 32px; height: 32px; border-radius: 11px; background: linear-gradient(160deg, color-mix(in oklab, var(--net) 88%, #fff), var(--net)); color: #fff; box-shadow: 0 6px 14px -6px var(--net); }
  .app-tile.all { background: linear-gradient(160deg, #56658a, #3a4767); box-shadow: none; }
  .app-name { font-size: 11.5px; font-weight: 500; line-height: 1.2; }
  .apps .on .app-name { font-weight: 600; }
  /* Seven items still share one row at the panel's width. */
  .apps.tight { gap: 0; margin: 0 8px 8px; }
  .apps.tight button { min-width: 40px; }
  .apps.tight .app-name { font-size: 10.5px; letter-spacing: -.01em; }
  .app-count { position: absolute; top: -6px; right: -9px; min-width: 18px; height: 18px; padding: 0 5px; border-radius: 9px; background: var(--accent); color: var(--text-on-accent); font-size: 11px; font-weight: 600; line-height: 18px; text-align: center; font-variant-numeric: tabular-nums; box-shadow: 0 0 0 2.5px var(--ink); }
  .conv-list .list { padding: 0 12px 16px; }
  .list .section-label { padding: 12px 6px 6px; font-size: 12.5px; font-weight: 600; color: var(--text-secondary); }
  .list .conv-item { margin-bottom: 4px; padding: 10px 12px 10px 6px; border-radius: 18px; }
  .list .conv-item:hover { background: #ffffff0d; }
  .list .conv-item.unread { background: linear-gradient(100deg, color-mix(in oklab, var(--account-color) 24%, var(--raised)), var(--raised) 75%); box-shadow: inset 0 0 0 1px #ffffff12; }
  .list .conv-item.unread:hover { background: linear-gradient(100deg, color-mix(in oklab, var(--account-color) 32%, var(--raised-hover)), var(--raised-hover) 75%); }
  .list .conv-item.unread.muted { background: none; box-shadow: none; }
  .list .network-badge { border-color: var(--ink); }
  .list .conv-item:hover .network-badge { border-color: var(--raised); }
  .slot { flex-basis: 24px; }
  .slot kbd { display: grid; place-items: center; width: 20px; height: 21px; border-radius: 6px; background: var(--keycap); color: var(--text-secondary); font-size: 11.5px; box-shadow: inset 0 -2px 0 #0d111c80, inset 0 1px 0 #ffffff14; transition: transform .1s, box-shadow .1s; }
  .conv-item:hover .slot kbd { background: #35416390; }
  .conv-item:active .slot kbd { transform: translateY(1px); box-shadow: inset 0 1px 0 #ffffff14; }
  .list .avatar { box-shadow: var(--edge, none); }
  .new-menu { background: var(--float); border-color: #ffffff14; padding: 6px; }
  .new-menu button { border-radius: 10px; padding: 10px 12px; font-size: 13.5px; }
  .new-menu button:hover { background: #ffffff12; }
  @media (prefers-reduced-motion: reduce) { .slot kbd { transition: none; } }
  .new-menu button { white-space: nowrap; }
  .bar-btn { position: relative; }
  .bar-muted, .app-muted { position: absolute; display: grid; place-items: center; width: 17px; height: 17px; border-radius: 50%; background: #3a4566; color: #e4eaf8; box-shadow: 0 0 0 2px var(--ink); }
  .bar-muted { right: 1px; bottom: 1px; }
  .app-muted { right: -5px; bottom: -4px; }
</style>

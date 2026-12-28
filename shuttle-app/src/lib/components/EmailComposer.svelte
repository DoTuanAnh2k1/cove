<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { listEmailContacts } from '$lib/api';
  import { providerDraftDelay } from '$lib/providerDrafts';
  import { providerSaver } from '$lib/providerSaver';
  import { mailPrefs } from '$lib/mailPrefs.svelte';
  import type { RecipientFields } from '$lib/composeDrafts';
  import type { Outgoing } from '$lib/outbox';
  import {
    emailMessageView,
    formatEmailAddressListInput,
    cleanFileName,
    legacySubjectFromTitle,
    parseEmailAddressList,
    replyFromAddress,
    replyRecipients,
    type EmailAddress,
  } from '$lib/email';
  import {
    emailDraftHtml,
    emailHtmlHasContent,
    emailHtmlToPlainText,
    escapeHtml,
    restoreRemoteImages,
    sanitizeComposeHtml,
  } from '$lib/emailHtml';
  import PendingAttachments from '$lib/components/PendingAttachments.svelte';
  import type { PendingAttachment } from '$lib/attachments';
  import type { Account, Conversation, EmailContact, EmailSendPayload, Message } from '$lib/types';

  interface Props {
    conversation: Conversation;
    account?: Account | null;
    draft: string;
    subject?: string;
    replyingTo?: Message | null;
    replyingToAll?: boolean;
    messages?: Message[];
    pending?: PendingAttachment[];
    locked?: boolean;
    /** A forward composed in the thread: the original and what of its attachments is left out. */
    forward?: { source: Message; skip: number[] } | null;
    /** Recipients as the person last left them; null lets them follow the reply target. */
    fields?: RecipientFields | null;
    /** The alias chosen to send as, and the account's own aliases. */
    from?: string;
    aliases?: string[];
    /** A send being held for "Undo send", or on its way: nothing is editable meanwhile. */
    busy?: Outgoing | null;
    error?: string;
    uncertain?: boolean;
    /** Attached files that did not survive a restart. */
    lost?: string[];
    /** `signature` is the bare rich editor, for the account's signature. */
    variant?: 'mail' | 'signature';
    ondraft: (html: string) => void;
    onsubject?: (subject: string) => void;
    onfields?: (fields: RecipientFields) => void;
    onfrom?: (address: string) => void;
    onskip?: (skip: number[]) => void;
    onsubmit?: (payload: EmailSendPayload) => void | Promise<void>;
    onundo?: () => void;
    ondismisslost?: () => void;
    onremoveattachment?: (id: string) => void;
    onattach?: () => void;
    /** Stage a pasted or picked inline image as a MIME attachment too. */
    onattachfile?: (file: File) => void | Promise<void>;
    ondiscard?: () => void | Promise<void>;
    oncancelreply?: () => void;
  }

  let {
    conversation,
    account = null,
    draft,
    subject = '',
    replyingTo = null,
    replyingToAll = false,
    messages = [],
    pending = [],
    locked = false,
    forward = null,
    fields = null,
    from = '',
    aliases = [],
    busy = null,
    error = '',
    uncertain = false,
    lost = [],
    variant = 'mail',
    ondraft,
    onsubject,
    onfields,
    onfrom,
    onskip,
    onsubmit,
    onundo,
    ondismisslost,
    onremoveattachment,
    onattach,
    onattachfile,
    ondiscard,
    oncancelreply,
  }: Props = $props();

  const forwarding = $derived(!!forward);
  let editor = $state<HTMLDivElement | null>(null);
  let imageInput = $state<HTMLInputElement | null>(null);
  let linkInput = $state<HTMLInputElement | null>(null);
  let toInput = $state<HTMLInputElement | null>(null);
  let ccInput = $state<HTMLInputElement | null>(null);
  let bccInput = $state<HTMLInputElement | null>(null);
  let editorEmpty = $state(true);
  let submitting = $state(false);
  let loadedConversationId = '';
  let lastEmitted = '';
  let savedRange: Range | null = null;

  let contactField = $state<'to' | 'cc' | 'bcc' | null>(null);
  let contactOptions = $state<EmailContact[]>([]);
  let contactActive = $state(-1);
  let contactTimer: ReturnType<typeof setTimeout> | null = null;
  let contactSeq = 0;

  let deliveryReceipt = $state(false);
  let readReceipt = $state(false);
  let receiptOpen = $state(false);

  let linkOpen = $state(false);
  let linkUrl = $state('');
  let linkText = $state('');
  let textColor = $state('#1f2328');
  let highlightColor = $state('#fff3a3');

  let activeCommands = $state<Record<string, boolean>>({});
  let blockValue = $state('p');
  let toRecipients = $state<EmailAddress[]>([]);
  let ccRecipients = $state<EmailAddress[]>([]);
  let bccRecipients = $state<EmailAddress[]>([]);
  let toText = $state('');
  let ccText = $state('');
  let bccText = $state('');
  const knownNames = new Map<string, string>();
  const nameLookups = new Set<string>();
  let showCc = $state(false);
  let showBcc = $state(false);
  let recipientError = $state('');
  let recipientBaseKey = '';
  let recipientFullKey = '';
  let autoTo = '';
  let autoCc = '';
  let autoBcc = '';
  /** Typing is sanitised and handed to the page at a pause, not on every key. */
  const EMIT_PAUSE_MS = 600;
  let emitTimer: ReturnType<typeof setTimeout> | null = null;
  let unemitted = false;
  let fieldsOwned = false;
  let saveArmed = false;
  let now = $state(Date.now());

  const isNewCompose = $derived(
    !messages.length && conversation.remote_id.startsWith('compose:')
  );
  const subjectEditable = $derived(isNewCompose || forwarding);
  const originals = $derived.by<PendingAttachment[]>(() => {
    if (!forward) return [];
    const skip = new Set(forward.skip);
    return emailMessageView(forward.source)
      .attachments.filter((a) => !skip.has(a.index))
      .map((a) => ({
        id: `original:${a.index}`,
        kind: 'document',
        filename: cleanFileName(a.filename),
        mime: a.mime ?? 'application/octet-stream',
        size: a.size ?? 0,
        data_base64: '',
        preview: null,
      }));
  });
  const chips = $derived([...originals, ...pending]);
  const latestMessage = $derived(messages.length ? messages[messages.length - 1] : null);
  const contextMessage = $derived(replyingTo ?? latestMessage);
  const contextView = $derived(
    contextMessage ? emailMessageView(contextMessage, conversation.title) : null
  );
  const fromAddress = $derived(
    from || replyFromAddress(contextView, account?.identity, aliases)
  );
  const replySubject = $derived.by(() => {
    const base =
      (contextView?.subject && contextView.subject.trim()) ||
      legacySubjectFromTitle(conversation.title) ||
      '';
    if (!base) return '(no subject)';
    return /^re:/i.test(base) ? base : `Re: ${base}`;
  });
  function parseRecipientField(committed: EmailAddress[], draft: string) {
    const parsed = parseEmailAddressList(draft);
    const list = [...committed];
    const seen = new Set(list.map((a) => a.email.toLowerCase()));
    for (const address of parsed.list) {
      const key = address.email.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      list.push(address);
    }
    return { list, invalid: parsed.invalid };
  }

  const toParsed = $derived(parseRecipientField(toRecipients, toText));
  const ccParsed = $derived(parseRecipientField(ccRecipients, ccText));
  const bccParsed = $derived(parseRecipientField(bccRecipients, bccText));
  const recipientIssue = $derived.by(() => {
    if (recipientError) return recipientError;
    if (toText.trim() && toParsed.invalid.length) {
      return `Check recipient: ${toParsed.invalid[0]}`;
    }
    if (ccText.trim() && ccParsed.invalid.length) {
      return `Check Cc: ${ccParsed.invalid[0]}`;
    }
    if (bccText.trim() && bccParsed.invalid.length) {
      return `Check Bcc: ${bccParsed.invalid[0]}`;
    }
    return '';
  });
  const recipientsReady = $derived(
    toParsed.list.length > 0 &&
      toParsed.invalid.length === 0 &&
      ccParsed.invalid.length === 0 &&
      bccParsed.invalid.length === 0
  );
  const canSend = $derived(
    (!editorEmpty || chips.length > 0) && recipientsReady && !locked && !submitting && !busy && !uncertain && !lost.length
  );

  function normalizeLink(raw: string): string | null {
    const value = raw.trim();
    if (!value) return null;
    if (/^(https?:|mailto:|tel:)/i.test(value)) return value;
    if (/^[^\s/@]+@[^\s/@]+\.[^\s/@]+$/.test(value)) return `mailto:${value}`;
    if (/^[a-z0-9.-]+\.[a-z]{2,}(\/.*)?$/i.test(value)) return `https://${value}`;
    return null;
  }

  /** Cheap enough for every key: no sanitising, only whether anything is there. */
  function updateEditorEmpty() {
    if (!editor) return;
    editorEmpty =
      !editor.querySelector('img') && !(editor.textContent || '').replace(/\u200b/g, '').trim();
  }

  function syncDraft() {
    if (!editor) return;
    updateEditorEmpty();
    unemitted = true;
    if (emitTimer) window.clearTimeout(emitTimer);
    emitTimer = window.setTimeout(flush, EMIT_PAUSE_MS);
    armSave();
  }

  /** Hand what was typed to the page now: before it switches chat, sends, or goes away. */
  export function flush() {
    if (emitTimer) window.clearTimeout(emitTimer);
    emitTimer = null;
    if (!unemitted || !editor) return;
    unemitted = false;
    const clean = sanitizeComposeHtml(editor.innerHTML);
    // Browsers leave a stray <br> after selecting all and deleting; treat it as an empty draft.
    const value = emailHtmlHasContent(clean) ? clean : '';
    lastEmitted = value;
    ondraft(value);
  }

  /** Called before the page moves to another chat, while the editor still holds this one. */
  export function leave() {
    flush();
    // A chat merged away is already gone from the list, and has nothing left to save.
    if (saveArmed && conversation) {
      const payload = providerDraftPayload();
      armSave(() => payload);
    }
  }

  function saveSelection() {
    if (!editor) return;
    const sel = window.getSelection();
    if (!sel || !sel.rangeCount) return;
    const range = sel.getRangeAt(0);
    if (editor.contains(range.commonAncestorContainer)) {
      savedRange = range.cloneRange();
    }
  }

  function restoreSelection() {
    editor?.focus();
    if (savedRange) {
      const sel = window.getSelection();
      sel?.removeAllRanges();
      sel?.addRange(savedRange);
    }
  }

  function refreshActive() {
    if (!editor) return;
    const sel = window.getSelection();
    if (!sel || !sel.anchorNode || !editor.contains(sel.anchorNode)) return;
    const state = (cmd: string) => {
      try {
        return document.queryCommandState(cmd);
      } catch {
        return false;
      }
    };
    let block = 'p';
    try {
      const value = String(document.queryCommandValue('formatBlock') || '').toLowerCase();
      if (value && value !== 'div' && value !== 'normal') block = value;
    } catch {
      // queryCommandValue is not implemented on every webview.
    }
    blockValue = ['h1', 'h2', 'h3', 'pre', 'blockquote'].includes(block) ? block : 'p';
    activeCommands = {
      bold: state('bold'),
      italic: state('italic'),
      underline: state('underline'),
      strikeThrough: state('strikeThrough'),
      insertUnorderedList: state('insertUnorderedList'),
      insertOrderedList: state('insertOrderedList'),
      justifyLeft: state('justifyLeft'),
      justifyCenter: state('justifyCenter'),
      justifyRight: state('justifyRight'),
    };
  }

  function exec(command: string, value?: string) {
    if (!editor) return;
    editor.focus();
    try {
      document.execCommand('styleWithCSS', false, 'false');
    } catch {
      // ignored
    }
    document.execCommand(command, false, value);
    syncDraft();
    refreshActive();
  }

  function execBlock(value: string) {
    if (!editor) return;
    restoreSelection();
    applyBlock(value);
  }

  function applyBlock(value: string) {
    editor?.focus();
    try {
      document.execCommand('styleWithCSS', false, 'false');
    } catch {
      // ignored
    }
    const tag = value === 'p' ? 'p' : value;
    document.execCommand('formatBlock', false, tag);
    syncDraft();
    refreshActive();
  }

  function applyColor(command: 'foreColor' | 'backColor', color: string) {
    if (!editor) return;
    restoreSelection();
    try {
      document.execCommand('styleWithCSS', false, 'true');
    } catch {
      // ignored
    }
    document.execCommand(command, false, color);
    syncDraft();
    refreshActive();
  }

  function applyLink() {
    if (!editor) return;
    const url = normalizeLink(linkUrl);
    if (!url) {
      linkInput?.focus();
      return;
    }
    restoreSelection();
    const selectionText = savedRange?.toString().trim() ?? '';
    const label = linkText.trim() || selectionText || url;
    if (savedRange && !savedRange.collapsed) {
      document.execCommand('createLink', false, url);
    } else {
      document.execCommand(
        'insertHTML',
        false,
        `<a href="${escapeHtml(url)}">${escapeHtml(label)}</a>`
      );
    }
    linkOpen = false;
    linkUrl = '';
    linkText = '';
    syncDraft();
    refreshActive();
  }

  function removeLink() {
    restoreSelection();
    document.execCommand('unlink', false);
    linkOpen = false;
    linkUrl = '';
    linkText = '';
    syncDraft();
  }

  function onLinkKeydown(event: KeyboardEvent) {
    if (event.key !== 'Escape') return;
    event.preventDefault();
    event.stopPropagation();
    linkOpen = false;
  }

  function openLinkPopover() {
    saveSelection();
    let href = '';
    if (savedRange) {
      const node = savedRange.commonAncestorContainer;
      const element = node.nodeType === Node.ELEMENT_NODE ? (node as Element) : node.parentElement;
      const anchor = element?.closest('a');
      if (anchor && editor?.contains(anchor)) href = anchor.getAttribute('href') || '';
    }
    linkUrl = href;
    linkText = savedRange?.toString() ?? '';
    linkOpen = true;
    void tick().then(() => {
      linkInput?.focus();
      linkInput?.select();
    });
  }

  type RecipientField = 'to' | 'cc' | 'bcc';

  function recipientToken(text: string, caret: number): { start: number; query: string } {
    const pos = Math.max(0, Math.min(caret, text.length));
    const before = text.slice(0, pos);
    const match = /(?:^|[,;\n])([^,;\n]*)$/.exec(before);
    const raw = match?.[1] ?? '';
    const leading = raw.length - raw.trimStart().length;
    return { start: pos - raw.length + leading, query: raw.trim() };
  }

  function recipientDraft(field: RecipientField): string {
    return field === 'to' ? toText : field === 'cc' ? ccText : bccText;
  }

  function setRecipientDraft(field: RecipientField, value: string) {
    if (field === 'to') toText = value;
    else if (field === 'cc') ccText = value;
    else bccText = value;
  }

  function recipientInput(field: RecipientField): HTMLInputElement | null {
    return field === 'to' ? toInput : field === 'cc' ? ccInput : bccInput;
  }

  function recipientList(field: RecipientField): EmailAddress[] {
    return field === 'to' ? toRecipients : field === 'cc' ? ccRecipients : bccRecipients;
  }

  function setRecipientList(field: RecipientField, list: EmailAddress[]) {
    if (field === 'to') toRecipients = list;
    else if (field === 'cc') ccRecipients = list;
    else bccRecipients = list;
  }

  function recipientLabel(address: EmailAddress): string {
    const name = address.name.trim();
    return name && name.toLowerCase() !== address.email.toLowerCase()
      ? name
      : address.email;
  }

  function recipientSignature(list: EmailAddress[], draft: string): string {
    return `${formatEmailAddressListInput(list)}\u0000${draft.trim()}`;
  }

  function closeContacts() {
    if (contactTimer) {
      window.clearTimeout(contactTimer);
      contactTimer = null;
    }
    contactSeq++;
    contactField = null;
    contactOptions = [];
    contactActive = -1;
  }

  async function resolveRecipientName(field: RecipientField, email: string) {
    if (!account || account.connector_id !== 'email') return;
    const key = email.toLowerCase();
    if (nameLookups.has(key)) return;
    nameLookups.add(key);
    try {
      const rows = await listEmailContacts(account.id, email);
      const match = rows.find((row) => row.email.toLowerCase() === key);
      const name = match?.name?.trim() ?? '';
      if (!name || name.toLowerCase() === key) return;
      knownNames.set(key, name);
      setRecipientList(
        field,
        recipientList(field).map((item) =>
          item.email.toLowerCase() === key &&
          (!item.name.trim() || item.name.trim().toLowerCase() === key)
            ? { ...item, name }
            : item
        )
      );
      if (fieldsOwned) emitFields();
    } catch {
      // Keep the email chip when no contact name can be loaded.
    } finally {
      nameLookups.delete(key);
    }
  }

  function addRecipients(field: RecipientField, addresses: EmailAddress[]) {
    let list = [...recipientList(field)];
    for (const raw of addresses) {
      const email = raw.email.trim();
      if (!email) continue;
      const key = email.toLowerCase();
      const provided = raw.name.trim();
      const known =
        provided && provided.toLowerCase() !== key
          ? provided
          : knownNames.get(key) ?? '';
      const idx = list.findIndex((item) => item.email.toLowerCase() === key);
      if (idx >= 0) {
        const existing = list[idx];
        if ((!existing.name.trim() || existing.name.trim().toLowerCase() === key) && known) {
          list = list.map((item, i) => (i === idx ? { ...item, name: known } : item));
        }
      } else {
        list = [...list, { name: known, email }];
        if (known) knownNames.set(key, known);
        else void resolveRecipientName(field, email);
      }
    }
    setRecipientList(field, list);
  }

  /** The person changed the recipients: they are kept as they are from here on. */
  function ownFields() {
    fieldsOwned = true;
    autoTo = '\u0001';
    emitFields();
    armSave();
  }

  function emitFields() {
    onfields?.({
      to: $state.snapshot(toRecipients),
      cc: $state.snapshot(ccRecipients),
      bcc: $state.snapshot(bccRecipients),
      toText,
      ccText,
      bccText,
    });
  }

  function removeRecipient(field: RecipientField, email: string) {
    const key = email.toLowerCase();
    setRecipientList(
      field,
      recipientList(field).filter((item) => item.email.toLowerCase() !== key)
    );
    recipientError = '';
    ownFields();
  }

  function removeLastRecipient(field: RecipientField) {
    const list = recipientList(field);
    if (!list.length) return;
    setRecipientList(field, list.slice(0, -1));
    recipientError = '';
    ownFields();
  }

  function commitDraft(field: RecipientField): boolean {
    const text = recipientDraft(field);
    if (!text.trim()) return false;
    const parsed = parseEmailAddressList(text);
    if (parsed.invalid.length || !parsed.list.length) return false;
    addRecipients(field, parsed.list);
    setRecipientDraft(field, '');
    ownFields();
    closeContacts();
    return true;
  }

  function queryContacts(field: RecipientField, text: string, caret: number) {
    if (!account || account.connector_id !== 'email') return;
    const accountId = account.id;
    const token = recipientToken(text, caret);
    const hasQuery = !!token.query.trim();
    if (contactTimer) window.clearTimeout(contactTimer);
    contactField = field;
    contactOptions = [];
    contactActive = -1;
    const seq = ++contactSeq;
    contactTimer = window.setTimeout(() => {
      void listEmailContacts(accountId, token.query)
        .then((rows) => {
          if (seq !== contactSeq || contactField !== field) return;
          contactOptions = rows;
          contactActive = rows.length && hasQuery ? 0 : -1;
          for (const row of rows) {
            const key = row.email.trim().toLowerCase();
            const name = row.name.trim();
            if (key && name && name.toLowerCase() !== key) knownNames.set(key, name);
          }
        })
        .catch(() => {
          if (seq === contactSeq && contactField === field) {
            contactOptions = [];
            contactActive = -1;
          }
        });
    }, 110);
  }

  function onRecipientFocus(field: RecipientField, event: FocusEvent) {
    const input = event.currentTarget as HTMLInputElement;
    queryContacts(field, input.value, input.selectionStart ?? input.value.length);
  }

  function onRecipientInput(field: RecipientField, event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const raw = input.value;
    recipientError = '';
    if (/[,;\n]/.test(raw)) {
      const parts = raw.split(/[,;\n]/);
      const trailing = parts.pop() ?? '';
      const parsed = parseEmailAddressList(parts.join(','));
      if (!parsed.invalid.length) {
        if (parsed.list.length) addRecipients(field, parsed.list);
        const next = trailing.trimStart();
        setRecipientDraft(field, next);
        ownFields();
        input.value = next;
        const caret = next.length;
        try {
          input.setSelectionRange(caret, caret);
        } catch {
          // Some webviews reject selection changes before layout; focus still keeps typing.
        }
        if (next.trim()) queryContacts(field, next, caret);
        else closeContacts();
        return;
      }
    }
    setRecipientDraft(field, raw);
    ownFields();
    queryContacts(field, raw, input.selectionStart ?? raw.length);
  }

  function onRecipientBlur(field: RecipientField) {
    commitDraft(field);
    window.setTimeout(() => {
      if (contactField === field) closeContacts();
    }, 120);
  }

  function onRecipientKeydown(field: RecipientField, event: KeyboardEvent) {
    const menuOpen = contactField === field;
    if (menuOpen && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
      if (!contactOptions.length) return;
      event.preventDefault();
      const n = contactOptions.length;
      if (contactActive < 0) contactActive = event.key === 'ArrowDown' ? 0 : n - 1;
      else contactActive = (contactActive + (event.key === 'ArrowDown' ? 1 : n - 1)) % n;
    } else if (event.key === 'Enter' || event.key === 'Tab') {
      const picked = menuOpen && contactActive >= 0 ? contactOptions[contactActive] : undefined;
      if (picked) {
        event.preventDefault();
        void applyContact(picked);
      } else if (event.key === 'Enter' && commitDraft(field)) {
        event.preventDefault();
      }
    } else if (event.key === 'Escape' && menuOpen) {
      event.preventDefault();
      event.stopPropagation();
      closeContacts();
    } else if (event.key === 'Backspace' && !recipientDraft(field)) {
      if (recipientList(field).length) {
        event.preventDefault();
        removeLastRecipient(field);
      }
    }
  }

  async function applyContact(contact: EmailContact) {
    const field = contactField;
    if (!field) return;
    const input = recipientInput(field);
    const email = contact.email.trim();
    const name = contact.name.trim();
    if (name && name.toLowerCase() !== email.toLowerCase()) {
      knownNames.set(email.toLowerCase(), name);
    }
    addRecipients(field, [{ name, email }]);
    setRecipientDraft(field, '');
    ownFields();
    recipientError = '';
    closeContacts();
    await tick();
    input?.focus();
    input?.setSelectionRange(0, 0);
  }

  function insertInlineImage() {
    imageInput?.click();
  }

  function insertImageFile(file: File) {
    if (!file.type.startsWith('image/')) return;
    const reader = new FileReader();
    reader.onload = () => {
      const dataUrl = String(reader.result ?? '');
      if (!dataUrl.startsWith('data:image/')) return;
      restoreSelection();
      const html = `<img src="${dataUrl}" alt="${escapeHtml(file.name)}">`;
      document.execCommand('insertHTML', false, html);
      syncDraft();
      refreshActive();
    };
    reader.readAsDataURL(file);
    void onattachfile?.(file);
  }

  function insertPendingInline(item: PendingAttachment) {
    if (!editor || item.kind !== 'image' || !item.preview) return;
    if (savedRange) {
      restoreSelection();
    } else {
      editor.focus();
      const range = document.createRange();
      range.selectNodeContents(editor);
      range.collapse(false);
      const sel = window.getSelection();
      sel?.removeAllRanges();
      sel?.addRange(range);
    }
    const html = `<img src="${item.preview}" alt="${escapeHtml(item.filename)}">`;
    document.execCommand('insertHTML', false, html);
    syncDraft();
    refreshActive();
  }

  function onPickInlineImage(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (file) insertImageFile(file);
  }

  function onPaste(event: ClipboardEvent) {
    event.preventDefault();
    saveSelection();
    const files = Array.from(event.clipboardData?.files ?? []);
    const images = files.filter((file) => file.type.startsWith('image/'));
    if (images.length) {
      for (const file of images) insertImageFile(file);
      return;
    }
    const html = event.clipboardData?.getData('text/html') ?? '';
    const text = event.clipboardData?.getData('text/plain') ?? '';
    const insert = html
      ? sanitizeComposeHtml(html)
      : escapeHtml(text).replace(/\r\n/g, '\n').replace(/\n/g, '<br>');
    if (insert) document.execCommand('insertHTML', false, insert);
    syncDraft();
    refreshActive();
  }

  function clearFormatting() {
    if (!editor) return;
    restoreSelection();
    try {
      document.execCommand('styleWithCSS', false, 'false');
    } catch {
      // ignored
    }
    document.execCommand('removeFormat', false);
    document.execCommand('unlink', false);
    syncDraft();
    refreshActive();
  }

  function placeCaretAtStart() {
    if (!editor) return;
    editor.focus();
    const first = editor.firstElementChild ?? editor;
    const range = document.createRange();
    range.selectNodeContents(first);
    range.collapse(true);
    const sel = window.getSelection();
    sel?.removeAllRanges();
    sel?.addRange(range);
  }

  function placeCaretAtEnd() {
    const el = editor;
    if (!el) return;
    el.focus();
    const range = document.createRange();
    range.selectNodeContents(el);
    range.collapse(false);
    const sel = window.getSelection();
    sel?.removeAllRanges();
    sel?.addRange(range);
  }

  function recipientNames(): Record<string, string> {
    const names: Record<string, string> = {};
    for (const a of [...toParsed.list, ...ccParsed.list, ...bccParsed.list]) {
      const name = a.name.trim();
      if (name && name.toLowerCase() !== a.email.toLowerCase()) names[a.email.toLowerCase()] = name;
    }
    return names;
  }

  async function submit(confirmed = false) {
    if (!editor || locked || submitting || busy || lost.length || (uncertain && !confirmed)) return;
    if (!toParsed.list.length) {
      recipientError = 'Add at least one recipient email.';
      return;
    }
    if (toParsed.invalid.length || ccParsed.invalid.length || bccParsed.invalid.length) {
      recipientError = '';
      return;
    }
    if (editorEmpty && !chips.length) return;
    recipientError = '';
    submitting = true;
    try {
      flush();
      saveArmed = false;
      const clean = sanitizeComposeHtml(editor.innerHTML);
      const hasContent = emailHtmlHasContent(clean);
      const html = restoreRemoteImages(clean);
      await onsubmit?.({
        html: hasContent || chips.length ? html : '',
        text: emailHtmlToPlainText(clean),
        // Always explicit, so the core never guesses one from another mail of the thread.
        subject: subjectEditable ? subject.trim() : replySubject,
        to: toParsed.list.map((a) => a.email),
        cc: ccParsed.list.map((a) => a.email),
        bcc: bccParsed.list.map((a) => a.email),
        recipient_names: recipientNames(),
        from_address: aliases.length ? fromAddress : undefined,
        delivery_receipt: deliveryReceipt || undefined,
        read_receipt: readReceipt || undefined,
        forward_message_id: forward?.source.id,
        forward_skip_attachments: forward ? [...forward.skip] : undefined,
      });
    } catch {
      // The page shows the send error and keeps the draft.
    } finally {
      submitting = false;
    }
  }

  function onEditorKeydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      if (linkOpen) {
        event.preventDefault();
        event.stopPropagation();
        linkOpen = false;
        return;
      }
      if (busy) return;
      flush();
      if (replyingTo && oncancelreply) {
        event.preventDefault();
        oncancelreply();
      } else if ((forwarding || isNewCompose) && ondiscard) {
        event.preventDefault();
        void ondiscard();
      }
      return;
    }
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      if (variant === 'mail') void submit();
      return;
    }
    if (event.key.toLowerCase() === 'k' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      openLinkPopover();
    }
  }

  function onPointerDown(event: PointerEvent) {
    const target = event.target;
    if (linkOpen && !(target instanceof Element && target.closest('.link-wrap'))) {
      linkOpen = false;
    }
    if (receiptOpen && !(target instanceof Element && target.closest('.receipt-wrap'))) {
      receiptOpen = false;
    }
    if (contactField && !(target instanceof Element && target.closest('.recipient-field'))) {
      closeContacts();
    }
  }

  $effect(() => {
    void `${conversation.id}|${replyingTo?.id ?? ''}|${replyingToAll ? 'all' : 'reply'}`;
    deliveryReceipt = false;
    readReceipt = false;
    receiptOpen = false;
    closeContacts();
  });

  $effect(() => {
    const target = replyingTo ?? latestMessage;
    const baseKey = `${conversation.id}|${replyingTo?.id ?? ''}|${replyingToAll ? 'all' : 'reply'}|${forwarding ? 'forward' : ''}`;
    const fullKey = `${baseKey}|${isNewCompose ? 'new' : target?.id ?? ''}`;
    if (fullKey === recipientFullKey) return;
    const restored = recipientFullKey ? null : untrack(() => fields);
    if (restored) {
      toRecipients = [...restored.to];
      ccRecipients = [...restored.cc];
      bccRecipients = [...restored.bcc];
      toText = restored.toText;
      ccText = restored.ccText;
      bccText = restored.bccText;
      showCc = ccRecipients.length > 0 || !!ccText;
      showBcc = bccRecipients.length > 0 || !!bccText;
      fieldsOwned = true;
      autoTo = '\u0001';
      recipientBaseKey = baseKey;
      recipientFullKey = fullKey;
      return;
    }
    const sameBase = baseKey === recipientBaseKey;
    const untouched =
      recipientSignature(toRecipients, toText) === autoTo &&
      recipientSignature(ccRecipients, ccText) === autoCc &&
      recipientSignature(bccRecipients, bccText) === autoBcc;
    if (sameBase && !untouched) return;
    fieldsOwned = false;
    let nextTo = '';
    let nextCc = '';
    if (forwarding) {
      nextTo = '';
      nextCc = '';
    } else if (isNewCompose) {
      const match = /^compose:[^:]+:(.*)$/.exec(conversation.remote_id);
      nextTo = (match?.[1] ?? '').trim();
    } else if (target) {
      const view = contextView ?? emailMessageView(target, conversation.title);
      const recipients = replyRecipients(view, {
        ownEmails: account?.identity ? [account.identity] : [],
        replyAll: replyingTo ? replyingToAll : false,
        outbound: target.direction === 'outbound',
      });
      nextTo = formatEmailAddressListInput(recipients.to);
      nextCc = formatEmailAddressListInput(recipients.cc);
    }
    if (!sameBase) {
      bccRecipients = [];
      bccText = '';
      showBcc = false;
    }
    const parsedTo = parseEmailAddressList(nextTo);
    const parsedCc = parseEmailAddressList(nextCc);
    toRecipients = parsedTo.list;
    toText = '';
    ccRecipients = parsedCc.list;
    ccText = '';
    for (const address of parsedTo.list) {
      if (!address.name.trim() || address.name.trim().toLowerCase() === address.email.toLowerCase()) {
        void resolveRecipientName('to', address.email);
      }
    }
    for (const address of parsedCc.list) {
      if (!address.name.trim() || address.name.trim().toLowerCase() === address.email.toLowerCase()) {
        void resolveRecipientName('cc', address.email);
      }
    }
    showCc = parsedCc.list.length > 0;
    autoTo = recipientSignature(toRecipients, toText);
    autoCc = recipientSignature(ccRecipients, ccText);
    autoBcc = '';
    recipientBaseKey = baseKey;
    recipientFullKey = fullKey;
    recipientError = '';
  });

  /** An empty first line (a reply, a signature) is where writing starts; else at the end. */
  function placeCaret() {
    const first = editor?.firstElementChild;
    if (first?.tagName === 'P' && !first.textContent?.trim() && first.nextElementSibling) placeCaretAtStart();
    else placeCaretAtEnd();
  }

  $effect(() => {
    const convId = conversation.id;
    const value = draft;
    if (!editor) return;
    if (convId !== loadedConversationId) {
      loadedConversationId = convId;
      lastEmitted = value;
      editor.innerHTML = emailDraftHtml(value);
      untrack(updateEditorEmpty);
      linkOpen = false;
      savedRange = null;
      void tick().then(() => {
        if (variant === 'mail' && !document.activeElement?.matches('[data-inbox-search]')) placeCaret();
      });
      return;
    }
    // Echoes of our own input must never rewrite the contenteditable, or the caret jumps and
    // typing scrambles. Only an external change (clearing after send, a new quote) replaces it.
    if (value === lastEmitted) return;
    lastEmitted = value;
    const incoming = emailDraftHtml(value);
    if (sanitizeComposeHtml(editor.innerHTML) === incoming) return;
    editor.innerHTML = incoming;
    unemitted = false;
    untrack(updateEditorEmpty);
    savedRange = null;
    placeCaret();
  });

  function providerDraftPayload(): EmailSendPayload | null {
    const clean = sanitizeComposeHtml(editor?.innerHTML ?? '');
    const to = toParsed.list.map((a) => a.email);
    const cc = ccParsed.list.map((a) => a.email);
    const bcc = bccParsed.list.map((a) => a.email);
    const hasContent =
      emailHtmlHasContent(clean) ||
      chips.length > 0 ||
      (subjectEditable && (!!subject.trim() || to.length > 0 || cc.length > 0 || bcc.length > 0));
    if (!hasContent) return null;
    const html = restoreRemoteImages(clean);
    return {
      html,
      text: emailHtmlToPlainText(clean),
      subject: subjectEditable ? subject.trim() || replySubject : replySubject,
      to,
      cc,
      bcc,
      recipient_names: recipientNames(),
      from_address: aliases.length ? fromAddress : undefined,
      reply_to_message_id: (replyingTo ?? forward?.source ?? latestMessage)?.remote_id ?? null,
      forward_message_id: forward?.source.id,
      forward_skip_attachments: forward ? [...forward.skip] : undefined,
      attachments: pending.map((item) => ({
        filename: item.filename,
        mime: item.mime,
        data_base64: item.data_base64,
      })),
    };
  }

  function armSave(build?: () => EmailSendPayload | null) {
    if (variant !== 'mail' || !account || account.connector_id !== 'email' || locked || busy) return;
    saveArmed = true;
    providerSaver.schedule(
      {
        accountId: account.id,
        conversationId: conversation.id,
        attachmentKey: pending.map((item) => item.id).join(','),
        build: build ?? (() => (editor ? providerDraftPayload() : undefined)),
      },
      providerDraftDelay(pending)
    );
  }

  // Attaching, removing or leaving out a file is an edit; opening a restored draft is not.
  let seenFiles: string | null = null;
  $effect(() => {
    const key = `${pending.map((item) => item.id).join(',')}|${forward?.skip.join(',') ?? ''}`;
    untrack(() => {
      if (seenFiles !== null && seenFiles !== key) armSave();
      seenFiles = key;
    });
  });

  // The countdown beside "Undo".
  $effect(() => {
    if (busy?.phase !== 'held') return;
    now = Date.now();
    const timer = window.setInterval(() => (now = Date.now()), 250);
    return () => window.clearInterval(timer);
  });

  function removeChip(id: string) {
    if (!id.startsWith('original:')) {
      onremoveattachment?.(id);
    } else if (forward) {
      onskip?.([...forward.skip, Number(id.slice('original:'.length))]);
    }
  }

  onMount(() => {
    window.addEventListener('pointerdown', onPointerDown, true);
    let activeTimer: number | undefined;
    const onSelection = () => {
      window.clearTimeout(activeTimer);
      activeTimer = window.setTimeout(refreshActive, 120);
    };
    document.addEventListener('selectionchange', onSelection);
    return () => {
      document.removeEventListener('selectionchange', onSelection);
      window.removeEventListener('pointerdown', onPointerDown, true);
      window.clearTimeout(activeTimer);
      if (emitTimer) window.clearTimeout(emitTimer);
      if (contactTimer) window.clearTimeout(contactTimer);
    };
  });

  export function focus() {
    const first = editor?.firstElementChild;
    if (replyingTo && first?.tagName === 'P' && !first.textContent?.trim()) placeCaretAtStart();
    else editor?.focus();
  }
</script>

{#snippet contactSuggestions(field: 'to' | 'cc' | 'bcc')}
  {#if contactField === field && contactOptions.length}
    <div class="contact-pop" role="listbox" aria-label="Email suggestions">
      {#each contactOptions as contact, i (contact.email)}
        <button
          type="button"
          role="option"
          aria-selected={i === contactActive}
          class:active={i === contactActive}
          onmousedown={(e) => e.preventDefault()}
          onclick={() => void applyContact(contact)}
          onmouseenter={() => (contactActive = i)}
        >
          {#if contact.name && contact.name.toLowerCase() !== contact.email.toLowerCase()}
            <span class="contact-line">
              <span class="contact-name">{contact.name}</span>
              <span class="contact-email">&lt;{contact.email}&gt;</span>
            </span>
          {:else}
            <span class="contact-line">
              <span class="contact-email">{contact.email}</span>
            </span>
          {/if}
        </button>
      {/each}
    </div>
  {/if}
{/snippet}

<div class="email-composer" class:signature={variant === 'signature'}>
  {#if chips.length}
    <PendingAttachments
      items={chips}
      onremove={busy ? () => {} : removeChip}
      oninsertinline={insertPendingInline}
    />
  {/if}

  <div class="compose-card" class:locked>
    {#if locked}
      <p class="composer-locked">Only <strong>admins</strong> can send messages</p>
    {:else}
      {#if variant === 'mail'}
      <div class="compose-head" inert={!!busy}>
        {#if aliases.length}
          <label class="compose-field">
            <span class="field-label">From</span>
            <select
              class="from-select"
              aria-label="Send from"
              value={fromAddress}
              onchange={(e) => {
                onfrom?.(e.currentTarget.value);
                armSave();
              }}
            >
              {#each [account?.identity, ...aliases].filter(Boolean) as address (address)}
                <option value={address}>{address}</option>
              {/each}
            </select>
          </label>
        {/if}
        <div
          class="compose-field recipient-field"
          class:invalid={!!recipientIssue || (!!toText.trim() && !toParsed.list.length)}
        >
          <span class="field-label">To</span>
          <div class="recipient-entry">
            {#each toRecipients as recipient (recipient.email.toLowerCase())}
              <span
                class="recipient-chip"
                data-email={recipient.email}
                aria-label={`${recipientLabel(recipient)} <${recipient.email}>`}
              >
                <span class="recipient-chip-label">{recipientLabel(recipient)}</span>
                <button
                  type="button"
                  class="recipient-chip-remove"
                  onclick={(e) => {
                    e.stopPropagation();
                    removeRecipient('to', recipient.email);
                    toInput?.focus();
                  }}
                  aria-label="Remove {recipientLabel(recipient)}"
                  title="Remove"
                >×</button>
              </span>
            {/each}
            <input
              bind:this={toInput}
              class="recipient-input"
              type="text"
              value={toText}
              oninput={(e) => onRecipientInput('to', e)}
              onfocus={(e) => onRecipientFocus('to', e)}
              onblur={() => onRecipientBlur('to')}
              onkeydown={(e) => onRecipientKeydown('to', e)}
              placeholder={toRecipients.length ? 'Add recipient' : 'name@example.com'}
              aria-label="Recipients"
              autocomplete="off"
              spellcheck="false"
            />
          </div>
          {#if (!showCc && !ccRecipients.length && !ccText.trim()) || (!showBcc && !bccRecipients.length && !bccText.trim())}
            <span class="recipient-toggles">
              {#if !showCc && !ccRecipients.length && !ccText.trim()}
                <button type="button" class="cc-toggle" onclick={() => (showCc = true)}>Cc</button>
              {/if}
              {#if !showBcc && !bccRecipients.length && !bccText.trim()}
                <button type="button" class="cc-toggle" onclick={() => (showBcc = true)}>Bcc</button>
              {/if}
            </span>
          {/if}
          {@render contactSuggestions('to')}
        </div>
        {#if showCc || ccRecipients.length || ccText.trim()}
          <div class="compose-field recipient-field">
            <span class="field-label">Cc</span>
            <div class="recipient-entry">
              {#each ccRecipients as recipient (recipient.email.toLowerCase())}
                <span
                class="recipient-chip"
                data-email={recipient.email}
                aria-label={`${recipientLabel(recipient)} <${recipient.email}>`}
              >
                  <span class="recipient-chip-label">{recipientLabel(recipient)}</span>
                  <button
                    type="button"
                    class="recipient-chip-remove"
                    onclick={(e) => {
                      e.stopPropagation();
                      removeRecipient('cc', recipient.email);
                      ccInput?.focus();
                    }}
                    aria-label="Remove {recipientLabel(recipient)}"
                    title="Remove"
                  >×</button>
                </span>
              {/each}
              <input
                bind:this={ccInput}
                class="recipient-input"
                type="text"
                value={ccText}
                oninput={(e) => onRecipientInput('cc', e)}
                onfocus={(e) => onRecipientFocus('cc', e)}
                onblur={() => onRecipientBlur('cc')}
                onkeydown={(e) => onRecipientKeydown('cc', e)}
                placeholder={ccRecipients.length ? 'Add recipient' : 'name@example.com'}
                aria-label="Cc recipients"
                autocomplete="off"
                spellcheck="false"
              />
            </div>
            <button
              type="button"
              class="cc-toggle hide"
              onclick={() => {
                showCc = false;
                ccRecipients = [];
                ccText = '';
                recipientError = '';
                ownFields();
                closeContacts();
              }}
              aria-label="Hide Cc"
              title="Hide Cc"
            >×</button>
            {@render contactSuggestions('cc')}
          </div>
        {/if}
        {#if showBcc || bccRecipients.length || bccText.trim()}
          <div class="compose-field recipient-field">
            <span class="field-label">Bcc</span>
            <div class="recipient-entry">
              {#each bccRecipients as recipient (recipient.email.toLowerCase())}
                <span
                class="recipient-chip"
                data-email={recipient.email}
                aria-label={`${recipientLabel(recipient)} <${recipient.email}>`}
              >
                  <span class="recipient-chip-label">{recipientLabel(recipient)}</span>
                  <button
                    type="button"
                    class="recipient-chip-remove"
                    onclick={(e) => {
                      e.stopPropagation();
                      removeRecipient('bcc', recipient.email);
                      bccInput?.focus();
                    }}
                    aria-label="Remove {recipientLabel(recipient)}"
                    title="Remove"
                  >×</button>
                </span>
              {/each}
              <input
                bind:this={bccInput}
                class="recipient-input"
                type="text"
                value={bccText}
                oninput={(e) => onRecipientInput('bcc', e)}
                onfocus={(e) => onRecipientFocus('bcc', e)}
                onblur={() => onRecipientBlur('bcc')}
                onkeydown={(e) => onRecipientKeydown('bcc', e)}
                placeholder={bccRecipients.length ? 'Add recipient' : 'name@example.com'}
                aria-label="Bcc recipients"
                autocomplete="off"
                spellcheck="false"
              />
            </div>
            <button
              type="button"
              class="cc-toggle hide"
              onclick={() => {
                showBcc = false;
                bccRecipients = [];
                bccText = '';
                recipientError = '';
                ownFields();
                closeContacts();
              }}
              aria-label="Hide Bcc"
              title="Hide Bcc"
            >×</button>
            {@render contactSuggestions('bcc')}
          </div>
        {/if}
        {#if subjectEditable}
          <label class="compose-field subject-field">
            <span class="field-label">Subject</span>
            <input
              class="subject-input"
              type="text"
              value={subject}
              oninput={(e) => {
                onsubject?.(e.currentTarget.value);
                armSave();
              }}
              placeholder="Add a subject"
              aria-label="Email subject"
              autocomplete="off"
              spellcheck="false"
            />
          </label>
        {:else}
          <div class="thread-context">
            <span class="context-kind">{replyingTo ? (replyingToAll ? 'Reply all' : 'Replying') : 'Reply in thread'}</span>
            <span class="context-sep">·</span>
            <span class="context-subject" title={replySubject}>{replySubject}</span>
          </div>
        {/if}
        {#if recipientIssue}
          <p class="recipient-error" role="alert">{recipientIssue}</p>
        {/if}
      </div>
      {/if}

      {#if uncertain}
        <div class="compose-alert" role="alert">
          <span>This email may already have been sent. Check your Sent folder before sending it again.</span>
          <button type="button" onclick={() => void submit(true)} disabled={!!busy || submitting}>Send again anyway</button>
        </div>
      {:else if error}
        <div class="compose-alert" role="alert"><span>{error}</span></div>
      {/if}
      {#if lost.length}
        <div class="compose-alert" role="alert">
          <span>Not kept after restart: {lost.join(', ')}. Attach again, or continue without.</span>
          <button type="button" onclick={() => ondismisslost?.()}>Continue without</button>
        </div>
      {/if}

      <div class="rich-toolbar" role="toolbar" aria-label="Email formatting" inert={!!busy}>
        <select
          class="block-select"
          value={blockValue}
          aria-label="Text style"
          title="Text style"
          onmousedown={saveSelection}
          onchange={(e) => execBlock(e.currentTarget.value)}
        >
          <option value="p">Paragraph</option>
          <option value="h1">Heading 1</option>
          <option value="h2">Heading 2</option>
          <option value="h3">Heading 3</option>
          <option value="pre">Code block</option>
          <option value="blockquote">Quote</option>
        </select>
        <span class="tool-sep" aria-hidden="true"></span>
        <button
          type="button"
          class="tool-btn"
          class:active={activeCommands.bold}
          aria-label="Bold"
          aria-pressed={!!activeCommands.bold}
          title="Bold (Ctrl+B)"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => exec('bold')}
        ><strong>B</strong></button>
        <button
          type="button"
          class="tool-btn"
          class:active={activeCommands.italic}
          aria-label="Italic"
          aria-pressed={!!activeCommands.italic}
          title="Italic (Ctrl+I)"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => exec('italic')}
        ><em>I</em></button>
        <button
          type="button"
          class="tool-btn"
          class:active={activeCommands.underline}
          aria-label="Underline"
          aria-pressed={!!activeCommands.underline}
          title="Underline (Ctrl+U)"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => exec('underline')}
        ><u>U</u></button>
        <button
          type="button"
          class="tool-btn"
          class:active={activeCommands.strikeThrough}
          aria-label="Strikethrough"
          aria-pressed={!!activeCommands.strikeThrough}
          title="Strikethrough"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => exec('strikeThrough')}
        ><s>S</s></button>
        <span class="tool-sep" aria-hidden="true"></span>
        <button
          type="button"
          class="tool-btn"
          class:active={activeCommands.insertUnorderedList}
          aria-label="Bulleted list"
          aria-pressed={!!activeCommands.insertUnorderedList}
          title="Bulleted list"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => exec('insertUnorderedList')}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><circle cx="5" cy="7" r="1"/><circle cx="5" cy="12" r="1"/><circle cx="5" cy="17" r="1"/><path d="M10 7h10M10 12h10M10 17h10"/></svg>
        </button>
        <button
          type="button"
          class="tool-btn"
          class:active={activeCommands.insertOrderedList}
          aria-label="Numbered list"
          aria-pressed={!!activeCommands.insertOrderedList}
          title="Numbered list"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => exec('insertOrderedList')}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M10 7h10M10 12h10M10 17h10M4 5h2v4M4 10h2l-2 2h2M4 15h2l-2 2h2"/></svg>
        </button>
        <button
          type="button"
          class="tool-btn"
          class:active={blockValue === 'blockquote'}
          aria-label="Blockquote"
          aria-pressed={blockValue === 'blockquote'}
          title="Blockquote"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => applyBlock(blockValue === 'blockquote' ? 'p' : 'blockquote')}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 17H5a2 2 0 0 1-2-2v-2a5 5 0 0 1 5-5h1v4H6v1h3zM21 17h-4a2 2 0 0 1-2-2v-2a5 5 0 0 1 5-5h1v4h-3v1h3z"/></svg>
        </button>
        <span class="tool-sep" aria-hidden="true"></span>
        <button
          type="button"
          class="tool-btn"
          class:active={activeCommands.justifyLeft}
          aria-label="Align left"
          title="Align left"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => exec('justifyLeft')}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M4 6h16M4 10h10M4 14h14M4 18h8"/></svg>
        </button>
        <button
          type="button"
          class="tool-btn"
          class:active={activeCommands.justifyCenter}
          aria-label="Align center"
          title="Align center"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => exec('justifyCenter')}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M4 6h16M7 10h10M5 14h14M8 18h8"/></svg>
        </button>
        <button
          type="button"
          class="tool-btn"
          class:active={activeCommands.justifyRight}
          aria-label="Align right"
          title="Align right"
          onmousedown={(e) => e.preventDefault()}
          onclick={() => exec('justifyRight')}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M4 6h16M10 10h10M6 14h14M12 18h8"/></svg>
        </button>
        <span class="tool-sep" aria-hidden="true"></span>
        <div class="link-wrap">
          <button
            type="button"
            class="tool-btn"
            class:active={linkOpen}
            aria-label="Insert link"
            aria-expanded={linkOpen}
            title="Insert link (Ctrl+K)"
            onmousedown={(e) => e.preventDefault()}
            onclick={() => (linkOpen ? (linkOpen = false) : openLinkPopover())}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/></svg>
          </button>
          {#if linkOpen}
            <form
              class="link-pop"
              onsubmit={(e) => {
                e.preventDefault();
                applyLink();
              }}
            >
              <label>
                <span>Link URL</span>
                <input
                  bind:this={linkInput}
                  type="text"
                  bind:value={linkUrl}
                  placeholder="https://example.com"
                  autocomplete="off"
                  spellcheck="false"
                  onkeydown={onLinkKeydown}
                />
              </label>
              <label>
                <span>Text (optional)</span>
                <input
                  type="text"
                  bind:value={linkText}
                  placeholder="Shown text"
                  autocomplete="off"
                  onkeydown={onLinkKeydown}
                />
              </label>
              <div class="link-actions">
                <button type="button" class="link-remove" onclick={removeLink}>Remove</button>
                <button type="button" class="link-cancel" onclick={() => (linkOpen = false)}>Cancel</button>
                <button type="submit" class="link-apply">Apply</button>
              </div>
            </form>
          {/if}
        </div>
        <label class="tool-btn color-tool" title="Text color">
          <input
            type="color"
            aria-label="Text color"
            bind:value={textColor}
            onmousedown={saveSelection}
            oninput={(e) => applyColor('foreColor', e.currentTarget.value)}
          />
          <span class="color-swatch" style="background: {textColor}">A</span>
        </label>
        <label class="tool-btn color-tool" title="Highlight color">
          <input
            type="color"
            aria-label="Highlight color"
            bind:value={highlightColor}
            onmousedown={saveSelection}
            oninput={(e) => applyColor('backColor', e.currentTarget.value)}
          />
          <span class="color-swatch highlight" style="background: {highlightColor}">A</span>
        </label>
        <button
          type="button"
          class="tool-btn"
          aria-label="Clear formatting"
          title="Clear formatting"
          onmousedown={(e) => e.preventDefault()}
          onclick={clearFormatting}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 4 12 12M4 20h16M15 4H8l-2 8"/><path d="m14 9 5 5"/></svg>
        </button>
        <span class="tool-sep" aria-hidden="true"></span>
        <button
          type="button"
          class="tool-btn"
          aria-label="Insert image"
          title="Insert image inline"
          onmousedown={saveSelection}
          onclick={insertInlineImage}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="2"/><circle cx="8.5" cy="10" r="1.5"/><path d="m21 15-5-5-4 4-2-2-5 5"/></svg>
        </button>
        {#if onattach}
        <button
          type="button"
          class="tool-btn attach-tool"
          aria-label="Attach files"
          title="Attach files"
          onmousedown={(e) => e.preventDefault()}
          onclick={onattach}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48"/></svg>
        </button>
        {/if}
        <input
          bind:this={imageInput}
          class="hidden-input"
          type="file"
          accept="image/*"
          onchange={onPickInlineImage}
        />
      </div>

      <div class="editor-shell">
        <div
          bind:this={editor}
          class="rich-editor"
          class:empty={editorEmpty}
          contenteditable={busy ? 'false' : 'true'}
          role="textbox"
          tabindex="0"
          aria-multiline="true"
          aria-label={variant === 'signature' ? 'Signature' : 'Email message'}
          data-placeholder={variant === 'signature' ? 'Your signature…' : 'Write your message…'}
          spellcheck="true"
          oninput={syncDraft}
          onblur={flush}
          onmouseup={refreshActive}
          onkeyup={refreshActive}
          onfocus={refreshActive}
          onkeydown={onEditorKeydown}
          onpaste={onPaste}
        ></div>
      </div>

      {#if variant === 'mail'}
      <div class="compose-foot">
        <span class="compose-hint">
          {#if chips.length}
            {chips.length} attachment{chips.length === 1 ? '' : 's'}
          {:else}
            {isNewCompose ? 'New HTML email' : forwarding ? 'Forwarding email' : 'HTML reply'}
          {/if}
        </span>
        <div class="compose-actions">
          <div class="receipt-wrap">
            <button
              type="button"
              class="receipt-btn"
              class:active={deliveryReceipt || readReceipt}
              aria-haspopup="true"
              aria-expanded={receiptOpen}
              onclick={() => (receiptOpen = !receiptOpen)}
              title="Delivery and read receipts"
            >
              Receipts{#if deliveryReceipt || readReceipt}<span class="receipt-dot" aria-hidden="true"></span>{/if}
            </button>
            {#if receiptOpen}
              <div class="receipt-pop" role="dialog" aria-label="Delivery and read receipts">
                <label class="receipt-option">
                  <input type="checkbox" bind:checked={deliveryReceipt} />
                  <span>Delivery receipt</span>
                </label>
                <label class="receipt-option">
                  <input type="checkbox" bind:checked={readReceipt} />
                  <span>Read receipt</span>
                </label>
                <p class="receipt-hint">Recipients’ mail apps may ask before returning a receipt.</p>
              </div>
            {/if}
          </div>
          {#if busy}
            <span class="sending-note" role="status">
              {#if busy.phase === 'held'}
                Sending in {Math.max(1, Math.ceil((busy.at - now) / 1000))}s…
                <button type="button" class="compose-undo" onclick={() => onundo?.()}>Undo</button>
              {:else}
                Sending…
              {/if}
            </span>
          {:else if ondiscard}
            <button type="button" class="compose-cancel" onclick={() => void ondiscard?.()}>Discard</button>
          {:else if replyingTo && oncancelreply}
            <button type="button" class="compose-cancel" onclick={oncancelreply}>Cancel reply</button>
          {/if}
          <button
            type="button"
            class="email-send-btn"
            disabled={!canSend}
            onclick={() => void submit()}
            aria-label="Send email"
            title="Send (Ctrl+Enter)"
          >
            {#if submitting || busy?.phase === 'sending'}
              <span class="send-spinner" aria-hidden="true"></span>
            {:else}
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/>
              </svg>
            {/if}
            <span>Send</span>
          </button>
        </div>
      </div>
      {/if}
    {/if}
  </div>
</div>

<style>
  .from-select {
    justify-self: start;
    max-width: 100%;
    border: 0;
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: 12.5px;
  }

  .from-select option {
    background: var(--bg-panel);
  }

  .compose-alert {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 6px 10px;
    padding: 7px 14px;
    border-top: 1px solid var(--border-subtle);
    border-left: 3px solid var(--danger, #e5484d);
    font-size: 12px;
  }

  .compose-alert button,
  .compose-undo {
    border: 1px solid var(--border);
    border-radius: 6px;
    background: transparent;
    color: var(--text);
    padding: 3px 9px;
    font: inherit;
    font-size: 11.5px;
    font-weight: 600;
    cursor: pointer;
  }

  .compose-alert button:hover,
  .compose-undo:hover {
    background: var(--bg-hover);
  }

  .sending-note {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 12px;
    color: var(--text-secondary);
  }

  .email-composer.signature .compose-card {
    box-shadow: none;
  }

  .email-composer.signature .rich-editor {
    min-height: 90px;
  }

  .email-composer {
    display: flex;
    flex-direction: column;
    min-width: 0;
    width: 100%;
  }

  .email-composer :global(.pending-files) {
    margin-bottom: 8px;
  }

  .compose-card {
    position: relative;
    border-radius: 14px;
    border: 1px solid var(--border);
    background: var(--bg-panel);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.16), 0 8px 24px rgba(0, 0, 0, 0.14);
    min-width: 0;
  }

  .compose-card:focus-within {
    border-color: color-mix(in srgb, var(--accent) 55%, var(--border));
    box-shadow: 0 0 0 3px var(--accent-muted), 0 8px 24px rgba(0, 0, 0, 0.14);
  }

  .compose-card.locked {
    padding: 10px 14px;
    box-shadow: none;
  }

  .composer-locked {
    margin: 0;
    text-align: center;
    font-size: 12.5px;
    color: var(--text-muted);
  }

  .composer-locked strong {
    color: var(--accent);
    font-weight: 600;
  }

  .compose-head {
    display: flex;
    flex-direction: column;
    padding: 8px 14px 6px;
    gap: 2px;
    min-width: 0;
  }

  .compose-field {
    display: grid;
    grid-template-columns: 54px minmax(0, 1fr);
    align-items: center;
    gap: 6px;
    min-height: 30px;
    border-bottom: 1px solid var(--border-subtle);
    min-width: 0;
  }

  .compose-field:last-child {
    border-bottom: 0;
  }

  .field-label {
    font-size: 11.5px;
    font-weight: 600;
    letter-spacing: 0.01em;
    color: var(--text-secondary);
  }

  .recipient-field {
    position: relative;
    grid-template-columns: 54px minmax(0, 1fr) auto;
  }

  .recipient-field.invalid {
    border-bottom-color: var(--destructive, #ef4444);
  }

  .contact-pop {
    position: absolute;
    top: calc(100% + 4px);
    left: 68px;
    z-index: 45;
    width: min(360px, calc(100% - 74px));
    max-height: 220px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding: 4px;
    border: 1px solid var(--border);
    border-radius: 9px;
    background: var(--bg-panel);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.32);
  }

  .contact-pop button {
    display: flex;
    align-items: center;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--text);
    text-align: left;
    padding: 6px 8px;
    font: inherit;
    cursor: pointer;
  }

  .contact-line {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 2px 6px;
    min-width: 0;
  }

  .contact-pop button:hover,
  .contact-pop button.active {
    background: var(--bg-hover);
  }

  .contact-pop button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -1px;
  }

  .contact-name {
    flex: none;
    font-size: 12px;
    font-weight: 600;
    line-height: 1.3;
    white-space: nowrap;
  }

  .contact-email {
    font-size: 11px;
    color: var(--text-secondary);
    line-height: 1.3;
    overflow-wrap: anywhere;
  }

  .recipient-entry {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 5px;
    min-width: 0;
    padding: 2px 0;
    cursor: text;
  }

  .recipient-chip {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: 2px;
    max-width: 100%;
    min-width: 0;
    padding: 2px 3px 2px 8px;
    border-radius: 999px;
    background: var(--bg-hover);
    color: var(--text);
    font-size: 12px;
    line-height: 1.35;
  }

  .recipient-chip::after {
    content: attr(data-email);
    position: absolute;
    top: calc(100% + 5px);
    left: 0;
    z-index: 70;
    max-width: min(320px, 70vw);
    padding: 4px 7px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--bg-panel);
    color: var(--text);
    box-shadow: 0 4px 14px rgba(0, 0, 0, 0.28);
    font-size: 11px;
    font-weight: 500;
    line-height: 1.3;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    opacity: 0;
    visibility: hidden;
    pointer-events: none;
    transition: opacity 0.1s ease;
  }

  .recipient-chip:hover::after,
  .recipient-chip:focus-within::after {
    opacity: 1;
    visibility: visible;
  }

  .recipient-chip-label {
    min-width: 0;
    max-width: 230px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .recipient-chip-remove {
    flex: none;
    display: grid;
    place-items: center;
    width: 16px;
    height: 16px;
    padding: 0;
    border: 0;
    border-radius: 50%;
    background: transparent;
    color: var(--text-secondary);
    font: inherit;
    font-size: 13px;
    line-height: 1;
    cursor: pointer;
  }

  .recipient-chip-remove:hover {
    background: var(--bg-panel);
    color: var(--text);
  }

  .recipient-chip-remove:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .recipient-input {
    width: 100%;
    min-width: 0;
    border: 0;
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: 12.5px;
    line-height: 1.5;
    padding: 3px 0 3px 8px;
    outline: none;
  }

  .recipient-entry .recipient-input {
    flex: 1 1 90px;
    width: auto;
    min-width: 70px;
    padding: 2px 0 2px 8px;
  }

  .recipient-input::placeholder {
    color: var(--text-secondary);
    opacity: 0.72;
  }

  .recipient-toggles {
    display: inline-flex;
    align-items: center;
    gap: 1px;
  }

  .cc-toggle {
    border: 0;
    background: transparent;
    color: var(--text-secondary);
    font: inherit;
    font-size: 11px;
    font-weight: 600;
    padding: 2px 5px;
    border-radius: 5px;
    cursor: pointer;
  }

  .cc-toggle:hover {
    background: var(--bg-hover);
    color: var(--text);
  }

  .cc-toggle:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .cc-toggle.hide {
    font-size: 15px;
    line-height: 1;
    padding: 1px 5px;
  }

  .recipient-error {
    margin: 3px 0 0 60px;
    font-size: 11px;
    line-height: 1.35;
    color: var(--destructive, #ef4444);
  }

  .subject-field {
    cursor: text;
  }

  .subject-input {
    width: 100%;
    min-width: 0;
    border: 0;
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: 13.5px;
    font-weight: 500;
    line-height: 1.5;
    padding: 3px 0 3px 8px;
    outline: none;
  }

  .subject-input::placeholder {
    color: var(--text-secondary);
    opacity: 0.8;
    font-weight: 400;
  }

  .thread-context {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 3px 6px;
    min-height: 30px;
    padding: 5px 0;
    font-size: 12px;
    color: var(--text-secondary);
    min-width: 0;
  }

  .context-kind {
    font-size: 11px;
    font-weight: 650;
    letter-spacing: 0.03em;
    text-transform: uppercase;
    color: var(--text-secondary);
  }

  .context-sep {
    opacity: 0.5;
  }

  .context-subject {
    color: var(--text);
    font-weight: 550;
    overflow-wrap: anywhere;
  }

  .rich-toolbar {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 2px;
    padding: 5px 10px;
    border-top: 1px solid var(--border-subtle);
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-input);
    position: relative;
    z-index: 3;
  }

  .tool-sep {
    width: 1px;
    height: 18px;
    margin: 0 4px;
    background: var(--border);
    flex: none;
  }

  .block-select {
    height: 28px;
    min-width: 98px;
    padding: 0 24px 0 8px;
    border-radius: var(--radius-sm);
    border-color: var(--border);
    background-color: var(--bg-panel);
    background-position: right 6px center;
    background-size: 11px 11px;
    font-size: 11.5px;
    font-weight: 550;
    color: var(--text);
  }

  .tool-btn {
    position: relative;
    display: inline-grid;
    place-items: center;
    width: 28px;
    height: 28px;
    flex: none;
    padding: 0;
    border: 1px solid transparent;
    border-radius: 6px;
    background: transparent;
    color: var(--text-secondary);
    font: inherit;
    font-size: 12.5px;
    line-height: 1;
    cursor: pointer;
    transition: background 0.12s ease, color 0.12s ease, border-color 0.12s ease;
  }

  .tool-btn:hover {
    background: var(--bg-hover);
    color: var(--text);
  }

  .tool-btn.active {
    background: var(--accent-muted);
    border-color: color-mix(in srgb, var(--accent) 35%, transparent);
    color: var(--accent);
  }

  .tool-btn:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .link-wrap {
    position: relative;
    display: inline-flex;
  }

  .link-pop {
    position: absolute;
    bottom: calc(100% + 8px);
    left: -4px;
    z-index: 60;
    width: min(300px, calc(100vw - 48px));
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px;
    border-radius: 10px;
    border: 1px solid var(--border);
    background: var(--bg-panel);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.32);
  }

  .link-pop label {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: 11px;
    color: var(--text-muted);
  }

  .link-pop input {
    width: 100%;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--bg-input);
    color: var(--text);
    font: inherit;
    font-size: 12.5px;
    padding: 6px 8px;
    outline: none;
  }

  .link-pop input:focus {
    border-color: var(--accent);
  }

  .link-actions {
    display: flex;
    justify-content: flex-end;
    align-items: center;
    gap: 5px;
  }

  .link-actions button {
    border: 1px solid var(--border);
    border-radius: 6px;
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: 11.5px;
    padding: 4px 9px;
    cursor: pointer;
  }

  .link-actions button:hover {
    background: var(--bg-hover);
  }

  .link-actions .link-remove {
    margin-right: auto;
    color: var(--destructive, #ef4444);
    border-color: transparent;
  }

  .link-actions .link-apply {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--text-on-accent, #fff);
  }

  .color-tool {
    cursor: pointer;
  }

  .color-tool input[type='color'] {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    opacity: 0;
    cursor: pointer;
    padding: 0;
    border: 0;
  }

  .color-swatch {
    display: grid;
    place-items: center;
    width: 17px;
    height: 17px;
    border-radius: 4px;
    color: #111;
    font-size: 11px;
    font-weight: 750;
    border: 1px solid color-mix(in srgb, #000 22%, transparent);
    line-height: 1;
  }

  .color-swatch.highlight {
    color: #111;
    box-shadow: inset 0 0 0 1px rgba(0, 0, 0, 0.08);
  }

  .hidden-input {
    display: none;
  }

  .editor-shell {
    padding: 0;
    background: #ffffff;
  }

  .rich-editor {
    position: relative;
    min-height: 132px;
    max-height: min(360px, 42vh);
    overflow-y: auto;
    padding: 14px 16px 16px;
    background: #ffffff;
    color: #1f2328;
    font-size: 14px;
    line-height: 1.6;
    outline: none;
    overflow-wrap: anywhere;
    caret-color: #111418;
  }

  .rich-editor.empty::before {
    content: attr(data-placeholder);
    position: absolute;
    top: 14px;
    left: 16px;
    color: #6b7280;
    pointer-events: none;
  }

  .rich-editor :global(p) {
    margin: 0 0 0.7em;
  }

  .rich-editor :global(p:last-child) {
    margin-bottom: 0;
  }

  .rich-editor :global(h1) {
    margin: 0.55em 0 0.4em;
    font-size: 1.45em;
    line-height: 1.25;
    font-weight: 700;
  }

  .rich-editor :global(h2) {
    margin: 0.5em 0 0.35em;
    font-size: 1.22em;
    line-height: 1.3;
    font-weight: 700;
  }

  .rich-editor :global(h3) {
    margin: 0.5em 0 0.3em;
    font-size: 1.06em;
    font-weight: 700;
  }

  .rich-editor :global(table) {
    max-width: 100%;
    border-collapse: collapse;
  }

  .rich-editor :global(img[data-shuttle-src]) {
    display: inline-block;
    min-width: 18px;
    min-height: 18px;
    border: 1px dashed var(--border);
    border-radius: 4px;
    font-size: 11px;
    color: var(--text-muted);
  }

  .rich-editor :global(blockquote) {
    margin: 0.5em 0;
    padding: 2px 0 2px 10px;
    border-left: 3px solid #b9c3cf;
    color: #4b5563;
  }

  .rich-editor :global(pre) {
    margin: 0.5em 0;
    padding: 8px 10px;
    border-radius: 6px;
    background: #f2f4f7;
    font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    font-size: 0.86em;
    line-height: 1.45;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .rich-editor :global(ul),
  .rich-editor :global(ol) {
    margin: 0.4em 0;
    padding-left: 1.4em;
  }

  .rich-editor :global(li) {
    margin: 0.16em 0;
  }

  .rich-editor :global(a) {
    color: #0b57d0;
    text-decoration: underline;
    text-underline-offset: 2px;
  }

  .rich-editor :global(img) {
    display: block;
    max-width: 100%;
    height: auto;
    margin: 8px 0;
    border-radius: 4px;
  }

  .rich-editor :global(font) {
    color: inherit;
  }

  :global(.rich-editor)::selection {
    background: color-mix(in srgb, #7c3aed 22%, transparent);
    color: inherit;
  }

  .compose-foot {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 10px 8px 14px;
    min-width: 0;
  }

  .compose-hint {
    flex: 1 1 auto;
    font-size: 11px;
    color: var(--text-secondary);
    opacity: 0.85;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .compose-actions {
    margin-left: auto;
    flex: none;
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .receipt-wrap {
    position: relative;
  }

  .receipt-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    border: 1px solid var(--border);
    background: transparent;
    color: var(--text-secondary);
    border-radius: 7px;
    font: inherit;
    font-size: 12px;
    padding: 5px 9px;
    cursor: pointer;
  }

  .receipt-btn:hover,
  .receipt-btn.active {
    background: var(--bg-hover);
    color: var(--text);
  }

  .receipt-btn:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .receipt-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--accent);
    display: inline-block;
  }

  .receipt-pop {
    position: absolute;
    bottom: calc(100% + 8px);
    right: 0;
    z-index: 50;
    width: min(240px, calc(100vw - 32px));
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 10px;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--bg-panel);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.32);
  }

  .receipt-option {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 12px;
    color: var(--text);
    cursor: pointer;
  }

  .receipt-option input {
    accent-color: var(--accent);
  }

  .receipt-hint {
    margin: 0;
    font-size: 10.5px;
    line-height: 1.35;
    color: var(--text-secondary);
  }

  .compose-cancel {
    border: 1px solid var(--border);
    background: transparent;
    color: var(--text-secondary);
    border-radius: 7px;
    font: inherit;
    font-size: 12px;
    padding: 5px 9px;
    cursor: pointer;
  }

  .compose-cancel:hover {
    background: var(--bg-hover);
    color: var(--text);
  }

  .compose-cancel:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .email-send-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 34px;
    padding: 0 14px;
    border: 0;
    border-radius: 9px;
    background: var(--accent);
    color: var(--text-on-accent, #ffffff);
    font: inherit;
    font-size: 13px;
    font-weight: 650;
    letter-spacing: -0.01em;
    cursor: pointer;
    transition: filter 0.15s ease, opacity 0.15s ease, transform 0.1s ease;
  }

  .email-send-btn:hover:not(:disabled) {
    filter: brightness(1.08);
  }

  .email-send-btn:active:not(:disabled) {
    transform: translateY(1px);
  }

  .email-send-btn:disabled {
    opacity: 0.42;
    cursor: default;
  }

  .email-send-btn:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .send-spinner {
    width: 13px;
    height: 13px;
    border-radius: 50%;
    border: 2px solid color-mix(in srgb, currentColor 35%, transparent);
    border-top-color: currentColor;
    animation: send-spin 0.7s linear infinite;
  }

  @keyframes send-spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .send-spinner {
      animation: none;
    }
  }

  @media (max-width: 639px) {
    .compose-head {
      padding: 6px 12px 4px;
    }

    .rich-toolbar {
      padding: 5px 8px;
    }

    .rich-editor {
      min-height: 110px;
      padding: 12px;
    }

    .rich-editor.empty::before {
      top: 12px;
      left: 12px;
    }

    .compose-hint {
      display: none;
    }
  }
</style>

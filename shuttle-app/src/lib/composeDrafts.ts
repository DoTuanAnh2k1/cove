/**
 * Half-written messages of every network, kept in one document the core seals on disk. Pure
 * logic with the storage passed in, so it can be tested without a window.
 */
import type { Message } from './types';
import type { EmailAddress } from './email';
import type { PendingAttachment } from './attachments';

/** What the To, Cc and Bcc rows hold once the person has changed them. */
export interface RecipientFields {
  to: EmailAddress[];
  cc: EmailAddress[];
  bcc: EmailAddress[];
  toText: string;
  ccText: string;
  bccText: string;
}

/** The parts of an email being written that the body and subject do not carry. */
export interface EmailCompose {
  replyTo?: Message | null;
  replyAll?: boolean;
  /** The generated quote of the current reply. */
  quote?: string;
  /** A forward composed in the thread, and the original's attachments left out of it. */
  forward?: { source: Message; skip: number[] } | null;
  /** Null: the recipients still follow the reply target. */
  fields?: RecipientFields | null;
  /** The alias chosen to send as. */
  from?: string;
  /** The draft a forward was opened on top of. */
  under?: ComposeDraft | null;
  /** Attached files that did not survive a restart. */
  lost?: string[];
  /** Attached files, stored only while a send is being held or made. */
  attachments?: PendingAttachment[];
  /** The mail was handed to the core and no answer has been recorded yet. */
  sending?: boolean;
  uncertain?: boolean;
  error?: string;
  /** The message row id of the last send of this draft. */
  sendId?: string;
  /** That send never reached the core, so sending again may use the same id. */
  notSent?: boolean;
  /** What was sent, so text written since is not thrown away when the send turns out fine. */
  sentAs?: string;
  /** Waiting out "Undo send". */
  held?: boolean;
}

export interface ComposeDraft extends EmailCompose {
  account_id?: string;
  email?: boolean;
  body: string;
  subject?: string;
  /** Discarded, still recoverable for a few seconds. */
  discarded?: boolean;
}

export const RESTORED = 'restored:';

export const MAX_DRAFT_BYTES = 16 * 1024 * 1024;

export function hasRecipients(fields: RecipientFields | null | undefined): boolean {
  return !!fields && !!(fields.to.length || fields.cc.length || fields.bcc.length || fields.toText || fields.ccText || fields.bccText);
}

export function draftIsEmpty(draft: ComposeDraft): boolean {
  return !(
    draft.body ||
    draft.subject ||
    draft.replyTo ||
    draft.forward ||
    draft.under ||
    draft.uncertain ||
    draft.attachments?.length ||
    draft.lost?.length ||
    hasRecipients(draft.fields)
  );
}

export interface DraftStorage {
  /** Rejects with `drafts_damaged:` when what is stored can never be read. */
  load: () => Promise<string | null>;
  /** Keep the unreadable file under another name, which is returned. */
  setAside?: () => Promise<string>;
  save: (json: string) => Promise<void>;
  /** Drafts were read late, for chats already written in: they wait under `RESTORED` + chat id. */
  onRestored?: () => void;
  /** Drafts an older version kept in localStorage. */
  legacy?: () => { drafts: Record<string, string>; subjects: Record<string, string> };
  clearLegacy?: () => void;
  /** A message when a draft could not be saved, null once saving works again. */
  onNotice?: (message: string | null) => void;
  delay?: number;
}

export const sentForm = (draft: ComposeDraft) => JSON.stringify([draft.body, draft.subject ?? '']);

export const NOT_SENT = 'This mail was not sent.';

/** What a draft becomes once the row it was sent as is known: 'sent' means it can go. */
export function settleDraft(
  draft: ComposeDraft,
  row: Pick<Message, 'status' | 'metadata'> | null
): ComposeDraft | 'sent' {
  const settled = { ...draft, sending: false };
  if (!row) return { ...settled, uncertain: false, notSent: true, error: NOT_SENT };
  if (row.status === 'pending' || row.metadata?.email_send_uncertain === true) {
    return { ...settled, uncertain: true };
  }
  if (row.status === 'failed') {
    return { ...settled, uncertain: false, error: draft.uncertain || !draft.error ? NOT_SENT : draft.error };
  }
  if (draft.sentAs === undefined || draft.sentAs === sentForm(draft)) return 'sent';
  return { ...settled, uncertain: false, sendId: undefined, sentAs: undefined, error: 'An earlier version of this mail was sent.' };
}

/** Two drafts of one chat as one: nothing written in either is lost. `first` wins where only one can. */
export function mergeDrafts(first: ComposeDraft, second: ComposeDraft): ComposeDraft {
  const given = (draft: ComposeDraft) =>
    Object.fromEntries(Object.entries(draft).filter(([, value]) => value !== undefined && value !== '')) as ComposeDraft;
  const gap = first.email || second.email ? '<p><br></p>' : '\n\n';
  const body = !first.body || first.body === second.body
    ? second.body
    : second.body ? `${first.body}${gap}${second.body}` : first.body;
  const files = [...(first.attachments ?? []), ...(second.attachments ?? [])];
  const lost = [...new Set([...(first.lost ?? []), ...(second.lost ?? [])])];
  const doubt = first.uncertain ? first : second.uncertain ? second : null;
  return {
    ...given(second),
    ...given(first),
    body,
    attachments: files.length ? files : undefined,
    lost: lost.length ? lost : undefined,
    ...(doubt ? { uncertain: true, error: doubt.error, sendId: doubt.sendId, sentAs: doubt.sentAs } : {}),
  };
}

/** A draft without its files, which are named as lost instead. */
function withoutFiles(draft: ComposeDraft): ComposeDraft {
  const names = draft.attachments?.map((a) => a.filename) ?? [];
  return {
    ...draft,
    attachments: undefined,
    lost: names.length ? [...new Set([...(draft.lost ?? []), ...names])] : draft.lost,
    under: draft.under ? withoutFiles(draft.under) : draft.under,
  };
}

/** A draft read back after a restart: nothing is in flight any more. */
function revive(draft: ComposeDraft): ComposeDraft {
  const next: ComposeDraft = { ...draft, discarded: false };
  if (next.held) {
    next.held = false;
    next.notSent = true;
    next.error = 'Shuttle was closed before this mail was sent.';
  }
  if (next.sending) {
    next.sending = false;
    next.uncertain = true;
  }
  return next;
}

/** Compares drafts without going through the contents of their files on every key. */
const fingerprint = (draft: ComposeDraft) =>
  JSON.stringify(draft, (key, value) => (key === 'data_base64' || key === 'preview' ? undefined : value));

export function createDraftStore(storage: DraftStorage) {
  const drafts = new Map<string, ComposeDraft>();
  /** Ids written or removed this session. What is read from disk later neither replaces them nor is dropped. */
  const touched = new Set<string>();
  let loaded = false;
  let loading: Promise<boolean> | null = null;
  let dirty = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let saving: Promise<void> | null = null;

  /** The stored drafts, or null when they are damaged. Anything that may pass is thrown. */
  async function stored(): Promise<Record<string, ComposeDraft> | null> {
    let raw: string | null;
    try {
      raw = await storage.load();
    } catch (e) {
      if (String(e instanceof Error ? e.message : e).startsWith('drafts_damaged')) return null;
      throw e;
    }
    if (!raw) return {};
    try {
      const parsed = JSON.parse(raw) as { drafts?: Record<string, ComposeDraft> };
      return parsed?.drafts && typeof parsed.drafts === 'object' ? parsed.drafts : null;
    } catch {
      return null;
    }
  }

  async function read(): Promise<boolean> {
    let restored = false;
    try {
      const found = await stored();
      if (!found) {
        const kept = await storage.setAside?.();
        storage.onNotice?.(
          `Saved drafts were damaged and could not be read. The old file was kept${kept ? ` as ${kept}` : ''}; new drafts are saved again.`
        );
      }
      for (const [id, draft] of Object.entries(found ?? {})) {
        if (!draft || typeof draft.body !== 'string') continue;
        const late = touched.has(id);
        drafts.set(late ? RESTORED + id : id, revive(draft));
        restored ||= late;
      }
    } catch (e) {
      console.warn('Could not read saved drafts', e);
      storage.onNotice?.('Saved drafts could not be read. New drafts are not being saved yet.');
      return false;
    }
    loaded = true;
    if (restored) storage.onRestored?.();
    const old = storage.legacy?.();
    if (old) {
      const ids = new Set([...Object.keys(old.drafts), ...Object.keys(old.subjects)]);
      for (const id of ids) {
        if (!drafts.has(id) && !touched.has(id)) {
          drafts.set(id, { body: old.drafts[id] ?? '', subject: old.subjects[id] ?? '' });
        }
      }
      if (ids.size) {
        dirty = true;
        await write();
      }
    }
    return true;
  }

  function load(): Promise<boolean> {
    if (loaded) return Promise.resolve(true);
    loading ??= read().finally(() => (loading = null));
    return loading;
  }

  function serialize(): { json: string; skipped: boolean } {
    const encode = (id: string, draft: ComposeDraft) => `${JSON.stringify(id)}:${JSON.stringify(draft)}`;
    const rows = [...drafts];
    const entries = rows.map(([id, draft]) => encode(id, draft));
    const size = (text: string) => new TextEncoder().encode(text).length;
    let total = entries.reduce((sum, entry) => sum + entry.length + 1, 20);
    let skipped = false;
    // One oversized draft must not stop every other one from being saved.
    while (entries.length && (total > MAX_DRAFT_BYTES / 3 ? size(entries.join(',')) + 20 : total) > MAX_DRAFT_BYTES) {
      const holds = ([, draft]: [string, ComposeDraft]) => !!(draft.attachments?.length || draft.under?.attachments?.length);
      // Files go before any text does.
      const files = rows.some(holds);
      let largest = -1;
      entries.forEach((entry, i) => {
        if ((!files || holds(rows[i])) && (largest < 0 || entry.length > entries[largest].length)) largest = i;
      });
      total -= entries[largest].length + 1;
      if (files) {
        const [id, draft] = rows[largest];
        rows[largest] = [id, withoutFiles(draft)];
        entries[largest] = encode(...rows[largest]);
        total += entries[largest].length + 1;
      } else {
        entries.splice(largest, 1);
        rows.splice(largest, 1);
        skipped = true;
      }
    }
    return { json: `{"version":1,"drafts":{${entries.join(',')}}}`, skipped };
  }

  async function write(): Promise<void> {
    while (saving) await saving;
    if (!dirty || !loaded) return;
    dirty = false;
    saving = (async () => {
      const { json, skipped } = serialize();
      try {
        await storage.save(json);
        storage.onNotice?.(skipped ? 'This draft is too large to save. Remove large images, or send it before closing Shuttle.' : null);
        if (!skipped) storage.clearLegacy?.();
      } catch (e) {
        dirty = true;
        console.warn('Could not save drafts', e);
        storage.onNotice?.('Your draft could not be saved. Keep Shuttle open until it is sent.');
      }
    })();
    try {
      await saving;
    } finally {
      saving = null;
    }
  }

  function schedule() {
    dirty = true;
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      void load().then(write);
    }, storage.delay ?? 500);
  }

  function set(id: string, draft: ComposeDraft | null) {
    touched.add(id);
    if (!draft || draftIsEmpty(draft)) {
      if (!drafts.delete(id) && loaded) return;
    } else {
      const before = drafts.get(id);
      if (before && fingerprint(before) === fingerprint(draft)) return;
      drafts.set(id, draft);
    }
    schedule();
  }

  return {
    load,
    get: (id: string | null) => (id ? drafts.get(id) : undefined),
    set,
    entries: () => [...drafts],
    /** Fill in what a draft from an older version lacks, once its chat is known. True if any was. */
    identify(chat: (id: string) => Pick<ComposeDraft, 'account_id' | 'email'> | undefined): boolean {
      let found = false;
      for (const [id, draft] of drafts) {
        const facts = draft.account_id ? undefined : chat(id);
        if (!facts) continue;
        set(id, { ...draft, ...facts });
        found = true;
      }
      return found;
    },
    /** Forget drafts of accounts that no longer exist. */
    prune(accountIds: Iterable<string>) {
      const known = new Set(accountIds);
      for (const [id, draft] of drafts) {
        if (draft.account_id && !known.has(draft.account_id)) set(id, null);
      }
    },
    /** Write now: the window is being hidden or closed, or a send is about to start. */
    async flush(): Promise<void> {
      if (timer) {
        clearTimeout(timer);
        timer = null;
      }
      await load();
      await write();
    },
  };
}

export type DraftStore = ReturnType<typeof createDraftStore>;

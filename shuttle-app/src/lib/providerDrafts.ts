/**
 * Autosave of email drafts to the provider: one save at a time per conversation, unchanged
 * attachments left out, and send or discard able to stop it.
 */
import type { EmailSendPayload } from './types';

export const DRAFT_DELAY_MS = 1400;
/** Attachments are uploaded again with every change of them, so large ones wait longer. */
export const HEAVY_DRAFT_DELAY_MS = 15_000;
const HEAVY_BYTES = 1024 * 1024;

export function providerDraftDelay(attachments: Array<{ data_base64: string }>): number {
  const bytes = attachments.reduce((sum, a) => sum + a.data_base64.length * 0.75, 0);
  return bytes > HEAVY_BYTES ? HEAVY_DRAFT_DELAY_MS : DRAFT_DELAY_MS;
}

export interface SaveJob {
  accountId: string;
  conversationId: string;
  /** Changes whenever the set of attachments does. */
  attachmentKey: string;
  /**
   * Built when the save runs, so the expensive work is not done while typing. Null deletes the
   * provider draft; undefined means the editor is gone and there is nothing to say.
   */
  build: () => EmailSendPayload | null | undefined;
}

export function createProviderSaver(api: {
  save: (accountId: string, conversationId: string, payload: EmailSendPayload) => Promise<unknown>;
  remove: (accountId: string, conversationId: string) => Promise<unknown>;
}) {
  interface Slot {
    timer: ReturnType<typeof setTimeout> | null;
    next: SaveJob | null;
    running: Promise<void> | null;
    saved: boolean;
    attachmentKey: string | null;
    /** Bumped by cancel: a save under way must not start over. */
    cancelled: number;
  }
  const slots = new Map<string, Slot>();

  function slot(id: string): Slot {
    let found = slots.get(id);
    if (!found) {
      found = { timer: null, next: null, running: null, saved: false, attachmentKey: null, cancelled: 0 };
      slots.set(id, found);
    }
    return found;
  }

  async function perform(s: Slot, job: SaveJob) {
    const payload = job.build();
    if (payload === undefined) return;
    if (payload === null) {
      if (s.saved) await api.remove(job.accountId, job.conversationId);
      s.saved = false;
      s.attachmentKey = null;
      return;
    }
    const full = payload.attachments ?? [];
    const unchanged = s.attachmentKey === job.attachmentKey;
    const started = s.cancelled;
    try {
      await api.save(job.accountId, job.conversationId, unchanged ? { ...payload, attachments: null } : payload);
    } catch (e) {
      if (!unchanged || !String(e instanceof Error ? e.message : e).startsWith('attachments_needed')) throw e;
      if (s.cancelled !== started) return;
      await api.save(job.accountId, job.conversationId, { ...payload, attachments: full });
    }
    s.saved = true;
    s.attachmentKey = job.attachmentKey;
  }

  /** Runs what is queued; a job arriving meanwhile is picked up by the same loop. */
  function pump(s: Slot) {
    if (s.running) return;
    s.running = (async () => {
      while (s.next && !s.timer) {
        const job = s.next;
        s.next = null;
        try {
          await perform(s, job);
        } catch (e) {
          console.warn('Could not save email draft on the provider', e);
        }
      }
    })().finally(() => (s.running = null));
  }

  return {
    schedule(job: SaveJob, delay: number) {
      const s = slot(job.conversationId);
      if (s.timer) clearTimeout(s.timer);
      s.next = job;
      s.timer = setTimeout(() => {
        s.timer = null;
        pump(s);
      }, delay);
    },
    /** Drop what is queued and wait for a save that is already on its way. */
    async cancel(conversationId: string): Promise<void> {
      const s = slots.get(conversationId);
      if (!s) return;
      if (s.timer) clearTimeout(s.timer);
      s.timer = null;
      s.next = null;
      s.cancelled++;
      await s.running;
    },
    /** The provider draft is gone (sent or discarded); the next save starts afresh. */
    forget(conversationId: string) {
      slots.delete(conversationId);
    },
  };
}

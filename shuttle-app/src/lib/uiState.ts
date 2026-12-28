/**
 * What the window looked like when it went away, so a rebuild from the tray (or a restart) puts
 * the same chat and filters back. Kept in one small localStorage key and never read across
 * devices; half-written messages live in composeDrafts. Every access is guarded: a full or blocked localStorage must not
 * take the UI down.
 */

export interface UiState {
  workspaceId: string | null;
  accountId: string | null;
  conversationId: string | null;
  /** Unsent text from versions before the sealed draft store. */
  drafts: Record<string, string>;
  subjects: Record<string, string>;
}

const KEY = 'shuttle.ui-state';

const empty = (): UiState => ({ workspaceId: null, accountId: null, conversationId: null, drafts: {}, subjects: {} });

function text(value: unknown): string | null {
  return typeof value === 'string' && value ? value : null;
}

function read(): UiState {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return empty();
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object') return empty();
    const record = parsed as Record<string, unknown>;
    const drafts: Record<string, string> = {};
    if (record.drafts && typeof record.drafts === 'object') {
      for (const [id, body] of Object.entries(record.drafts as Record<string, unknown>)) {
        if (typeof body === 'string' && body) drafts[id] = body;
      }
    }
    const subjects: Record<string, string> = {};
    if (record.subjects && typeof record.subjects === 'object') {
      for (const [id, value] of Object.entries(record.subjects as Record<string, unknown>)) {
        if (typeof value === 'string' && value) subjects[id] = value;
      }
    }
    return {
      workspaceId: text(record.workspaceId),
      accountId: text(record.accountId),
      conversationId: text(record.conversationId),
      drafts,
      subjects,
    };
  } catch {
    return empty();
  }
}

let state: UiState = read();

function write(): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(state));
  } catch {
    // Private browsing or a full quota: the window just rebuilds without its last view.
  }
}

export function loadUiState(): UiState {
  return state;
}

/** Remember which filters and chat are open. */
export function saveUiPlace(patch: Pick<UiState, 'workspaceId' | 'accountId' | 'conversationId'>): void {
  state = { ...state, ...patch };
  write();
}

/** Drafts an older version kept here; they move to the sealed store once. */
export function legacyDrafts(): { drafts: Record<string, string>; subjects: Record<string, string> } {
  return { drafts: { ...state.drafts }, subjects: { ...state.subjects } };
}

export function clearLegacyDrafts(): void {
  if (!Object.keys(state.drafts).length && !Object.keys(state.subjects).length) return;
  state = { ...state, drafts: {}, subjects: {} };
  write();
}

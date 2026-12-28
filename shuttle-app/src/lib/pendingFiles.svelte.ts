/** Files waiting to be sent, per conversation, so a chat switch neither loses nor moves them. */
import type { PendingAttachment } from './attachments';

export const pendingFiles = $state<{ byChat: Record<string, PendingAttachment[]> }>({ byChat: {} });

export function pendingFor(id: string | null | undefined): PendingAttachment[] {
  return (id && pendingFiles.byChat[id]) || [];
}

export function setPending(id: string, items: PendingAttachment[]): void {
  if (items.length) pendingFiles.byChat[id] = items;
  else delete pendingFiles.byChat[id];
}

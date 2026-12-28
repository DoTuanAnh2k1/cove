<script lang="ts">
  /** A Telegram-style horizontal row of mailbox folders and labels. */
  import { dragScroll } from '$lib/dragScroll';
  import type { MailFolder } from '$lib/types';

  interface Props {
    folders: MailFolder[];
    selectedId: string | null;
    onselect: (id: string | null) => void;
  }

  let { folders, selectedId, onselect }: Props = $props();
  let rowEl = $state<HTMLDivElement | undefined>();

  const ROLE_ORDER: Record<string, number> = {
    inbox: 0,
    starred: 1,
    important: 2,
    sent: 3,
    drafts: 4,
    archive: 5,
    outbox: 6,
    spam: 7,
    trash: 8,
    category: 9,
    folder: 10,
  };

  const STANDARD_ROLES = new Set([
    'inbox',
    'starred',
    'important',
    'sent',
    'drafts',
    'archive',
    'all',
    'spam',
    'trash',
    'outbox',
  ]);

  type Node = MailFolder & { children: Node[]; label: string; path: string };

  function roleLabel(role: string): string {
    switch (role) {
      case 'inbox': return 'Inbox';
      case 'starred': return 'Starred';
      case 'important': return 'Important';
      case 'sent': return 'Sent';
      case 'drafts': return 'Drafts';
      case 'archive': return 'Archive';
      case 'all': return 'All mail';
      case 'spam': return 'Spam';
      case 'trash': return 'Trash';
      case 'outbox': return 'Outbox';
      default: return 'Folder';
    }
  }

  function baseLabel(folder: MailFolder): string {
    if (STANDARD_ROLES.has(folder.role)) return roleLabel(folder.role);
    const raw = folder.name.trim();
    if (folder.role === 'category') {
      const category = raw.replace(/^CATEGORY_/i, '').replace(/_/g, ' ').toLowerCase();
      if (category) return category.replace(/^./, (c) => c.toUpperCase());
    }
    return raw || roleLabel(folder.role);
  }

  const chips = $derived.by(() => {
    const nodes = new Map<string, Node>();
    for (const folder of folders) {
      const label = baseLabel(folder);
      nodes.set(folder.id, { ...folder, children: [], label, path: label });
    }
    const roots: Node[] = [];
    for (const node of nodes.values()) {
      const parent = node.parent_id ? nodes.get(node.parent_id) : undefined;
      if (parent && parent.id !== node.id) parent.children.push(node);
      else roots.push(node);
    }
    const sort = (list: Node[], ancestors: Node[] = []) => {
      list.sort((a, b) => {
        const order = (ROLE_ORDER[a.role] ?? 20) - (ROLE_ORDER[b.role] ?? 20);
        return order !== 0 ? order : (a.name || '').localeCompare(b.name || '');
      });
      for (const node of list) {
        const lineage = [...ancestors, node];
        node.path = STANDARD_ROLES.has(node.role)
          ? node.label
          : lineage.map((item) => item.label).join(' / ');
        sort(node.children, lineage);
      }
    };
    sort(roots);

    const flat: Node[] = [];
    const walk = (list: Node[]) => {
      for (const node of list) {
        if (node.selectable !== false && node.role !== 'all') flat.push(node);
        walk(node.children);
      }
    };
    walk(roots);
    return flat;
  });

  // A mouse wheel scrolls the row sideways, like the Telegram folders and pinned chats.
  function wheel(e: WheelEvent) {
    if (!rowEl || rowEl.scrollWidth <= rowEl.clientWidth) return;
    if (Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
    e.preventDefault();
    rowEl.scrollLeft += e.deltaY;
  }
</script>

<div class="folder-bar" bind:this={rowEl} onwheel={wheel} use:dragScroll role="tablist" aria-label="Mail folders">
  <button
    type="button"
    role="tab"
    class="chip"
    class:active={selectedId === null}
    aria-selected={selectedId === null}
    title="All mail"
    onclick={() => onselect(null)}
  >All mail</button>
  {#each chips as folder (folder.id)}
    {@const unread = folder.unread ?? 0}
    <button
      type="button"
      role="tab"
      class="chip"
      class:active={selectedId === folder.id}
      aria-selected={selectedId === folder.id}
      title={folder.path}
      onclick={() => onselect(folder.id)}
    >
      <span class="label">{folder.path}</span>
      {#if unread > 0}
        <span class="count" aria-label={`${unread} unread`}>{unread > 99 ? '99+' : unread}</span>
      {/if}
    </button>
  {/each}
</div>

<style>
  .folder-bar {
    display: flex;
    gap: 6px;
    flex: 0 0 auto;
    min-height: fit-content;
    padding: 8px 12px 4px;
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
    touch-action: pan-x;
    overscroll-behavior-x: contain;
    user-select: none;
    background: var(--bg-panel);
  }

  .folder-bar::-webkit-scrollbar {
    display: none;
  }

  .chip {
    flex: 0 0 auto;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    max-width: 190px;
    min-height: 28px;
    line-height: 1.3;
    overflow: hidden;
    border: 0;
    border-radius: 999px;
    padding: 5px 12px;
    font: inherit;
    font-size: 12.5px;
    color: inherit;
    background: color-mix(in srgb, currentColor 9%, transparent);
    cursor: pointer;
    transition: background 0.12s ease;
  }

  .label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .count {
    flex: 0 0 auto;
    padding: 0 5px;
    border-radius: 999px;
    background: color-mix(in srgb, currentColor 14%, transparent);
    font-size: 10px;
    font-weight: 650;
    line-height: 1.5;
    font-variant-numeric: tabular-nums;
  }

  .chip:hover {
    background: color-mix(in srgb, currentColor 15%, transparent);
  }

  .chip:focus-visible {
    outline: 2px solid var(--accent, #c8643f);
    outline-offset: 1px;
  }

  .chip.active {
    font-weight: 600;
    color: #fff;
    background: var(--accent, #c8643f);
  }

  .chip.active .count {
    background: rgba(255, 255, 255, 0.22);
  }
</style>

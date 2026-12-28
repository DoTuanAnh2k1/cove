<script lang="ts">
  /** A short row of a Telegram account's chat folders. "All" shows every chat again. */
  import { dragScroll } from '$lib/dragScroll';

  interface Folder {
    id: string;
    title: string;
  }

  interface Props {
    folders: Folder[];
    selectedId: string | null;
    onselect: (id: string | null) => void;
  }

  let { folders, selectedId, onselect }: Props = $props();
  let rowEl = $state<HTMLDivElement | undefined>();

  // A mouse wheel scrolls the row sideways, like the pinned chats row.
  function wheel(e: WheelEvent) {
    if (!rowEl || rowEl.scrollWidth <= rowEl.clientWidth) return;
    if (Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
    e.preventDefault();
    rowEl.scrollLeft += e.deltaY;
  }
</script>

<div class="folder-bar" bind:this={rowEl} onwheel={wheel} use:dragScroll role="tablist" aria-label="Telegram folders">
  <button
    type="button"
    role="tab"
    class="chip"
    class:active={selectedId === null}
    aria-selected={selectedId === null}
    onclick={() => onselect(null)}>All</button
  >
  {#each folders as folder (folder.id)}
    <button
      type="button"
      role="tab"
      class="chip"
      class:active={selectedId === folder.id}
      aria-selected={selectedId === folder.id}
      title={folder.title}
      onclick={() => onselect(selectedId === folder.id ? null : folder.id)}>{folder.title}</button
    >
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
    max-width: 140px;
    min-height: 28px;
    line-height: 1.3;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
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
</style>

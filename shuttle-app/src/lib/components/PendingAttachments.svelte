<script lang="ts">
  import type { PendingAttachment } from '$lib/attachments';
  import { formatFileSize } from '$lib/messageMedia';

  interface Props {
    items: PendingAttachment[];
    onremove: (id: string) => void;
    /** Email composer: put a staged image into the rich body as well as keeping it attached. */
    oninsertinline?: (item: PendingAttachment) => void;
  }

  let { items, onremove, oninsertinline }: Props = $props();
</script>

<div class="pending-files">
  {#each items as item (item.id)}
    <div class="pending-file" class:picture={(item.kind === 'image' || !!item.clip) && !oninsertinline}>
      {#if item.preview}
        <img class="thumb" src={item.preview} alt="" />
      {:else if item.clip && !oninsertinline}
        <video class="thumb" src={item.clip} preload="metadata" muted playsinline></video>
        <span class="play" aria-hidden="true"><svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor"><path d="M8 5v14l11-7z"/></svg></span>
      {:else}
        <span class="glyph" aria-hidden="true">
          {#if item.kind === 'video'}
            <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor"><path d="M8 5v14l11-7z"/></svg>
          {:else if item.kind === 'audio'}
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>
          {:else}
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6"/></svg>
          {/if}
        </span>
      {/if}
      <span class="text">
        <span class="name" title={item.filename}>{item.filename}</span>
        {#if formatFileSize(item.size)}
          <span class="size">{formatFileSize(item.size)}</span>
        {/if}
      </span>
      {#if item.kind === 'image' && oninsertinline}
        <button
          type="button"
          class="insert-inline"
          onclick={() => oninsertinline?.(item)}
          aria-label="Insert {item.filename} inline"
          title="Insert inline"
        >Insert inline</button>
      {/if}
      <button
        type="button"
        class="remove"
        onclick={() => onremove(item.id)}
        aria-label="Remove {item.filename}"
        title="Remove"
      >×</button>
    </div>
  {/each}
</div>

<style>
  .pending-files {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-bottom: 8px;
  }

  .pending-file {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 8px;
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    color: var(--text);
    min-width: 0;
  }

  .thumb {
    width: 34px;
    height: 34px;
    flex: none;
    border-radius: var(--radius-sm);
    object-fit: cover;
    background: var(--bg-panel);
  }

  .glyph {
    width: 34px;
    height: 34px;
    flex: none;
    display: grid;
    place-items: center;
    border-radius: var(--radius-sm);
    background: var(--bg-panel);
    color: var(--text-muted);
  }

  .text {
    display: flex;
    flex-direction: column;
    gap: 1px;
    min-width: 0;
    flex: 1;
  }

  .name {
    font-size: 12px;
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .size {
    font-size: 11px;
    color: var(--text-muted);
  }

  .insert-inline {
    flex: none;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-secondary);
    font: inherit;
    font-size: 11px;
    font-weight: 600;
    line-height: 1.2;
    padding: 4px 7px;
    cursor: pointer;
  }

  .insert-inline:hover {
    background: var(--bg-hover);
    color: var(--text);
  }

  .insert-inline:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .remove {
    flex: none;
    width: 24px;
    height: 24px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-secondary);
    font-size: 17px;
    line-height: 1;
    cursor: pointer;
  }

  .remove:hover {
    background: var(--bg-hover);
    color: var(--text);
  }

  .remove:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  /* Pictures sit side by side as pictures; other files keep a named row. */
  .pending-files:has(.picture) { flex-direction: row; flex-wrap: wrap; max-height: 220px; overflow-y: auto; }
  .pending-files:has(.picture) .pending-file:not(.picture) { flex: 1 1 100%; }
  .picture { position: relative; padding: 0; border: 0; background: none; }
  .picture .thumb { display: block; width: 72px; height: 72px; border-radius: 10px; object-fit: cover; background: var(--bg-active, #2a3350); }
  .picture .text { display: none; }
  .play { position: absolute; inset: 0; display: grid; place-items: center; color: #fff; filter: drop-shadow(0 1px 3px #000); pointer-events: none; }
  .picture .remove { position: absolute; top: 4px; right: 4px; width: 22px; height: 22px; border-radius: 50%; background: var(--bg-main); color: var(--text); font-size: 15px; }
</style>

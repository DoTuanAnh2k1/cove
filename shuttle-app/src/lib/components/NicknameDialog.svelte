<script lang="ts">
  interface Props {
    /** The name the network gives this chat. */
    original: string;
    nickname: string;
    app: string;
    onsave: (nickname: string) => void;
    oncancel: () => void;
  }

  let { original, nickname, app, onsave, oncancel }: Props = $props();
  let text = $state('');
  let field = $state<HTMLInputElement | null>(null);

  $effect(() => {
    text = nickname;
    field?.focus();
    queueMicrotask(() => field?.select());
  });
</script>

<div class="backdrop" onclick={oncancel} role="presentation">
  <form
    class="dialog"
    role="dialog"
    tabindex="-1"
    aria-modal="true"
    aria-labelledby="nickname-title"
    onclick={(e) => e.stopPropagation()}
    onkeydown={(e) => {
      e.stopPropagation();
      if (e.key === 'Escape') oncancel();
    }}
    onsubmit={(e) => {
      e.preventDefault();
      onsave(text.trim());
    }}
  >
    <h2 id="nickname-title">Nickname</h2>
    <input bind:this={field} bind:value={text} maxlength="80" placeholder={original} aria-label="Nickname" autocomplete="off" />
    <p>Only you see this. On {app} the name stays {original}.</p>
    <div class="actions">
      {#if nickname}<button type="button" class="reset" onclick={() => onsave('')}>Remove</button>{/if}
      <button type="button" onclick={oncancel}>Cancel</button>
      <button type="submit" class="primary" disabled={text.trim() === nickname}>Save</button>
    </div>
  </form>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 85;
    display: flex;
    align-items: center;
    justify-content: center;
    background: rgba(0, 0, 0, 0.45);
  }
  .dialog {
    width: min(360px, 90vw);
    padding: 16px;
    background: var(--bg-panel);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-md);
  }
  h2 {
    margin: 0 0 10px;
    font-size: 15px;
    color: var(--text);
  }
  input {
    width: 100%;
    box-sizing: border-box;
    padding: 9px 11px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    color: var(--text);
    font: inherit;
    font-size: 14px;
  }
  p {
    margin: 8px 0 0;
    font-size: 13px;
    line-height: 1.45;
    color: var(--text-secondary);
    overflow-wrap: anywhere;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 14px;
  }
  button {
    padding: 8px 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    color: var(--text);
    font-size: 13px;
    cursor: pointer;
  }
  .reset {
    margin-right: auto;
  }
  button.primary {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--text-on-accent, #fff);
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
</style>

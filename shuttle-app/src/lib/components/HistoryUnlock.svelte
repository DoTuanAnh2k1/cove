<script lang="ts">
  import { unlockHistory } from '$lib/api';

  interface Props {
    accountId: string;
    /** What Messenger said about the last try. A new object on every answer. */
    answer: { error?: string } | null;
  }
  let { accountId, answer }: Props = $props();

  let open = $state(false);
  let secret = $state('');
  let busy = $state(false);
  let problem = $state('');
  let input = $state<HTMLInputElement>();

  $effect(() => {
    if (!answer) return;
    if (answer.error) {
      busy = false;
      problem = answer.error;
      open = true;
    }
  });

  $effect(() => {
    if (!busy) return;
    const timer = setTimeout(() => {
      busy = false;
      problem = 'Messenger did not answer. Try again';
    }, 120_000);
    return () => clearTimeout(timer);
  });

  // Also after a refused PIN: the box was disabled meanwhile, which dropped the focus.
  $effect(() => {
    if (open && !busy) input?.focus();
  });

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    const value = secret.replace(/[\s-]/g, '');
    if (busy) return;
    if (!/^(\d{6}|[0-9A-Za-z]{40})$/.test(value)) {
      problem = 'Enter your 6-digit PIN or your 40-character recovery code';
      return;
    }
    busy = true;
    problem = '';
    secret = '';
    try {
      await unlockHistory(accountId, value);
    } catch (e) {
      busy = false;
      problem = String(e);
    }
  }
</script>

<section class="unlock" aria-label="Older encrypted messages">
  <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="4" y="11" width="16" height="10" rx="2.5" /><path d="M8 11V7a4 4 0 0 1 8 0v4" /></svg>
  {#if open}
    <form onsubmit={submit}>
      <label for="history-pin">Enter your Messenger PIN to read older messages</label>
      <div class="row">
        <input id="history-pin" bind:this={input} bind:value={secret} type="password" autocomplete="off" maxlength="60" readonly={busy} aria-invalid={!!problem} aria-describedby="history-note" />
        <button type="submit" disabled={busy || !secret}>{busy ? 'Unlocking…' : 'Unlock'}</button>
      </div>
      <p id="history-note" class:problem={!!problem} role={problem ? 'alert' : undefined}>
        {problem || 'Messenger limits wrong tries. The PIN is not stored on this computer.'}
      </p>
    </form>
  {:else}
    <span>Older messages are locked</span>
    <button type="button" onclick={() => (open = true)}>Enter PIN</button>
  {/if}
</section>

<style>
  .unlock {
    flex: none;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 9px 14px;
    font-size: 13px;
    color: var(--text-primary);
    background: color-mix(in srgb, var(--net) 14%, var(--bg-panel));
    border-bottom: 1px solid color-mix(in srgb, var(--net) 28%, transparent);
  }
  .unlock:has(form) {
    align-items: flex-start;
  }
  svg {
    flex: none;
    color: color-mix(in srgb, var(--net) 60%, white);
  }
  span,
  form {
    flex: 1;
    min-width: 0;
  }
  .row {
    display: flex;
    gap: 8px;
    margin: 8px 0 6px;
  }
  input {
    flex: 1;
    min-width: 0;
    height: 34px;
    padding: 0 11px;
    font: inherit;
    letter-spacing: 0.12em;
    color: var(--text-primary);
    background: var(--bg-main);
    border: 1px solid var(--border-subtle);
    border-radius: 9px;
  }
  button {
    flex: none;
    min-height: 32px;
    padding: 0 13px;
    font: inherit;
    font-weight: 600;
    color: var(--text-primary);
    background: color-mix(in srgb, var(--net) 38%, var(--bg-panel));
    border: 0;
    border-radius: 9px;
    cursor: pointer;
  }
  button:hover:not(:disabled) {
    background: color-mix(in srgb, var(--net) 52%, var(--bg-panel));
  }
  button:disabled {
    opacity: 0.55;
    cursor: default;
  }
  input:focus-visible,
  button:focus-visible {
    outline: 2px solid color-mix(in srgb, var(--net) 70%, white);
    outline-offset: 1px;
  }
  p {
    margin: 0;
    font-size: 12px;
    color: var(--text-secondary);
  }
  p.problem {
    color: #ff9d94;
  }
</style>

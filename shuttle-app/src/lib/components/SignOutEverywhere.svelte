<script lang="ts">
  import AnchoredPopover from '$lib/components/AnchoredPopover.svelte';
  import { openExternal, revokeAccountSession } from '$lib/api';
  import type { Account, SessionRevokeOutcome } from '$lib/types';

  /**
   * Sign out of one account everywhere, opened beside the menu entry that asked for it.
   *
   * The network is asked first and its answer is shown as it came back; only a confirmed answer
   * reads as signed out. The local session always goes afterwards, because a login left usable on
   * this computer is the part an attacker with the machine would take.
   */
  let {
    anchor,
    account,
    onclose,
    ondone,
  }: {
    anchor: HTMLElement;
    account: Account;
    onclose: () => void;
    ondone: (outcome: SessionRevokeOutcome) => void;
  } = $props();

  let deleteChats = $state(false);
  let terminateOtherSessions = $state(false);
  let busy = $state(false);
  let result = $state<SessionRevokeOutcome | null>(null);
  let error = $state('');

  const network = $derived(account.connector_id);
  const canTerminateOthers = $derived(network === 'telegram');
  const metaAccountsCenter = $derived(network === 'instagram' || network === 'messenger');

  /** What this network will actually do, in the app's own words. */
  const explanation = $derived.by(() => {
    switch (network) {
      case 'whatsapp':
        return 'Fedchat unlinks this computer as a linked device on WhatsApp, then deletes its own copy of the login. Your phone stays signed in.';
      case 'telegram':
        return 'Fedchat asks Telegram to end this app\u2019s login, then deletes its own copy. Your phone stays signed in unless you also choose to sign out your other sessions below.';
      case 'instagram':
        return 'Fedchat asks Instagram to end this login, then deletes its own copy. Instagram cannot confirm that a copy of the login taken earlier stops working, so check Meta Accounts Center too.';
      case 'messenger':
        return 'Fedchat asks Facebook to end this login, then deletes its own copy. Facebook cannot confirm that a copy of the login taken earlier stops working, so check Meta Accounts Center too.';
      case 'zalo':
        return 'Fedchat asks Zalo to end this login, then deletes its own copy. Your phone stays signed in. Zalo cannot confirm that a copy of the login taken earlier stops working, so check the login list in Zalo\u2019s settings too.';
      case 'email':
        return 'Fedchat removes your saved login from this computer. Revoke access or rotate the app password at your mail provider to end remote access.';
      default:
        return 'Fedchat asks the network to end this login, then deletes its own copy.';
    }
  });

  const canRevoke = $derived(network !== 'email');
  const confirmLabel = $derived(
    network === 'email' ? 'Delete the saved login' : 'Sign out everywhere'
  );

  async function run() {
    if (busy) return;
    busy = true;
    error = '';
    try {
      const outcome = await revokeAccountSession(account.id, {
        deleteChats,
        terminateOtherSessions: canTerminateOthers && terminateOtherSessions,
      });
      result = outcome;
      ondone(outcome);
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  const tone = $derived(
    result?.status === 'revoked'
      ? 'good'
      : result?.status === 'requested'
        ? 'warn'
        : result?.status === 'unsupported'
          ? 'warn'
          : 'bad'
  );
</script>

<AnchoredPopover {anchor} title="Sign out everywhere" width={360} {onclose}>
  <div class="body">
    <p class="who">{account.name}</p>
    <p class="explain">{explanation}</p>

    {#if canRevoke}
      <label class="option">
        <input type="checkbox" bind:checked={deleteChats} />
        <span>
          Also delete local chats
          <small>Removes the stored history for this account. Your account and its settings stay.</small>
        </span>
      </label>
    {/if}

    {#if canTerminateOthers}
      <label class="option">
        <input type="checkbox" bind:checked={terminateOtherSessions} />
        <span>
          Also sign out my phone and other computers
          <small>
            Calls Telegram's "terminate all other sessions". You will sign in again on your phone
            and any other Telegram app.
          </small>
        </span>
      </label>
    {/if}

    {#if metaAccountsCenter}
      <button
        type="button"
        class="link"
        onclick={() => openExternal('https://accountscenter.instagram.com/password_and_security/')}
      >
        Open Meta Accounts Center security settings
      </button>
    {/if}

    {#if result}
      <p class="result {tone}" role="status">{result.message}</p>
    {:else if error}
      <p class="result bad" role="alert">{error}</p>
    {/if}
  </div>

  <footer>
    <button type="button" onclick={onclose}>{result ? 'Close' : 'Cancel'}</button>
    {#if !result}
      <button type="button" class="primary" disabled={busy} onclick={() => void run()}>
        {busy ? 'Working…' : confirmLabel}
      </button>
    {/if}
  </footer>
</AnchoredPopover>

<style>
  .body {
    overflow-y: auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 10px;
  }
  p {
    margin: 0;
  }
  .who {
    font-weight: 600;
  }
  .explain {
    opacity: 0.8;
    line-height: 1.4;
  }
  .option {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    line-height: 1.35;
    cursor: pointer;
  }
  .option input {
    margin-top: 2px;
  }
  .option small {
    display: block;
    opacity: 0.7;
    font-size: 0.85em;
  }
  .link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    font: inherit;
    text-align: left;
    cursor: pointer;
    text-decoration: underline;
  }
  .result {
    padding: 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-hover);
    line-height: 1.4;
  }
  .result.good {
    border-left: 3px solid #22c55e;
  }
  .result.warn {
    border-left: 3px solid #f59e0b;
  }
  .result.bad {
    border-left: 3px solid #ef4444;
  }
  footer {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
    padding: 8px;
    border-top: 1px solid var(--border-subtle);
  }
  footer button {
    padding: 5px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    cursor: pointer;
  }
  .primary {
    background: var(--accent-muted);
    font-weight: 600;
  }
  button:disabled {
    cursor: default;
    opacity: 0.6;
  }
</style>

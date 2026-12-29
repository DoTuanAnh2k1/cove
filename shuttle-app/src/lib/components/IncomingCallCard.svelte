<script lang="ts">
  import { rejectCall } from '$lib/api';
  import type { CallState } from '$lib/types';
  import CallIcon from '$lib/components/CallIcon.svelte';

  interface Props {
    call: CallState | null;
    /** Answer hands the call to whoever can join it: a connector that carries calls accepts it
     *  (native WhatsApp and Telegram calls) or the legacy fallback opens the web window. */
    onanswer: (call: CallState) => void;
    /** Names the call it closes, so a newer call on another account keeps its card. */
    onclose: (call: CallState) => void;
  }

  let { call, onanswer, onclose }: Props = $props();
  let busy = $state(false);

  /** A ring lasts about 45 seconds. The connector reports a finished ring, but a card must never
   *  outlive the call it names, so the same limit runs here too. */
  const RING_MS = 45_000;
  let ringTimer: number | undefined;

  $effect(() => {
    const ringing = call;
    window.clearTimeout(ringTimer);
    if (!ringing) return;
    ringTimer = window.setTimeout(() => onclose(ringing), RING_MS);
    return () => window.clearTimeout(ringTimer);
  });

  const kind = $derived(
    call?.mode === 'video' ? 'Video call' : call?.mode === 'audio' ? 'Audio call' : 'Incoming call'
  );

  /** Reject travels to the connector, which tells the caller. The card closes either way. */
  async function reject() {
    if (!call || busy) return;
    const rejecting = call;
    busy = true;
    try {
      await rejectCall(rejecting.account_id, rejecting.call_id);
    } catch (e) {
      console.error(e);
    }
    busy = false;
    onclose(rejecting);
  }
</script>

{#if call}
  <div class="incoming" role="alertdialog" aria-label="{kind} from {call.remote_name ?? 'someone'}">
    <div class="who">
      <span class="kind">{kind}</span>
      <span class="name">{call.remote_name ?? 'Unknown caller'}</span>
    </div>
    <div class="actions">
      <button type="button" class="reject" onclick={reject} disabled={busy} title="Reject" aria-label="Reject">
        <CallIcon name="hangup" />
      </button>
      <button type="button" class="answer" onclick={() => onanswer(call!)} title="Answer" aria-label="Answer">
        <CallIcon name={call.mode === 'video' ? 'video' : 'phone'} />
      </button>
    </div>
  </div>
{/if}

<style>
  /* Not raised by a click, so it sits where a system notification would rather than next to a
     button: bottom right of the window, above the chat but under a full-window panel. */
  .incoming {
    position: fixed;
    right: 16px;
    bottom: 16px;
    z-index: 240;
    width: min(320px, calc(100vw - 32px));
    padding: 14px 16px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border);
    background: var(--bg-panel);
    box-shadow: var(--shadow-md, 0 8px 24px rgba(0, 0, 0, 0.28));
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .who {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .kind {
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--text-muted);
  }

  .name {
    font-size: 15px;
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .actions {
    display: flex;
    gap: 14px;
    justify-content: flex-end;
  }

  .actions button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 44px;
    height: 44px;
    padding: 0;
    border-radius: 999px;
    border: none;
    color: #fff;
    cursor: pointer;
  }

  .actions button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .actions .reject {
    background: #ef4444;
  }

  .actions .answer {
    background: #22c55e;
  }

  .actions button:disabled {
    opacity: 0.6;
    cursor: progress;
  }
</style>

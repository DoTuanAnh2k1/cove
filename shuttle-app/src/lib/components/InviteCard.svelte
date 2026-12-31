<script lang="ts">
  import { respondEmailInvite } from '$lib/api';
  import { saveCalendarEntry } from '$lib/calendar/api';
  import { emailAddressFull, inviteCalendarDraft, inviteWhen, type EmailInvite } from '$lib/email';
  import type { Message } from '$lib/types';

  interface Props {
    msg: Message;
    conversationId: string;
    invite: EmailInvite;
  }

  let { msg, conversationId, invite }: Props = $props();

  type Response = 'accepted' | 'tentative' | 'declined';
  const CHOICES: Array<{ value: Response; label: string }> = [
    { value: 'accepted', label: 'Accept' },
    { value: 'tentative', label: 'Maybe' },
    { value: 'declined', label: 'Decline' },
  ];

  let sent = $state<Response | null>(null);
  let busy = $state(false);
  let added = $state(false);
  let error = $state<string | null>(null);

  const response = $derived(sent ?? (msg.metadata?.email_invite_response as Response | undefined) ?? null);
  const cancelled = $derived(
    invite.method?.toUpperCase() === 'CANCEL' || invite.status?.toUpperCase() === 'CANCELLED'
  );
  const answerable = $derived(
    !cancelled && msg.direction === 'inbound' && (invite.method?.toUpperCase() ?? 'REQUEST') === 'REQUEST'
  );
  /** Someone's answer to an invitation of ours: nothing to accept or to put in the calendar. */
  const reply = $derived(invite.method?.toUpperCase() === 'REPLY');
  const ANSWERS: Record<string, string> = { ACCEPTED: 'accepted', TENTATIVE: 'answered maybe', DECLINED: 'declined' };
  const answers = $derived(
    reply
      ? (invite.attendees ?? []).map(
          (a) => `${a.name || a.email || 'Someone'} ${ANSWERS[a.partstat?.toUpperCase() ?? ''] ?? 'replied'}`
        )
      : []
  );
  const organiser = $derived(
    invite.organizer?.email
      ? emailAddressFull({ name: invite.organizer.name ?? '', email: invite.organizer.email })
      : (invite.organizer?.name ?? '')
  );

  async function run(action: () => Promise<void>) {
    busy = true;
    error = null;
    try {
      await action();
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  const respond = (value: Response) =>
    run(async () => {
      await respondEmailInvite(conversationId, msg.id, value);
      sent = value;
    });

  const addToCalendar = () =>
    run(async () => {
      await saveCalendarEntry(inviteCalendarDraft(invite));
      added = true;
    });
</script>

<section class="invite" aria-label="Invitation">
  <div class="invite-title">
    {invite.summary || 'Invitation'}
    {#if cancelled}<span class="invite-cancelled">Cancelled</span>{/if}
  </div>
  {#if invite.start}<div>{inviteWhen(invite)}</div>{/if}
  {#each answers as answer}<div>{answer}</div>{/each}
  {#if invite.location}<div>{invite.location}</div>{/if}
  {#if organiser}<div class="invite-muted">Organiser: {organiser}</div>{/if}
  <div class="invite-actions">
    {#if answerable}
      {#each CHOICES as choice (choice.value)}
        <button
          type="button"
          class:chosen={response === choice.value}
          aria-pressed={response === choice.value}
          disabled={busy}
          onclick={() => respond(choice.value)}>{choice.label}</button>
      {/each}
    {/if}
    {#if !cancelled && !reply}
      <button type="button" class="add" disabled={busy || added || !!invite.time_zone_unknown} onclick={addToCalendar}>
        {added ? 'Added to calendar' : 'Add to calendar'}
      </button>
    {/if}
  </div>
  {#if invite.time_zone_unknown && !cancelled && !reply}
    <div class="invite-muted">
      Fedchat does not know the time zone “{invite.time_zone_unknown}”, so it cannot add this at the right time.
    </div>
  {/if}
  {#if error}<div class="invite-error" role="alert">{error}</div>{/if}
</section>

<style>
  .invite {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 10px 14px;
    border-top: 1px solid var(--border-subtle);
    background: var(--bg-panel);
    font-size: 12.5px;
    overflow-wrap: anywhere;
  }

  .invite-title {
    font-size: 13.5px;
    font-weight: 650;
  }

  .invite-muted {
    color: var(--text-secondary);
  }

  .invite-cancelled {
    margin-left: 6px;
    color: #d97706;
    font-size: 11px;
  }

  .invite-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-top: 6px;
  }

  button {
    border: 1px solid var(--border);
    border-radius: 7px;
    background: transparent;
    color: var(--text);
    padding: 4px 11px;
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }

  button:hover:not(:disabled) {
    background: var(--bg-hover);
  }

  button.chosen {
    border-color: var(--accent);
    background: var(--accent-muted);
  }

  button:disabled {
    cursor: default;
    opacity: 0.65;
  }

  .add {
    margin-left: auto;
  }

  .invite-error {
    color: #dc2626;
  }
</style>

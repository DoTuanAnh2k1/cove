<script lang="ts">
  import { avatarColor, openExternal, saveAttachmentData, unsubscribeEmail } from '$lib/api';
  import AnchoredPopover from '$lib/components/AnchoredPopover.svelte';
  import EmailBody from '$lib/components/EmailBody.svelte';
  import InviteCard from '$lib/components/InviteCard.svelte';
  import {
    cleanFileName,
    emailAuth,
    emailInvite,
    emailUnsubscribe,
    unsubscribeTarget,
    isRiskyAttachment,
    senderWarning,
    emailAddressFull,
    emailAddressLabel,
    emailMessageView,
    formatEmailDate,
    type EmailAttachmentMeta,
  } from '$lib/email';
  import { mediaFailed, mediaFilename } from '$lib/messageMedia';
  import type { Conversation, Message } from '$lib/types';

  interface Props {
    msg: Message;
    conversation: Conversation;
    attachmentRows?: Message[];
    downloading?: Set<string>;
    accountEmail?: string | null;
    /** Render the iframe/images only once the card is near or inside the reading pane. */
    bodyActive?: boolean;
    ondownload?: (row: Message) => void;
    onsave?: (row: Message) => void;
    onreply?: (msg: Message) => void;
    onreplyall?: (msg: Message) => void;
    onforward?: (msg: Message) => void;
  }

  let {
    msg,
    conversation,
    attachmentRows = [],
    downloading,
    accountEmail = null,
    bodyActive = true,
    ondownload,
    onsave,
    onreply,
    onreplyall,
    onforward,
  }: Props = $props();

  let detailsOpen = $state(false);
  let confirming = $state<
    | { kind: 'save'; anchor: HTMLElement; filename: string; run: () => void }
    | { kind: 'unsubscribe'; anchor: HTMLElement }
    | null
  >(null);
  let unsubscribeNote = $state<string | null>(null);
  let unsubscribing = $state(false);
  let attachmentError = $state<string | null>(null);

  const view = $derived(emailMessageView(msg, conversation.title));
  const sender = $derived(
    view.from[0] ?? { name: '', email: msg.sender_id ?? msg.sender_name ?? '' }
  );
  const senderName = $derived(emailAddressLabel(sender) || 'Unknown sender');
  const senderAddress = $derived(sender.email || '');
  const outbound = $derived(msg.direction === 'outbound');

  function initials(label: string): string {
    const cleaned = label
      .replace(/[^\p{L}\p{N} ]/gu, ' ')
      .trim();
    if (!cleaned) return '?';
    const parts = cleaned.split(/\s+/).filter(Boolean);
    if (parts.length >= 2) return `${parts[0][0]}${parts[1][0]}`.toUpperCase();
    return cleaned.slice(0, 2).toUpperCase();
  }

  const avatarText = $derived(initials(senderName));
  const avatarBg = $derived(avatarColor((senderAddress || senderName).toLowerCase()));

  const recipientSummary = $derived.by(() => {
    const list = view.to.length
      ? view.to
      : msg.direction === 'inbound' && accountEmail
        ? [{ name: '', email: accountEmail }]
        : [];
    const shown = list.slice(0, 2).map(emailAddressFull).join(', ');
    const extra = Math.max(0, list.length - 2);
    return { list, shown, extra };
  });

  const ccSummary = $derived.by(() => {
    const list = view.cc;
    const shown = list.slice(0, 1).map(emailAddressFull).join(', ');
    const extra = Math.max(0, list.length - 1);
    return { list, shown, extra };
  });

  const bccSummary = $derived.by(() => {
    const list = view.bcc;
    const shown = list.slice(0, 1).map(emailAddressFull).join(', ');
    const extra = Math.max(0, list.length - 1);
    return { list, shown, extra };
  });

  function formatSize(bytes: number | undefined): string {
    if (!bytes || bytes <= 0) return '';
    const units = ['B', 'KB', 'MB', 'GB'];
    let value = bytes;
    let unit = 0;
    while (value >= 1024 && unit < units.length - 1) {
      value /= 1024;
      unit += 1;
    }
    return `${unit === 0 ? value.toFixed(0) : value.toFixed(value >= 10 ? 0 : 1)} ${units[unit]}`;
  }

  interface AttachmentItem {
    key: string;
    filename: string;
    sizeLabel: string;
    state: 'idle' | 'downloading' | 'ready' | 'failed';
    row: Message | null;
    /** The bytes of a file that travelled with the message, as sent mail keeps them. */
    data: string | null;
    /** The name as the sender wrote it, before disguising characters were removed. */
    rawName: string;
  }

  const attachmentItems = $derived.by<AttachmentItem[]>(() => {
    const rows = attachmentRows ?? [];
    const used = new Set<string>();
    const items: AttachmentItem[] = [];
    const stateFor = (row: Message | null): AttachmentItem['state'] => {
      if (!row) return 'idle';
      if (downloading?.has(row.id)) return 'downloading';
      if (mediaFailed(row)) return 'failed';
      const meta = row.metadata ?? {};
      if (meta.media_path || meta.media_data || meta.media_inline) return 'ready';
      return 'idle';
    };
    const pushMeta = (meta: EmailAttachmentMeta) => {
      const row =
        rows.find(
          (r) =>
            !used.has(r.id) &&
            (r.metadata?.email_attachment_index === meta.index ||
              (typeof r.remote_id === 'string' && r.remote_id.endsWith(`:file:${meta.index}`)))
        ) ?? null;
      if (row) used.add(row.id);
      const filename = meta.filename || (row ? mediaFilename(row) || row.body : '') || 'Attachment';
      const size = meta.size ?? (typeof row?.metadata?.size === 'number' ? row.metadata.size : undefined);
      items.push({
        key: row?.id ?? `meta:${meta.index}:${filename}`,
        filename: cleanFileName(filename),
        rawName: filename,
        sizeLabel: formatSize(size),
        state: stateFor(row),
        row,
        data: meta.data_base64 ?? null,
      });
    };
    for (const meta of view.attachments) pushMeta(meta);
    for (const row of rows) {
      if (used.has(row.id)) continue;
      const filename = mediaFilename(row) || row.body || 'Attachment';
      const size = typeof row.metadata?.size === 'number' ? row.metadata.size : undefined;
      items.push({
        key: row.id,
        filename: cleanFileName(filename),
        rawName: filename,
        sizeLabel: formatSize(size),
        state: stateFor(row),
        row,
        data: null,
      });
    }
    return items;
  });

  const warning = $derived(senderWarning(msg));
  const auth = $derived(emailAuth(msg));
  const authResults = $derived(
    ([['SPF', auth?.spf], ['DKIM', auth?.dkim], ['DMARC', auth?.dmarc]] as const).filter(([, value]) => value)
  );
  const unsubscribe = $derived(outbound ? null : emailUnsubscribe(msg));
  const invite = $derived(emailInvite(msg));

  function save(event: MouseEvent, item: AttachmentItem) {
    const run = () => {
      attachmentError = null;
      if (item.row && item.state === 'ready' && onsave) onsave(item.row);
      else if (item.data) {
        void saveAttachmentData(item.data, item.filename).catch((e) => {
          attachmentError = e instanceof Error ? e.message : String(e);
        });
      }
    };
    if (isRiskyAttachment(item.rawName)) {
      confirming = { kind: 'save', anchor: event.currentTarget as HTMLElement, filename: item.filename, run };
    } else run();
  }

  async function confirmUnsubscribe() {
    confirming = null;
    unsubscribing = true;
    unsubscribeNote = null;
    try {
      const result = await unsubscribeEmail(conversation.id, msg.id);
      if (!result.done && result.open_url) await openExternal(result.open_url);
      unsubscribeNote = result.done ? 'Unsubscribe request sent.' : 'Finish unsubscribing in your browser.';
    } catch (e) {
      unsubscribeNote = e instanceof Error ? e.message : String(e);
    } finally {
      unsubscribing = false;
    }
  }
</script>

<article class="email-card" class:outbound>
  <header class="email-head">
    <span
      class="sender-avatar"
      style="background: color-mix(in srgb, {avatarBg} 68%, #141418)"
      aria-hidden="true"
    >{avatarText}</span>
    <div class="email-identity">
      <div class="sender-line">
        <span class="sender-name">{senderName}</span>
        {#if senderAddress && senderAddress.toLowerCase() !== senderName.toLowerCase()}
          <span class="sender-address">&lt;{senderAddress}&gt;</span>
        {/if}
        {#if outbound}
          <span class="sent-pill">Sent</span>
        {/if}
        <button
          type="button"
          class="details-btn"
          class:open={detailsOpen}
          aria-expanded={detailsOpen}
          aria-label={detailsOpen ? 'Hide message details' : 'Show message details'}
          title={detailsOpen ? 'Hide details' : 'Show details'}
          onclick={() => (detailsOpen = !detailsOpen)}
        >
          <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="m6 9 6 6 6-6" />
          </svg>
        </button>
      </div>
      <div class="recipient-line">
        <span class="to-label">to</span>
        {#if recipientSummary.shown}
          <span class="recipient-names" title={recipientSummary.list.map(emailAddressFull).join(', ')}>{recipientSummary.shown}</span>
        {:else}
          <span class="recipient-names">{outbound ? 'recipient' : 'me'}</span>
        {/if}
        {#if recipientSummary.extra > 0}
          <span class="more-count">+{recipientSummary.extra} more</span>
        {/if}
        {#if ccSummary.shown}
          <span class="recipient-sep">·</span>
          <span class="to-label">cc</span>
          <span class="recipient-names">{ccSummary.shown}</span>
          {#if ccSummary.extra > 0}
            <span class="more-count">+{ccSummary.extra}</span>
          {/if}
        {/if}
        {#if bccSummary.shown && outbound}
          <span class="recipient-sep">·</span>
          <span class="to-label">bcc</span>
          <span class="recipient-names">{bccSummary.shown}</span>
          {#if bccSummary.extra > 0}
            <span class="more-count">+{bccSummary.extra}</span>
          {/if}
        {/if}
      </div>
    </div>
    <time class="email-time" datetime={msg.timestamp}>{formatEmailDate(msg.timestamp)}</time>
  </header>

  {#if detailsOpen}
    <div class="email-details">
      <dl>
        <div>
          <dt>From</dt>
          <dd>{view.from.length ? view.from.map(emailAddressFull).join(', ') : senderName}</dd>
        </div>
        <div>
          <dt>To</dt>
          <dd>{recipientSummary.list.length ? recipientSummary.list.map(emailAddressFull).join(', ') : '—'}</dd>
        </div>
        {#if view.cc.length}
          <div>
            <dt>Cc</dt>
            <dd>{view.cc.map(emailAddressFull).join(', ')}</dd>
          </div>
        {/if}
        {#if view.bcc.length && outbound}
          <div>
            <dt>Bcc</dt>
            <dd>{view.bcc.map(emailAddressFull).join(', ')}</dd>
          </div>
        {/if}
        {#if view.replyTo.length}
          <div>
            <dt>Reply-To</dt>
            <dd>{view.replyTo.map(emailAddressFull).join(', ')}</dd>
          </div>
        {/if}
        <div>
          <dt>Subject</dt>
          <dd>{view.subject || '(no subject)'}</dd>
        </div>
        <div>
          <dt>Date</dt>
          <dd>{formatEmailDate(msg.timestamp)}</dd>
        </div>
        {#if authResults.length}
          <div>
            <dt>Checks</dt>
            <dd>{authResults.map(([name, value]) => `${name}: ${value}`).join(' · ')}</dd>
          </div>
        {/if}
      </dl>
    </div>
  {/if}

  {#if warning}
    <div class="sender-warning" role="note">{warning}</div>
  {/if}

  {#if invite}
    <InviteCard {msg} {invite} conversationId={conversation.id} />
  {/if}

  {#if bodyActive}
    <EmailBody {msg} html={view.html} plain={view.plain} />
  {:else}
    <div class="email-body-placeholder" aria-hidden="true">
      <span></span><span></span><span></span>
    </div>
  {/if}

  {#if attachmentItems.length}
    <div class="attachment-strip" aria-label="Attachments">
      {#each attachmentItems as item (item.key)}
        <div class="attachment-chip" class:failed={item.state === 'failed'}>
          <span class="attachment-icon" aria-hidden="true">
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
              <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
              <path d="M14 2v6h6" />
            </svg>
          </span>
          <span class="attachment-meta">
            <span class="attachment-name" title={item.filename}>{item.filename}</span>
            <span class="attachment-sub">
              {item.sizeLabel || (item.state === 'failed' ? 'Download failed' : item.state === 'downloading' ? 'Downloading…' : 'Attachment')}
              {#if item.sizeLabel && item.state === 'downloading'} · Downloading…{/if}
              {#if item.sizeLabel && item.state === 'failed'} · Retry
              {/if}
            </span>
          </span>
          {#if (item.row && item.state === 'ready' && onsave) || item.data}
            <button
              type="button"
              class="attachment-action"
              onclick={(e) => save(e, item)}
              aria-label={`Save ${item.filename}`}
              title="Save attachment"
            >
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M12 4v11m0 0-4-4m4 4 4-4M5 20h14" />
              </svg>
            </button>
          {:else if item.row && ondownload}
            <button
              type="button"
              class="attachment-action"
              disabled={item.state === 'downloading'}
              onclick={() => item.row && ondownload(item.row)}
              aria-label={item.state === 'failed' ? `Retry download ${item.filename}` : `Download ${item.filename}`}
              title={item.state === 'failed' ? 'Retry download' : 'Download attachment'}
            >
              {#if item.state === 'downloading'}
                <span class="attachment-spinner" aria-hidden="true"></span>
              {:else}
                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <path d="M12 4v11m0 0-4-4m4 4 4-4M5 20h14" />
                </svg>
              {/if}
            </button>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
  {#if attachmentError}
    <div class="sender-warning" role="alert">{attachmentError}</div>
  {/if}

  <div class="email-actions" role="group" aria-label="Reply and forward">
    <button type="button" class="email-action" onclick={() => onreply?.(msg)}>
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M9 17H5a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2h10"/><path d="m13 3-4 4 4 4"/>
      </svg>
      Reply
    </button>
    <button type="button" class="email-action" onclick={() => onreplyall?.(msg)}>
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="m7 17 5-5-5-5"/><path d="M12 17h5a4 4 0 0 0 4-4V7"/>
      </svg>
      Reply all
    </button>
    <button type="button" class="email-action" onclick={() => onforward?.(msg)}>
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="m15 17 5-5-5-5"/><path d="M4 18v-2a4 4 0 0 1 4-4h12"/>
      </svg>
      Forward
    </button>
    {#if unsubscribe}
      <button
        type="button"
        class="email-action unsubscribe"
        disabled={unsubscribing}
        onclick={(e) => (confirming = { kind: 'unsubscribe', anchor: e.currentTarget })}
      >{unsubscribing ? 'Unsubscribing…' : 'Unsubscribe'}</button>
    {/if}
    {#if unsubscribeNote}
      <span class="unsubscribe-note" role="status">{unsubscribeNote}</span>
    {/if}
  </div>
</article>

{#if confirming}
  {@const pending = confirming}
  <AnchoredPopover
    anchor={pending.anchor}
    title={pending.kind === 'save' ? 'Save this file?' : 'Unsubscribe?'}
    onclose={() => (confirming = null)}
  >
    <div class="pop-body">
      {#if pending.kind === 'save'}
        <p><strong>{pending.filename}</strong> can run code or hide what it is. Save it only if you trust the sender.</p>
      {:else}
        <p>Ask <strong>{senderAddress || senderName}</strong> to stop sending you this mailing list.</p>
        {@const target = unsubscribe && unsubscribeTarget(unsubscribe)}
        {#if target && 'address' in target}
          <p>This sends an email from your address to <strong class="target">{target.address}</strong>.</p>
        {:else if target}
          <p>This contacts <strong class="target">{target.host}</strong>.</p>
        {/if}
      {/if}
      <div class="pop-actions">
        <button type="button" onclick={() => (confirming = null)}>Cancel</button>
        <button
          type="button"
          onclick={() => {
            if (pending.kind === 'unsubscribe') void confirmUnsubscribe();
            else {
              confirming = null;
              pending.run();
            }
          }}>{pending.kind === 'save' ? 'Save anyway' : 'Unsubscribe'}</button>
      </div>
    </div>
  </AnchoredPopover>
{/if}

<style>
  .email-card {
    width: 100%;
    border-radius: 14px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-panel);
    color: var(--text);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.16), 0 6px 18px rgba(0, 0, 0, 0.1);
    overflow: hidden;
  }

  .email-body-placeholder {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-height: 132px;
    padding: 20px 18px;
    background: #ffffff;
    border-bottom-left-radius: 13px;
    border-bottom-right-radius: 13px;
  }

  .email-body-placeholder span {
    display: block;
    height: 12px;
    border-radius: 999px;
    background: linear-gradient(90deg, #eef1f5 0%, #f7f9fb 50%, #eef1f5 100%);
  }

  .email-body-placeholder span:first-child {
    width: 44%;
  }

  .email-body-placeholder span:nth-child(2) {
    width: 88%;
  }

  .email-body-placeholder span:nth-child(3) {
    width: 64%;
  }

  .email-actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    padding: 7px 10px;
    background: #ffffff;
    border-top: 1px solid #e8eaed;
  }

  .email-action {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    border: 1px solid transparent;
    border-radius: 7px;
    background: transparent;
    color: #3d4652;
    padding: 5px 9px;
    font: inherit;
    font-size: 11.5px;
    font-weight: 600;
    line-height: 1.25;
    cursor: pointer;
    transition: background 0.12s ease, color 0.12s ease;
  }

  .email-action:hover {
    background: #f1f3f5;
    color: #111418;
  }

  .email-action:active {
    background: #e6e9ed;
  }

  .email-action:focus-visible {
    outline: 2px solid #0b57d0;
    outline-offset: 1px;
  }

  .sender-warning {
    padding: 8px 14px;
    border-top: 1px solid var(--border-subtle);
    background: color-mix(in srgb, #f59e0b 16%, var(--bg-panel));
    color: var(--text);
    font-size: 12px;
    line-height: 1.45;
  }

  .unsubscribe {
    margin-left: auto;
  }

  .target {
    overflow-wrap: anywhere;
  }

  .unsubscribe-note {
    color: #52525b;
    font-size: 11.5px;
  }

  .email-card.outbound {
    border-color: color-mix(in srgb, var(--accent) 34%, var(--border-subtle));
  }

  .email-head {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 12px 14px 11px;
    background: var(--bg-panel);
    min-width: 0;
  }

  .sender-avatar {
    flex: none;
    width: 32px;
    height: 32px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    color: #fff;
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.02em;
    user-select: none;
  }

  .email-identity {
    flex: 1 1 auto;
    min-width: 0;
  }

  .sender-line {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 4px 6px;
    min-width: 0;
    line-height: 1.35;
  }

  .sender-name {
    font-size: 13.5px;
    font-weight: 650;
    color: var(--text);
    letter-spacing: -0.01em;
    overflow-wrap: anywhere;
  }

  .sender-address {
    font-size: 12px;
    color: var(--text-secondary);
    overflow-wrap: anywhere;
  }

  .sent-pill {
    flex: none;
    padding: 1px 6px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--accent) 22%, transparent);
    color: color-mix(in srgb, var(--accent) 70%, var(--text));
    font-size: 10px;
    font-weight: 650;
    letter-spacing: 0.02em;
    line-height: 1.5;
  }

  .details-btn {
    flex: none;
    display: inline-grid;
    place-items: center;
    width: 20px;
    height: 20px;
    padding: 0;
    border: 0;
    border-radius: 50%;
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    transition: background 0.15s ease, color 0.15s ease;
  }

  .details-btn:hover,
  .details-btn.open {
    background: var(--bg-hover);
    color: var(--text);
  }

  .details-btn:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .details-btn.open svg {
    transform: rotate(180deg);
  }

  .details-btn svg {
    transition: transform 0.16s ease;
  }

  .recipient-line {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 3px 5px;
    margin-top: 2px;
    font-size: 11.5px;
    color: var(--text-secondary);
    line-height: 1.4;
    min-width: 0;
  }

  .recipient-names {
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .to-label {
    color: var(--text-secondary);
    opacity: 0.85;
  }

  .more-count {
    flex: none;
    padding: 0 5px;
    border-radius: 999px;
    background: var(--bg-hover);
    color: var(--text-secondary);
    font-size: 10.5px;
    font-weight: 600;
    line-height: 1.5;
  }

  .recipient-sep {
    opacity: 0.55;
  }

  .email-time {
    flex: none;
    margin-left: 2px;
    padding-top: 2px;
    font-size: 11px;
    color: var(--text-secondary);
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }

  .email-details {
    padding: 2px 14px 12px;
    background: var(--bg-panel);
    border-top: 1px solid var(--border-subtle);
  }

  .email-details dl {
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .email-details dl > div {
    display: grid;
    grid-template-columns: 68px minmax(0, 1fr);
    gap: 8px;
    font-size: 11.5px;
    line-height: 1.45;
  }

  .email-details dt {
    color: var(--text-secondary);
    opacity: 0.85;
  }

  .email-details dd {
    margin: 0;
    color: var(--text-secondary);
    overflow-wrap: anywhere;
  }

  .attachment-strip {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(190px, 1fr));
    gap: 8px;
    padding: 10px 14px 12px;
    background: #ffffff;
    border-top: 1px solid #e8eaed;
  }

  .attachment-chip {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    padding: 7px 8px;
    border-radius: 9px;
    border: 1px solid #e3e6ea;
    background: #f7f8fa;
    color: #1f2328;
  }

  .attachment-chip.failed {
    border-color: #f2c6c2;
    background: #fff6f5;
  }

  .attachment-icon {
    flex: none;
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: 7px;
    background: #e9edf3;
    color: #475569;
  }

  .attachment-meta {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1 1 auto;
    line-height: 1.3;
  }

  .attachment-name {
    font-size: 12px;
    font-weight: 600;
    color: #1f2328;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .attachment-sub {
    font-size: 10.5px;
    color: #68707c;
  }

  .attachment-action {
    flex: none;
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    padding: 0;
    border: 0;
    border-radius: 7px;
    background: transparent;
    color: #3d4652;
    cursor: pointer;
    text-decoration: none;
  }

  .attachment-action:hover:not(:disabled) {
    background: #e6e9ee;
    color: #111418;
  }

  .attachment-action:disabled {
    cursor: progress;
  }

  .attachment-action:focus-visible {
    outline: 2px solid #0b57d0;
    outline-offset: 1px;
  }

  .attachment-spinner {
    width: 13px;
    height: 13px;
    border-radius: 50%;
    border: 2px solid #c2c9d2;
    border-top-color: #475569;
    animation: attachment-spin 0.7s linear infinite;
  }

  @keyframes attachment-spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .attachment-spinner {
      animation: none;
    }
  }

  @media (max-width: 540px) {
    .email-head {
      flex-wrap: wrap;
      padding: 10px 12px;
    }

    .email-time {
      order: 3;
      width: 100%;
      padding-left: 42px;
      margin-left: 0;
    }

    .attachment-strip {
      grid-template-columns: 1fr;
      padding: 9px 12px 11px;
    }
  }
</style>

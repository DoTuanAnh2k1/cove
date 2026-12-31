<script lang="ts">
  import AnchoredPopover from '$lib/components/AnchoredPopover.svelte';
  import EmailAccountForm from '$lib/components/EmailAccountForm.svelte';
  import NetworkTile from '$lib/components/NetworkTile.svelte';
  import UiIcon from '$lib/components/UiIcon.svelte';
  import { CONNECTOR_COLORS, type Account, type AccountPatch, type AppConfig, type ConnectorInfo, type Workspace } from '$lib/types';

  interface Props {
    accounts: Account[];
    connectors: ConnectorInfo[];
    workspaces: Workspace[];
    config: AppConfig;
    onadd: () => void;
    onaccount: (id: string, action: 'mute' | 'disable' | 'enable' | 'remove' | 'receipts' | 'workspace', extra?: string) => void;
    onaccountpatch?: (id: string, patch: AccountPatch) => void;
    onaccountmove?: (id: string, direction: -1 | 1) => void;
    onaccountmenu?: (account: Account, x: number, y: number) => void;
    onrelogin?: (account: Account) => void;
    /** Open "sign out everywhere" beside the button that asked for it. */
    onsignout?: (account: Account, anchor: HTMLElement) => void;
  }

  let { accounts, connectors, workspaces, config, onadd, onaccount, onaccountpatch, onaccountmove, onaccountmenu, onrelogin, onsignout }: Props = $props();

  let selectedId = $state<string | null>(null);
  const account = $derived(accounts.find((a) => a.id === selectedId) ?? accounts[0] ?? null);
  const index = $derived(account ? accounts.indexOf(account) : -1);
  /** The button the account's mail settings popover is open beside. */
  let mailAnchor = $state<HTMLElement | null>(null);

  type Tone = 'ok' | 'busy' | 'problem' | 'idle';
  const STATUS: Record<Account['status'], { label: string; tone: Tone }> = {
    connected: { label: 'Connected', tone: 'ok' },
    connecting: { label: 'Connecting', tone: 'busy' },
    sleeping: { label: 'Asleep', tone: 'idle' },
    disconnected: { label: 'Disconnected', tone: 'problem' },
    awaiting_auth: { label: 'Login needed', tone: 'problem' },
    error: { label: 'Not working', tone: 'problem' },
  };
  const statusOf = (a: Account) => (a.disabled ? { label: 'Turned off', tone: 'idle' as Tone } : STATUS[a.status]);

  const networkName = (a: Account) => connectors.find((c) => c.id === a.connector_id)?.name ?? a.connector_id;
  const accentOf = (a: Account) => (typeof a.metadata?.accent_color === 'string' ? a.metadata.accent_color : undefined);
  /** Only a colour the person changed; otherwise the tile shows the network's own brand colour. */
  function networkColor(a: Account): string | undefined {
    const tag = config.channel_styles[a.connector_id]?.tag;
    return tag && tag.toLowerCase() !== CONNECTOR_COLORS[a.connector_id]?.toLowerCase() ? tag : undefined;
  }

  const sleepMode = $derived(account?.sleep_enabled === false ? 'always' : account?.sleep_enabled === true ? 'custom' : 'default');

  function patch(change: AccountPatch) {
    if (account) onaccountpatch?.(account.id, change);
  }

  function rename(input: HTMLInputElement) {
    const name = input.value.trim();
    if (name && account && name !== account.name) patch({ name });
    else input.value = account?.name ?? '';
  }

  function setSleepMode(mode: string) {
    if (mode === 'default') patch({ clear_sleep_enabled: true, clear_sleep_after: true, clear_sleep_check: true });
    else if (mode === 'always') patch({ sleep_enabled: false });
    else {
      patch({
        sleep_enabled: true,
        sleep_after_minutes: account?.sleep_after_minutes ?? config.sleep?.after_minutes ?? 5,
        sleep_check_minutes: account?.sleep_check_minutes ?? config.sleep?.check_minutes ?? 15,
      });
    }
  }
</script>

{#if !account}
  <div class="empty">
    <p class="empty-title">No accounts yet</p>
    <p class="hint">Connect WhatsApp, Telegram, Signal, Messenger, WorkAI, Instagram or email to see your chats here.</p>
    <button type="button" class="add primary" onclick={onadd}><UiIcon name="plus" /> Add account</button>
  </div>
{:else}
  <div class="accounts">
    <div class="list">
      <ul>
        {#each accounts as a (a.id)}
          {@const status = statusOf(a)}
          <li>
            <button
              type="button"
              class="item"
              class:active={a.id === account.id}
              class:off={a.disabled}
              aria-pressed={a.id === account.id}
              onclick={() => { selectedId = a.id; mailAnchor = null; }}
              oncontextmenu={(e) => { e.preventDefault(); onaccountmenu?.(a, e.clientX, e.clientY); }}
            >
              <NetworkTile connectorId={a.connector_id} color={networkColor(a)} size={32} />
              <span class="item-text">
                <span class="item-name">{a.name}</span>
                <span class="item-status {status.tone}"><span class="dot"></span>{status.label}{a.muted ? ', muted' : ''}</span>
              </span>
            </button>
          </li>
        {/each}
      </ul>
      <button type="button" class="add" onclick={onadd}><UiIcon name="plus" /> Add account</button>
    </div>

    {#key account.id}
      {@const status = statusOf(account)}
      <div class="detail" role="group" aria-label="{account.name} settings">
        <div class="head">
          <NetworkTile connectorId={account.connector_id} color={networkColor(account)} size={44} />
          <div class="head-text">
            <p class="head-name">{account.name}</p>
            <p class="hint">{[networkName(account), account.identity].filter(Boolean).join(' · ')}</p>
          </div>
          {#if status.tone === 'problem'}
            <button type="button" class="primary" onclick={() => onrelogin?.(account)}>Log in again</button>
          {:else}
            <span class="item-status {status.tone}"><span class="dot"></span>{status.label}</span>
          {/if}
        </div>

        <div class="group">
          <div class="row">
            <label for="acct-name">Name</label>
            <input id="acct-name" value={account.name} maxlength="60" onchange={(e) => rename(e.currentTarget)} />
          </div>
          <div class="row">
            <label for="acct-colour">Colour</label>
            <input id="acct-colour" type="color" value={accentOf(account) ?? CONNECTOR_COLORS[account.connector_id] ?? '#888888'} onchange={(e) => patch({ accent_color: e.currentTarget.value })} />
          </div>
          <div class="row">
            <label for="acct-workspace">Workspace</label>
            <select id="acct-workspace" value={account.workspace_id ?? 'default'} onchange={(e) => onaccount(account.id, 'workspace', e.currentTarget.value)}>
              {#each workspaces as ws (ws.id)}<option value={ws.id}>{ws.name}</option>{/each}
            </select>
          </div>
          {#if accounts.length > 1}
            <div class="row">
              <span>Position in the sidebar</span>
              <span class="move">
                <button type="button" aria-label="Move {account.name} up" title="Move up" disabled={index === 0} onclick={() => { selectedId = account.id; onaccountmove?.(account.id, -1); }}><UiIcon name="up" /></button>
                <button type="button" aria-label="Move {account.name} down" title="Move down" disabled={index === accounts.length - 1} onclick={() => { selectedId = account.id; onaccountmove?.(account.id, 1); }}><UiIcon name="down" /></button>
              </span>
            </div>
          {/if}
        </div>

        <div class="group">
          <label class="row">
            <span>Account is on<small>Turn off to stop syncing without losing the login.</small></span>
            <input type="checkbox" role="switch" checked={!account.disabled} onchange={() => onaccount(account.id, account.disabled ? 'enable' : 'disable')} />
          </label>
          <label class="row">
            <span>Mute notifications</span>
            <input type="checkbox" role="switch" checked={!!account.muted} onchange={() => onaccount(account.id, 'mute')} />
          </label>
          <label class="row">
            <span>Send read receipts<small>Others see when you have read their messages.</small></span>
            <input type="checkbox" role="switch" checked={!!account.send_receipts} onchange={() => onaccount(account.id, 'receipts')} />
          </label>
        </div>

        <div class="group">
          {#if account.connector_id === 'email'}
            <div class="row">
              <label for="acct-sync">Months of mail to sync<small>Leave empty for all mail. Older local mail is kept.</small></label>
              <input
                id="acct-sync"
                class="number"
                type="number"
                min="1"
                max="1200"
                step="1"
                placeholder="All"
                value={account.metadata?.mail_sync_months || ''}
                onchange={(e) => {
                  if (e.currentTarget.reportValidity()) patch({ mail_sync_months: Number(e.currentTarget.value) });
                }}
              />
            </div>
            <div class="row">
              <span>Display name, signature and From addresses</span>
              <button type="button" aria-haspopup="dialog" onclick={(e) => (mailAnchor = mailAnchor ? null : e.currentTarget)}>Mail settings</button>
            </div>
          {/if}
          <div class="row">
            <label for="acct-sleep">Sleep when idle<small>A sleeping account frees memory and checks for messages now and then.</small></label>
            <select id="acct-sleep" value={sleepMode} onchange={(e) => setSleepMode(e.currentTarget.value)}>
              <option value="default">App default ({config.sleep?.enabled ? 'on' : 'off'})</option>
              <option value="always">Never sleep</option>
              <option value="custom">Custom</option>
            </select>
          </div>
          {#if sleepMode === 'custom'}
            <div class="row">
              <label for="acct-after">Minutes before it sleeps</label>
              <input id="acct-after" class="number" type="number" min="1" value={account.sleep_after_minutes ?? config.sleep?.after_minutes ?? 5} onchange={(e) => patch({ sleep_after_minutes: Math.max(1, Number(e.currentTarget.value) || 5) })} />
            </div>
            <div class="row">
              <label for="acct-check">Minutes between checks<small>0 means it never checks while asleep.</small></label>
              <input id="acct-check" class="number" type="number" min="0" value={account.sleep_check_minutes ?? config.sleep?.check_minutes ?? 15} onchange={(e) => patch({ sleep_check_minutes: Math.max(0, Number(e.currentTarget.value) || 0) })} />
            </div>
          {/if}
        </div>

        <div class="group">
          <div class="row">
            <span>Sign out everywhere<small>Ends this login on the network too, for example after a lost computer.</small></span>
            <button type="button" class="danger" onclick={(e) => onsignout?.(account, e.currentTarget)}>Sign out…</button>
          </div>
          <div class="row">
            <span>Remove account<small>Deletes its chats and login from this device.</small></span>
            <button type="button" class="danger" onclick={() => onaccount(account.id, 'remove')}>Remove…</button>
          </div>
        </div>
      </div>
    {/key}
  </div>

  {#if mailAnchor}
    <AnchoredPopover anchor={mailAnchor} title="Mail settings: {account.name}" width={460} onclose={() => (mailAnchor = null)}>
      {#key account.id}
        <EmailAccountForm {account} onclose={() => (mailAnchor = null)} />
      {/key}
    </AnchoredPopover>
  {/if}
{/if}

<style>
  .accounts {
    display: grid;
    grid-template-columns: 230px minmax(0, 620px);
    gap: 28px;
    align-items: start;
  }
  ul {
    display: flex;
    flex-direction: column;
    gap: 2px;
    margin-bottom: 8px;
    list-style: none;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 11px;
    width: 100%;
    padding: 8px 10px;
    border: none;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--text);
    text-align: left;
    cursor: pointer;
  }
  .item:hover {
    background: var(--bg-hover);
  }
  .item.active {
    background: color-mix(in srgb, var(--accent) 16%, transparent);
  }
  .item.off :global(.tile) {
    filter: grayscale(1);
    opacity: 0.6;
  }
  .item-text,
  .head-text {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .item-name,
  .head-name {
    overflow: hidden;
    font-size: 13.5px;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .head-name {
    font-size: 17px;
  }
  .item-status {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-secondary);
  }
  .dot {
    flex-shrink: 0;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--text-muted);
  }
  .ok .dot {
    background: var(--success);
  }
  .busy .dot {
    background: var(--warning);
  }
  .problem .dot {
    background: var(--destructive);
  }
  .detail {
    display: flex;
    flex-direction: column;
    gap: 14px;
    min-width: 0;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 14px;
    padding-bottom: 4px;
  }
  .hint,
  small {
    font-size: 12.5px;
    line-height: 1.45;
    color: var(--text-secondary);
    overflow-wrap: anywhere;
  }
  small {
    display: block;
    margin-top: 2px;
  }
  .group {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 20px;
    min-height: 50px;
    padding: 8px 14px;
    font-size: 13.5px;
  }
  .row + .row {
    border-top: 1px solid var(--border-subtle);
  }
  label.row {
    cursor: pointer;
  }
  .row > :first-child {
    min-width: 0;
  }
  .row > input:not([type='checkbox'], [type='color']),
  .row > select {
    flex-shrink: 0;
    width: 210px;
    max-width: 55%;
    padding-block: 7px;
    font-size: 13px;
  }
  .row > input:not([type='checkbox'], [type='color']) {
    padding-inline: 10px;
  }
  .row > input.number {
    width: 84px;
  }
  .row input[type='color'] {
    width: 44px;
    height: 32px;
    padding: 3px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    cursor: pointer;
  }
  .row button,
  .add,
  .primary {
    display: inline-flex;
    flex-shrink: 0;
    align-items: center;
    justify-content: center;
    gap: 7px;
    min-height: 34px;
    padding: 6px 13px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text);
    font-size: 13px;
    font-weight: 500;
    cursor: pointer;
  }
  .row button:hover:not(:disabled),
  .add:hover {
    background: var(--bg-hover);
  }
  .row button:disabled {
    opacity: 0.4;
    cursor: default;
  }
  .row .danger {
    color: color-mix(in srgb, var(--destructive) 72%, var(--text));
  }
  .move {
    display: flex;
    gap: 6px;
  }
  .move button {
    padding: 6px 9px;
  }
  .add {
    width: 100%;
  }
  .primary,
  .add.primary {
    width: auto;
    border-color: transparent;
    background: var(--accent);
    color: var(--text-on-accent);
  }
  .primary:hover,
  .add.primary:hover {
    background: var(--accent-hover);
  }
  button:focus-visible,
  input:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .empty {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 10px;
    max-width: 420px;
  }
  .empty-title {
    font-size: 15px;
    font-weight: 600;
  }

  /* The settings body is the container: too narrow for two columns, the list sits on top. */
  @container settings-body (max-width: 700px) {
    .accounts {
      grid-template-columns: minmax(0, 1fr);
      gap: 20px;
    }
    ul {
      display: grid;
      grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
    }
  }
  .group { border: 0; background: #ffffff0a; box-shadow: inset 0 0 0 1px #ffffff0f; border-radius: 18px; }
  .item { border-radius: 16px; background: #ffffff0a; box-shadow: inset 0 0 0 1px #ffffff0f; }
  .item:hover { background: #ffffff14; }
  .item.active { background: #ffffff1a; box-shadow: inset 0 0 0 1.5px var(--accent); }
  @media (max-width: 639px) { ul { gap: 8px; } }
</style>

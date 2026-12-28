<script lang="ts">
  import { getEmailAccountSettings, setEmailAccountSettings } from '$lib/api';
  import EmailComposer from '$lib/components/EmailComposer.svelte';
  import type { Account, Conversation } from '$lib/types';

  interface Props {
    account: Account;
    onclose: () => void;
  }

  let { account, onclose }: Props = $props();

  let loaded = $state(false);
  let displayName = $state('');
  let signature = $state('');
  let onReply = $state(true);
  let aliasText = $state('');
  let saving = $state(false);
  let error = $state<string | null>(null);
  let editor = $state<ReturnType<typeof EmailComposer> | null>(null);

  /** The signature editor is the composer without a mail around it. */
  const holder = $derived({ id: `signature:${account.id}`, remote_id: '', title: '' } as Conversation);

  const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

  $effect(() => {
    void getEmailAccountSettings(account.id)
      .then((settings) => {
        displayName = settings.display_name;
        signature = settings.signature_html;
        onReply = settings.signature_on_reply;
        aliasText = settings.aliases.join('\n');
        loaded = true;
      })
      .catch((e) => (error = message(e)));
  });

  async function save() {
    editor?.flush();
    saving = true;
    error = null;
    try {
      await setEmailAccountSettings(account.id, {
        display_name: displayName.trim(),
        signature_html: signature,
        signature_on_reply: onReply,
        aliases: aliasText.split(/[\s,;]+/).filter(Boolean),
      });
      onclose();
    } catch (e) {
      error = message(e);
    } finally {
      saving = false;
    }
  }
</script>

<div class="mail-form">
  {#if loaded}
    <label>
      Display name
      <input type="text" maxlength="200" bind:value={displayName} placeholder={account.name} />
    </label>
    <div class="field">
      <span>Signature</span>
      <div class="signature-box">
        <EmailComposer
          bind:this={editor}
          variant="signature"
          conversation={holder}
          {account}
          draft={signature}
          ondraft={(html) => (signature = html)}
        />
      </div>
    </div>
    <label class="check">
      <input type="checkbox" bind:checked={onReply} />
      Use the signature on replies and forwards
    </label>
    <label>
      Other addresses you send from (one per line)
      <textarea rows="3" bind:value={aliasText} placeholder="you@example.org"></textarea>
    </label>
  {:else if !error}
    <p>Loading…</p>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <div class="actions">
    <button type="button" onclick={onclose}>Cancel</button>
    <button type="button" class="save" disabled={!loaded || saving} onclick={() => void save()}>
      {saving ? 'Saving…' : 'Save'}
    </button>
  </div>
</div>

<style>
  .mail-form {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-height: 0;
    overflow-y: auto;
    padding: 10px 12px;
  }

  label,
  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-weight: 500;
  }

  .check {
    flex-direction: row;
    align-items: center;
    gap: 8px;
  }

  input[type='text'],
  textarea {
    padding: 6px 8px;
    font: inherit;
  }

  .signature-box {
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    overflow: hidden;
    font-weight: 400;
  }

  p {
    margin: 0;
  }

  .error {
    color: #dc2626;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
  }

  button {
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text);
    padding: 4px 12px;
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }

  .save {
    border-color: var(--accent);
    background: var(--accent);
    color: #fff;
  }

  button:disabled {
    cursor: default;
    opacity: 0.6;
  }
</style>

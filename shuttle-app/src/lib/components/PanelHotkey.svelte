<script lang="ts">
  import { onMount } from 'svelte';
  import { getAutostart, getPanelHotkey, setAutostart, setPanelHotkey } from '$lib/api';
  import { hotkeyFromEvent, hotkeyLabel } from '$lib/panelHotkey';

  let current = $state('');
  let autostart = $state(false);
  let listening = $state(false);
  let busy = $state(false);
  let problem = $state<string | null>(null);

  const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

  onMount(async () => {
    try {
      autostart = await getAutostart();
      current = await getPanelHotkey();
    } catch (e) {
      problem = message(e);
    }
  });

  async function apply(binding: string) {
    listening = false;
    busy = true;
    problem = null;
    try {
      await setPanelHotkey(binding);
      current = binding;
    } catch (e) {
      problem = message(e);
    } finally {
      busy = false;
    }
  }

  async function toggleAutostart() {
    problem = null;
    try {
      await setAutostart(!autostart);
    } catch (e) {
      problem = message(e);
    }
    autostart = await getAutostart();
  }

  function record(e: KeyboardEvent) {
    if (!listening) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'Escape') {
      listening = false;
      return;
    }
    const binding = hotkeyFromEvent(e);
    if (binding) void apply(binding);
  }
</script>

<div class="hotkey">
  <div class="row">
    <span class="what">Show or hide the inbox</span>
    <button type="button" class="record" class:listening disabled={busy} onclick={() => (listening = !listening)} onkeydown={record} onblur={() => (listening = false)}>
      {listening ? 'Press a shortcut…' : current ? hotkeyLabel(current) : 'Set a shortcut'}
    </button>
    {#if current && !listening}
      <button type="button" class="clear" disabled={busy} onclick={() => void apply('')}>Remove shortcut</button>
    {/if}
  </div>
  <label class="row auto">
    <span class="what">Start in the background when I log in</span>
    <input type="checkbox" checked={autostart} onchange={() => void toggleAutostart()} />
  </label>
  {#if problem}
    <p class="problem" role="alert">{problem}</p>
  {:else}
    <p class="hint">Works from any app. Press it again to hide.</p>
  {/if}
</div>

<style>
  .hotkey { margin-bottom: 20px; }
  .row { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; }
  .what { flex: 1; min-width: 130px; font-size: 14px; }
  button { padding: 8px 14px; border: 1px solid var(--border); border-radius: 10px; background: var(--bg-input); color: var(--text); font: inherit; font-size: 13px; cursor: pointer; }
  button:hover:not(:disabled) { background: var(--bg-hover); }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 1px; }
  .record.listening { border-color: var(--accent); }
  .clear { border-color: transparent; background: transparent; color: var(--text-secondary); }
  .auto { margin-top: 14px; cursor: pointer; }
  .auto input { width: 18px; height: 18px; accent-color: var(--accent); }
  p { margin-top: 8px; font-size: 12.5px; line-height: 1.5; color: var(--text-secondary); }
  .problem { color: var(--destructive, #ef4444); }
</style>

<script lang="ts">
  import { PRESETS, preparePicture, textOn, type ChatBackgroundChoice, type ChatLook } from '$lib/chatBackground';

  interface Props {
    /** The background chosen here before, if any. */
    current: ChatLook | null;
    /** What the chat shows without one. */
    fallback: ChatLook | null;
    /** The network's own colour. */
    netColor: string;
    app: string;
    /** Turns a stored picture into something an image can show. */
    resolve: (path: string) => Promise<string | null>;
    onsave: (choice: ChatBackgroundChoice) => Promise<void>;
    oncancel: () => void;
  }

  let { current, fallback, netColor, app, resolve, onsave, oncancel }: Props = $props();
  // svelte-ignore state_referenced_locally
  let color = $state(current?.color ?? '');
  // svelte-ignore state_referenced_locally
  let end = $state(current?.end ?? '');
  /** A picture chosen just now, as a data URL. */
  let fresh = $state<string | null>(null);
  // svelte-ignore state_referenced_locally
  let keeps = $state(!!current?.picture);
  let stored = $state<string | null>(null);
  let fallbackPicture = $state<string | null>(null);
  let busy = $state(false);
  let error = $state('');
  let dialog = $state<HTMLElement | null>(null);
  let picker = $state<HTMLInputElement | null>(null);

  $effect(() => {
    dialog?.focus();
    if (current?.picture) void resolve(current.picture).then((url) => (stored = url));
    if (fallback?.picture) void resolve(fallback.picture).then((url) => (fallbackPicture = url));
  });

  const hasPicture = $derived(!!fresh || keeps);
  const isOwn = $derived(!!color || hasPicture);
  const picture = $derived(fresh ?? (keeps ? stored : isOwn ? null : fallbackPicture));
  const first = $derived(color || (isOwn ? '' : fallback?.color) || netColor);
  const last = $derived(end || (isOwn ? '' : fallback?.end) || first);

  async function choose(file: File | undefined) {
    if (!file) return;
    error = '';
    busy = true;
    try {
      fresh = await preparePicture(file);
      keeps = false;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  async function save() {
    busy = true;
    error = '';
    try {
      await onsave({ color, end: end || color, picture: fresh ? fresh.slice(fresh.indexOf(',') + 1) : null, keep_picture: keeps });
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
      busy = false;
    }
  }

  function reset() {
    color = end = '';
    fresh = null;
    keeps = false;
  }
</script>

<div class="backdrop" onclick={oncancel} role="presentation">
  <div
    class="dialog"
    role="dialog"
    tabindex="-1"
    aria-modal="true"
    aria-labelledby="background-title"
    bind:this={dialog}
    onclick={(e) => e.stopPropagation()}
    onkeydown={(e) => {
      e.stopPropagation();
      if (e.key === 'Escape') oncancel();
    }}
  >
    <h2 id="background-title">Chat background</h2>
    <div class="preview" class:pictured={!!picture} style="--one: {first}; --two: {last}; --on: {textOn(first, last)};{picture ? ` --picture: url('${picture}');` : ''}" aria-hidden="true">
      <span class="in">Are we still on for tonight?</span>
      <span class="out">Yes, see you at seven</span>
    </div>
    <div class="swatches" role="group" aria-label="Colour">
      {#each PRESETS as p (p.name)}
        <button type="button" class="swatch" class:on={color === p.color && end === p.end} style="--one: {p.color}; --two: {p.end}" aria-label={p.name} title={p.name} aria-pressed={color === p.color && end === p.end} onclick={() => ((color = p.color), (end = p.end))}></button>
      {/each}
      <label class="swatch any" title="Any colour" style={color ? `--one: ${color}; --two: ${end}` : ''}>
        <input type="color" aria-label="Any colour" value={color || netColor} oninput={(e) => (color = end = e.currentTarget.value)} />
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" aria-hidden="true"><path d="M12 5v14M5 12h14" /></svg>
      </label>
    </div>
    <div class="pictures">
      <button type="button" onclick={() => picker?.click()} disabled={busy}>{hasPicture ? 'Change picture' : 'Choose a picture'}</button>
      {#if hasPicture}<button type="button" onclick={() => ((fresh = null), (keeps = false))}>Remove picture</button>{/if}
      <input bind:this={picker} type="file" accept="image/*" aria-label="Background picture" hidden onchange={(e) => { void choose(e.currentTarget.files?.[0]); e.currentTarget.value = ''; }} />
    </div>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <p>Only you see this. It does not change the chat on {app}.</p>
    <div class="actions">
      {#if isOwn}<button type="button" class="reset" onclick={reset}>Use default</button>{/if}
      <button type="button" onclick={oncancel}>Cancel</button>
      <button type="button" class="primary" onclick={() => void save()} disabled={busy}>Save</button>
    </div>
  </div>
</div>

<style>
  .backdrop { position: fixed; inset: 0; z-index: 85; display: flex; align-items: center; justify-content: center; background: rgba(0, 0, 0, 0.45); }
  .dialog { width: min(360px, 92vw); padding: 16px; border-radius: 20px; background: var(--bg-panel); box-shadow: inset 0 0 0 1px #ffffff14, var(--shadow-md); outline: none; }
  h2 { margin: 0 0 12px; font-size: 15px; color: var(--text); }
  .preview { --a: oklch(from var(--one) min(l, .61) c h); --b: oklch(from var(--two) min(l, .61) c h); display: flex; flex-direction: column; gap: 8px; height: 150px; padding: 14px; box-sizing: border-box; justify-content: flex-end; border-radius: 14px; background: radial-gradient(120% 130px at 30% -20px, color-mix(in oklab, var(--a) 58%, #181e38), transparent), linear-gradient(color-mix(in oklab, var(--a) 24%, #151b30), color-mix(in oklab, var(--b) 30%, #10152a)); }
  .preview.pictured { background: var(--picture) center / cover; }
  .preview span { max-width: 80%; padding: 8px 12px; border-radius: 14px; font-size: 13px; color: #fff; }
  .in { align-self: flex-start; background: #2b3550; }
  .preview .out { color: var(--on); }
  .out { align-self: flex-end; background: linear-gradient(var(--one), var(--two)); }
  .swatches { display: grid; grid-template-columns: repeat(9, 1fr); gap: 7px; margin-top: 14px; }
  .swatch { aspect-ratio: 1; min-width: 0; padding: 0; border: 0; border-radius: 50%; background: linear-gradient(var(--one, #46506e), var(--two, #343d59)); cursor: pointer; box-shadow: inset 0 0 0 1px #ffffff24; }
  .swatch.on { box-shadow: 0 0 0 2px var(--bg-panel), 0 0 0 4px var(--text); }
  .swatch:focus-visible, .any:focus-within { outline: 2px solid var(--accent); outline-offset: 3px; }
  .any { position: relative; display: grid; place-items: center; color: #fff; }
  .any input { position: absolute; inset: 0; width: 100%; height: 100%; opacity: 0; cursor: pointer; }
  .pictures, .actions { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 14px; }
  .actions { justify-content: flex-end; }
  p { margin: 12px 0 0; font-size: 13px; line-height: 1.45; color: var(--text-secondary); }
  .error { color: var(--danger, #ff8a8a); }
  .pictures button, .actions button { padding: 9px 14px; border: 0; border-radius: 11px; background: #ffffff12; color: var(--text); font: inherit; font-size: 13px; cursor: pointer; }
  .pictures button:hover, .actions button:hover { background: #ffffff1f; }
  .actions .reset { margin-right: auto; }
  .actions .primary { background: var(--accent); color: var(--text-on-accent, #fff); }
  button:disabled { opacity: .5; cursor: default; }
</style>

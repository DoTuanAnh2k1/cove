<script lang="ts">
  import { avatarColor, getInitials } from '$lib/api';
  import type { ContactProfile } from '$lib/types';

  interface Props {
    anchor: HTMLElement | null;
    rect: { left: number; top: number; bottom: number };
    name: string;
    avatar: string | null;
    phone: string;
    profile: ContactProfile;
    busy: boolean;
    error: string;
    onmessage: () => void;
    onclose: (restoreFocus?: boolean) => void;
  }

  let { anchor, rect, name, avatar, phone, profile, busy, error, onmessage, onclose }: Props = $props();

  let panel = $state<HTMLElement>();
  let height = $state(0);
  let left = $state(8);
  let top = $state(8);

  $effect(() => {
    const width = Math.min(280, window.innerWidth - 16);
    left = Math.max(8, Math.min(rect.left, window.innerWidth - width - 8));
    const below = rect.bottom + 6;
    const above = rect.top - height - 6;
    const preferred = below + height <= window.innerHeight - 8 ? below : above;
    top = Math.max(8, Math.min(preferred, window.innerHeight - height - 8));
  });

  $effect(() => {
    panel?.focus({ preventScroll: true });
  });

  function dismissOnOutside(event: PointerEvent) {
    if (!(event.target instanceof Node)) return;
    if (panel?.contains(event.target) || anchor?.contains(event.target)) return;
    onclose();
  }

  function dismissOnScroll(event: Event) {
    if (!(event.target instanceof Node) || !panel?.contains(event.target)) onclose();
  }
</script>

<svelte:window onpointerdown={dismissOnOutside} onscrollcapture={dismissOnScroll} onresize={() => onclose()} />

<div
  bind:this={panel}
  bind:offsetHeight={height}
  class="sender-profile"
  role="dialog"
  aria-label={`Profile of ${name}`}
  tabindex="-1"
  style:left={`${left}px`}
  style:top={`${top}px`}
>
  <div class="profile-heading">
    <span class="avatar" style:background={avatarColor(name)}>
      {#if avatar}<img src={avatar} alt="" />{:else}{getInitials(name)}{/if}
    </span>
    <div>
      <strong>{name}</strong>
      {#if profile.business_name && profile.business_name !== name}
        <div>{profile.business_name}</div>
      {/if}
      {#if profile.username && profile.username !== name}
        <div>{profile.username}</div>
      {/if}
    </div>
    <button type="button" class="close" aria-label="Close profile" onclick={() => onclose(true)}>×</button>
  </div>
  {#if phone}<div class="phone">{phone}</div>{:else if !busy}<div class="phone">Phone number unavailable</div>{/if}
  {#if profile.about}<p>{profile.about}</p>{/if}
  {#if error}<p role="status">{error}</p>{/if}
  <button type="button" class="message" disabled={busy} onclick={onmessage}>Message</button>
</div>

<style>
  .sender-profile {
    position: fixed;
    z-index: 100;
    box-sizing: border-box;
    width: min(280px, calc(100vw - 16px));
    max-height: min(360px, calc(100vh - 16px));
    overflow: auto;
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: 12px;
    background: var(--bg-panel);
    color: var(--text);
    box-shadow: var(--shadow-lg);
    font-size: 13px;
    overflow-wrap: anywhere;
  }

  .profile-heading {
    display: flex;
    align-items: center;
    gap: 10px;
  }

  .avatar {
    display: grid;
    place-items: center;
    flex: 0 0 38px;
    height: 38px;
    border-radius: 50%;
    overflow: hidden;
    color: #fff;
  }

  .avatar img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .phone, p {
    margin: 8px 0 0;
    color: var(--text-muted);
  }

  .close {
    align-self: start;
    margin-inline-start: auto;
    padding: 0 4px;
    border: 0;
    background: transparent;
    color: var(--text-muted);
    font-size: 18px;
    cursor: pointer;
  }

  .message {
    margin-top: 10px;
    padding: 5px 10px;
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    color: var(--text);
    cursor: pointer;
  }

  .message:hover:not(:disabled) {
    background: var(--bg-hover);
  }
</style>

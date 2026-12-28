<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import { formatClock } from '$lib/recorder';
  import { playableUrl } from '$lib/playableMedia';

  interface Props {
    load: () => Promise<string | null>;
    poster?: string;
    autoplay?: boolean;
    onstarted?: () => void;
    onfail?: () => void;
  }

  let { load, poster, autoplay = false, onstarted, onfail }: Props = $props();

  /** Only one video plays at a time. */
  let current: HTMLVideoElement | null = null;

  let box = $state<HTMLDivElement | null>(null);
  let video = $state<HTMLVideoElement | null>(null);
  let playUrl = $state<string | null>(null);
  let loading = $state(false);
  let destroyed = false;
  let playing = $state(false);
  let muted = $state(false);
  let full = $state(false);
  let nowS = $state(0);
  let totalS = $state(0);

  $effect(() => {
    if (autoplay) untrack(() => void play());
  });

  onDestroy(() => { destroyed = true; });

  // Leaving the page or the chat while full screen must not strand the overlay.
  $effect(() => () => {
    if (current === video) current = null;
    if (document.fullscreenElement === box) void document.exitFullscreen().catch(() => {});
  });

  async function play() {
    if (loading) return;
    if (!playUrl) {
      loading = true;
      try {
        const url = await load();
        if (!url) throw new Error('Video is unavailable');
        if (destroyed) return;
        const resolved = await playableUrl(url);
        if (destroyed) return;
        playUrl = resolved;
        await tick();
      } catch {
        if (!destroyed) onfail?.();
      } finally {
        if (!destroyed) loading = false;
      }
    }
    if (destroyed) return;
    onstarted?.();
    const el = video;
    if (!el) return;
    if (current && current !== el) current.pause();
    current = el;
    try {
      await el.play();
    } catch {
      onfail?.();
    }
  }

  function toggle() {
    if (!video || video.paused) void play();
    else video.pause();
  }

  function seekAt(event: MouseEvent) {
    const bar = (event.currentTarget as HTMLElement).getBoundingClientRect();
    if (!video || !bar.width || !totalS) return;
    video.currentTime = totalS * Math.min(1, Math.max(0, (event.clientX - bar.left) / bar.width));
  }

  function seekKey(event: KeyboardEvent) {
    if (!video || !totalS) return;
    if (event.key === 'ArrowRight') video.currentTime = Math.min(totalS, video.currentTime + 5);
    else if (event.key === 'ArrowLeft') video.currentTime = Math.max(0, video.currentTime - 5);
    else return;
    event.preventDefault();
  }

  /**
   * Real full screen where the webview grants it, otherwise a window-sized overlay on the same
   * element, so the video keeps playing either way (no remount, no lost position).
   */
  async function toggleFull() {
    if (full) {
      full = false;
      if (document.fullscreenElement) await document.exitFullscreen().catch(() => {});
      return;
    }
    full = true;
    try {
      await box?.requestFullscreen?.();
    } catch {
      // The overlay is already showing.
    }
  }

  function onFullChange() {
    if (!document.fullscreenElement) full = false;
  }

  function onKey(event: KeyboardEvent) {
    if (full && event.key === 'Escape') void toggleFull();
  }

  function onMeta() {
    if (video && Number.isFinite(video.duration)) totalS = video.duration;
  }
</script>

<svelte:document onfullscreenchange={onFullChange} onkeydown={onKey} />

<div class="vid" class:full bind:this={box}>
  {#if playUrl}
    <!-- svelte-ignore a11y_media_has_caption -->
    <video
      bind:this={video}
      src={playUrl}
      {poster}
      playsinline
      preload="none"
      bind:muted
      onclick={toggle}
      ondblclick={toggleFull}
      onloadedmetadata={onMeta}
      ondurationchange={onMeta}
      ontimeupdate={() => (nowS = video?.currentTime ?? 0)}
      onplay={() => (playing = true)}
      onpause={() => (playing = false)}
      onended={() => (playing = false)}
      onerror={() => onfail?.()}
    ></video>
  {:else if poster}
    <img class="poster" src={poster} alt="" decoding="async" />
  {/if}

  {#if !playing}
    <button type="button" class="big" onclick={toggle} aria-label={loading ? 'Loading video' : 'Play video'} disabled={loading}>
      <svg width="22" height="22" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M8 5v14l11-7z" /></svg>
    </button>
  {/if}

  {#if playUrl}
  <div class="bar" class:show={!playing || full}>
    <button type="button" class="ctl" onclick={toggle} aria-label={playing ? 'Pause' : 'Play'}>
      {#if playing}
        <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M7 4h4v16H7zM13 4h4v16h-4z" /></svg>
      {:else}
        <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M8 5v14l11-7z" /></svg>
      {/if}
    </button>
    <div
      class="seek"
      role="slider"
      tabindex="0"
      aria-label="Seek"
      aria-valuemin="0"
      aria-valuemax={Math.round(totalS)}
      aria-valuenow={Math.round(nowS)}
      onclick={seekAt}
      onkeydown={seekKey}
    >
      <span class="fill" style="width: {totalS ? (nowS / totalS) * 100 : 0}%"></span>
    </div>
    <span class="time">{formatClock(nowS * 1000)}{totalS ? ` / ${formatClock(totalS * 1000)}` : ''}</span>
    <button type="button" class="ctl" onclick={() => (muted = !muted)} aria-label={muted ? 'Unmute' : 'Mute'}>
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
        <path d="M4 9v6h4l5 4V5L8 9z" fill="currentColor" />
        {#if muted}<path d="M17 9l5 6M22 9l-5 6" />{:else}<path d="M16.5 8.5a5 5 0 0 1 0 7" />{/if}
      </svg>
    </button>
    <button type="button" class="ctl" onclick={toggleFull} aria-label={full ? 'Exit full screen' : 'Full screen'}>
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
        {#if full}<path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" />{:else}<path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />{/if}
      </svg>
    </button>
  </div>
  {/if}
</div>

<style>
  .vid {
    position: relative;
    display: inline-block;
    width: 220px;
    max-width: 100%;
    height: 160px;
    border-radius: 10px;
    overflow: hidden;
    background: #000;
    line-height: 0;
  }

  .vid.full {
    position: fixed;
    inset: 0;
    z-index: 1000;
    max-width: none;
    width: 100vw;
    height: 100vh;
    border-radius: 0;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  video,
  .poster {
    display: block;
    max-width: 100%;
    height: 100%;
    width: 100%;
    object-fit: contain;
    cursor: pointer;
  }

  .vid.full video {
    max-height: 100%;
    height: 100%;
  }

  .big {
    position: absolute;
    top: 50%;
    left: 50%;
    transform: translate(-50%, -50%);
    width: 48px;
    height: 48px;
    border: none;
    border-radius: 50%;
    background: rgba(0, 0, 0, 0.6);
    color: #fff;
    display: grid;
    place-items: center;
    cursor: pointer;
  }

  .bar {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 14px 6px 5px;
    background: linear-gradient(transparent, rgba(0, 0, 0, 0.7));
    color: #fff;
    opacity: 0;
    transition: opacity 0.12s ease;
  }

  .vid:hover .bar,
  .vid:focus-within .bar,
  .bar.show {
    opacity: 1;
  }

  .ctl {
    flex: none;
    width: 24px;
    height: 24px;
    border: none;
    background: transparent;
    color: inherit;
    display: grid;
    place-items: center;
    cursor: pointer;
    border-radius: 4px;
  }

  .ctl:hover {
    background: rgba(255, 255, 255, 0.18);
  }

  .seek {
    flex: 1;
    min-width: 0;
    height: 14px;
    display: flex;
    align-items: center;
    cursor: pointer;
    position: relative;
  }

  .seek::before {
    content: '';
    position: absolute;
    left: 0;
    right: 0;
    height: 3px;
    border-radius: 2px;
    background: rgba(255, 255, 255, 0.35);
  }

  .fill {
    position: relative;
    height: 3px;
    border-radius: 2px;
    background: var(--accent, #fff);
  }

  .time {
    flex: none;
    font-size: 10px;
    line-height: 1;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }

  .seek:focus-visible,
  .ctl:focus-visible,
  .big:focus-visible {
    outline: 2px solid var(--accent, #fff);
    outline-offset: 1px;
  }
</style>

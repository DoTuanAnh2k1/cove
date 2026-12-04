<script lang="ts">
  import { untrack } from 'svelte';
  import { formatClock } from '$lib/recorder';
  import { audioShape, playableUrl } from '$lib/playableMedia';
  import { playback, nextSpeed, setSpeed, speedLabel } from '$lib/playbackSpeed.svelte';

  interface Props {
    src: string;
    autoplay?: boolean;
    /** Called once an autoplay request has been honoured. */
    onstarted?: () => void;
  }

  let { src, autoplay = false, onstarted }: Props = $props();

  const BARS = 44;
  /** Only one clip talks at a time. */
  let current: HTMLAudioElement | null = null;

  let audioEl = $state<HTMLAudioElement | null>(null);
  let playUrl = $state<string | null>(null);
  let peaks = $state<number[]>([]);
  let playing = $state(false);
  let failed = $state(false);
  let progress = $state(0);
  let nowMs = $state(0);
  let totalMs = $state(0);
  /** The length from the decoded samples; the element's own can be missing or absurd. */
  let decodedMs = $state(0);

  const bars = $derived(peaks.length ? peaks : Array.from({ length: BARS }, (_, i) => 0.25 + 0.2 * Math.abs(Math.sin(i * 1.3))));

  $effect(() => {
    const url = src;
    let live = true;
    playUrl = null;
    failed = false;
    peaks = [];
    progress = 0;
    nowMs = 0;
    totalMs = 0;
    decodedMs = 0;
    void playableUrl(url).then((resolved) => {
      if (live) playUrl = resolved;
    });
    void audioShape(url, BARS).then((found) => {
      if (!live) return;
      peaks = found.peaks;
      decodedMs = found.duration * 1000;
      if (!totalMs) totalMs = decodedMs;
    });
    return () => {
      live = false;
    };
  });

  $effect(() => {
    if (audioEl) audioEl.playbackRate = playback.speed;
  });

  $effect(() => {
    if (autoplay && audioEl && playUrl) {
      untrack(() => {
        void start();
        onstarted?.();
      });
    }
  });

  async function start() {
    const audio = audioEl;
    if (!audio) return;
    if (current && current !== audio) current.pause();
    current = audio;
    audio.playbackRate = playback.speed;
    try {
      await audio.play();
    } catch {
      failed = true;
    }
  }

  function toggle() {
    const audio = audioEl;
    if (!audio) return;
    if (audio.paused) void start();
    else audio.pause();
  }

  /** Seconds. The element reports Infinity or a huge number for a WebM with no length header. */
  function clipSeconds(): number {
    const d = audioEl?.duration;
    if (decodedMs) return decodedMs / 1000;
    return d && Number.isFinite(d) && d > 0 && d < 36000 ? d : 0;
  }

  function onMeta() {
    totalMs = clipSeconds() * 1000;
  }

  function onTime() {
    const audio = audioEl;
    if (!audio) return;
    const total = clipSeconds() * 1000;
    if (total) totalMs = total;
    nowMs = Math.min(audio.currentTime * 1000, totalMs || Infinity);
    progress = totalMs ? Math.min(1, nowMs / totalMs) : 0;
  }

  function seekTo(ratio: number) {
    const audio = audioEl;
    if (!audio) return;
    const clamped = Math.min(1, Math.max(0, ratio));
    audio.currentTime = clipSeconds() * clamped;
    progress = clamped;
    nowMs = clamped * totalMs;
  }

  function seekAt(event: MouseEvent) {
    const box = (event.currentTarget as HTMLElement).getBoundingClientRect();
    if (box.width) seekTo((event.clientX - box.left) / box.width);
  }

  function seekKey(event: KeyboardEvent) {
    if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') {
      event.preventDefault();
      seekTo(progress + (event.key === 'ArrowRight' ? 0.05 : -0.05));
    } else if (event.key === ' ') {
      event.preventDefault();
      toggle();
    }
  }
</script>

<div class="voice">
  <button
    type="button"
    class="play"
    onclick={toggle}
    disabled={!playUrl}
    aria-label={playing ? 'Pause' : 'Play'}
  >
    {#if playing}
      <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M7 4h4v16H7zM13 4h4v16h-4z" /></svg>
    {:else}
      <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M8 5v14l11-7z" /></svg>
    {/if}
  </button>

  <div class="mid">
    <div
      class="track"
      role="slider"
      tabindex="0"
      aria-label="Seek"
      aria-valuemin="0"
      aria-valuemax={Math.round(totalMs / 1000)}
      aria-valuenow={Math.round(nowMs / 1000)}
      aria-valuetext={formatClock(nowMs)}
      onclick={seekAt}
      onkeydown={seekKey}
    >
      <span class="bars">
        {#each bars as peak, at (at)}
          <span class="bar" class:played={at / bars.length < progress} style="height: {Math.round(4 + peak * 20)}px"></span>
        {/each}
      </span>
      <span class="head" style="left: {progress * 100}%"></span>
    </div>
    <span class="clock">{failed ? "Can't play this clip" : playing || nowMs > 0 ? formatClock(nowMs) : formatClock(totalMs)}</span>
  </div>

  <button
    type="button"
    class="speed"
    class:fast={playback.speed !== 1}
    onclick={() => setSpeed(nextSpeed(playback.speed))}
    aria-label="Playback speed {speedLabel(playback.speed)}. Click to change"
    title="Playback speed"
  >{speedLabel(playback.speed)}</button>

  {#if playUrl}
    <audio
      bind:this={audioEl}
      src={playUrl}
      preload="auto"
      onloadedmetadata={onMeta}
      ondurationchange={onTime}
      ontimeupdate={onTime}
      onplay={() => (playing = true)}
      onpause={() => (playing = false)}
      onerror={() => (failed = true)}
      onended={() => {
        playing = false;
        progress = 0;
        nowMs = 0;
      }}
    ></audio>
  {/if}
</div>

<style>
  .voice {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 260px;
    max-width: 100%;
    padding: 4px 0;
    margin-bottom: 4px;
  }

  .play {
    flex: none;
    width: 32px;
    height: 32px;
    border: none;
    border-radius: 50%;
    background: var(--accent);
    color: var(--text-on-accent, var(--primary-foreground, #fff));
    display: grid;
    place-items: center;
    cursor: pointer;
  }

  .play:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .mid {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }

  .track {
    position: relative;
    height: 26px;
    display: flex;
    align-items: center;
    cursor: pointer;
    border-radius: var(--radius-sm, 4px);
  }

  .track:focus-visible,
  .play:focus-visible,
  .speed:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .bars {
    display: flex;
    align-items: center;
    gap: 2px;
    width: 100%;
    height: 100%;
  }

  .bar {
    flex: 1 1 0;
    min-width: 1px;
    border-radius: 999px;
    background: currentColor;
    opacity: 0.35;
  }

  .bar.played {
    background: var(--accent);
    opacity: 1;
  }

  .head {
    position: absolute;
    top: 1px;
    bottom: 1px;
    width: 3px;
    border-radius: 999px;
    background: var(--accent);
    transform: translateX(-1px);
    pointer-events: none;
  }

  .clock {
    font-size: 11px;
    opacity: 0.7;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }

  .speed {
    flex: none;
    min-width: 38px;
    height: 24px;
    padding: 0 6px;
    border: none;
    border-radius: 999px;
    background: color-mix(in srgb, currentColor 14%, transparent);
    color: inherit;
    font-size: 11px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    cursor: pointer;
  }

  .speed.fast {
    background: var(--accent);
    color: var(--text-on-accent, var(--primary-foreground, #fff));
  }

  audio {
    display: none;
  }

  /* Our own bubbles are filled with the accent colour, so accent-on-accent vanishes: swap to
     white on the accent. */
  :global(.outbound) .play {
    background: var(--text-on-accent, #fff);
    color: var(--accent);
  }

  :global(.outbound) .bar {
    background: var(--text-on-accent, #fff);
    opacity: 0.5;
  }

  :global(.outbound) .bar.played {
    opacity: 1;
  }

  :global(.outbound) .head {
    background: var(--text-on-accent, #fff);
  }

  :global(.outbound) .speed {
    background: color-mix(in srgb, var(--text-on-accent, #fff) 24%, transparent);
    color: var(--text-on-accent, #fff);
  }

  :global(.outbound) .speed.fast {
    background: var(--text-on-accent, #fff);
    color: var(--accent);
  }

  :global(.outbound) .track:focus-visible,
  :global(.outbound) .play:focus-visible,
  :global(.outbound) .speed:focus-visible {
    outline-color: var(--text-on-accent, #fff);
  }
</style>

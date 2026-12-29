<script lang="ts">
  import { untrack } from 'svelte';
  import {
    hangupCall,
    rejectCall,
    setCallMuted,
    setCallScreenShare,
    setCallVideo,
  } from '$lib/api';
  import { CallMediaSession, type CallMediaLayout, type CallVideoState } from '$lib/callMedia';
  import { callDurationSeconds, formatCallDuration } from '$lib/callDuration';
  import type { CallState } from '$lib/types';
  import CallIcon, { type CallIconName } from '$lib/components/CallIcon.svelte';

  interface Props {
    call: CallState | null;
    /** The active call's connector carries video (calls:video); WhatsApp does, Telegram doesn't yet. */
    carriesVideo?: boolean;
    /** Epoch ms when the call connected, for the live and final duration. */
    connectedAt?: number | null;
    /** Epoch ms when the call ended; set during the 10-second post-call summary. */
    endedAt?: number | null;
    ended?: boolean;
    endedStatus?: string | null;
    onclose: () => void;
  }

  let {
    call,
    carriesVideo = false,
    connectedAt = null,
    endedAt = null,
    ended = false,
    endedStatus = null,
    onclose,
  }: Props = $props();

  const isIncoming = $derived(call?.direction === 'inbound');
  const isRinging = $derived(call?.status === 'ringing');
  const isVideoCall = $derived(call?.mode === 'video');
  const videoCarried = $derived(!!call && carriesVideo);
  const hasCallMedia = $derived(!!call?.media_url);
  const videoAvailable = $derived(videoCarried && hasCallMedia);
  const callConnected = $derived(call?.status === 'connected');

  let remoteCanvas = $state<HTMLCanvasElement | null>(null);
  let localVideo = $state<HTMLVideoElement | null>(null);
  let panelEl = $state<HTMLDivElement | null>(null);
  let mediaNotice = $state('');
  let remoteState = $state<CallVideoState>({ active: false, upgrade: false, orientation: 0, raw: 0 });
  let mediaSession = $state<CallMediaSession | null>(null);
  /** How other callers see our camera: landscape 640x480 or portrait 480x640. */
  let videoLayout = $state<CallMediaLayout>('horizontal');

  /** The call started as video or an audio→video upgrade was accepted. */
  let upgraded = $state(false);
  /** Local camera capture is wanted/active (suspended while sharing the screen). */
  let cameraOn = $state(false);
  /** Local screen is replacing the camera as the outbound video source. */
  let screenSharing = $state(false);
  /** Our audio→video upgrade request is waiting for the peer's answer. */
  let pendingVideo = $state(false);
  let videoBusy = $state(false);
  let shareBusy = $state(false);
  /** A hang-up request was sent; the panel waits for call.ended before showing the summary. */
  let ending = $state(false);
  /** No end event came for a hung-up call; offer Close rather than waiting forever. */
  let endingStuck = $state(false);
  $effect(() => {
    if (!ending || ended) return;
    const timer = window.setTimeout(() => (endingStuck = true), 8000);
    return () => {
      window.clearTimeout(timer);
      endingStuck = false;
    };
  });
  /** The camera stopped by itself; WhatsApp is told once the call can carry that. */
  let cameraLost = $state(false);
  $effect(() => {
    if (!cameraLost || !callConnected || !call) return;
    cameraLost = false;
    void setCallVideo(call.account_id, call.call_id, 'disable').catch(() => undefined);
  });

  let nowMs = $state(Date.now());
  $effect(() => {
    if (ended || connectedAt == null) return;
    nowMs = Date.now();
    const timer = window.setInterval(() => {
      nowMs = Date.now();
    }, 1000);
    return () => window.clearInterval(timer);
  });
  const durationSeconds = $derived(
    callDurationSeconds(connectedAt, ended ? endedAt : null, nowMs)
  );
  const durationLabel = $derived(
    durationSeconds == null ? '' : formatCallDuration(durationSeconds)
  );

  const statusLabel = $derived.by(() => {
    if (ended) {
      if (endedStatus === 'rejected') return 'Call declined';
      if (endedStatus === 'missed') return isIncoming ? 'Missed call' : 'No answer';
      if (endedStatus === 'error') return 'Call failed';
      return 'Call ended';
    }
    if (ending) return 'Ending…';
    if (isRinging) return isIncoming ? 'Incoming call' : 'Calling…';
    if (call?.status === 'connected') return 'Connected';
    if (call?.status === 'connecting') return 'Connecting…';
    return call?.status ?? '';
  });
  const kindLabel = $derived(isVideoCall || upgraded ? 'Video call' : 'Audio call');
  const showVideoStage = $derived(
    videoAvailable &&
      (isVideoCall || upgraded || screenSharing || remoteState.active || remoteState.upgrade)
  );
  /** The call whose mute state the buttons show. A different call starts unmuted. */
  let mutedFor = $state<string | null>(null);
  const muted = $derived(!!call && mutedFor === call.call_id);

  /** The icon shows the present state; the label says what a click does. */
  const videoButton = $derived.by((): { icon: CallIconName; label: string } => {
    if (pendingVideo) return { icon: 'video-cancel', label: 'Cancel video request' };
    if (remoteState.upgrade && !upgraded) return { icon: 'video', label: 'Accept video' };
    if (!upgraded) return { icon: 'video-add', label: 'Switch to video' };
    return cameraOn
      ? { icon: 'video', label: 'Turn camera off' }
      : { icon: 'video-off', label: 'Turn camera on' };
  });
  const shareLabel = $derived(screenSharing ? 'Stop sharing screen' : 'Share screen');
  const muteLabel = $derived(muted ? 'Unmute' : 'Mute');
  const endLabel = $derived(isIncoming && isRinging ? 'Decline' : ending ? 'Ending…' : 'Hang up');
  const layoutLabel = $derived(
    videoLayout === 'horizontal'
      ? 'Others see you horizontally. Switch to vertical'
      : 'Others see you vertically. Switch to horizontal'
  );

  /** Fullscreen covers the app and asks the Tauri window to go fullscreen. */
  let fullscreen = $state(false);
  /** Detached: a freely movable/resizable floating panel instead of the docked corner. */
  let detached = $state(false);
  let floating = $state({ x: 0, y: 0, w: 360, h: 520 });
  let dragOffset: { x: number; y: number } | null = null;

  /** Never leave the OS window fullscreen after the call summary starts. */
  $effect(() => {
    if (!ended) return;
    if (fullscreen) {
      fullscreen = false;
      void setNativeFullscreen(false);
    }
    dragOffset = null;
  });

  function clamp(value: number, min: number, max: number): number {
    return Math.min(Math.max(value, min), Math.max(min, max));
  }

  function errorMessage(error: unknown): string {
    if (error instanceof Error && error.message) return error.message;
    return typeof error === 'string' && error.trim() ? error : 'The call action failed.';
  }

  async function setNativeFullscreen(on: boolean): Promise<void> {
    try {
      const { isTauri } = await import('@tauri-apps/api/core');
      if (!isTauri()) return;
      const { getCurrentWindow } = await import('@tauri-apps/api/window');
      await getCurrentWindow().setFullscreen(on);
    } catch {
      // The CSS overlay still fills the Shuttle window when OS fullscreen is refused.
    }
  }

  async function toggleFullscreen() {
    if (!call) return;
    const next = !fullscreen;
    fullscreen = next;
    if (next) detached = false;
    await setNativeFullscreen(next);
  }

  function toggleDetached() {
    if (fullscreen) {
      fullscreen = false;
      void setNativeFullscreen(false);
    }
    if (detached) {
      detached = false;
      dragOffset = null;
      return;
    }
    const width = Math.min(420, Math.max(280, window.innerWidth - 32));
    const height = Math.min(560, Math.max(280, window.innerHeight - 96));
    floating = {
      x: clamp(window.innerWidth - width - 16, 8, Math.max(8, window.innerWidth - width - 8)),
      y: clamp(window.innerHeight - height - 80, 8, Math.max(8, window.innerHeight - height - 8)),
      w: width,
      h: height,
    };
    detached = true;
  }

  function resizeDetached(delta: number) {
    if (!detached) return;
    const w = clamp(floating.w + delta * 90, 260, Math.max(260, window.innerWidth - 16));
    const h = clamp(floating.h + delta * 60, 260, Math.max(260, window.innerHeight - 16));
    floating = {
      x: clamp(floating.x, 4, Math.max(4, window.innerWidth - w - 4)),
      y: clamp(floating.y, 4, Math.max(4, window.innerHeight - h - 4)),
      w,
      h,
    };
  }

  function startDrag(event: PointerEvent) {
    if (!detached || fullscreen) return;
    const target = event.target as HTMLElement | null;
    if (target?.closest('button, select, input, a, textarea')) return;
    dragOffset = { x: event.clientX - floating.x, y: event.clientY - floating.y };
    (event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId);
    event.preventDefault();
  }

  function dragMove(event: PointerEvent) {
    if (!dragOffset || !detached) return;
    floating = {
      ...floating,
      x: clamp(event.clientX - dragOffset.x, 0, Math.max(0, window.innerWidth - 120)),
      y: clamp(event.clientY - dragOffset.y, 0, Math.max(0, window.innerHeight - 80)),
    };
  }

  function endDrag() {
    dragOffset = null;
  }

  function keepInsideWindow() {
    if (!detached) return;
    floating = {
      ...floating,
      w: Math.min(floating.w, Math.max(240, window.innerWidth - 8)),
      h: Math.min(floating.h, Math.max(240, window.innerHeight - 8)),
      x: clamp(floating.x, 0, Math.max(0, window.innerWidth - floating.w)),
      y: clamp(floating.y, 0, Math.max(0, window.innerHeight - floating.h)),
    };
  }

  /** React to GOWA's peer video state (accept/reject/request/off). */
  function handleRemoteVideoState(state: CallVideoState) {
    if (state.upgrade) {
      pendingVideo = false;
      return;
    }
    if (state.active || state.raw === 4 || state.raw === 1) {
      pendingVideo = false;
      upgraded = true;
      return;
    }
    if (state.raw !== 5 && state.raw !== 8) return;
    if (!pendingVideo) return;
    pendingVideo = false;
    if (!isVideoCall) {
      upgraded = false;
      cameraOn = false;
      mediaSession?.disableCamera();
    }
    if (screenSharing) {
      mediaSession?.stopScreenShare();
      screenSharing = false;
      const active = call;
      if (active) {
        void setCallScreenShare(active.account_id, active.call_id, false).catch(() => undefined);
      }
    }
    mediaNotice = `${call?.remote_name ?? 'The other person'} declined the video switch.`;
  }

  /** The call's media socket carries audio and (for video-capable connectors) video. */
  $effect(() => {
    const url = call?.media_url ?? '';
    const canvas = remoteCanvas;
    const video = localVideo;
    const wantsVideo = untrack(() => videoAvailable);
    const startCamera = untrack(() => call?.mode === 'video' && videoAvailable);
    if (!url) return;
    if (wantsVideo && (!canvas || !video)) return;
    let stale = false;
    mediaNotice = '';
    remoteState = { active: startCamera, upgrade: false, orientation: 0, raw: 0 };
    const session = new CallMediaSession(url, {
      withVideo: wantsVideo,
      startCamera,
      remoteCanvas: canvas ?? undefined,
      localVideo: video ?? undefined,
      layout: untrack(() => videoLayout),
      onError: (message) => {
        if (!stale) mediaNotice = message;
      },
      onState: (state) => {
        if (stale) return;
        remoteState = state;
        handleRemoteVideoState(state);
      },
      onCameraChange: (active) => {
        if (!stale) cameraOn = active;
      },
      onCameraLost: () => {
        if (!stale) cameraLost = true;
      },
      onScreenShareEnded: () => {
        if (!stale) void finishScreenShare();
      },
    });
    mediaSession = session;
    void session.start().catch((error) => {
      if (!stale) mediaNotice = error instanceof Error ? error.message : String(error);
    });
    return () => {
      stale = true;
      session.close();
      if (mediaSession === session) mediaSession = null;
    };
  });

  /** Orientation changes reconfigure the local camera encoder without restarting the socket. */
  $effect(() => {
    const layout = videoLayout;
    untrack(() => mediaSession?.setLayout(layout));
  });

  /** Switching calls clears notes and window modes that belonged to the previous call. */
  let shownCallId: string | undefined;
  $effect(() => {
    const id = call?.call_id;
    untrack(() => {
      if (id === shownCallId) return;
      shownCallId = id;
      mediaNotice = '';
      // The media address can arrive after the call does, so it must not decide this.
      const startsWithVideo = call?.mode === 'video' && carriesVideo;
      remoteState = { active: startsWithVideo, upgrade: false, orientation: 0, raw: 0 };
      upgraded = startsWithVideo;
      cameraOn = startsWithVideo;
      screenSharing = false;
      pendingVideo = false;
      videoBusy = false;
      shareBusy = false;
      ending = false;
      cameraLost = false;
      if (fullscreen) {
        fullscreen = false;
        void setNativeFullscreen(false);
      }
      detached = false;
      dragOffset = null;
    });
  });

  let busy = $state(false);

  async function toggleMute() {
    if (!call || busy) return;
    const next = !muted;
    busy = true;
    try {
      await setCallMuted(call.account_id, call.call_id, next);
      mutedFor = next ? call.call_id : null;
    } catch {
      // The call keeps going unmuted; the button shows the state that reached the connector.
    }
    busy = false;
  }

  async function startVideoUpgrade() {
    if (!call || videoBusy || !videoAvailable || screenSharing) return;
    videoBusy = true;
    mediaNotice = '';
    try {
      await setCallVideo(call.account_id, call.call_id, 'start');
      upgraded = true;
      pendingVideo = true;
      const ok = mediaSession ? await mediaSession.enableCamera() : false;
      if (!ok) {
        pendingVideo = false;
        upgraded = isVideoCall;
        cameraOn = false;
        await setCallVideo(call.account_id, call.call_id, 'cancel').catch(() => undefined);
        return;
      }
      cameraOn = true;
    } catch (error) {
      mediaNotice = errorMessage(error);
      pendingVideo = false;
      upgraded = isVideoCall;
      cameraOn = false;
    } finally {
      videoBusy = false;
    }
  }

  async function cancelVideoUpgrade() {
    if (!call || videoBusy || !pendingVideo) return;
    videoBusy = true;
    mediaNotice = '';
    try {
      await setCallVideo(call.account_id, call.call_id, 'cancel');
      pendingVideo = false;
      if (!isVideoCall) {
        upgraded = false;
        cameraOn = false;
        mediaSession?.disableCamera();
      }
    } catch (error) {
      mediaNotice = errorMessage(error);
    } finally {
      videoBusy = false;
    }
  }

  async function acceptPeerUpgrade() {
    if (!call || videoBusy || !videoAvailable) return;
    videoBusy = true;
    mediaNotice = '';
    let ok = false;
    try {
      ok = mediaSession ? await mediaSession.enableCamera() : false;
    } catch (error) {
      mediaNotice = errorMessage(error);
    }
    if (!ok) {
      videoBusy = false;
      return;
    }
    try {
      await setCallVideo(call.account_id, call.call_id, 'accept');
      // AcceptVideo only accepts the peer's inbound video; enable our camera too.
      await setCallVideo(call.account_id, call.call_id, 'enable');
      upgraded = true;
      pendingVideo = false;
      cameraOn = true;
      remoteState = { ...remoteState, upgrade: false };
    } catch (error) {
      mediaNotice = errorMessage(error);
      mediaSession?.disableCamera();
      cameraOn = false;
    } finally {
      videoBusy = false;
    }
  }

  async function declinePeerUpgrade() {
    if (!call || videoBusy) return;
    videoBusy = true;
    mediaNotice = '';
    try {
      await setCallVideo(call.account_id, call.call_id, 'reject');
      remoteState = { ...remoteState, upgrade: false };
    } catch (error) {
      mediaNotice = errorMessage(error);
    } finally {
      videoBusy = false;
    }
  }

  async function toggleCamera() {
    if (!call || videoBusy || !upgraded || screenSharing) return;
    videoBusy = true;
    mediaNotice = '';
    if (cameraOn) {
      try {
        await setCallVideo(call.account_id, call.call_id, 'disable');
        mediaSession?.disableCamera();
        cameraOn = false;
      } catch (error) {
        mediaNotice = errorMessage(error);
      }
    } else {
      let ok = false;
      try {
        ok = mediaSession ? await mediaSession.enableCamera() : false;
      } catch (error) {
        mediaNotice = errorMessage(error);
      }
      if (ok) {
        try {
          cameraLost = false;
          await setCallVideo(call.account_id, call.call_id, 'enable');
          cameraOn = true;
        } catch (error) {
          mediaNotice = errorMessage(error);
          mediaSession?.disableCamera();
          cameraOn = false;
        }
      }
    }
    videoBusy = false;
  }

  async function onVideoButton() {
    if (!call || !videoAvailable) return;
    if (pendingVideo) {
      await cancelVideoUpgrade();
    } else if (remoteState.upgrade && !upgraded) {
      await acceptPeerUpgrade();
    } else if (!upgraded) {
      await startVideoUpgrade();
    } else {
      await toggleCamera();
    }
  }

  /** Withdraws the shared screen from the call, whether the panel or the system stopped it. */
  async function finishScreenShare() {
    screenSharing = false;
    if (!call || ended) return;
    const { account_id, call_id } = call;
    if (pendingVideo) {
      pendingVideo = false;
      if (!isVideoCall) {
        upgraded = false;
        cameraOn = false;
      }
      await setCallVideo(account_id, call_id, 'cancel').catch(() => undefined);
    }
    if (!cameraOn && upgraded) {
      await setCallVideo(account_id, call_id, 'disable').catch(() => undefined);
    }
    try {
      await setCallScreenShare(account_id, call_id, false);
    } catch (error) {
      mediaNotice = errorMessage(error);
    }
  }

  async function toggleScreenShare() {
    if (!call || !videoAvailable || shareBusy || videoBusy || isRinging) return;
    shareBusy = true;
    mediaNotice = '';
    if (screenSharing) {
      mediaSession?.stopScreenShare();
      await finishScreenShare();
      shareBusy = false;
      return;
    }
    if (!mediaSession) {
      mediaNotice = 'Call media is not connected yet.';
      shareBusy = false;
      return;
    }
    if (!(await mediaSession.startScreenShare())) {
      shareBusy = false;
      return;
    }
    screenSharing = true;
    if (!upgraded) {
      try {
        const action = remoteState.upgrade ? 'accept' : 'start';
        await setCallVideo(call.account_id, call.call_id, action);
        if (action === 'accept') {
          await setCallVideo(call.account_id, call.call_id, 'enable');
        }
        upgraded = true;
        if (action === 'start') pendingVideo = true;
        else remoteState = { ...remoteState, upgrade: false };
      } catch (error) {
        mediaNotice = errorMessage(error);
        mediaSession.stopScreenShare();
        screenSharing = false;
        shareBusy = false;
        return;
      }
    } else if (!cameraOn) {
      // A video call with the camera off has its sender disabled; enable it so
      // the shared screen flows without turning the camera on.
      try {
        await setCallVideo(call.account_id, call.call_id, 'enable');
      } catch (error) {
        mediaNotice = errorMessage(error);
        mediaSession.stopScreenShare();
        screenSharing = false;
        shareBusy = false;
        return;
      }
    }
    try {
      await setCallScreenShare(call.account_id, call.call_id, true);
    } catch (error) {
      mediaNotice = errorMessage(error);
    }
    shareBusy = false;
  }

  /** Send hang up; the parent keeps this panel up with the final duration for 10 seconds. */
  async function end() {
    if (!call || busy || ending || ended) return;
    const endingCall = call;
    busy = true;
    let requested = false;
    try {
      if (isIncoming && isRinging) await rejectCall(endingCall.account_id, endingCall.call_id);
      else await hangupCall(endingCall.account_id, endingCall.call_id);
      requested = true;
    } catch {
      // A request the connector never took leaves the panel up, so the person can try again
      // instead of losing the only way to end the call.
    }
    busy = false;
    if (requested) ending = true;
  }
</script>

<svelte:window onpointermove={dragMove} onpointerup={endDrag} onpointercancel={endDrag} onresize={keepInsideWindow} />

{#if call}
  <div
    bind:this={panelEl}
    class="panel"
    class:fullscreen
    class:detached
    class:with-video={showVideoStage}
    style:left={detached ? `${floating.x}px` : undefined}
    style:top={detached ? `${floating.y}px` : undefined}
    style:width={detached ? `${floating.w}px` : undefined}
    style:height={detached ? `${floating.h}px` : undefined}
    role="dialog"
    aria-label="{kindLabel} with {call.remote_name ?? 'someone'}"
  >
    <div class="head" role="group" aria-label="Call header" onpointerdown={startDrag}>
      <div class="who">
        <span class="name-row">
          <span class="kind" role="img" title={kindLabel} aria-label={kindLabel}>
            <CallIcon name={isVideoCall || upgraded ? 'video' : 'phone'} size={15} />
          </span>
          <span class="name">{call.remote_name ?? 'Call'}</span>
        </span>
        {#if statusLabel}
          <span class="status">{durationLabel ? `${statusLabel} · ${durationLabel}` : statusLabel}</span>
        {/if}
      </div>
      <div class="window-actions">
        {#if showVideoStage && !ended}
          <button
            type="button"
            class="tool"
            onclick={toggleFullscreen}
            title={fullscreen ? 'Exit fullscreen' : 'Fullscreen video'}
            aria-label={fullscreen ? 'Exit fullscreen' : 'Fullscreen video'}
          >
            <CallIcon name={fullscreen ? 'fullscreen-exit' : 'fullscreen'} size={15} />
          </button>
        {/if}
        <button
          type="button"
          class="tool"
          onclick={toggleDetached}
          title={detached ? 'Dock call back to the corner' : 'Detach call window'}
          aria-label={detached ? 'Dock call' : 'Detach call'}
        >
          <CallIcon name={detached ? 'dock' : 'detach'} size={15} />
        </button>
        {#if detached && !fullscreen}
          <button
            type="button"
            class="tool"
            onclick={() => resizeDetached(-1)}
            title="Make call smaller"
            aria-label="Make call window smaller"
          ><CallIcon name="minus" size={15} /></button>
          <button
            type="button"
            class="tool"
            onclick={() => resizeDetached(1)}
            title="Make call bigger"
            aria-label="Make call window bigger"
          ><CallIcon name="plus" size={15} /></button>
        {/if}
      </div>
    </div>

    {#if call.mode === 'video' && !carriesVideo}
      <p class="notice">Video is not carried in this build yet, so this call runs with audio only.</p>
    {/if}

    {#if videoAvailable}
      <div
        class="video-stage"
        class:video-hidden={!showVideoStage}
        class:off={!remoteState.active && !screenSharing}
      >
        <canvas bind:this={remoteCanvas} class="remote" aria-label="Remote video"></canvas>
        <video
          bind:this={localVideo}
          class="local"
          class:portrait={!screenSharing && videoLayout === 'vertical'}
          class:sharing={screenSharing}
          autoplay
          muted
          playsinline
          aria-label="Your camera"
        ></video>
        {#if !screenSharing && !remoteState.active && showVideoStage}
          <span class="cam-off">
            {pendingVideo ? 'Waiting for video…' : upgraded ? 'Remote camera off' : ''}
          </span>
        {/if}
        {#if screenSharing}
          <span class="sharing-badge">Sharing screen</span>
        {/if}
      </div>

      {#if remoteState.upgrade && !screenSharing}
        <div class="upgrade-prompt" role="group" aria-label="Video upgrade request">
          <span>{call.remote_name ?? 'They'} wants to switch to video.</span>
          <button
            type="button"
            class="accept"
            onclick={acceptPeerUpgrade}
            disabled={videoBusy}
            title="Accept video"
            aria-label="Accept video"
          ><CallIcon name="check" size={16} /></button>
          <button
            type="button"
            onclick={declinePeerUpgrade}
            disabled={videoBusy}
            title="Decline video"
            aria-label="Decline video"
          ><CallIcon name="close" size={16} /></button>
        </div>
      {/if}
    {/if}

    {#if mediaNotice}
      <p class="notice warning">{mediaNotice}</p>
    {/if}
    {#if call.message}
      <p class="notice">{call.message}</p>
    {/if}

    <div class="controls">
      {#if ended || endingStuck}
        <button type="button" class="ctrl" onclick={onclose} title="Close" aria-label="Close">
          <CallIcon name="close" />
        </button>
      {:else}
        {#if videoAvailable && callConnected}
          <button
            type="button"
            class="ctrl"
            class:off={upgraded && !cameraOn && !pendingVideo}
            class:pending={pendingVideo}
            onclick={onVideoButton}
            disabled={videoBusy || shareBusy || ending || (screenSharing && !pendingVideo)}
            title={videoButton.label}
            aria-label={videoButton.label}
          >
            <CallIcon name={videoButton.icon} />
          </button>
        {/if}
        {#if videoAvailable && upgraded && !screenSharing}
          <button
            type="button"
            class="ctrl"
            onclick={() => (videoLayout = videoLayout === 'horizontal' ? 'vertical' : 'horizontal')}
            title={layoutLabel}
            aria-label={layoutLabel}
          >
            <CallIcon name={videoLayout === 'horizontal' ? 'landscape' : 'portrait'} />
          </button>
        {/if}
        {#if videoAvailable && callConnected}
          <button
            type="button"
            class="ctrl"
            class:sharing={screenSharing}
            onclick={toggleScreenShare}
            disabled={shareBusy || videoBusy || ending}
            title={shareLabel}
            aria-label={shareLabel}
          >
            <CallIcon name={screenSharing ? 'screen-stop' : 'screen-share'} />
          </button>
        {/if}
        <button
          type="button"
          class="ctrl"
          class:off={muted}
          onclick={toggleMute}
          disabled={busy || ending}
          title={muteLabel}
          aria-label={muteLabel}
        >
          <CallIcon name={muted ? 'mic-off' : 'mic'} />
        </button>
        <button
          type="button"
          class="ctrl end"
          onclick={end}
          disabled={busy || ending}
          title={endLabel}
          aria-label={endLabel}
        >
          <CallIcon name="hangup" />
        </button>
      {/if}
    </div>
  </div>
{/if}

<style>
  .panel {
    position: fixed;
    right: 16px;
    bottom: 16px;
    z-index: 245;
    width: min(320px, calc(100vw - 32px));
    padding: 14px 16px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border);
    background: var(--bg-panel);
    box-shadow: var(--shadow-md, 0 8px 24px rgba(0, 0, 0, 0.28));
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .panel.detached {
    right: auto;
    bottom: auto;
    z-index: 260;
    min-width: 260px;
    min-height: 240px;
    overflow: auto;
    resize: both;
  }

  .panel.fullscreen {
    inset: 0;
    right: 0;
    bottom: 0;
    width: 100vw;
    height: 100vh;
    z-index: 1000;
    border-radius: 0;
    border: 0;
    padding: 18px 24px 24px;
    background: #050505;
    color: #f5f5f5;
  }

  .head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 8px;
    cursor: default;
    user-select: none;
    touch-action: none;
  }

  .panel.detached .head {
    cursor: move;
  }

  .who {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .window-actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 4px;
    flex-shrink: 0;
  }

  .tool {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 26px;
    height: 26px;
    padding: 0;
    border-radius: 6px;
    border: none;
    background: transparent;
    color: inherit;
    cursor: pointer;
    opacity: 0.82;
  }

  .tool:hover {
    opacity: 1;
    background: var(--bg-hover);
  }

  .fullscreen .tool:hover {
    background: rgba(255, 255, 255, 0.16);
  }

  .name-row {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }

  .kind {
    display: inline-flex;
    flex-shrink: 0;
    color: var(--text-muted);
  }

  .fullscreen .kind,
  .fullscreen .status,
  .fullscreen .notice {
    color: rgba(255, 255, 255, 0.72);
  }

  .name {
    font-size: 15px;
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .status {
    font-size: 12px;
    color: var(--text-muted);
  }

  .notice {
    margin: 0;
    font-size: 12px;
    color: var(--text-muted);
    line-height: 1.4;
  }

  .notice.warning {
    color: #f59e0b;
  }

  .video-stage.video-hidden {
    display: none;
  }

  .video-stage {
    position: relative;
    width: 100%;
    aspect-ratio: 4 / 3;
    border-radius: var(--radius-sm, 8px);
    overflow: hidden;
    background: #111;
    flex-shrink: 0;
  }

  .panel.with-video.detached .video-stage,
  .panel.with-video.fullscreen .video-stage {
    flex: 1 1 auto;
    min-height: 0;
    height: auto;
    aspect-ratio: auto;
  }

  .remote {
    width: 100%;
    height: 100%;
    display: block;
    object-fit: contain;
  }

  .local {
    position: absolute;
    right: 8px;
    bottom: 8px;
    width: 30%;
    max-width: 104px;
    aspect-ratio: 4 / 3;
    object-fit: cover;
    border-radius: 6px;
    border: 1px solid rgba(255, 255, 255, 0.35);
    background: #000;
    pointer-events: none;
  }

  .local.portrait {
    max-width: 92px;
    aspect-ratio: 3 / 4;
  }

  .local.sharing {
    display: none;
  }

  .sharing-badge {
    position: absolute;
    top: 8px;
    left: 8px;
    padding: 2px 8px;
    border-radius: 999px;
    background: rgba(0, 0, 0, 0.65);
    color: #fff;
    font-size: 11px;
  }

  .upgrade-prompt {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm, 8px);
    font-size: 12px;
  }

  .upgrade-prompt span {
    flex: 1 1 0;
  }

  .upgrade-prompt button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    padding: 0;
    border-radius: 999px;
    border: 1px solid var(--border);
    background: transparent;
    color: inherit;
    cursor: pointer;
  }

  .upgrade-prompt .accept {
    background: #22c55e;
    border-color: transparent;
    color: #fff;
  }

  .fullscreen .upgrade-prompt {
    border-color: rgba(255, 255, 255, 0.25);
  }

  .cam-off {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
    font-size: 12px;
  }

  .controls {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    justify-content: center;
    flex-shrink: 0;
  }

  .fullscreen .controls {
    gap: 12px;
    padding-top: 4px;
  }

  .ctrl {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 40px;
    height: 40px;
    padding: 0;
    border-radius: 999px;
    border: 1px solid var(--border);
    background: transparent;
    color: var(--text);
    cursor: pointer;
  }

  .ctrl:hover:not(:disabled) {
    background: var(--bg-hover);
  }

  .fullscreen .ctrl {
    width: 48px;
    height: 48px;
    border-color: rgba(255, 255, 255, 0.35);
    color: #f5f5f5;
  }

  .fullscreen .ctrl:hover:not(:disabled) {
    background: rgba(255, 255, 255, 0.16);
  }

  /* A muted microphone or a camera turned off must be seen without reading the slash. */
  .ctrl.off,
  .ctrl.off:hover:not(:disabled) {
    background: var(--text);
    border-color: transparent;
    color: var(--bg-panel);
  }

  .fullscreen .ctrl.off,
  .fullscreen .ctrl.off:hover:not(:disabled) {
    background: #f5f5f5;
    color: #050505;
  }

  .ctrl.sharing,
  .ctrl.sharing:hover:not(:disabled),
  .ctrl.pending,
  .ctrl.pending:hover:not(:disabled) {
    background: var(--accent);
    border-color: transparent;
    color: #fff;
  }

  .ctrl.end,
  .ctrl.end:hover:not(:disabled) {
    background: #ef4444;
    border-color: transparent;
    color: #fff;
  }

  .tool:focus-visible,
  .ctrl:focus-visible,
  .upgrade-prompt button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .ctrl:disabled {
    opacity: 0.6;
    cursor: progress;
  }
</style>

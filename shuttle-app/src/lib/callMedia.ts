/**
 * Audio and video media for native WhatsApp calls.
 *
 * GOWA owns the call and codecs; this module owns the devices in the Shuttle
 * webview, over one authenticated localhost websocket:
 *
 * - Browser audio (microphone with echoCancellation/noiseSuppression/AGC,
 *   and playback through the same 16 kHz AudioContext) travels as tagged
 *   s16le PCM frames. Browser echo cancellation needs the playback reference,
 *   which keeps the remote party from hearing their own echo through our
 *   speakers.
 * - Video is H.264 encoded with WebCodecs in the chosen orientation (landscape
 *   640x480 or portrait 480x640) and decoded from the peer. WebKit's
 *   VideoDecoder requires AVCC frames plus an avcC description, so incoming
 *   Annex-B access units are repackaged and the SPS/PPS are cached.
 */

import { EchoCanceller } from './echoCancel';

export interface CallVideoState {
  /** Peer camera is active (meowcaller state 1 or accepted upgrade state 4). */
  active: boolean;
  /** Peer asked to upgrade from audio to video. */
  upgrade: boolean;
  /** Clockwise quarter turns to rotate the remote picture. */
  orientation: number;
  /** Raw meowcaller video state value from the latest stanza (0 when unavailable). */
  raw: number;
}

export type CallMediaLayout = 'horizontal' | 'vertical';

export interface CallMediaOptions {
  /** The call can carry H.264 video (decoder active even before a camera starts). */
  withVideo: boolean;
  /** Acquire the camera when the session starts (video calls); audio calls upgrade on demand. */
  startCamera?: boolean;
  remoteCanvas?: HTMLCanvasElement;
  localVideo?: HTMLVideoElement;
  layout?: CallMediaLayout;
  onState?: (state: CallVideoState) => void;
  onError?: (message: string) => void;
  /** The browser's own screen share ended (track ended or picker cancelled). */
  onScreenShareEnded?: () => void;
  /** The local camera became active/inactive (permission failure flips it off). */
  onCameraChange?: (active: boolean) => void;
  /** The camera could not start or its encoder failed, without anyone turning it off. */
  onCameraLost?: () => void;
}

const SAMPLE_RATE = 16000;
const AUDIO_FRAME_SAMPLES = 960; // 60 ms at 16 kHz
const CLOCK_WINDOW = 8; // microphone callbacks, about half a second
const CLOCK_TOLERANCE = 256; // samples, 16 ms
const PLAYBACK_LEAD = 0.08; // seconds of jitter buffer
const MAX_PLAYBACK_LEAD = 0.5;
const TAG_AUDIO = 0x01;
const TAG_VIDEO = 0x02;

const VIDEO_FPS = 15;
const VIDEO_FRAME_MS = 1000 / VIDEO_FPS;
const KEYFRAME_INTERVAL = 15; // one second at 15 fps
const MAX_BUFFERED_VIDEO_BYTES = 2_000_000;
const H264_CODEC = 'avc1.42E01F';

const LAYOUT_SIZES: Record<CallMediaLayout, { width: number; height: number }> = {
  horizontal: { width: 640, height: 480 },
  vertical: { width: 480, height: 640 },
};
/** Shared screens keep a 16:9 frame; the image is letterboxed inside it. */
const SCREEN_SIZE = { width: 1280, height: 720 };

let sharedAudioContext: AudioContext | null = null;
let audioGestureInstalled = false;

export function getCallAudioContext(): AudioContext {
  if (!sharedAudioContext || sharedAudioContext.state === 'closed') {
    try {
      sharedAudioContext = new AudioContext({ sampleRate: SAMPLE_RATE, latencyHint: 'interactive' });
    } catch {
      sharedAudioContext = new AudioContext();
    }
  }
  return sharedAudioContext;
}

/** Who needs the call audio right now. A running context costs CPU even while it is silent. */
const audioUsers = new Set<string>();

export function holdCallAudio(user: string, on: boolean): void {
  if (on) {
    audioUsers.add(user);
    if (sharedAudioContext?.state === 'suspended') void sharedAudioContext.resume().catch(() => undefined);
  } else if (audioUsers.delete(user)) {
    restCallAudio();
  }
}

function restCallAudio(): void {
  if (!audioUsers.size && sharedAudioContext?.state === 'running') {
    void sharedAudioContext.suspend().catch(() => undefined);
  }
}

/**
 * Create or resume the shared call AudioContext synchronously inside a click
 * handler (calling a call button, answering a ring). Webviews keep an
 * AudioContext suspended without a user gesture; the call's media handshake
 * completes later, so the gesture has to be captured when the button is hit.
 */
export function primeCallAudio(): void {
  try {
    const ctx = getCallAudioContext();
    // Once a gesture let it run, it may run again later without one.
    if (ctx.state === 'suspended') void ctx.resume().then(restCallAudio, () => undefined);
    if (!audioGestureInstalled && typeof window !== 'undefined') {
      audioGestureInstalled = true;
      const resume = () => {
        if (sharedAudioContext?.state === 'suspended') {
          void sharedAudioContext.resume().then(restCallAudio, () => undefined);
        }
        window.removeEventListener('pointerdown', resume, true);
        window.removeEventListener('keydown', resume, true);
      };
      window.addEventListener('pointerdown', resume, true);
      window.addEventListener('keydown', resume, true);
    }
  } catch {
    // An unsupported audio context leaves the call video-only; start() reports it.
  }
}

function errorText(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message) return error.message;
  if (typeof error === 'string' && error.trim()) return error;
  return fallback;
}

function hasWebCodecs(): boolean {
  return (
    typeof window !== 'undefined' &&
    'VideoEncoder' in window &&
    'VideoDecoder' in window &&
    'EncodedVideoChunk' in window &&
    'VideoFrame' in window
  );
}

function bytesEqual(a: Uint8Array | null, b: Uint8Array | null): boolean {
  if (!a || !b || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

/** Split an Annex-B byte stream into NAL units (start codes removed, trailing zeros trimmed). */
export function splitAnnexBNalus(data: Uint8Array): Uint8Array[] {
  const out: Uint8Array[] = [];
  const starts: Array<{ at: number; code: number }> = [];
  let i = 0;
  while (i + 2 < data.length) {
    if (data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1) {
      starts.push({ at: i + 3, code: 3 });
      i += 3;
    } else if (i + 3 < data.length && data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 0 && data[i + 3] === 1) {
      starts.push({ at: i + 4, code: 4 });
      i += 4;
    } else {
      i++;
    }
  }
  for (let s = 0; s < starts.length; s++) {
    const start = starts[s].at;
    let end = s + 1 < starts.length ? starts[s + 1].at - starts[s + 1].code : data.length;
    while (end > start && data[end - 1] === 0) end--;
    if (end > start) out.push(data.slice(start, end));
  }
  return out;
}

/** True when an Annex-B H.264 access unit contains an IDR (5) or SPS (7) NAL. */
export function isKeyAccessUnit(data: Uint8Array): boolean {
  for (const nalu of splitAnnexBNalus(data)) {
    const type = nalu[0] & 0x1f;
    if (type === 5 || type === 7) return true;
  }
  return false;
}

/** Build the WebCodecs codec string and AVCDecoderConfigurationRecord for an SPS/PPS pair. */
export function avcConfigFromSpsPps(sps: Uint8Array, pps: Uint8Array): { codec: string; description: Uint8Array } {
  const codec = 'avc1.' + [sps[1], sps[2], sps[3]].map((b) => b.toString(16).padStart(2, '0')).join('').toUpperCase();
  const description = new Uint8Array(11 + sps.length + pps.length);
  description[0] = 1;
  description[1] = sps[1];
  description[2] = sps[2];
  description[3] = sps[3];
  description[4] = 0xff;
  description[5] = 0xe1;
  description[6] = (sps.length >> 8) & 0xff;
  description[7] = sps.length & 0xff;
  description.set(sps, 8);
  let at = 8 + sps.length;
  description[at++] = 1; // one PPS
  description[at++] = (pps.length >> 8) & 0xff;
  description[at++] = pps.length & 0xff;
  description.set(pps, at);
  return { codec, description };
}

/** Repackage Annex-B NAL units as length-prefixed AVCC (AUD NALs dropped). */
export function annexBToAvcc(nalus: Uint8Array[]): Uint8Array {
  const kept = nalus.filter((n) => n.length > 0 && (n[0] & 0x1f) !== 9);
  let total = 0;
  for (const n of kept) total += 4 + n.length;
  const out = new Uint8Array(total);
  const view = new DataView(out.buffer);
  let at = 0;
  for (const n of kept) {
    view.setUint32(at, n.length, false);
    out.set(n, at + 4);
    at += 4 + n.length;
  }
  return out;
}

/**
 * Places microphone buffers on the playback clock for the echo canceller. The audio thread
 * drops buffers while the page is busy, so counting samples alone falls behind for good.
 */
export class CaptureClock {
  private end: number | null = null;
  private behind = Infinity;
  private seen = 0;

  /** `now` is the clock when a buffer of `samples` arrives, in samples. Returns where it ends. */
  advance(now: number, samples: number): number {
    if (this.end === null) return (this.end = Math.round(now));
    this.end += samples;
    // A late callback only looks behind until the queue is worked off; a lost buffer stays
    // behind, so the smallest value of a few callbacks tells them apart.
    this.behind = Math.min(this.behind, now - this.end);
    if (++this.seen === CLOCK_WINDOW) {
      if (Math.abs(this.behind) > CLOCK_TOLERANCE) this.end += Math.round(this.behind);
      this.behind = Infinity;
      this.seen = 0;
    }
    return this.end;
  }
}

/** Schedules remote audio frames back to back, a little ahead of the speaker. */
export class PlaybackQueue {
  private next = 0;
  private draining = false;

  /** When to start a frame of `seconds`, or null to drop it because playback is too far behind. */
  schedule(now: number, seconds: number): number | null {
    const ahead = this.next - now;
    if (ahead > MAX_PLAYBACK_LEAD) this.draining = true;
    if (this.draining) {
      if (ahead > 2 * PLAYBACK_LEAD) return null;
      this.draining = false;
    }
    if (ahead < 0.03) this.next = now + PLAYBACK_LEAD;
    const at = this.next;
    this.next = at + seconds;
    return at;
  }
}

export class CallMediaSession {
  private readonly options: CallMediaOptions;
  private readonly url: string;
  private ws: WebSocket | null = null;
  private audioStream: MediaStream | null = null;
  private cameraStream: MediaStream | null = null;
  private screenStream: MediaStream | null = null;
  private nativeScreenId: string | null = null;
  private nativeScreenUnlisten: (() => void) | null = null;
  private screenImage: HTMLImageElement | null = null;
  private screenSharing = false;
  private cameraActive = false;
  /** Changes whenever the camera is wanted or unwanted, so a slow permission prompt can tell. */
  private cameraRequest = 0;
  private cameraSuspendedForShare = false;
  private captureMode: 'camera' | 'screen' | null = null;
  private audioContext: AudioContext | null = null;
  private sourceNode: MediaStreamAudioSourceNode | null = null;
  private processorNode: ScriptProcessorNode | null = null;
  private silentGain: GainNode | null = null;
  private playbackGain: GainNode | null = null;
  private readonly activeSources = new Set<AudioBufferSourceNode>();
  private captureSamples: number[] = [];
  private resamplePos = 0;
  private readonly playback = new PlaybackQueue();
  private readonly echo = new EchoCanceller();
  private readonly captureClock = new CaptureClock();

  private encoder: VideoEncoder | null = null;
  private decoder: VideoDecoder | null = null;
  private captureCanvas: HTMLCanvasElement | null = null;
  private captureTimer: number | undefined;
  private withVideo = false;
  private layout: CallMediaLayout;
  private encodeWidth = 640;
  private encodeHeight = 480;
  private forceKeyframe = true;
  private frameNumber = 0;

  private sps: Uint8Array | null = null;
  private pps: Uint8Array | null = null;
  private decoderDescription: Uint8Array | null = null;
  private decodeStarted = false;
  private orientation = 0;
  private remoteActive = true;
  private decodeErrorReported = false;

  private closed = false;
  private reportedFatal = false;

  constructor(url: string, options: CallMediaOptions) {
    this.url = url;
    this.options = options;
    this.layout = options.layout ?? 'horizontal';
    const dims = LAYOUT_SIZES[this.layout];
    this.encodeWidth = dims.width;
    this.encodeHeight = dims.height;
  }

  async start(): Promise<void> {
    primeCallAudio();
    holdCallAudio(this.url, true);
    this.audioContext = getCallAudioContext();
    this.withVideo = this.options.withVideo && hasWebCodecs();
    if (this.options.withVideo && !this.withVideo) {
      this.report(
        'Video needs WebCodecs support in this webview; the call continues with audio.'
      );
    }
    this.openSocket();
    await Promise.allSettled([
      this.startAudio(),
      this.options.startCamera && this.withVideo
        ? this.enableCamera().then((ok) => {
            if (ok || this.closed || this.cameraActive) return;
            this.options.onCameraChange?.(false);
            if (!this.screenSharing) this.options.onCameraLost?.();
          })
        : Promise.resolve(),
    ]);
  }

  /** Switch the camera encoder between landscape and portrait (ignored while sharing). */
  setLayout(layout: CallMediaLayout): void {
    if (this.layout === layout) return;
    this.layout = layout;
    const dims = LAYOUT_SIZES[layout];
    if (this.screenSharing || this.closed) return;
    this.encodeWidth = dims.width;
    this.encodeHeight = dims.height;
    if (!this.captureCanvas) return;
    this.captureCanvas.width = this.encodeWidth;
    this.captureCanvas.height = this.encodeHeight;
    if (this.captureMode === 'camera' && this.encoder) {
      this.restartEncoder();
    }
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    holdCallAudio(this.url, false);
    this.screenSharing = false;
    this.captureMode = null;
    this.cameraSuspendedForShare = false;
    this.stopCapturePipeline();
    this.stopCameraTracks();
    this.stopScreenSource();
    if (this.decoder) {
      try {
        if (this.decoder.state !== 'closed') this.decoder.close();
      } catch {
        // Codec already closed.
      }
      this.decoder = null;
    }
    for (const track of this.audioStream?.getTracks() ?? []) track.stop();
    this.audioStream = null;
    if (this.options.localVideo) this.options.localVideo.srcObject = null;
    if (this.processorNode) this.processorNode.onaudioprocess = null;
    this.sourceNode?.disconnect();
    this.processorNode?.disconnect();
    this.silentGain?.disconnect();
    this.playbackGain?.disconnect();
    this.sourceNode = null;
    this.processorNode = null;
    this.silentGain = null;
    this.playbackGain = null;
    for (const source of this.activeSources) {
      try {
        source.stop();
      } catch {
        // Already ended.
      }
    }
    this.activeSources.clear();
    if (this.ws) {
      this.ws.onopen = null;
      this.ws.onmessage = null;
      this.ws.onerror = null;
      this.ws.onclose = null;
      try {
        this.ws.close();
      } catch {
        // Already closed.
      }
      this.ws = null;
    }
  }

  private report(message: string): void {
    if (!this.closed) this.options.onError?.(message);
  }

  private reportOnce(message: string): void {
    if (this.reportedFatal) return;
    this.reportedFatal = true;
    this.report(message);
  }

  private openSocket(): void {
    let socket: WebSocket;
    try {
      socket = new WebSocket(this.url);
    } catch (error) {
      this.reportOnce(`Call connection could not open: ${errorText(error, 'invalid address')}.`);
      return;
    }
    socket.binaryType = 'arraybuffer';
    this.ws = socket;
    socket.onopen = () => {
      if (this.closed) return;
      this.forceKeyframe = true;
    };
    socket.onmessage = (event) => {
      if (this.closed) return;
      if (typeof event.data === 'string') {
        this.handleControl(event.data);
      } else if (event.data instanceof ArrayBuffer) {
        this.handleBinary(new Uint8Array(event.data));
      }
    };
    socket.onerror = () => {
      if (!this.closed) this.report('Call media connection was interrupted; audio or video may pause.');
    };
    socket.onclose = () => {
      if (!this.closed) this.report('Call media connection closed.');
    };
  }

  private sendPacket(packet: Uint8Array): void {
    const socket = this.ws;
    if (!socket || socket.readyState !== WebSocket.OPEN) return;
    if (socket.bufferedAmount > MAX_BUFFERED_VIDEO_BYTES) return;
    try {
      socket.send(packet);
    } catch {
      // Socket closed between the check and send.
    }
  }

  private handleBinary(data: Uint8Array): void {
    if (data.length < 1) return;
    const tag = data[0];
    if (tag === TAG_AUDIO) {
      this.playRemoteAudio(data.subarray(1));
    } else if (tag === TAG_VIDEO) {
      if (this.withVideo) this.decodeAccessUnit(data.subarray(1));
    }
  }

  private handleControl(raw: string): void {
    let message: Record<string, unknown>;
    try {
      message = JSON.parse(raw) as Record<string, unknown>;
    } catch {
      return;
    }
    const type = String(message.type || '');
    if (type === 'video.keyframe') {
      this.forceKeyframe = true;
      return;
    }
    if (type !== 'video.state') return;
    const state = Number(message.state ?? 0);
    this.orientation = Number(message.orientation ?? this.orientation) || 0;
    // Meowcaller video states: 0 disabled, 1 enabled, 3 upgrade request,
    // 4 upgrade accept, 5 upgrade reject, 6 stopped, 8 cancel, 11 upgrade v2.
    const active = state === 1 || state === 4;
    const upgrade = message.upgrade === true || state === 3 || state === 11;
    this.remoteActive = active;
    if (!active && this.options.remoteCanvas) {
      const canvas = this.options.remoteCanvas;
      canvas.getContext('2d')?.clearRect(0, 0, canvas.width, canvas.height);
    }
    this.options.onState?.({
      active,
      upgrade,
      orientation: this.orientation,
      raw: Number.isFinite(state) ? state : 0,
    });
  }

  // ------------------------------------------------------------------ audio

  private async startAudio(): Promise<void> {
    const ctx = this.audioContext ?? getCallAudioContext();
    this.audioContext = ctx;
    void ctx.resume().catch(() => undefined);
    let stream: MediaStream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({
        audio: {
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
          channelCount: { ideal: 1 },
        },
        video: false,
      });
    } catch (error) {
      this.report(`Microphone is unavailable (${errorText(error, 'permission denied')}); others will not hear you.`);
      return;
    }
    if (this.closed) {
      for (const track of stream.getTracks()) track.stop();
      return;
    }
    this.audioStream = stream;
    const track = stream.getAudioTracks()[0];
    const settings = track?.getSettings?.();
    if (settings && settings.echoCancellation === false) {
      this.report('Echo cancellation is unavailable in this webview; use headphones if callers hear an echo.');
    }
    try {
      this.sourceNode = ctx.createMediaStreamSource(stream);
      // 1024 samples at 16 kHz = 64 ms, small enough for a natural call.
      this.processorNode = ctx.createScriptProcessor(1024, 1, 1);
      this.processorNode.onaudioprocess = (event) => this.captureAudio(event);
      this.silentGain = ctx.createGain();
      this.silentGain.gain.value = 0;
      this.sourceNode.connect(this.processorNode);
      this.processorNode.connect(this.silentGain);
      this.silentGain.connect(ctx.destination);
    } catch (error) {
      this.report(`Microphone audio could not start (${errorText(error, 'audio graph failed')}).`);
    }
  }

  private captureAudio(event: AudioProcessingEvent): void {
    if (this.closed) return;
    const input = event.inputBuffer.getChannelData(0);
    const inputRate = event.inputBuffer.sampleRate;
    const queued = this.captureSamples.length;
    if (inputRate === SAMPLE_RATE) {
      for (let i = 0; i < input.length; i++) this.captureSamples.push(input[i]);
    } else {
      // Fallback for engines that ignore the requested 16 kHz context rate.
      const ratio = inputRate / SAMPLE_RATE;
      let pos = this.resamplePos;
      while (pos < input.length) {
        const i0 = Math.floor(pos);
        const i1 = Math.min(i0 + 1, input.length - 1);
        const frac = pos - i0;
        this.captureSamples.push(input[i0] * (1 - frac) + input[i1] * frac);
        pos += ratio;
      }
      this.resamplePos = pos - input.length;
    }
    const now = (this.audioContext?.currentTime ?? 0) * SAMPLE_RATE;
    const bufferEnd = this.captureClock.advance(now, this.captureSamples.length - queued);
    while (this.captureSamples.length >= AUDIO_FRAME_SAMPLES) {
      const frameEnd = bufferEnd - this.captureSamples.length + AUDIO_FRAME_SAMPLES;
      const frame = new Float32Array(AUDIO_FRAME_SAMPLES);
      for (let i = 0; i < AUDIO_FRAME_SAMPLES; i++) frame[i] = this.captureSamples[i];
      this.captureSamples.splice(0, AUDIO_FRAME_SAMPLES);
      // Software echo cancellation complements the webview's echoCancellation:
      // WebKitGTK's capture pipeline has no playback reference probe, so the
      // remote voice would otherwise loop back through the speaker and mic.
      const clean = this.echo.process(frame, frameEnd);
      const packet = new Uint8Array(1 + AUDIO_FRAME_SAMPLES * 2);
      packet[0] = TAG_AUDIO;
      const view = new DataView(packet.buffer);
      for (let i = 0; i < AUDIO_FRAME_SAMPLES; i++) {
        let sample = clean[i];
        if (sample > 1) sample = 1;
        else if (sample < -1) sample = -1;
        view.setInt16(1 + i * 2, Math.round(sample * 32767), true);
      }
      this.sendPacket(packet);
    }
  }

  private playRemoteAudio(pcm: Uint8Array): void {
    const ctx = this.audioContext ?? getCallAudioContext();
    this.audioContext = ctx;
    if (ctx.state === 'suspended') void ctx.resume().catch(() => undefined);
    const samples = Math.floor(pcm.length / 2);
    if (!samples) return;
    const playAt = this.playback.schedule(ctx.currentTime, samples / SAMPLE_RATE);
    if (playAt === null) return;
    const view = new DataView(pcm.buffer, pcm.byteOffset, pcm.byteLength);
    const floats = new Float32Array(samples);
    for (let i = 0; i < samples; i++) floats[i] = view.getInt16(i * 2, true) / 32768;
    const buffer = ctx.createBuffer(1, samples, SAMPLE_RATE);
    buffer.copyToChannel(floats, 0);
    if (!this.playbackGain) {
      this.playbackGain = ctx.createGain();
      this.playbackGain.gain.value = 1;
      this.playbackGain.connect(ctx.destination);
    }
    const source = ctx.createBufferSource();
    source.buffer = buffer;
    source.connect(this.playbackGain);
    try {
      source.start(playAt);
      // The echo canceller needs the exact playback timeline, not just the
      // arrival order, because frames are scheduled ahead of the speaker.
      this.echo.writeReference(Math.round(playAt * SAMPLE_RATE), floats);
      this.activeSources.add(source);
      source.onended = () => this.activeSources.delete(source);
    } catch {
      // Buffer source declined to start; the next frame will try again.
    }
  }

  // ------------------------------------------------------------------ video

  private async acquireCamera(): Promise<boolean> {
    if (this.closed || !this.withVideo) return false;
    const video = this.options.localVideo;
    if (!video) {
      this.report('Camera preview is unavailable; the call continues with audio.');
      return false;
    }
    video.muted = true;
    video.playsInline = true;
    const request = ++this.cameraRequest;
    let stream: MediaStream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({
        video: {
          width: { ideal: 1280, max: 1280 },
          height: { ideal: 720, max: 720 },
          frameRate: { ideal: VIDEO_FPS, max: 30 },
        },
        audio: false,
      });
    } catch (error) {
      this.report(`Camera is unavailable (${errorText(error, 'permission denied')}); the call continues with audio.`);
      return false;
    }
    if (this.closed || request !== this.cameraRequest) {
      for (const track of stream.getTracks()) track.stop();
      return false;
    }
    this.cameraStream = stream;
    video.srcObject = stream;
    void video.play().catch(() => undefined);
    const dims = LAYOUT_SIZES[this.layout];
    this.encodeWidth = dims.width;
    this.encodeHeight = dims.height;
    this.ensureCaptureCanvas();
    this.captureMode = 'camera';
    this.forceKeyframe = true;
    if (!this.startEncoder()) {
      this.stopCameraHardware();
      return false;
    }
    this.startCaptureTimer();
    return true;
  }

  private ensureCaptureCanvas(): HTMLCanvasElement {
    if (!this.captureCanvas) this.captureCanvas = document.createElement('canvas');
    this.captureCanvas.width = this.encodeWidth;
    this.captureCanvas.height = this.encodeHeight;
    return this.captureCanvas;
  }

  private startCaptureTimer(): void {
    if (this.captureTimer !== undefined) window.clearInterval(this.captureTimer);
    this.captureTimer = window.setInterval(() => this.encodeCaptureFrame(), VIDEO_FRAME_MS);
  }

  private stopCapturePipeline(): void {
    if (this.captureTimer !== undefined) {
      window.clearInterval(this.captureTimer);
      this.captureTimer = undefined;
    }
    if (this.encoder) {
      try {
        if (this.encoder.state !== 'closed') this.encoder.close();
      } catch {
        // Already closed.
      }
      this.encoder = null;
    }
  }

  private stopCameraTracks(): void {
    for (const track of this.cameraStream?.getTracks() ?? []) track.stop();
    this.cameraStream = null;
  }

  private stopCameraHardware(): void {
    if (this.captureMode === 'camera') this.stopCapturePipeline();
    this.stopCameraTracks();
    if (this.options.localVideo && this.captureMode !== 'screen' && !this.screenStream) {
      this.options.localVideo.srcObject = null;
    }
    if (this.captureMode === 'camera') this.captureMode = null;
  }

  private stopScreenSource(): void {
    for (const track of this.screenStream?.getTracks() ?? []) track.stop();
    this.screenStream = null;
    if (this.nativeScreenUnlisten) {
      try {
        this.nativeScreenUnlisten();
      } catch {
        // Already unlistened.
      }
      this.nativeScreenUnlisten = null;
    }
    if (this.nativeScreenId) {
      const captureId = this.nativeScreenId;
      this.nativeScreenId = null;
      void import('@tauri-apps/api/core')
        .then(({ invoke }) => invoke('stop_screen_capture', { captureId }))
        .catch(() => undefined);
    }
    this.screenImage = null;
  }

  /** Turn the local camera on. Safe to call on an audio call that was upgraded. */
  async enableCamera(): Promise<boolean> {
    if (this.closed || !this.withVideo) return false;
    if (this.cameraActive) return true;
    if (this.screenSharing) return false;
    const ok = await this.acquireCamera();
    if (ok) {
      this.cameraActive = true;
      this.options.onCameraChange?.(true);
    }
    return ok;
  }

  /** Turn the local camera off; remote video and audio continue. */
  disableCamera(): void {
    this.cameraRequest++;
    const wasActive = this.cameraActive || this.cameraSuspendedForShare;
    this.cameraActive = false;
    this.cameraSuspendedForShare = false;
    if (this.captureMode === 'camera') this.stopCapturePipeline();
    if (!this.screenSharing) {
      this.stopCameraHardware();
      if (this.options.localVideo) this.options.localVideo.srcObject = null;
    }
    if (wasActive) this.options.onCameraChange?.(false);
  }

  private async startNativeScreenCapture(): Promise<boolean> {
    let tauriCore: typeof import('@tauri-apps/api/core');
    try {
      tauriCore = await import('@tauri-apps/api/core');
    } catch {
      return false;
    }
    if (!tauriCore.isTauri()) return false;
    const captureId = `call-${Date.now()}-${Math.random().toString(36).slice(2)}`;
    try {
      const { listen } = await import('@tauri-apps/api/event');
      let resolveFirst: (() => void) | undefined;
      let failFirst: ((reason: Error) => void) | undefined;
      const firstFrame = new Promise<void>((resolve, reject) => {
        resolveFirst = resolve;
        failFirst = reject;
      });
      firstFrame.catch(() => undefined);
      let gotFirst = false;
      const stopEnded = await listen<{ capture_id: string }>('screen-capture-ended', (event) => {
        if (event.payload?.capture_id !== captureId || this.nativeScreenId !== captureId) return;
        failFirst?.(new Error('screen capture stopped'));
        if (this.screenSharing) {
          this.report('Screen sharing stopped.');
          this.videoSourceFailed();
        }
      });
      const stopFrames = await listen<{ capture_id: string; jpeg: string }>(
        'screen-capture-frame',
        (event) => {
          if (!event.payload || event.payload.capture_id !== captureId) return;
          if (this.closed || this.nativeScreenId !== captureId) return;
          const image = new Image();
          image.onload = () => {
            if (this.closed || this.nativeScreenId !== captureId) return;
            this.screenImage = image;
            if (!gotFirst) {
              gotFirst = true;
              resolveFirst?.();
            }
          };
          image.src = `data:image/jpeg;base64,${event.payload.jpeg}`;
        }
      );
      this.nativeScreenId = captureId;
      this.nativeScreenUnlisten = () => {
        stopFrames();
        stopEnded();
      };
      await tauriCore.invoke('start_screen_capture', { captureId });
      await Promise.race([
        firstFrame,
        new Promise<void>((_, reject) => {
          window.setTimeout(() => reject(new Error('screen capture produced no frames')), 5000);
        }),
      ]);
      return true;
    } catch (error) {
      this.report(`Screen sharing is unavailable (${errorText(error, 'capture failed')}).`);
      this.stopScreenSource();
      return false;
    }
  }

  /** Start sharing this display as the call's outbound video (upgrading audio to video if needed). */
  async startScreenShare(): Promise<boolean> {
    if (this.closed || !this.withVideo) return false;
    if (this.screenSharing) return true;
    if (!this.options.localVideo || !this.options.remoteCanvas) {
      this.report('Screen sharing needs the call video surface; the call continues with audio.');
      return false;
    }
    let displayStream: MediaStream | null = null;
    if (typeof navigator !== 'undefined' && navigator.mediaDevices?.getDisplayMedia) {
      try {
        displayStream = await navigator.mediaDevices.getDisplayMedia({
          video: { frameRate: { ideal: 10, max: 15 } },
          audio: false,
        });
      } catch (error) {
        const name = error instanceof Error ? error.name : '';
        if (name === 'NotAllowedError') return false;
        // No portal/backend or unsupported: fall through to the native frame stream.
      }
    }
    if (this.closed) {
      for (const track of displayStream?.getTracks() ?? []) track.stop();
      return false;
    }
    let native = false;
    if (!displayStream) {
      if (!(await this.startNativeScreenCapture())) return false;
      native = true;
    }
    if (this.closed) {
      for (const track of displayStream?.getTracks() ?? []) track.stop();
      if (native) this.stopScreenSource();
      return false;
    }
    this.cameraRequest++;
    if (this.captureMode === 'camera') this.stopCapturePipeline();
    if (this.cameraActive) {
      this.cameraSuspendedForShare = true;
      this.stopCameraTracks();
    } else {
      this.cameraSuspendedForShare = false;
    }
    if (this.options.localVideo) this.options.localVideo.srcObject = null;
    if (displayStream) {
      this.screenStream = displayStream;
      const video = this.options.localVideo;
      if (video) {
        video.muted = true;
        video.playsInline = true;
        video.srcObject = displayStream;
        void video.play().catch(() => undefined);
      }
      const track = displayStream.getVideoTracks()[0];
      if (track) {
        track.onended = () => {
          if (!this.screenSharing) return;
          this.stopScreenShare();
          this.options.onScreenShareEnded?.();
        };
      }
    } else {
      this.screenStream = null;
      this.screenImage = null;
    }
    this.screenSharing = true;
    this.captureMode = 'screen';
    this.encodeWidth = SCREEN_SIZE.width;
    this.encodeHeight = SCREEN_SIZE.height;
    this.ensureCaptureCanvas();
    this.forceKeyframe = true;
    if (!this.startEncoder()) {
      this.screenSharing = false;
      this.captureMode = null;
      this.stopCapturePipeline();
      this.stopScreenSource();
      if (this.options.localVideo) this.options.localVideo.srcObject = null;
      if (this.cameraActive) {
        void this.acquireCamera()
          .then((ok) => {
            if (!ok) {
              this.cameraActive = false;
              this.options.onCameraChange?.(false);
            }
          })
          .catch(() => undefined);
      }
      return false;
    }
    this.startCaptureTimer();
    return true;
  }

  /** Stop screen sharing and return to the camera if it was on before sharing. */
  stopScreenShare(): void {
    if (!this.screenSharing) return;
    this.screenSharing = false;
    if (this.captureMode === 'screen') {
      this.stopCapturePipeline();
      this.captureMode = null;
    }
    this.stopScreenSource();
    if (this.options.localVideo) this.options.localVideo.srcObject = null;
    const resumeCamera = this.cameraActive || this.cameraSuspendedForShare;
    this.cameraSuspendedForShare = false;
    if (resumeCamera) {
      void this.acquireCamera()
        .then((ok) => {
          if (ok) {
            this.cameraActive = true;
          } else if (this.cameraActive && !this.screenSharing && !this.closed) {
            this.cameraActive = false;
            this.options.onCameraChange?.(false);
            this.options.onCameraLost?.();
          }
        })
        .catch(() => undefined);
    }
  }

  private configureEncoder(encoder: VideoEncoder): void {
    encoder.configure({
      codec: H264_CODEC,
      avc: { format: 'annexb' },
      width: this.encodeWidth,
      height: this.encodeHeight,
      framerate: VIDEO_FPS,
      bitrate: Math.max(250_000, Math.min(2_000_000, this.encodeWidth * this.encodeHeight * 2)),
      latencyMode: 'realtime',
    });
  }

  /** Turns off whatever was being sent, so the panel and the other side stop showing it as live. */
  private videoSourceFailed(): void {
    if (this.closed) return;
    if (this.screenSharing) {
      this.stopScreenShare();
      this.options.onScreenShareEnded?.();
    } else if (this.cameraActive) {
      this.disableCamera();
      this.options.onCameraLost?.();
    }
  }

  private newEncoder(): VideoEncoder {
    const encoder = new VideoEncoder({
      output: (chunk) => {
        if (this.closed || !chunk.byteLength) return;
        const bytes = new Uint8Array(chunk.byteLength);
        chunk.copyTo(bytes);
        const packet = new Uint8Array(1 + bytes.length);
        packet[0] = TAG_VIDEO;
        packet.set(bytes, 1);
        this.sendPacket(packet);
      },
      error: (error) => {
        this.report(
          `Video stopped (${errorText(error, 'encoder error')}); the call continues with audio.`
        );
        if (this.encoder === encoder) this.videoSourceFailed();
      },
    });
    this.configureEncoder(encoder);
    return encoder;
  }

  private startEncoder(): boolean {
    try {
      this.encoder = this.newEncoder();
      this.forceKeyframe = true;
      this.frameNumber = 0;
      return true;
    } catch (error) {
      this.encoder = null;
      this.report(
        `Video is unavailable (${errorText(error, 'encoder unsupported')}); the call continues with audio.`
      );
      return false;
    }
  }

  private restartEncoder(): void {
    if (this.encoder) {
      try {
        if (this.encoder.state !== 'closed') this.encoder.close();
      } catch {
        // Already closed.
      }
      this.encoder = null;
    }
    this.startEncoder();
  }

  private encodeCaptureFrame(): void {
    const encoder = this.encoder;
    const canvas = this.captureCanvas;
    if (this.closed || !encoder || encoder.state !== 'configured' || !canvas) return;
    if (encoder.encodeQueueSize > 4) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    if (this.captureMode === 'screen') {
      const video = this.screenStream ? this.options.localVideo : null;
      const image = this.screenImage;
      let sourceWidth = 0;
      let sourceHeight = 0;
      let source: CanvasImageSource | null = null;
      if (this.screenStream) {
        if (!video || video.readyState < 2 || !video.videoWidth || !video.videoHeight) return;
        source = video;
        sourceWidth = video.videoWidth;
        sourceHeight = video.videoHeight;
      } else if (image) {
        source = image;
        sourceWidth = image.naturalWidth;
        sourceHeight = image.naturalHeight;
      }
      if (!source || !sourceWidth || !sourceHeight) return;
      ctx.fillStyle = '#000';
      ctx.fillRect(0, 0, this.encodeWidth, this.encodeHeight);
      const scale = Math.min(this.encodeWidth / sourceWidth, this.encodeHeight / sourceHeight);
      const outWidth = sourceWidth * scale;
      const outHeight = sourceHeight * scale;
      ctx.drawImage(
        source,
        0,
        0,
        sourceWidth,
        sourceHeight,
        (this.encodeWidth - outWidth) / 2,
        (this.encodeHeight - outHeight) / 2,
        outWidth,
        outHeight
      );
    } else {
      const video = this.options.localVideo;
      if (!video || video.readyState < 2 || !video.videoWidth || !video.videoHeight) return;
      const sourceWidth = video.videoWidth;
      const sourceHeight = video.videoHeight;
      const targetAspect = this.encodeWidth / this.encodeHeight;
      let cropWidth = sourceWidth;
      let cropHeight = sourceHeight;
      let cropX = 0;
      let cropY = 0;
      if (sourceWidth / sourceHeight > targetAspect) {
        cropWidth = sourceHeight * targetAspect;
        cropX = (sourceWidth - cropWidth) / 2;
      } else {
        cropHeight = sourceWidth / targetAspect;
        cropY = (sourceHeight - cropHeight) / 2;
      }
      ctx.drawImage(video, cropX, cropY, cropWidth, cropHeight, 0, 0, this.encodeWidth, this.encodeHeight);
    }
    const keyFrame = this.forceKeyframe || this.frameNumber % KEYFRAME_INTERVAL === 0;
    this.forceKeyframe = false;
    this.frameNumber++;
    let frame: VideoFrame | null = null;
    try {
      frame = new VideoFrame(canvas, { timestamp: Math.round(performance.now() * 1000) });
      encoder.encode(frame, { keyFrame });
    } catch (error) {
      this.forceKeyframe = true;
      this.report(
        `Video stopped (${errorText(error, 'encode failed')}); the call continues with audio.`
      );
    } finally {
      frame?.close();
    }
  }

  private configureDecoder(): boolean {
    if (!this.sps || !this.pps) return false;
    const config = avcConfigFromSpsPps(this.sps, this.pps);
    if (
      this.decoder &&
      this.decoder.state === 'configured' &&
      bytesEqual(this.decoderDescription, config.description)
    ) {
      return true;
    }
    if (this.decoder) {
      try {
        if (this.decoder.state !== 'closed') this.decoder.close();
      } catch {
        // Already closed.
      }
      this.decoder = null;
    }
    this.decodeStarted = false;
    const decoder = new VideoDecoder({
      output: (frame) => {
        try {
          this.drawRemoteFrame(frame);
        } finally {
          frame.close();
        }
      },
      error: () => {
        // Wait for the next keyframe; cached SPS/PPS let us reconfigure.
        this.decodeStarted = false;
        try {
          if (decoder.state !== 'closed') decoder.close();
        } catch {
          // Already closed.
        }
        if (this.decoder === decoder) this.decoder = null;
        if (!this.decodeErrorReported) {
          this.decodeErrorReported = true;
          this.report('Remote video had a decode error; waiting for the next keyframe.');
        }
      },
    });
    try {
      decoder.configure({
        codec: config.codec,
        description: config.description,
        optimizeForLatency: true,
      });
    } catch (error) {
      try {
        decoder.close();
      } catch {
        // Not configured.
      }
      this.report(
        `Video decoding is unavailable (${errorText(error, 'unsupported codec')}); the call continues with audio.`
      );
      return false;
    }
    this.decoder = decoder;
    this.decoderDescription = config.description;
    return true;
  }

  private decodeAccessUnit(accessUnit: Uint8Array): void {
    const nalus = splitAnnexBNalus(accessUnit);
    if (!nalus.length) return;
    let hasIdr = false;
    for (const nalu of nalus) {
      const type = nalu[0] & 0x1f;
      if (type === 5) hasIdr = true;
      else if (type === 7) this.sps = nalu.slice();
      else if (type === 8) this.pps = nalu.slice();
    }
    if (!this.sps || !this.pps) return;
    if (!this.configureDecoder()) return;
    if (!this.decodeStarted && !hasIdr) return;
    const avcc = annexBToAvcc(nalus);
    if (!avcc.length || !this.decoder || this.decoder.state !== 'configured') return;
    try {
      this.decoder.decode(
        new EncodedVideoChunk({
          type: hasIdr ? 'key' : 'delta',
          timestamp: Math.round(performance.now() * 1000),
          data: avcc,
        })
      );
      this.decodeStarted = true;
    } catch {
      this.decodeStarted = false;
    }
  }

  private drawRemoteFrame(frame: VideoFrame): void {
    const canvas = this.options.remoteCanvas;
    if (!canvas) return;
    const width = frame.displayWidth;
    const height = frame.displayHeight;
    if (!width || !height) return;
    const turns = ((this.orientation % 4) + 4) % 4;
    const portrait = turns % 2 === 1;
    if (canvas.width !== (portrait ? height : width)) canvas.width = portrait ? height : width;
    if (canvas.height !== (portrait ? width : height)) canvas.height = portrait ? width : height;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    ctx.save();
    if (turns === 1) {
      ctx.translate(canvas.width, 0);
      ctx.rotate(Math.PI / 2);
    } else if (turns === 2) {
      ctx.translate(canvas.width, canvas.height);
      ctx.rotate(Math.PI);
    } else if (turns === 3) {
      ctx.translate(0, canvas.height);
      ctx.rotate(-Math.PI / 2);
    }
    ctx.drawImage(frame, 0, 0, width, height);
    ctx.restore();
  }
}

/** Older imports used this name; the media session now carries audio and video. */
export { CallMediaSession as CallVideoSession };

/**
 * Ringback and incoming-ring tones for native calls.
 *
 * Both tones are synthesized with Web Audio (no asset to download). The
 * outgoing "calling" tone is a low single ringback burst; the incoming ring
 * is a brighter two-note chime, so a ring and a call in progress cannot be
 * mistaken for each other. The shared call AudioContext is unlocked by
 * `primeCallAudio()` on the first user gesture (and on every call button).
 */

import { getCallAudioContext, holdCallAudio } from './callMedia';

export type CallToneKind = 'incoming' | 'outgoing';

export interface CallToneBurst {
  /** Seconds from the start of the repeating pattern. */
  at: number;
  /** Seconds the burst sounds. */
  duration: number;
  /** Frequencies (Hz) sounding together in the burst. */
  frequencies: readonly number[];
  /** Linear gain for each oscillator in the burst. */
  gain: number;
}

export interface CallTonePattern {
  /** Seconds between pattern starts. */
  period: number;
  bursts: readonly CallToneBurst[];
}

export const CALL_TONE_PATTERNS: Record<CallToneKind, CallTonePattern> = {
  // Caller's ringback: one warm 440 + 480 Hz burst every 3.2 s.
  outgoing: {
    period: 3.2,
    bursts: [{ at: 0, duration: 1, frequencies: [440, 480], gain: 0.045 }],
  },
  // Incoming ring: two rising two-oscillator notes every 2.4 s.
  incoming: {
    period: 2.4,
    bursts: [
      { at: 0, duration: 0.18, frequencies: [784, 1176], gain: 0.05 },
      { at: 0.26, duration: 0.28, frequencies: [988, 1482], gain: 0.05 },
    ],
  },
};

export interface CallToneCall {
  direction?: string | null;
  status?: string | null;
}

/** Which tone a call state asks for, or null when it should be silent. */
export function callToneKind(call: CallToneCall | null | undefined): CallToneKind | null {
  if (!call) return null;
  if (call.status !== 'ringing' && call.status !== 'connecting') return null;
  if (call.direction === 'inbound') return call.status === 'ringing' ? 'incoming' : null;
  return 'outgoing';
}

let currentKind: CallToneKind | null = null;
let repeatTimer: ReturnType<typeof setTimeout> | undefined;
const liveOscillators = new Set<OscillatorNode>();
const liveGains = new Set<GainNode>();

function scheduleBurst(context: AudioContext, start: number, burst: CallToneBurst): void {
  const end = start + burst.duration;
  const attack = Math.min(0.02, burst.duration / 3);
  const release = Math.min(0.03, burst.duration / 3);
  for (const frequency of burst.frequencies) {
    const oscillator = context.createOscillator();
    const gain = context.createGain();
    oscillator.type = 'sine';
    oscillator.frequency.setValueAtTime(frequency, start);
    gain.gain.setValueAtTime(0.0001, start);
    gain.gain.linearRampToValueAtTime(burst.gain, start + attack);
    gain.gain.setValueAtTime(burst.gain, end - release);
    gain.gain.linearRampToValueAtTime(0.0001, end);
    oscillator.connect(gain);
    gain.connect(context.destination);
    oscillator.start(start);
    oscillator.stop(end + 0.01);
    liveOscillators.add(oscillator);
    liveGains.add(gain);
    oscillator.onended = () => {
      liveOscillators.delete(oscillator);
      liveGains.delete(gain);
      try {
        oscillator.disconnect();
        gain.disconnect();
      } catch {
        // Nodes were already detached by stopCallTone().
      }
    };
  }
}

function startTone(kind: CallToneKind): void {
  const pattern = CALL_TONE_PATTERNS[kind];
  const schedule = () => {
    if (currentKind !== kind) return;
    try {
      const context = getCallAudioContext();
      if (context.state === 'suspended') void context.resume().catch(() => undefined);
      const start = context.currentTime + 0.03;
      for (const burst of pattern.bursts) {
        scheduleBurst(context, start + burst.at, burst);
      }
    } catch {
      // An unavailable AudioContext leaves calls silent rather than failing them.
    }
    repeatTimer = setTimeout(schedule, pattern.period * 1000);
  };
  schedule();
}

function stopToneNodes(): void {
  if (repeatTimer !== undefined) {
    clearTimeout(repeatTimer);
    repeatTimer = undefined;
  }
  for (const oscillator of liveOscillators) {
    oscillator.onended = null;
    try {
      oscillator.stop();
    } catch {
      // It had already ended.
    }
    try {
      oscillator.disconnect();
    } catch {
      // Already disconnected.
    }
  }
  for (const gain of liveGains) {
    try {
      gain.disconnect();
    } catch {
      // Already disconnected.
    }
  }
  liveOscillators.clear();
  liveGains.clear();
}

/** Switch the audible call tone; a no-op when the same tone is already playing. */
export function setCallTone(kind: CallToneKind | null): void {
  if (kind === currentKind) return;
  currentKind = kind;
  stopToneNodes();
  holdCallAudio('tone', kind !== null);
  if (kind && typeof window !== 'undefined') startTone(kind);
}

export function stopCallTone(): void {
  setCallTone(null);
}

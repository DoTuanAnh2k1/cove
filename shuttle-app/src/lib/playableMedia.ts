import { peaksFromChannelData } from './recorder';

/**
 * WebKitGTK streams `asset://` files through GStreamer and often stalls or refuses to start
 * (range requests over a custom scheme are unreliable), which is why clips played "sometimes".
 * Reading the file once and playing it from a `blob:` URL is deterministic. Big files keep the
 * streaming URL so a long video never sits whole in memory.
 */
const MAX_BLOB_BYTES = 96 * 1024 * 1024;
const KEEP = 12;

const blobs = new Map<string, string>();
const inflight = new Map<string, Promise<string>>();
const peaksCache = new Map<string, Promise<AudioShape>>();

export async function playableUrl(url: string): Promise<string> {
  if (!url || url.startsWith('blob:') || url.startsWith('data:')) return url;
  const hit = blobs.get(url);
  if (hit) {
    blobs.delete(url);
    blobs.set(url, hit);
    return hit;
  }
  let pending = inflight.get(url);
  if (!pending) {
    pending = (async () => {
      try {
        const response = await fetch(url);
        if (!response.ok) return url;
        const length = Number(response.headers.get('content-length') ?? 0);
        if (length > MAX_BLOB_BYTES) return url;
        const blob = await response.blob();
        const made = URL.createObjectURL(blob);
        blobs.set(url, made);
        // Revoking a URL a player still holds would stop it, so only trim the oldest idle ones.
        while (blobs.size > KEEP) {
          const oldest = blobs.keys().next().value as string;
          const stale = blobs.get(oldest);
          blobs.delete(oldest);
          if (stale) setTimeout(() => URL.revokeObjectURL(stale), 60_000);
        }
        return made;
      } catch {
        return url;
      } finally {
        inflight.delete(url);
      }
    })();
    inflight.set(url, pending);
  }
  return pending;
}

export interface AudioShape {
  peaks: number[];
  /** Seconds, from the decoded samples: a WebM voice note declares no length of its own. */
  duration: number;
}

const NO_SHAPE: AudioShape = { peaks: [], duration: 0 };

/** Bars and true length of an audio file, or nothing when the browser cannot decode it. */
export function audioShape(url: string, bars: number): Promise<AudioShape> {
  const key = `${bars}:${url}`;
  let cached = peaksCache.get(key);
  if (!cached) {
    cached = (async () => {
      let context: AudioContext | null = null;
      try {
        const response = await fetch(url);
        if (!response.ok) return NO_SHAPE;
        const bytes = await response.arrayBuffer();
        context = new AudioContext();
        const decoded = await context.decodeAudioData(bytes);
        const channels = Array.from({ length: decoded.numberOfChannels }, (_, i) => decoded.getChannelData(i));
        return { peaks: peaksFromChannelData(channels, bars), duration: decoded.duration };
      } catch {
        return NO_SHAPE;
      } finally {
        void context?.close().catch(() => {});
      }
    })();
    peaksCache.set(key, cached);
    if (peaksCache.size > 200) peaksCache.delete(peaksCache.keys().next().value as string);
  }
  return cached;
}

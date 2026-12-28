/**
 * Software acoustic echo cancellation for the call microphone path.
 *
 * On webviews whose getUserMedia echo canceller has no playback reference
 * (WebKitGTK's webrtcdsp needs a webrtcechoprobe that a plain getUserMedia
 * track does not get), the remote voice comes back through the speaker and
 * microphone. This keeps a timeline of the samples scheduled for playback,
 * finds the speaker-to-microphone delay, and subtracts the echo with a
 * partitioned frequency-domain adaptive filter.
 *
 * Doing nothing is always better than distorting the person's own voice, so
 * the filter engages only after one delay stays correlated for about a second
 * (headphones, or a webview that already cancels, never engage it), and a block
 * whose cancelled version is louder than the microphone is sent as recorded.
 *
 * All samples are mono float32 at 16 kHz, the same format as the call's
 * audio WebSocket.
 */

const RING_SIZE = 1 << 18; // ~16.4 s at 16 kHz
const RING_MASK = RING_SIZE - 1;

const FFT_SIZE = 512;
const BINS = FFT_SIZE / 2 + 1;
const BLOCK = 240; // 15 ms; a call frame is four blocks
const PARTITIONS = 8; // 120 ms echo tail
/** The filter starts this much before the estimated delay, so a slightly late estimate still fits. */
const DELAY_MARGIN = 80;

const DECIMATION = 4;
const LAG_STEP = 2; // decimated samples, 0.5 ms
const MAX_LAG = 4800; // decimated samples, 1.2 s of output + acoustic + input delay
const LAGS = MAX_LAG / LAG_STEP + 1;
const SEARCH_DECAY = 0.93;
const SEARCH_MIN_FRAMES = 16; // ~1 s of playback before the first decision
const LOCK_SCORE = 0.12;
const LOCKED_SEARCH_INTERVAL = 4;
const RELOCK_VOTES = 4;

const MIN_REFERENCE_ENERGY = 6e-6; // per sample, ~0.0025 RMS
/** How much of the echo path is expected to survive one block; the rest is the room changing. */
const PATH_MEMORY = 0.9995;
const INITIAL_UNCERTAINTY = 0.5;
const NEAR_SMOOTHING = 0.5;
const LEFTOVER_MARGIN = 2;
const SUPPRESSION_FLOOR = 0.05; // -26 dB

// -------------------------------------------------------------------- FFT

const BIT_REVERSE = new Uint16Array(FFT_SIZE);
const COS = new Float32Array(FFT_SIZE / 2);
const SIN = new Float32Array(FFT_SIZE / 2);
for (let i = 0, bits = Math.log2(FFT_SIZE); i < FFT_SIZE; i++) {
  let reversed = 0;
  for (let b = 0; b < bits; b++) if (i & (1 << b)) reversed |= 1 << (bits - 1 - b);
  BIT_REVERSE[i] = reversed;
}
for (let i = 0; i < FFT_SIZE / 2; i++) {
  COS[i] = Math.cos((2 * Math.PI * i) / FFT_SIZE);
  SIN[i] = Math.sin((2 * Math.PI * i) / FFT_SIZE);
}

/** In-place radix-2 FFT; swapping `re` and `im` gives the unscaled inverse. */
function fft(re: Float32Array, im: Float32Array): void {
  for (let i = 0; i < FFT_SIZE; i++) {
    const j = BIT_REVERSE[i];
    if (j > i) {
      const r = re[i];
      re[i] = re[j];
      re[j] = r;
      const m = im[i];
      im[i] = im[j];
      im[j] = m;
    }
  }
  for (let size = 2; size <= FFT_SIZE; size <<= 1) {
    const half = size >> 1;
    const step = FFT_SIZE / size;
    for (let start = 0; start < FFT_SIZE; start += size) {
      for (let k = 0; k < half; k++) {
        const c = COS[k * step];
        const s = SIN[k * step];
        const a = start + k;
        const b = a + half;
        const xr = re[b] * c + im[b] * s;
        const xi = im[b] * c - re[b] * s;
        re[b] = re[a] - xr;
        im[b] = im[a] - xi;
        re[a] += xr;
        im[a] += xi;
      }
    }
  }
}

const scratchRe = new Float32Array(FFT_SIZE);
const scratchIm = new Float32Array(FFT_SIZE);

/** Spectrum of the real signal in scratchRe, stored at `offset`. */
function forward(outRe: Float32Array, outIm: Float32Array, offset: number): void {
  scratchIm.fill(0);
  fft(scratchRe, scratchIm);
  for (let k = 0; k < BINS; k++) {
    outRe[offset + k] = scratchRe[k];
    outIm[offset + k] = scratchIm[k];
  }
}

/** Real signal of a half spectrum, left in scratchRe. */
function inverse(inRe: Float32Array, inIm: Float32Array): void {
  for (let k = 0; k < BINS; k++) {
    scratchRe[k] = inRe[k];
    scratchIm[k] = inIm[k];
  }
  for (let k = 1; k < BINS - 1; k++) {
    scratchRe[FFT_SIZE - k] = scratchRe[k];
    scratchIm[FFT_SIZE - k] = -scratchIm[k];
  }
  fft(scratchIm, scratchRe);
  for (let i = 0; i < FFT_SIZE; i++) scratchRe[i] /= FFT_SIZE;
}

function energy(samples: Float32Array): number {
  let sum = 0;
  for (let i = 0; i < samples.length; i++) sum += samples[i] * samples[i];
  return sum;
}

export class EchoCanceller {
  private readonly ring = new Float32Array(RING_SIZE);
  /** Absolute position after the last reference sample; anything later has not been played. */
  private writtenEnd: number | null = null;

  /** Speaker-to-microphone delay in samples, once one has been confirmed. */
  private delay: number | null = null;
  private readonly lagCross = new Float32Array(LAGS);
  private readonly lagReference = new Float32Array(LAGS);
  private lagMic = 0;
  private searchedFrames = 0;
  private searchSkip = 0;
  private relockVotes = 0;
  private relockLag = 0;

  private readonly weightsRe = new Float32Array(PARTITIONS * BINS);
  private readonly weightsIm = new Float32Array(PARTITIONS * BINS);
  /** Expected squared error of every weight; it sets how fast that weight still learns. */
  private readonly uncertainty = new Float32Array(PARTITIONS * BINS);
  private readonly xRe = new Float32Array(PARTITIONS * BINS);
  private readonly xIm = new Float32Array(PARTITIONS * BINS);
  private newestPartition = 0;
  private readonly nearPower = new Float32Array(BINS);

  private readonly binRe = new Float32Array(BINS);
  private readonly binIm = new Float32Array(BINS);
  private readonly errorRe = new Float32Array(BINS);
  private readonly errorIm = new Float32Array(BINS);
  private readonly echo = new Float32Array(BLOCK);
  private readonly error = new Float32Array(BLOCK);
  private subtract = 0;
  private gain = 1;

  /** Whether a real echo path has been found and is being cancelled. */
  get engaged(): boolean {
    return this.delay !== null;
  }

  /**
   * Write a remote-audio frame into the playback timeline. `startSample` is
   * the absolute 16 kHz sample position where the frame begins playing
   * (AudioContext time × 16000).
   */
  writeReference(startSample: number, samples: Float32Array): void {
    if (!samples.length) return;
    const start = Math.round(startSample);
    // Nothing plays between two frames. Without this the ring would replay what was
    // there 16 seconds ago as if the speaker had just played it.
    if (this.writtenEnd !== null && start > this.writtenEnd) {
      const gap = Math.min(start - this.writtenEnd, RING_SIZE);
      for (let i = 1; i <= gap; i++) this.ring[(start - i) & RING_MASK] = 0;
    }
    for (let i = 0; i < samples.length; i++) this.ring[(start + i) & RING_MASK] = samples[i];
    this.writtenEnd = start + samples.length;
  }

  private referenceAt(position: number): number {
    const end = this.writtenEnd;
    if (end === null || position >= end || position < end - RING_SIZE || position < 0) return 0;
    return this.ring[position & RING_MASK];
  }

  /**
   * Remove echo from one microphone frame. `endSample` is the absolute 16 kHz
   * sample position of the end of this frame in the capture timeline.
   */
  process(mic: Float32Array, endSample: number): Float32Array {
    if (!mic.length || mic.length % BLOCK !== 0 || this.writtenEnd === null) return mic;
    const end = Math.round(endSample);
    this.searchDelay(mic, end);
    if (this.delay === null) return mic;
    const output = new Float32Array(mic.length);
    const start = end - mic.length;
    for (let at = 0; at < mic.length; at += BLOCK) {
      this.processBlock(mic.subarray(at, at + BLOCK), start + at, output.subarray(at, at + BLOCK));
    }
    return output;
  }

  // ------------------------------------------------------------------ delay

  /** Accumulates the correlation of the microphone with every candidate delay of the playback. */
  private searchDelay(mic: Float32Array, end: number): void {
    if (this.delay !== null && this.searchSkip++ % LOCKED_SEARCH_INTERVAL !== 0) return;
    const count = Math.floor(mic.length / DECIMATION);
    const start = end - mic.length;
    const decimate = (from: number, length: number, read: (at: number) => number) => {
      const out = new Float32Array(length);
      let previous = 0;
      for (let i = -1; i < length; i++) {
        let sum = 0;
        for (let j = 0; j < DECIMATION; j++) sum += read(from + i * DECIMATION + j);
        // The first difference flattens speech, whose low-frequency energy would
        // otherwise correlate with any other speech.
        if (i >= 0) out[i] = sum - previous;
        previous = sum;
      }
      return out;
    };
    const micLow = decimate(0, count, (at) => (at < 0 ? mic[0] : mic[at]));
    const reference = decimate(start - MAX_LAG * DECIMATION, count + MAX_LAG, (at) =>
      this.referenceAt(at)
    );
    let window = 0;
    for (let i = MAX_LAG; i < reference.length; i++) window += reference[i] * reference[i];
    const micEnergy = energy(micLow);
    if (micEnergy / count < 1e-7 || energy(reference) / reference.length < MIN_REFERENCE_ENERGY) return;

    this.searchedFrames++;
    this.lagMic = this.lagMic * SEARCH_DECAY + micEnergy;
    let best = 0;
    let bestScore = 0;
    for (let l = 0; l < LAGS; l++) {
      const offset = MAX_LAG - l * LAG_STEP;
      if (l > 0) {
        for (let s = 0; s < LAG_STEP; s++) {
          const incoming = reference[offset + s];
          const outgoing = reference[offset + s + count];
          window += incoming * incoming - outgoing * outgoing;
        }
      }
      let cross = 0;
      for (let i = 0; i < count; i++) cross += micLow[i] * reference[offset + i];
      this.lagCross[l] = this.lagCross[l] * SEARCH_DECAY + cross;
      this.lagReference[l] = this.lagReference[l] * SEARCH_DECAY + Math.max(0, window);
      const score = this.scoreAt(l);
      if (score > bestScore) {
        bestScore = score;
        best = l;
      }
    }
    if (this.searchedFrames < SEARCH_MIN_FRAMES || bestScore < LOCK_SCORE) {
      this.relockVotes = 0;
      return;
    }
    const lag = best * LAG_STEP * DECIMATION;
    // One delay has to win several times in a row; unrelated speech moves its peak around.
    if (this.relockVotes === 0 || Math.abs(lag - this.relockLag) > 32) {
      this.relockVotes = 1;
      this.relockLag = lag;
      return;
    }
    this.relockLag = lag;
    if (++this.relockVotes < RELOCK_VOTES) return;
    const delay = Math.max(0, lag - DELAY_MARGIN);
    if (this.delay !== null) {
      const covered = lag - this.delay;
      if (covered >= 0 && covered < (PARTITIONS * BLOCK) / 2) return;
    }
    this.delay = delay;
    this.resetFilter();
  }

  private scoreAt(l: number): number {
    const reference = this.lagReference[l];
    if (reference < 1e-6 || this.lagMic <= 0) return 0;
    return (this.lagCross[l] * this.lagCross[l]) / (reference * this.lagMic);
  }

  private resetFilter(): void {
    this.weightsRe.fill(0);
    this.weightsIm.fill(0);
    this.uncertainty.fill(INITIAL_UNCERTAINTY);
    this.xRe.fill(0);
    this.xIm.fill(0);
    this.nearPower.fill(0);
    this.subtract = 0;
  }

  // ----------------------------------------------------------------- filter

  private processBlock(mic: Float32Array, micStart: number, output: Float32Array): void {
    const referenceEnd = micStart + BLOCK - (this.delay ?? 0);
    this.newestPartition = (this.newestPartition + 1) % PARTITIONS;
    let referenceEnergy = 0;
    for (let i = 0; i < FFT_SIZE; i++) {
      const sample = this.referenceAt(referenceEnd - FFT_SIZE + i);
      scratchRe[i] = sample;
      referenceEnergy += sample * sample;
    }
    forward(this.xRe, this.xIm, this.newestPartition * BINS);

    this.binRe.fill(0);
    this.binIm.fill(0);
    for (let p = 0; p < PARTITIONS; p++) {
      const x = this.partitionOffset(p);
      const w = p * BINS;
      for (let k = 0; k < BINS; k++) {
        this.binRe[k] += this.xRe[x + k] * this.weightsRe[w + k] - this.xIm[x + k] * this.weightsIm[w + k];
        this.binIm[k] += this.xRe[x + k] * this.weightsIm[w + k] + this.xIm[x + k] * this.weightsRe[w + k];
      }
    }
    inverse(this.binRe, this.binIm);
    this.echo.set(scratchRe.subarray(FFT_SIZE - BLOCK));

    let micEnergy = 0;
    let errorEnergy = 0;
    for (let i = 0; i < BLOCK; i++) {
      this.error[i] = mic[i] - this.echo[i];
      micEnergy += mic[i] * mic[i];
      errorEnergy += this.error[i] * this.error[i];
    }
    const leftover = this.learn();

    // Ramping in and out of the subtraction avoids a click at the switch.
    const previous = this.subtract;
    this.subtract = errorEnergy < micEnergy ? 1 : 0;
    // The filter knows how much echo it still leaves behind. Attenuate only while that explains
    // the output; the person's own speech is far above it.
    const playing = referenceEnergy / FFT_SIZE > MIN_REFERENCE_ENERGY;
    const target =
      playing && errorEnergy > 1e-9
        ? Math.max(SUPPRESSION_FLOOR, 1 - (LEFTOVER_MARGIN * leftover) / errorEnergy)
        : 1;
    const from = this.gain;
    this.gain += (target - this.gain) * (target < this.gain ? 0.5 : 0.3);
    for (let i = 0; i < BLOCK; i++) {
      const mix = (i + 1) / BLOCK;
      const share = previous + (this.subtract - previous) * mix;
      output[i] = (mic[i] - this.echo[i] * share) * (from + (this.gain - from) * mix);
    }
  }

  private partitionOffset(age: number): number {
    return ((this.newestPartition - age + PARTITIONS) % PARTITIONS) * BINS;
  }

  /**
   * One step of the partitioned frequency-domain Kalman filter (Enzner and Vary, "Frequency-
   * domain adaptive Kalman filter for acoustic echo control in hands-free telephones", 2006).
   * Each frequency learns as fast as its leftover echo stands out from the person's own voice,
   * so speech on both sides does not pull the filter away. Returns the energy of the echo the
   * filter still leaves in this block.
   */
  private learn(): number {
    scratchRe.fill(0);
    scratchRe.set(this.error, FFT_SIZE - BLOCK);
    forward(this.errorRe, this.errorIm, 0);
    const share = BLOCK / FFT_SIZE;
    const total = new Float32Array(BINS);
    let leftover = 0;
    for (let k = 0; k < BINS; k++) {
      let echoPower = 0;
      for (let p = 0; p < PARTITIONS; p++) {
        const x = p * BINS + k;
        const age = (this.newestPartition - p + PARTITIONS) % PARTITIONS;
        const power = this.xRe[x] * this.xRe[x] + this.xIm[x] * this.xIm[x];
        echoPower += power * this.uncertainty[age * BINS + k];
      }
      echoPower *= share;
      const errorPower = this.errorRe[k] * this.errorRe[k] + this.errorIm[k] * this.errorIm[k];
      this.nearPower[k] = this.nearPower[k] * NEAR_SMOOTHING + errorPower * (1 - NEAR_SMOOTHING);
      total[k] = echoPower + this.nearPower[k] + 1e-6;
      const mirrored = k === 0 || k === BINS - 1 ? 1 : 2;
      leftover += (mirrored * Math.min(echoPower, errorPower)) / FFT_SIZE;
    }
    for (let p = 0; p < PARTITIONS; p++) {
      const x = this.partitionOffset(p);
      const w = p * BINS;
      for (let k = 0; k < BINS; k++) {
        const xr = this.xRe[x + k];
        const xi = this.xIm[x + k];
        const step = this.uncertainty[w + k] / total[k];
        this.binRe[k] = step * (xr * this.errorRe[k] + xi * this.errorIm[k]);
        this.binIm[k] = step * (xr * this.errorIm[k] - xi * this.errorRe[k]);
        this.uncertainty[w + k] *= Math.max(0, 1 - share * step * (xr * xr + xi * xi));
      }
      // Each partition covers one block of the echo path; dropping the rest keeps the
      // circular convolution equal to the real one.
      inverse(this.binRe, this.binIm);
      scratchRe.fill(0, BLOCK);
      forward(this.binRe, this.binIm, 0);
      for (let k = 0; k < BINS; k++) {
        const re = (this.weightsRe[w + k] += this.binRe[k]);
        const im = (this.weightsIm[w + k] += this.binIm[k]);
        this.uncertainty[w + k] =
          this.uncertainty[w + k] * PATH_MEMORY * PATH_MEMORY +
          (1 - PATH_MEMORY * PATH_MEMORY) * (re * re + im * im);
      }
    }
    return leftover;
  }
}

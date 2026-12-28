import { test } from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

const result = await build({
  entryPoints: ['src/lib/echoCancel.ts'],
  bundle: true,
  platform: 'node',
  format: 'esm',
  write: false,
});
const { EchoCanceller } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`
);

const FRAME = 960;

function noiseSource(seed) {
  let state = seed >>> 0;
  return () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return (state / 4294967296) * 2 - 1;
  };
}

test('removes loudspeaker echo from a synthetic speaker-to-microphone path', () => {
  const frames = 100;
  const delay = 4000; // 250 ms playback + acoustic delay
  const tail = 300;
  const random = noiseSource(12345);
  const reference = new Float32Array(frames * FRAME);
  for (let i = 0; i < reference.length; i++) {
    const envelope = Math.sin((i / 16000) * 2 * Math.PI * 0.7) > -0.2 ? 1 : 0.05;
    reference[i] = random() * 0.12 * envelope;
  }
  const impulse = new Float32Array(tail);
  for (let k = 0; k < tail; k++) {
    impulse[k] = k === 0 ? 0.6 : 0.02 * random() * Math.exp(-k / 70);
  }

  const canceller = new EchoCanceller();
  let inputEnergy = 0;
  let outputEnergy = 0;
  for (let frame = 0; frame < frames; frame++) {
    canceller.writeReference(frame * FRAME, reference.subarray(frame * FRAME, (frame + 1) * FRAME));
    const mic = new Float32Array(FRAME);
    for (let i = 0; i < FRAME; i++) {
      const at = frame * FRAME + i;
      let sample = 0;
      for (let k = 0; k < tail; k++) {
        const index = at - delay - k;
        if (index >= 0) sample += reference[index] * impulse[k];
      }
      sample += random() * 0.001;
      mic[i] = sample;
    }
    const output = canceller.process(mic, (frame + 1) * FRAME);
    if (frame >= frames - 20) {
      for (let i = 0; i < FRAME; i++) {
        inputEnergy += mic[i] * mic[i];
        outputEnergy += output[i] * output[i];
      }
    }
  }
  const reductionDb = 10 * Math.log10(inputEnergy / (outputEnergy + 1e-12));
  assert.ok(reductionDb > 20, `expected >20 dB echo reduction, got ${reductionDb.toFixed(1)} dB`);
});

test('leaves the microphone untouched when nothing has been played', () => {
  const canceller = new EchoCanceller();
  const mic = new Float32Array(FRAME);
  for (let i = 0; i < FRAME; i++) mic[i] = Math.sin(i * 0.1) * 0.01;
  const output = canceller.process(mic, 48000);
  assert.deepEqual(Array.from(output), Array.from(mic));
});

const RATE = 16000;

/** Speech-like sound: pitch pulses or noise through moving formants, with syllables and pauses. */
function speech(seconds, seed, pitchHz) {
  const random = noiseSource(seed);
  const out = new Float32Array(seconds * RATE);
  const formants = [[500, 80], [1500, 120], [2500, 160]].map(([hz, width]) => ({ hz, width, y1: 0, y2: 0 }));
  let phase = 0;
  let level = 0;
  let target = 0;
  let pitch = pitchHz;
  let voiced = true;
  let next = 0;
  for (let i = 0; i < out.length; i++) {
    if (i >= next) {
      target = random() > 0.55 ? 0 : 0.5 + 0.5 * Math.abs(random());
      voiced = random() > -0.6;
      pitch = pitchHz * (1 + 0.25 * random());
      formants[0].hz = 450 + 250 * random();
      formants[1].hz = 1500 + 600 * random();
      formants[2].hz = 2600 + 300 * random();
      next = i + Math.round(RATE * (0.12 + 0.12 * Math.abs(random())));
    }
    level += (target - level) * 0.002;
    phase += (pitch * (1 + 0.01 * random())) / RATE;
    let source = voiced ? 0 : random() * 0.15;
    if (phase >= 1) {
      phase -= 1;
      if (voiced) source = 1;
    }
    for (const f of formants) {
      const r = Math.exp((-Math.PI * f.width) / RATE);
      const y = source * (1 - r) * 4 + 2 * r * Math.cos((2 * Math.PI * f.hz) / RATE) * f.y1 - r * r * f.y2;
      f.y2 = f.y1;
      f.y1 = y;
      out[i] += y * level;
    }
  }
  const rms = Math.sqrt(out.reduce((sum, v) => sum + v * v, 0) / out.length);
  return out.map((v) => (v * 0.07) / rms);
}

/** Runs a call and measures it from `from` seconds on; the filter learns the room before that. */
function simulate({ echo, near, seconds = 12, from = 4 }) {
  const far = speech(seconds, 8, 120);
  const voice = speech(seconds, 18, 205).map((v) => v * near);
  const random = noiseSource(100);
  const room = new Float32Array(300);
  for (let k = 0; k < room.length; k++) room[k] = k ? 0.12 * random() * Math.exp(-k / 90) : 1;
  const canceller = new EchoCanceller();
  const sums = { echo: 0, voice: 0, out: 0, error: 0 };
  let changed = 0;
  let spoken = 0;
  let cut = 0;
  const frames = Math.floor((seconds * RATE) / FRAME);
  for (let frame = 0; frame < frames; frame++) {
    const start = frame * FRAME;
    canceller.writeReference(start, far.subarray(start, start + FRAME));
    const mic = new Float32Array(FRAME);
    const echoes = new Float32Array(FRAME);
    for (let i = 0; i < FRAME; i++) {
      for (let k = 0; echo && k < room.length; k++) {
        const at = start + i - 4000 - k;
        if (at >= 0) echoes[i] += far[at] * room[k] * echo;
      }
      mic[i] = echoes[i] + voice[start + i] + random() * 0.0005;
    }
    const out = canceller.process(mic, start + FRAME);
    if (start < from * RATE) continue;
    let frameVoice = 0;
    let frameOut = 0;
    for (let i = 0; i < FRAME; i++) {
      const v = voice[start + i];
      sums.echo += echoes[i] ** 2;
      sums.error += (out[i] - v) ** 2;
      frameVoice += v * v;
      frameOut += out[i] ** 2;
      if (out[i] !== mic[i]) changed++;
    }
    sums.voice += frameVoice;
    sums.out += frameOut;
    if (frameVoice / FRAME > 1e-4) {
      spoken++;
      if (frameOut < frameVoice / 4) cut++;
    }
  }
  const db = (a, b) => 10 * Math.log10((a + 1e-12) / (b + 1e-12));
  return {
    echoReduction: db(sums.echo, sums.out),
    voiceOverEcho: db(sums.voice, sums.echo),
    voiceOverError: db(sums.voice, sums.error),
    changed,
    cutShare: spoken ? cut / spoken : 0,
    engaged: canceller.engaged,
  };
}

test('removes the echo of speech, not only of noise', () => {
  const early = simulate({ echo: 0.6, near: 0, seconds: 5, from: 2 }).echoReduction;
  assert.ok(early > 10, `got ${early.toFixed(1)} dB in seconds 2 to 5`);
  const settled = simulate({ echo: 0.6, near: 0, seconds: 14, from: 8 }).echoReduction;
  assert.ok(settled > 30, `got ${settled.toFixed(1)} dB once settled`);
});

test('with headphones the voice passes through unchanged', () => {
  const { engaged, changed } = simulate({ echo: 0, near: 1 });
  assert.equal(engaged, false);
  assert.equal(changed, 0);
});

test('when both people talk the voice gets clearer and is not cut out', () => {
  const { voiceOverEcho, voiceOverError, cutShare } = simulate({ echo: 0.5, near: 1 });
  assert.ok(voiceOverError > voiceOverEcho + 6, `${voiceOverEcho.toFixed(1)} -> ${voiceOverError.toFixed(1)} dB`);
  assert.ok(cutShare < 0.05, `${(cutShare * 100).toFixed(1)}% of spoken frames cut`);
});

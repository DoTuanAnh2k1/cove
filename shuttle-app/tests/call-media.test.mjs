import { test } from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

const result = await build({ entryPoints: ['src/lib/callMedia.ts'], bundle: true, platform: 'node', format: 'esm', write: false });
const { isKeyAccessUnit, splitAnnexBNalus, avcConfigFromSpsPps, annexBToAvcc, CaptureClock, PlaybackQueue } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`
);

test('an Annex-B access unit with an IDR NAL is a keyframe', () => {
  // 4-byte start code + IDR (type 5)
  assert.equal(isKeyAccessUnit(new Uint8Array([0, 0, 0, 1, 0x65, 0x88])), true);
});

test('an Annex-B access unit with an SPS NAL is a keyframe', () => {
  // 3-byte start code + SPS (type 7)
  assert.equal(isKeyAccessUnit(new Uint8Array([0, 0, 1, 0x67, 0x42])), true);
});

test('a P-frame or an empty buffer is not a keyframe', () => {
  assert.equal(isKeyAccessUnit(new Uint8Array([0, 0, 0, 1, 0x41, 0x9a])), false);
  assert.equal(isKeyAccessUnit(new Uint8Array([0, 0, 0, 1, 0x01, 0x00])), false);
  assert.equal(isKeyAccessUnit(new Uint8Array([])), false);
});

test('splitting Annex-B keeps NAL units and drops AUD from AVCC', () => {
  const sps = [0x67, 0x42, 0xc0, 0x1f, 0xa5];
  const pps = [0x68, 0xcb, 0x83, 0xcb, 0x20];
  const idr = [0x65, 0x88, 0x84];
  const stream = new Uint8Array([
    0, 0, 0, 1, 0x09, 0x10,
    0, 0, 0, 1, ...sps,
    0, 0, 1, ...pps,
    0, 0, 0, 1, ...idr,
  ]);
  const nalus = splitAnnexBNalus(stream);
  assert.equal(nalus.length, 4);
  assert.deepEqual(Array.from(nalus[1]), sps);
  assert.deepEqual(Array.from(nalus[2]), pps);
  const avcc = annexBToAvcc(nalus);
  assert.equal(avcc.length, 4 + sps.length + 4 + pps.length + 4 + idr.length);
  assert.deepEqual(Array.from(avcc.slice(0, 4)), [0, 0, 0, sps.length]);
  assert.deepEqual(Array.from(avcc.slice(4, 4 + sps.length)), sps);
});

test('an avcC description carries codec profile, SPS and PPS for WebKit', () => {
  const sps = new Uint8Array([0x67, 0x42, 0xc0, 0x1f, 0xa5]);
  const pps = new Uint8Array([0x68, 0xcb, 0x83]);
  const { codec, description } = avcConfigFromSpsPps(sps, pps);
  assert.equal(codec, 'avc1.42C01F');
  assert.equal(description.length, 11 + sps.length + pps.length);
  assert.deepEqual(Array.from(description.slice(0, 8)), [1, 0x42, 0xc0, 0x1f, 0xff, 0xe1, 0, sps.length]);
  assert.deepEqual(Array.from(description.slice(8, 8 + sps.length)), Array.from(sps));
  assert.equal(description[8 + sps.length], 1);
  assert.equal(description[8 + sps.length + 1], 0);
  assert.equal(description[8 + sps.length + 2], pps.length);
});

test('the capture clock finds its place again after the page dropped microphone buffers', () => {
  const clock = new CaptureClock();
  let now = 0;
  let end = 0;
  for (let i = 0; i < 40; i++) {
    now += 1024;
    if (i === 10) now += 3 * 1024;
    end = clock.advance(now, 1024);
  }
  assert.ok(Math.abs(end - now) <= 256, `off by ${end - now} samples`);
});

test('callbacks that only run late do not move the capture clock', () => {
  const clock = new CaptureClock();
  let captured = 0;
  for (let i = 0; i < 64; i++) {
    captured += 1024;
    const late = i % 4 === 0 ? 0 : (i % 4) * 700;
    assert.equal(clock.advance(captured + late, 1024), captured);
  }
});

test('remote audio never overlaps, even when a backlog arrives at once', () => {
  const queue = new PlaybackQueue();
  const starts = [];
  for (let i = 0; i < 30; i++) {
    const at = queue.schedule(1, 0.06);
    if (at !== null) starts.push(at);
  }
  assert.ok(starts.length < 30, 'a backlog is dropped, not queued without limit');
  for (let i = 1; i < starts.length; i++) assert.ok(starts[i] - starts[i - 1] > 0.0599);
  assert.ok(starts.at(-1) - 1 < 0.6);
  const later = queue.schedule(1.5, 0.06);
  assert.ok(later >= starts.at(-1) + 0.0599, 'playback resumes after what is already queued');
});

test('remote audio restarts with a small lead after a gap', () => {
  const queue = new PlaybackQueue();
  queue.schedule(0, 0.06);
  const at = queue.schedule(5, 0.06);
  assert.ok(at > 5 && at < 5.2);
});

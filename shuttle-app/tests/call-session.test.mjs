import { test } from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

const result = await build({ entryPoints: ['src/lib/callSession.ts'], bundle: true, platform: 'node', format: 'esm', write: false });
const { NO_CALL, applyCallEvent, callRequested, dismissCall, takeIncoming } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`
);

const call = (extra = {}) => ({
  call_id: 'c1',
  conversation_id: 'chat-1',
  account_id: 'acc-a',
  direction: 'outbound',
  mode: 'audio',
  status: 'ringing',
  remote_name: 'Bob',
  ...extra,
});
const media = 'ws://127.0.0.1:1/shuttle/call/media';
const run = (session, ...events) =>
  events.reduce((state, [kind, payload, now]) => applyCallEvent(state, kind, payload, now ?? 0), session);

test('ending a call closes its media at once and keeps the duration', () => {
  const s = run(
    NO_CALL,
    ['call.connected', call({ status: 'connected', media_url: media }), 1000],
    ['call.ended', call({ status: 'ended' }), 61000]
  );
  assert.equal(s.active.media_url, null);
  assert.deepEqual([s.connectedAt, s.endedAt, s.endedStatus], [1000, 61000, 'ended']);
  assert.deepEqual(dismissCall(s), NO_CALL);
});

test('a start reply that lands after the events does not take them back', () => {
  const live = run(NO_CALL, ['call.connected', call({ status: 'connected', media_url: media }), 5]);
  assert.equal(callRequested(live, call(), 9), live);
  const failed = run(NO_CALL, ['call.ringing', call()], ['call.error', call({ status: 'error', message: 'no' }), 3]);
  assert.equal(callRequested(failed, call(), 9).endedAt, 3);
});

test('an accept reply that lands after connecting keeps the call connected', () => {
  const ring = call({ direction: 'inbound' });
  let s = takeIncoming(run(NO_CALL, ['call.ringing', ring]), ring);
  assert.equal(s.incoming, null);
  s = run(s, ['call.connected', { ...ring, status: 'connected', media_url: media }, 7]);
  s = callRequested(s, { ...ring, status: 'connecting' }, 8);
  assert.equal(s.active.status, 'connected');
  assert.equal(s.connectedAt, 7);
});

test('a waiting call that rings again keeps waiting', () => {
  const ring = call({ direction: 'inbound' });
  const s = run(NO_CALL, ['call.ringing', ring], ['call.ringing', ring]);
  assert.equal(s.active, null);
  assert.equal(s.incoming.call_id, 'c1');
});

test('the end of an earlier call in the same chat leaves the new call alone', () => {
  const s = run(NO_CALL, ['call.ringing', call({ call_id: 'c2' })]);
  assert.equal(run(s, ['call.ended', call({ call_id: 'c1' }), 5]), s);
  assert.equal(run(s, ['call.ended', call({ call_id: 'c2', account_id: 'acc-b' }), 5]), s);
  assert.equal(run(s, ['call.error', call({ call_id: '', status: 'error' }), 5]).endedAt, 5);
});

test('nothing revives a call that ended', () => {
  const s = run(NO_CALL, ['call.ringing', call()], ['call.ended', call({ status: 'missed' }), 5]);
  const late = run(s, ['call.connected', call({ status: 'connected', media_url: media }), 6], ['call.ended', call(), 7]);
  assert.equal(late.active.media_url, null);
  assert.deepEqual([late.endedAt, late.endedStatus, late.connectedAt], [5, 'missed', null]);
});

test('rejecting a second caller does not touch the running call', () => {
  const ring = call({ call_id: 'c9', conversation_id: 'chat-9', direction: 'inbound' });
  const s = run(
    NO_CALL,
    ['call.connected', call({ status: 'connected', media_url: media }), 1],
    ['call.ringing', ring],
    ['call.ended', { ...ring, status: 'rejected' }, 2]
  );
  assert.equal(s.incoming, null);
  assert.equal(s.active.media_url, media);
  assert.equal(s.endedAt, null);
});

test('later events keep the media address and name they leave out', () => {
  const s = run(
    NO_CALL,
    ['call.ringing', call({ media_url: media })],
    ['call.connected', call({ status: 'connected', remote_name: null }), 2]
  );
  assert.equal(s.active.media_url, media);
  assert.equal(s.active.remote_name, 'Bob');
});

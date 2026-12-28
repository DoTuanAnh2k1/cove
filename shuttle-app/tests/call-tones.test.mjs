import { test } from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

const result = await build({
  entryPoints: ['src/lib/callTones.ts'],
  bundle: true,
  platform: 'node',
  format: 'esm',
  write: false,
});
const { CALL_TONE_PATTERNS, callToneKind } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`
);

test('an outbound ring or connecting call plays the outgoing calling tone', () => {
  assert.equal(callToneKind({ direction: 'outbound', status: 'ringing' }), 'outgoing');
  assert.equal(callToneKind({ direction: 'outbound', status: 'connecting' }), 'outgoing');
});

test('a ringing inbound call plays the distinct incoming ring tone', () => {
  assert.equal(callToneKind({ direction: 'inbound', status: 'ringing' }), 'incoming');
});

test('answered, connected and absent calls are silent', () => {
  assert.equal(callToneKind({ direction: 'inbound', status: 'connecting' }), null);
  assert.equal(callToneKind({ direction: 'outbound', status: 'connected' }), null);
  assert.equal(callToneKind({ direction: 'inbound', status: 'connected' }), null);
  assert.equal(callToneKind({ direction: 'outbound', status: 'ended' }), null);
  assert.equal(callToneKind(null), null);
  assert.equal(callToneKind({}), null);
});

test('incoming ringing and outgoing calling have different tones and rhythms', () => {
  const incoming = CALL_TONE_PATTERNS.incoming;
  const outgoing = CALL_TONE_PATTERNS.outgoing;
  assert.notEqual(incoming.period, outgoing.period);
  assert.ok(incoming.bursts.length > 1);
  assert.equal(outgoing.bursts.length, 1);
  assert.notDeepEqual(
    incoming.bursts.map((burst) => burst.frequencies),
    outgoing.bursts.map((burst) => burst.frequencies)
  );
});

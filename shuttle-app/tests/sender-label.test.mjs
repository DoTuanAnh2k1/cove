import { test } from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

const result = await build({
  entryPoints: ['src/lib/senderIdentity.ts'],
  bundle: true,
  platform: 'node',
  format: 'esm',
  alias: { '$lib': './src/lib' },
  write: false,
});
const { senderLabel } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`
);

test('an id that is not a phone number is never shown as one', () => {
  assert.equal(senderLabel({ sender_id: '3f2b8c1e-94aa-4d10-8d5e-1c2f3a4b5c6d' }), 'Group member');
  assert.equal(senderLabel({ sender_id: '3f2b8c1e-94aa', sender_name: 'An' }), 'An');
});

test('a phone number still is', () => {
  assert.equal(senderLabel({ sender_id: '84912345678@s.whatsapp.net' }), '+8 49123 45678');
});

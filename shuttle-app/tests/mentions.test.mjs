import { test } from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

const result = await build({
  entryPoints: ['src/lib/mentions.ts'],
  bundle: true,
  platform: 'node',
  format: 'esm',
  write: false,
  alias: { $lib: './src/lib' },
});
const { mentionSegments } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`
);

/** Flat "text|segment" form, so the assertion reads as what the person sees. */
const flat = (segments) =>
  segments.map((s) => ('mention' in s ? `[${s.mention}]` : s.text)).join('');

const resolver = { names: new Map([['628111111111', 'Sarah Chen']]), selfUser: '628100000001' };
const message = (mentions) => ({ metadata: { mentions } });

test('a resolved mention keeps its leading @ and the name', () => {
  const segments = mentionSegments(
    message([{ token: '628111111111', jid: '628111111111@s.whatsapp.net' }]),
    'hey @628111111111 look',
    resolver
  );
  assert.equal(flat(segments), 'hey [@Sarah Chen] look');
});

test('a name that already starts with @ is never doubled', () => {
  const segments = mentionSegments(
    message([{ token: '628111111111', jid: '628111111111@s.whatsapp.net' }]),
    '@628111111111 is late',
    { names: new Map([['628111111111', '@Sarah']]), selfUser: '' }
  );
  assert.equal(flat(segments), '[@Sarah] is late');
});

test('a mention of this account reads as @You', () => {
  const segments = mentionSegments(
    message([{ token: '628100000001', jid: '628100000001@s.whatsapp.net', self: true }]),
    '@628100000001 ping',
    resolver
  );
  assert.equal(flat(segments), '[@You] ping');
});

test('a mention with no known name keeps the number it was written with', () => {
  const segments = mentionSegments(
    message([]),
    '@628999999999 ping',
    resolver
  );
  assert.equal(flat(segments), '[@+62 89999 99999] ping');
  assert.ok(segments[0].mention.startsWith('@'));
});

test('plain text and email addresses are left alone', () => {
  assert.equal(flat(mentionSegments(message([]), 'no mentions here', resolver)), 'no mentions here');
  assert.equal(flat(mentionSegments(message([]), 'mail me at a@628111111111.x', resolver)), 'mail me at a@628111111111.x');
});

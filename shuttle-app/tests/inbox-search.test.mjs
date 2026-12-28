import { test } from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

const result = await build({ entryPoints: ['src/lib/inboxSearch.ts'], bundle: true, platform: 'node', format: 'esm', write: false });
const { mergeHits, matchSnippet } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`
);

const hit = (id, day, typo = false, body = id) => ({
  message: { id, body, timestamp: `2026-01-${String(day).padStart(2, '0')}T10:00:00Z` },
  typo,
});
const ids = (hits) => hits.map((h) => h.message.id);

test('results that arrive later take their place by date', () => {
  const first = mergeHits([], [hit('a9', 9), hit('a3', 3)]);
  assert.deepEqual(ids(mergeHits(first, [hit('b5', 5), hit('b1', 1)])), ['a9', 'b5', 'a3', 'b1']);
});

test('near-miss spellings stay below real matches, however new', () => {
  const shown = mergeHits([], [hit('slip', 20, true), hit('old', 1)]);
  assert.deepEqual(ids(shown), ['old', 'slip']);
  assert.deepEqual(ids(mergeHits(shown, [hit('older', 1), hit('mid', 5)])).at(-1), 'slip');
});

test('a message found again is not listed twice and shows its latest copy', () => {
  const shown = mergeHits([hit('a', 2, false, 'short')], [hit('a', 2, false, 'full text'), hit('b', 1)]);
  assert.deepEqual(ids(shown), ['a', 'b']);
  assert.equal(shown[0].message.body, 'full text');
});

test('only the newest hundred are kept, whatever order they arrive in', () => {
  const at = (n) => ({ message: { id: `m${n}`, body: '', timestamp: new Date(n * 1000).toISOString() }, typo: false });
  const old = Array.from({ length: 80 }, (_, i) => at(i));
  const recent = Array.from({ length: 80 }, (_, i) => at(i + 80));
  const shown = mergeHits(mergeHits([], old), recent);
  assert.equal(shown.length, 100);
  assert.equal(shown[0].message.id, 'm159');
  assert.equal(shown.at(-1).message.id, 'm60');
});

test('the snippet shows the match, or the first word that matched', () => {
  const text = `${'x '.repeat(100)}flat for rent in Riyadh`;
  assert.match(matchSnippet(text, 'rent in'), /rent in Riyadh/);
  assert.match(matchSnippet(text, 'riyadh flat'), /Riyadh/);
  assert.equal(matchSnippet('A typo match', 'tpyo'), 'A typo match');
});

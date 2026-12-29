import assert from 'node:assert/strict';
import { test } from 'node:test';
import { build } from 'esbuild';

const result = await build({ entryPoints: ['src/lib/settingsSearch.ts'], bundle: true, platform: 'node', format: 'esm', write: false });
const { searchSettings } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`
);

test('finds a setting by its name, wherever it lives', () => {
  assert.deepEqual(searchSettings('undo send')[0], { tab: 'email', label: 'Undo send', terms: 'delay unsend recall' });
});

test('finds a setting by a word people use for it', () => {
  assert.equal(searchSettings('openrouter')[0].tab, 'integrations');
  assert.equal(searchSettings('telemetry')[0].tab, 'privacy');
});

test('puts name matches before related words', () => {
  const labels = searchSettings('account').map((s) => s.label);
  assert.ok(labels.indexOf('Remove account') < labels.indexOf('Mute notifications'));
});

test('every typed word must match, and an empty search lists nothing', () => {
  assert.deepEqual(searchSettings('undo zebra'), []);
  assert.deepEqual(searchSettings('   '), []);
});

test('punctuation in a name does not hide it', () => {
  assert.equal(searchSettings('auto-download')[0].label, 'Auto-download');
});

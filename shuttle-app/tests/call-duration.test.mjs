import { test } from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

const result = await build({
  entryPoints: ['src/lib/callDuration.ts'],
  bundle: true,
  platform: 'node',
  format: 'esm',
  write: false,
});
const { formatCallDuration, callDurationSeconds } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`
);

test('formats call durations as minutes and seconds, with hours when needed', () => {
  assert.equal(formatCallDuration(0), '0:00');
  assert.equal(formatCallDuration(5), '0:05');
  assert.equal(formatCallDuration(65), '1:05');
  assert.equal(formatCallDuration(3600), '1:00:00');
  assert.equal(formatCallDuration(3661), '1:01:01');
});

test('duration counts from connection and freezes at the end time', () => {
  const connected = 1_000_000;
  assert.equal(callDurationSeconds(connected, null, connected + 12_900), 12);
  assert.equal(callDurationSeconds(connected, connected + 42_400, connected + 100_000), 42);
  assert.equal(callDurationSeconds(null, connected + 1000, connected + 2000), null);
});

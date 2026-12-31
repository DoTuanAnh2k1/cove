import { test } from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

const result = await build({ entryPoints: ['src/lib/chatBackground.ts'], bundle: true, platform: 'node', format: 'esm', write: false });
const { chatLook, ownLook, fitWithin, textOn, lookStyle } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`
);
const plain = { backdrop: [], incoming: [], incomingText: null };
const theme = { color: '#ff0000', end: '#00ff00', picture: '/theme.jpg' };

test('a background chosen here wins over the one from the network', () => {
  const look = chatLook({ theme, background: { color: '#0000ff', end: '', picture: '' } });
  assert.deepEqual(look, { color: '#0000ff', end: '#0000ff', picture: null, ...plain });
});

test('without a chosen one the network look shows, and false means none', () => {
  assert.deepEqual(chatLook({ theme, background: false }), { ...theme, ...plain });
  assert.equal(chatLook({ theme: false, background: false }), null);
  assert.equal(ownLook({ theme }), null);
  assert.equal(chatLook(undefined), null);
});

test('only a plain hex colour is used', () => {
  assert.equal(chatLook({ background: { color: 'red;}', end: 'x', picture: '' } }), null);
});

test('a large picture shrinks and a small one stays', () => {
  assert.deepEqual(fitWithin(3600, 1800), [1800, 900]);
  assert.deepEqual(fitWithin(300, 200), [300, 200]);
});

test('bubble text stays readable on any theme', () => {
  assert.equal(textOn('#1ae6ff'), '#0b0f1b');
  for (const c of ['#ff5ca1', '#a033ff', '#0084ff', '#8b6cf6']) assert.equal(textOn(c), '#ffffff', c);
});

test('a full theme becomes style variables, and nothing but colours gets in', () => {
  const look = chatLook({ theme: { color: '#1ae6ff', end: '#1ae6ff', picture: '', backdrop: ['#4422cc', 'red;}', '#110055'], incoming: ['#1a0e40'], incoming_text: '#ffffff' } });
  const css = lookStyle(look);
  assert.match(css, /--backdrop: linear-gradient\(#4422cc, #110055\);/);
  assert.match(css, /--on-theme: #0b0f1b;/);
  assert.match(css, /--on-incoming: #ffffff;/);
  assert.equal(lookStyle(null), '');
});

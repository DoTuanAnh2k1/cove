import { test } from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

const result = await build({
  entryPoints: ['src/lib/panelHotkey.ts'],
  bundle: true,
  platform: 'node',
  format: 'esm',
  write: false,
});
const { hotkeyFromEvent, hotkeyLabel } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`
);

const press = (code, mods = {}) =>
  hotkeyFromEvent({ code, ctrlKey: false, altKey: false, metaKey: false, shiftKey: false, ...mods });

test('a pressed combination becomes the name GNOME uses', () => {
  assert.equal(press('Backquote', { ctrlKey: true }), '<Control>grave');
  assert.equal(press('Space', { altKey: true }), '<Alt>space');
  assert.equal(press('KeyM', { ctrlKey: true, shiftKey: true }), '<Control><Shift>m');
});

test('a key alone, Shift alone or a bare modifier is not a shortcut', () => {
  assert.equal(press('KeyA'), null);
  assert.equal(press('KeyA', { shiftKey: true }), null);
  assert.equal(press('ControlLeft', { ctrlKey: true }), null);
});

test('labels read like the keys on the keyboard', () => {
  assert.equal(hotkeyLabel('<Control>grave'), 'Ctrl + `');
  assert.equal(hotkeyLabel('<Alt>space'), 'Alt + Space');
});

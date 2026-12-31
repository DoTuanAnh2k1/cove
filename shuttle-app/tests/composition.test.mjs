import { test } from 'node:test';
import assert from 'node:assert/strict';
import { build } from 'esbuild';

const result = await build({ entryPoints: ['src/lib/composition.ts'], bundle: true, platform: 'node', format: 'esm', write: false });
const { dropRepeatedCommit } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].text).toString('base64')}`
);

function box() {
  const target = new EventTarget();
  let clock = 0;
  const stop = dropRepeatedCommit(target, () => clock);
  const fire = (type, fields = {}) => {
    const event = Object.assign(new Event(type, { cancelable: true }), fields);
    target.dispatchEvent(event);
    return !event.defaultPrevented;
  };
  return {
    stop,
    wait: (ms) => (clock += ms),
    compose: (data) => {
      fire('compositionstart');
      const kept = fire('beforeinput', { inputType: 'insertFromComposition', data });
      fire('compositionend', { data });
      return kept;
    },
    commit: (data, inputType = 'insertFromComposition') => fire('beforeinput', { inputType, data }),
  };
}

test('the second copy of a word the window confirmed is dropped', () => {
  const b = box();
  assert.equal(b.compose('hello'), true);
  b.wait(5);
  assert.equal(b.commit('hello'), false);
});

test('the same word typed again on purpose stays', () => {
  const b = box();
  b.compose('ha');
  b.wait(5);
  assert.equal(b.compose('ha'), true);
  b.wait(200);
  assert.equal(b.commit('ha'), true);
});

test('other text right after a word stays', () => {
  const b = box();
  b.compose('hello');
  assert.equal(b.commit('there'), true);
  assert.equal(b.commit('hello', 'insertText'), true);
  assert.equal(b.commit('hello', 'insertFromPaste'), true);
});

test('nothing is watched after it stops', () => {
  const b = box();
  b.compose('hello');
  b.stop();
  assert.equal(b.commit('hello'), true);
});

/** WebKitGTK confirms a half-composed word when the window loses the focus, and the input method
 *  then commits the same word once more. This drops the second copy, which arrives outside any
 *  composition and right after the first. */
export function dropRepeatedCommit(target: EventTarget, now: () => number = () => performance.now()): () => void {
  let composing = false;
  let last = '';
  let endedAt = -Infinity;
  const start = () => (composing = true);
  const end = (e: Event) => {
    composing = false;
    last = (e as CompositionEvent).data;
    endedAt = now();
  };
  const before = (e: Event) => {
    const { inputType, data } = e as InputEvent;
    if (inputType !== 'insertFromComposition' || composing || !data) return;
    if (data === last && now() - endedAt < 60) e.preventDefault();
  };
  target.addEventListener('compositionstart', start, { capture: true });
  target.addEventListener('compositionend', end, { capture: true });
  target.addEventListener('beforeinput', before, { capture: true });
  return () => {
    target.removeEventListener('compositionstart', start, { capture: true });
    target.removeEventListener('compositionend', end, { capture: true });
    target.removeEventListener('beforeinput', before, { capture: true });
  };
}

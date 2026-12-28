/**
 * Svelte action: click-and-drag a horizontally scrolling row with a mouse.
 * Touch already pans natively (`touch-action: pan-x`), so only mouse and pen
 * pointers are handled. A drag past a small threshold scrolls the row and
 * swallows the click that would otherwise follow, so buttons inside still work.
 */
export function dragScroll(node: HTMLElement) {
  const THRESHOLD = 5;
  let startX = 0;
  let startLeft = 0;
  let pointerId: number | null = null;
  let dragging = false;

  function down(e: PointerEvent) {
    if (e.pointerType === 'touch' || e.button !== 0) return;
    if (node.scrollWidth <= node.clientWidth) return;
    pointerId = e.pointerId;
    startX = e.clientX;
    startLeft = node.scrollLeft;
    dragging = false;
  }

  function move(e: PointerEvent) {
    if (e.pointerId !== pointerId) return;
    const dx = e.clientX - startX;
    if (!dragging) {
      if (Math.abs(dx) < THRESHOLD) return;
      dragging = true;
      node.setPointerCapture(e.pointerId);
      node.style.cursor = 'grabbing';
    }
    node.scrollLeft = startLeft - dx;
  }

  function end(e: PointerEvent) {
    if (e.pointerId !== pointerId) return;
    pointerId = null;
    if (dragging) {
      node.style.cursor = '';
      if (node.hasPointerCapture(e.pointerId)) node.releasePointerCapture(e.pointerId);
    }
  }

  function click(e: MouseEvent) {
    if (!dragging) return;
    dragging = false;
    e.preventDefault();
    e.stopPropagation();
  }

  node.addEventListener('pointerdown', down);
  node.addEventListener('pointermove', move);
  node.addEventListener('pointerup', end);
  node.addEventListener('pointercancel', end);
  node.addEventListener('click', click, true);
  return {
    destroy() {
      node.removeEventListener('pointerdown', down);
      node.removeEventListener('pointermove', move);
      node.removeEventListener('pointerup', end);
      node.removeEventListener('pointercancel', end);
      node.removeEventListener('click', click, true);
    }
  };
}

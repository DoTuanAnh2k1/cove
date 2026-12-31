import { setViewerWide } from '$lib/api';

let wide = false;
let restore: ReturnType<typeof setTimeout> | undefined;

/** While the viewer covers the screen, the chat behind it must keep its narrow layout. */
export const viewerIsWide = () => wide;

/**
 * The chat behind keeps its width and is not drawn, so growing the window lays out the picture
 * alone. It comes back once the window has its own size again.
 */
export function spreadViewer(on: boolean) {
  if (wide === on) return;
  wide = on;
  clearTimeout(restore);
  const root = document.documentElement;
  if (on) {
    if (!root.classList.contains('viewer-wide')) root.style.setProperty('--panel-width', `${window.innerWidth}px`);
    root.classList.add('viewer-wide');
  } else {
    const back = () => {
      clearTimeout(restore);
      window.removeEventListener('resize', back);
      if (!wide) root.classList.remove('viewer-wide');
    };
    window.addEventListener('resize', back);
    restore = setTimeout(back, 250);
  }
  void setViewerWide(on).catch(() => {});
}

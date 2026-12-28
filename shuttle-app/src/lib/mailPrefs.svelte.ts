/** Email privacy and sending choices, shared by the mail cards, the composer and the page. */
import { SvelteSet } from 'svelte/reactivity';
import { emailImagesAllowed } from './email';
import type { Message } from './types';

export const mailPrefs = $state({
  remoteImages: false,
  imageSenders: [] as string[],
  undoSeconds: 5,
  /** Set by the page, which owns the saved config. */
  onallowsender: null as ((address: string) => void) | null,
});

/** Messages whose images the person asked to see, for as long as the window lives. */
export const shownImages = new SvelteSet<string>();

export function imagesAllowed(msg: Message): boolean {
  return shownImages.has(msg.id) || emailImagesAllowed(msg, mailPrefs.remoteImages, mailPrefs.imageSenders);
}

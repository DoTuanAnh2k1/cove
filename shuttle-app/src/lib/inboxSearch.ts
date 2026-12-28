import type { SearchMessageHit } from './types';

/** How many results the list shows; the core stops reading at the same numbers. */
const MAX_HITS = 100;
const MAX_TYPO_HITS = 20;

/**
 * Add newly found messages to the ones already shown. Real matches come first and near-miss
 * spellings after them, each newest first. A message found twice (on this device, then again
 * after the mail server answered) keeps its latest copy.
 */
export function mergeHits(shown: SearchMessageHit[], found: SearchMessageHit[]): SearchMessageHit[] {
  if (!found.length) return shown;
  const byId = new Map([...shown, ...found].map((hit) => [hit.message.id, hit]));
  const newest = [...byId.values()].sort(
    (a, b) => Date.parse(b.message.timestamp) - Date.parse(a.message.timestamp)
  );
  return [
    ...newest.filter((hit) => !hit.typo).slice(0, MAX_HITS),
    ...newest.filter((hit) => hit.typo).slice(0, MAX_TYPO_HITS),
  ];
}

/** Part of `text` around the first place the query, or else one of its words, appears. */
export function matchSnippet(text: string, query: string): string {
  const lower = text.toLowerCase();
  const phrase = query.trim().toLowerCase();
  const places = [phrase, ...phrase.split(/\s+/)].map((part) => lower.indexOf(part));
  const match = places.find((at) => at >= 0) ?? 0;
  const start = Math.max(0, match - 28);
  const end = start + 96;
  return `${start ? '…' : ''}${text.slice(start, end)}${text.length > end ? '…' : ''}`;
}

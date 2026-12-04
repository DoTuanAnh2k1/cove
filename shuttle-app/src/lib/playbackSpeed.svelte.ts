/**
 * The playback speed shared by every voice note and audio message. Changing it on one clip
 * changes it for the next, and the choice survives a restart (one small localStorage key,
 * every access guarded).
 */
export const SPEEDS = [1, 1.5, 2, 3, 4] as const;

const KEY = 'shuttle.playback-speed';

function load(): number {
  try {
    const value = Number(localStorage.getItem(KEY));
    return SPEEDS.includes(value as (typeof SPEEDS)[number]) ? value : 1;
  } catch {
    return 1;
  }
}

export const playback = $state({ speed: load() });

export function setSpeed(speed: number): void {
  if (!SPEEDS.includes(speed as (typeof SPEEDS)[number])) return;
  playback.speed = speed;
  try {
    localStorage.setItem(KEY, String(speed));
  } catch {
    // The speed still applies for this session.
  }
}

export function nextSpeed(current: number): number {
  const at = SPEEDS.indexOf(current as (typeof SPEEDS)[number]);
  return SPEEDS[(at + 1) % SPEEDS.length];
}

export function speedLabel(speed: number): string {
  return `${speed}×`;
}

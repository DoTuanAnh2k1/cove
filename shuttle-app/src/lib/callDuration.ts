/** Formats an active or finished call duration as m:ss (or h:mm:ss past an hour). */
export function formatCallDuration(totalSeconds: number): string {
  const seconds = Math.max(0, Math.floor(totalSeconds));
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  const rest = seconds % 60;
  const two = (value: number) => String(value).padStart(2, '0');
  return hours > 0 ? `${hours}:${two(minutes)}:${two(rest)}` : `${minutes}:${two(rest)}`;
}

/** Whole seconds between a connected timestamp and now (or the end timestamp). */
export function callDurationSeconds(
  connectedAt: number | null | undefined,
  endedAt: number | null | undefined,
  now: number
): number | null {
  if (connectedAt == null) return null;
  const end = endedAt ?? now;
  return Math.max(0, Math.floor((end - connectedAt) / 1000));
}

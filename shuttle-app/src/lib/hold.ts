/** Work the page would lose if the hidden window were unloaded: a login, a recording, unsent files. */
import { holdWindow } from './api';

const reasons = new Set<string>();

export function hold(reason: string, active: boolean): void {
  const before = reasons.size > 0;
  if (active) reasons.add(reason);
  else reasons.delete(reason);
  const now = reasons.size > 0;
  if (now !== before) void holdWindow(now).catch(() => {});
}

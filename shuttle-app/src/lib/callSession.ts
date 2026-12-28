/**
 * What the window shows about calls, as one state changed only by the functions below.
 * Core events and the replies of start/accept requests arrive in any order; each function
 * gives the same result whichever came first.
 */
import type { CallState } from './types';

export interface CallSession {
  /** The call in the panel: placed, answered, or just ended. */
  active: CallState | null;
  /** An inbound call waiting to be answered or rejected. */
  incoming: CallState | null;
  /** When the active call connected (ms), for the live and final duration. */
  connectedAt: number | null;
  /** When the active call ended; non-null keeps the summary up for a while. */
  endedAt: number | null;
  endedStatus: string | null;
}

export const NO_CALL: CallSession = {
  active: null,
  incoming: null,
  connectedAt: null,
  endedAt: null,
  endedStatus: null,
};

function sameCall(a: CallState | null, b: CallState | null | undefined): boolean {
  return !!a && !!b && a.account_id === b.account_id && a.call_id === b.call_id;
}

/** Put a call in the panel. Newer facts win, but a known media address or name is kept. */
function show(session: CallSession, call: CallState, now: number): CallSession {
  const incoming = sameCall(session.incoming, call) ? null : session.incoming;
  const connected = call.status === 'connected';
  if (!sameCall(session.active, call)) {
    return { ...NO_CALL, incoming, active: call, connectedAt: connected ? now : null };
  }
  if (session.endedAt !== null) return { ...session, incoming };
  return {
    ...session,
    incoming,
    active: {
      ...call,
      media_url: call.media_url ?? session.active?.media_url,
      remote_name: call.remote_name ?? session.active?.remote_name,
    },
    connectedAt: session.connectedAt ?? (connected ? now : null),
  };
}

/** The reply of a start or accept request. Events may have told more about the call already. */
export function callRequested(session: CallSession, call: CallState, now: number): CallSession {
  return sameCall(session.active, call) ? session : show(session, call, now);
}

export function takeIncoming(session: CallSession, call: CallState): CallSession {
  return sameCall(session.incoming, call) ? { ...session, incoming: null } : session;
}

export function dismissCall(session: CallSession): CallSession {
  return { ...NO_CALL, incoming: session.incoming };
}

export function applyCallEvent(
  session: CallSession,
  kind: string,
  call: CallState,
  now: number
): CallSession {
  if (kind === 'call.ringing' || kind === 'call.connected') {
    if (call.direction === 'inbound' && call.status === 'ringing') {
      return sameCall(session.active, call) ? session : { ...session, incoming: call };
    }
    return show(session, call, now);
  }
  if (kind !== 'call.ended' && kind !== 'call.error') return session;
  if (sameCall(session.incoming, call)) return { ...session, incoming: null };
  const active = session.active;
  // Only an event that names no call (a start that failed early) is matched by its chat, or a
  // late end of an earlier call would close the new one.
  const mine =
    !!active &&
    active.account_id === call.account_id &&
    (call.call_id
      ? call.call_id === active.call_id
      : !!call.conversation_id && call.conversation_id === active.conversation_id);
  if (!mine || session.endedAt !== null) return session;
  const status = call.status || (kind === 'call.error' ? 'error' : 'ended');
  return {
    ...session,
    // Without its media address the panel closes the microphone, camera and screen at once.
    active: { ...active, status, media_url: null, message: call.message ?? active.message ?? null },
    endedAt: now,
    endedStatus: status,
  };
}

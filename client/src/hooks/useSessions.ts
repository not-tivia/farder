import { useCallback, useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import type { SessionInfo } from "../lib/tauri-bridge";

/** Fired (detail: { serverId }) when a session on that server was made, changed or ended. */
export const SESSIONS_CHANGED = "farder:sessions-changed";

// The last list per server, so the event handler can tell whether an ended session was one this person made.
const lastKnown = new Map<string, SessionInfo[]>();
export function knownSession(serverId: string, sessionId: number): SessionInfo | undefined {
  return lastKnown.get(serverId)?.find((s) => s.id === sessionId);
}

/**
 * The open temporary sessions on a server (docs/modules/sessions.md), re-read when one is made, changed or
 * ended. A temporary member sees only their own one.
 */
export function useSessions(serverId: string | null): { sessions: SessionInfo[]; refresh: () => void } {
  const [sessions, setSessions] = useState<SessionInfo[]>([]);
  const refresh = useCallback(() => {
    if (!serverId) { setSessions([]); return; }
    api.listSessions(serverId)
      .then((s) => { lastKnown.set(serverId, s); setSessions(s); })
      .catch(() => setSessions([])); // an older server without sessions: none
  }, [serverId]);
  useEffect(() => {
    refresh();
    const on = (e: Event) => {
      const id = (e as CustomEvent<{ serverId: string }>).detail?.serverId;
      if (!id || id === serverId) refresh();
    };
    window.addEventListener(SESSIONS_CHANGED, on);
    return () => window.removeEventListener(SESSIONS_CHANGED, on);
  }, [serverId, refresh]);
  return { sessions, refresh };
}

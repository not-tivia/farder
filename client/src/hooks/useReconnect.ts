import { useEffect, useRef } from "react";
import { useApp, useActiveServerId } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { connectOnce } from "../lib/connectOnce";
import { selectServer } from "../lib/selectServer";

const ACTIVE_RETRY_MS = 3000;
/** The one on screen, once it has been away for a minute: a relay counts connections per address, and this address may be shared. */
const ACTIVE_SLOW_MS = 10000;
const QUICK_TRIES = 20;
const MAX_RETRY_MS = 30000;

/**
 * Brings back EVERY server whose connection dropped (a computer that slept, a network change), not only the one
 * on screen: a server left disconnected sends no messages, unread dots or pop-ups until someone clicks it.
 * The server on screen is tried every 3 s (after a minute every 10 s); the others ever less often, up to every 30 s, since one may be off
 * for good. The same for a server that did not answer when Farder started (`SERVER_OFFLINE`). Channel subscriptions are sent again by `useSubscriptions`. Mounted once, in `AppShell`.
 */
export function useReconnect(): void {
  const { state, dispatch } = useApp();
  const activeId = useActiveServerId();
  const now = useRef({ state, activeId });
  now.current = { state, activeId };
  const trying = useRef(new Set<string>());
  const mounted = useRef(true);
  /** Ends the current waits, so a server that is opened is tried at once. */
  const wake = useRef(new Set<() => void>());

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  useEffect(() => { for (const f of [...wake.current]) f(); }, [activeId]);

  useEffect(() => {
    for (const { id } of state.serverList) {
      const server = state.servers[id];
      if (!server?.connectionLost) continue;
      // The call is over with its connection: stop the microphone and do not go on showing "in call".
      if (server.currentVoiceChannelId != null) {
        api.voiceLeave().catch(() => {});
        dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId: id });
      }
      if (trying.current.has(id)) continue;
      trying.current.add(id);
      void bringBack(id).finally(() => trying.current.delete(id));
    }
  }, [state.serverList, state.servers]); // eslint-disable-line react-hooks/exhaustive-deps

  async function bringBack(serverId: string): Promise<void> {
    const lost = () => mounted.current && !!now.current.state.servers[serverId]?.connectionLost;
    for (let n = 0; lost(); n++) {
      try {
        await api.getPublicKey();
        const fresh = now.current.state.servers[serverId]?.channels.length === 0;
        const { relayed } = await connectOnce(serverId);
        dispatch({ type: "RECONNECTED", serverId, relayed });
        dispatch({ type: "CONNECTED", serverId, payload: await api.getServerInfoV2(serverId) });
        dispatch({ type: "SET_MEMBERS", serverId, payload: await api.getMembers(serverId) });
        try {
          dispatch({ type: "SET_DMS", serverId, payload: await api.listDms(serverId) });
        } catch { /* a temporary member has none */ }
        // Seen for the first time, and on screen: load the rest too (who is in which voice channel).
        if (fresh && now.current.activeId === serverId) void selectServer(dispatch, serverId);
        return;
      } catch (e) {
        console.error(`[reconnect] ${serverId}:`, e);
        // A temporary member whose session ended while this app was away: the server will never take them
        // back, so say so once instead of retrying for ever.
        if (/session has ended/i.test(String(e))) {
          const serverName = now.current.state.servers[serverId]?.serverName ?? "the server";
          dispatch({ type: "SESSION_ENDED_FOR_ME", serverId, serverName });
          api.disconnectServer(serverId).catch(() => {});
          dispatch({ type: "SERVER_REMOVED", serverId });
          return;
        }
        // Banned while this app was away: the same.
        if (/member is banned/i.test(String(e))) {
          const serverName = now.current.state.servers[serverId]?.serverName ?? "the server";
          dispatch({ type: "YOU_WERE_BANNED", serverId, serverName, reason: null });
          api.disconnectServer(serverId).catch(() => {});
          dispatch({ type: "SERVER_REMOVED", serverId });
          return;
        }
        const ms = now.current.activeId === serverId ? (n < QUICK_TRIES ? ACTIVE_RETRY_MS : ACTIVE_SLOW_MS) : Math.min(ACTIVE_RETRY_MS * 2 ** n, MAX_RETRY_MS);
        await new Promise<void>((resolve) => {
          const done = () => { clearTimeout(t); wake.current.delete(done); resolve(); };
          const t = setTimeout(done, ms);
          wake.current.add(done);
        });
      }
    }
  }
}

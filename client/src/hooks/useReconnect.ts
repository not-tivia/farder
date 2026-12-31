import { useEffect, useRef } from "react";
import { useApp, useActiveServerId } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { connectOnce } from "../lib/connectOnce";
import { selectServer } from "../lib/selectServer";
import { getCall, isBusy } from "../lib/calls";
import { enterVoice } from "../lib/enterVoice";
import { REJOIN_MS, Rejoin, voiceWas, type VoiceWas } from "../lib/rejoin";
import { toast } from "../lib/toast";
import { holdPhoneCall } from "../lib/phoneCall";
import { PHONE } from "../lib/system";

const ACTIVE_RETRY_MS = 3000;
/** The one on screen, once it has been away for a minute: a relay counts connections per address, and this address may be shared. */
const ACTIVE_SLOW_MS = 10000;
const QUICK_TRIES = 20;
const MAX_RETRY_MS = 30000;
/** A server that does not answer in this time on a new network is connected to again. */
const ANSWER_MS = 4000;

declare global { interface Window { /** The phone has a network again, or another one. */ __farderNetwork?: () => void } }

/**
 * Brings back EVERY server whose connection dropped (a computer that slept, a network change), not only the one
 * on screen: a server left disconnected sends no messages, unread dots or pop-ups until someone clicks it.
 * The server on screen is tried every 3 s (after a minute every 10 s); the others ever less often, up to every 30 s, since one may be off
 * for good. A voice channel one was in is entered again if that takes less than two minutes (`lib/rejoin.ts`). The same for a server that did not answer when Farder started (`SERVER_OFFLINE`). Channel subscriptions are sent again by `useSubscriptions`. Mounted once, in `AppShell`.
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
  const seenAt = useRef(0);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  useEffect(() => { for (const f of [...wake.current]) f(); }, [activeId]);
  // Somebody looks at Farder again (a phone lets nothing run while it is in the background): now, not after the wait.
  useEffect(() => {
    const seen = () => { if (document.visibilityState !== "visible") return; seenAt.current = Date.now(); for (const f of [...wake.current]) f(); };
    document.addEventListener("visibilitychange", seen);
    return () => document.removeEventListener("visibilitychange", seen);
  }, []);

  // A phone's network is back. The old connections may live on, but try ever later: ask each server, and do not wait for one that is silent.
  useEffect(() => {
    if (!PHONE) return;
    window.__farderNetwork = () => {
      for (const f of [...wake.current]) f();
      for (const [id, s] of Object.entries(now.current.state.servers)) if (s.connected) {
        void Promise.race([api.listDms(id), new Promise<never>((_, no) => window.setTimeout(() => no(new Error("no answer")), ANSWER_MS))])
          .catch(() => { if (now.current.state.servers[id]?.connected) dispatch({ type: "CONNECTION_LOST", serverId: id }); });
      }
    };
    return () => { delete window.__farderNetwork; };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  /** The voice channel each lost connection took away. */
  const wasIn = useRef(new Map<string, { channelId: number; at: number; was: Promise<VoiceWas>; free: () => void }>());
  const rejoin = useRef(new Rejoin(Date.now()));
  useEffect(() => {
    const t = setInterval(() => rejoin.current.tick(Date.now()), 5000);
    return () => clearInterval(t);
  }, []);

  useEffect(() => {
    for (const { id } of state.serverList) {
      const server = state.servers[id];
      if (!server?.connectionLost) continue;
      // The call is over with its connection: stop the microphone and do not go on showing "in call".
      if (server.currentVoiceChannelId != null) {
        // Asked BEFORE leaving, which forgets it.
        const was = api.voiceGetState().then(voiceWas, () => voiceWas(null));
        const at = Date.now(), name = server.channels.find((c) => c.id === server.currentVoiceChannelId)?.name;
        wasIn.current.set(id, { channelId: server.currentVoiceChannelId, at, was, free: holdPhoneCall(REJOIN_MS) });
        void was.then(() => api.voiceLeave()).catch(() => {});
        dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId: id });
        if (name && rejoin.current.may(at, at)) {
          toast.info(`The connection was lost. Farder goes back into ${name} when it returns.`, { label: "Don't", ms: 15000, run: () => { wasIn.current.get(id)?.free(); wasIn.current.delete(id); } });
        }
      }
      if (trying.current.has(id)) continue;
      trying.current.add(id);
      void bringBack(id).finally(() => trying.current.delete(id));
    }
  }, [state.serverList, state.servers]); // eslint-disable-line react-hooks/exhaustive-deps

  async function backIntoVoice(serverId: string): Promise<void> {
    const v = wasIn.current.get(serverId);
    if (!v) return;
    try {
      const was = await v.was, { servers } = now.current.state;
      // Not when somebody chose otherwise meanwhile, or the channel is gone.
      if (!wasIn.current.delete(serverId) || !rejoin.current.may(v.at, Date.now()) || isBusy(getCall())) return;
      if (Object.values(servers).some((s) => s.currentVoiceChannelId != null) || !servers[serverId]?.channels.some((c) => c.id === v.channelId)) return;
      await enterVoice(dispatch, serverId, v.channelId, was);
    } catch (e) {
      wasIn.current.delete(serverId);
      console.warn("[reconnect] not back in the call:", e);
      toast.info("The connection is back, but not the call. Click the voice channel to join it again.");
    } finally { v.free(); }
  }

  async function bringBack(serverId: string): Promise<void> {
    const lost = () => mounted.current && !!now.current.state.servers[serverId]?.connectionLost;
    for (let n = 0; lost(); n++) {
      const began = Date.now();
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
        void backIntoVoice(serverId);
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
        // Begun in the background, where nothing gets through: that one says nothing about now.
        const ms = seenAt.current > began ? 0 : now.current.activeId === serverId ? (n < QUICK_TRIES ? ACTIVE_RETRY_MS : ACTIVE_SLOW_MS) : Math.min(ACTIVE_RETRY_MS * 2 ** n, MAX_RETRY_MS);
        await new Promise<void>((resolve) => {
          const done = () => { clearTimeout(t); wake.current.delete(done); resolve(); };
          const t = setTimeout(done, ms);
          wake.current.add(done);
        });
      }
    }
  }
}

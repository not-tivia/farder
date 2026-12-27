import { useEffect, useRef } from "react";
import { emitTo, listen } from "@tauri-apps/api/event";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useApp } from "../context/ServerContext";
import { getOwnPk } from "./useServerEvents";
import { loadHistory as loadChannel } from "../lib/history";
import { setWatched } from "../lib/watchedChannels";
import { publicKeyToString } from "../lib/types";
import {
  BUDDY_READY_EVENT, BUDDY_STATE_EVENT, CHAT_READ_EVENT, CHAT_READY_EVENT, CHAT_STATE_EVENT,
  WEB_CHATS_EVENT, buildBuddyState, buildChatState, parseChatRead, parseChatRef, webEntries,
  type BuddyEntry, type ChatRef,
} from "../lib/buddy";
import { connectorHub, isExternal, startSignal } from "../lib/connectors";
import * as api from "../lib/tauri-bridge";

/**
 * Feeds the buddy list and the chat windows (see lib/buddy.ts, buddy.rs).
 *
 * Mounted once in the main window. Those windows only DRAW; this hook is the one
 * that knows the conversations. It does nothing while no such window is open
 * (the check is one cheap look at the open windows, not building any text).
 * Requests coming back are from another window, so they are checked against
 * what really exists before anything happens.
 */
export function useSmallWindows(): void {
  const { state, dispatch } = useApp();
  const stateRef = useRef(state);
  stateRef.current = state;
  const chats = useRef(new Map<string, ChatRef>());
  const lastSent = useRef(new Map<string, string>());
  const timer = useRef<number | null>(null);
  const web = useRef<BuddyEntry[]>([]);

  async function exists(label: string): Promise<boolean> {
    // If the lookup itself fails we cannot tell, so assume the window is there
    // (sending to a closed one is harmless) rather than silently never sending.
    try { return (await WebviewWindow.getByLabel(label)) !== null; } catch (e) {
      console.warn("[buddy] could not look up window", label, e);
      return true;
    }
  }

  /** Record which channels the chat windows show; useSubscriptions subscribes to them. */
  function syncWatched() {
    const bySrv = new Map<string, number[]>();
    for (const r of chats.current.values()) if (!isExternal(r.serverId)) bySrv.set(r.serverId, [...(bySrv.get(r.serverId) ?? []), r.channelId]);
    for (const sid of new Set<string>([...bySrv.keys(), ...Object.keys(stateRef.current.servers)])) setWatched(sid, bySrv.get(sid) ?? []);
  }

  async function publish() {
    const st = stateRef.current;
    const own = await getOwnPk();
    // The buddy list.
    if (await exists("buddy")) {
      const farder = buildBuddyState(st.servers, st.serverList.map((s) => s.id), own, st.activeServerId);
      // Outside chats (connectors) go above the Farder ones.
      const bs = { entries: [...web.current, ...connectorHub.buddyEntries(), ...farder.entries] };
      const json = JSON.stringify(bs);
      if (lastSent.current.get("buddy") !== json) {
        lastSent.current.set("buddy", json);
        console.log("[buddy] sending the list:", bs.entries.length, "entries");
        await emitTo("buddy", BUDDY_STATE_EVENT, bs).catch((e) => console.warn("[buddy] could not send the list:", e));
      }
    } else {
      lastSent.current.delete("buddy");
    }
    // Each open chat window gets its own conversation, addressed by label.
    for (const [label, ref] of [...chats.current]) {
      if (!(await exists(label))) { chats.current.delete(label); lastSent.current.delete(label); syncWatched(); continue; }
      const cs = isExternal(ref.serverId)
        ? connectorHub.chatState(ref.serverId, ref.channelId)
        : buildChatState(st.servers[ref.serverId], ref.serverId, ref.channelId, own);
      const json = JSON.stringify(cs);
      if (lastSent.current.get(label) === json) continue;
      lastSent.current.set(label, json);
      console.log("[chat] sending", label, cs ? `${cs.lines.length} lines, last id ${cs.last_id}` : "nothing (conversation not found)");
      // A conversation that no longer exists is sent as `null` so the window says so.
      await emitTo(label, CHAT_STATE_EVENT, cs).catch((e) => console.warn("[chat] could not send the conversation:", e));
    }
  }

  /** A conversation nobody opened in the main window has no messages loaded yet:
   *  fetch them the way the main window would, so the small window is not empty. */
  async function loadHistory(ref: ChatRef) {
    const server = stateRef.current.servers[ref.serverId];
    if (!server) return;
    const dm = server.dms.find((d) => d.channel.id === ref.channelId);
    const channel = server.channels.find((c) => c.id === ref.channelId);
    if (!dm && !channel) return;
    try {
      await loadChannel(dispatch, ref.serverId, (dm?.channel ?? channel)!, dm ? publicKeyToString(dm.participant.public_key) : null);
    } catch (e) {
      console.warn("[chat] could not load the history for", ref.label, e);
    }
  }

  function schedule() {
    if (timer.current !== null) return;
    timer.current = window.setTimeout(() => { timer.current = null; void publish(); }, 200);
  }

  // Anything in the app's state may change what these windows show.
  useEffect(() => { schedule(); }, [state]);
  // So may a message from an outside service.
  useEffect(() => connectorHub.onChange(schedule), []);
  useEffect(() => startSignal(), []);

  useEffect(() => {
    const un: (() => void)[] = [];
    let cancelled = false;
    const keep = (p: Promise<() => void>) => p.then((u) => { if (cancelled) u(); else un.push(u); });
    // Discord's rows: read once, and again whenever they changed.
    const readWeb = () => api.getWebChats().then((w) => { web.current = w.flatMap(webEntries); schedule(); }).catch((e) => console.warn("[buddy] could not read the rows of chat services:", e));
    void readWeb();
    keep(listen(WEB_CHATS_EVENT, () => void readWeb()));
    keep(listen(BUDDY_READY_EVENT, () => { console.log("[buddy] list asked for its state"); lastSent.current.delete("buddy"); schedule(); }));
    keep(listen(CHAT_READY_EVENT, (e) => {
      const ref = parseChatRef(e.payload);
      if (!ref) return;
      chats.current.set(ref.label, ref);
      console.log("[chat] window asked for its conversation:", ref.label);
      syncWatched();
      void loadHistory(ref);
      lastSent.current.delete(ref.label);
      schedule();
    }));
    keep(listen(CHAT_READ_EVENT, (e) => {
      const r = parseChatRead(e.payload);
      if (!r) return;
      if (isExternal(r.serverId)) { connectorHub.markRead(r.serverId, r.channelId, r.lastId); return; }
      const server = stateRef.current.servers[r.serverId];
      const known = server && (server.dms.some((d) => d.channel.id === r.channelId) || server.channels.some((c) => c.id === r.channelId));
      if (!known) return;
      if (r.lastId <= (server.readState[r.channelId] ?? 0)) return;
      dispatch({ type: "MARK_READ", serverId: r.serverId, payload: { channelId: r.channelId, lastMessageId: r.lastId } });
    }));
    return () => {
      cancelled = true;
      un.forEach((u) => u());
      // Clear AND forget the timer: React (dev) mounts, unmounts and remounts this
      // effect once, and a cancelled timer still marked pending made `schedule`
      // return early forever, so nothing was ever sent to the small windows.
      if (timer.current !== null) { window.clearTimeout(timer.current); timer.current = null; }
    };
  }, []);

}

import { peerOf } from "../lib/privateChat";
import { useEffect, useRef } from "react";
import { emit, emitTo } from "@tauri-apps/api/event";
import { listen } from "../lib/events";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useApp } from "../context/ServerContext";
import { getOwnPk } from "./useServerEvents";
import { loadHistory as loadChannel } from "../lib/history";
import { setWatched } from "../lib/watchedChannels";
import { memberDisplayName, publicKeyToString } from "../lib/types";
import {
  BUDDY_READY_EVENT, BUDDY_STATE_EVENT, CHAT_READ_EVENT, CHAT_READY_EVENT, CHAT_STATE_EVENT, CHAT_WHO_EVENT,
  BUDDY_ERROR_EVENT, BUDDY_START_EVENT, WEB_CHATS_EVENT, buildBuddyState, buildChatState, parseChatRead, parseChatRef, webEntries,
  BUDDY_DO_EVENT, parseBuddyDo, withoutBlocked, type BuddyEntry, type BuddyOther, type ChatRef,
} from "../lib/buddy";
import { connectorHub, isExternal, startSignal } from "../lib/connectors";
import * as api from "../lib/tauri-bridge";
import { getCall, onCall, sameCall } from "../lib/calls";
import { getPrefs, onPrefs } from "../lib/channelMarks";
import { LAYOUT_CHANGED, getLayout, showsEverything } from "../lib/layout";

/** Messenger mode with the main window out of sight: nothing in it is being read. */
const messengerOnly = () => getLayout() === "messenger" && !showsEverything();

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
  /** Chat windows whose history is being asked for, and those that have it. */
  const loading = useRef(new Set<string>()), loaded = useRef(new Set<string>());
  const web = useRef<BuddyEntry[]>([]);
  const asked = useRef(new Set<string>());
  const others = useRef(new Map<string, { pending: BuddyOther[]; blocked: BuddyOther[] }>());
  const startedAt = useRef(new Map<string, number>());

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

  /** Messenger mode lists the people of EVERY server, but only the open one is kept up to date: ask the others. */
  async function askServer(sid: string) {
    try { dispatch({ type: "SET_MEMBERS", serverId: sid, payload: await api.getMembers(sid) }); } catch (e) { console.warn("[buddy] no members from", sid, e); }
    try { dispatch({ type: "SET_DMS", serverId: sid, payload: await api.listDms(sid) }); } catch { /* a temporary member may not use them */ }
  }

  /** Who waits to be let in (only the server's owner and helpers are told) and whom you blocked there. */
  async function askOthers(sid: string) {
    const server_name = stateRef.current.servers[sid]?.serverName ?? "";
    const [pending, blocked] = await Promise.all([api.getPendingMembers(sid).catch(() => []), api.listBlocked(sid).catch(() => [])]);
    others.current.set(sid, {
      pending: pending.map((m) => ({ server_id: sid, server_name, key: publicKeyToString(m.public_key), name: memberDisplayName(m.display_name) })),
      blocked: blocked.map((b) => ({ server_id: sid, server_name, key: b.public_key, name: b.display_name ? memberDisplayName(b.display_name) : "Somebody who left" })),
    });
    schedule();
  }

  /** The channel that is open in the hidden main window: what it held when messenger mode began was seen, what comes after is new. */
  function settleHidden() {
    const st = stateRef.current, sid = st.activeServerId, v = sid ? st.servers[sid] : undefined;
    if (!sid || !v || v.currentChannelId === null) return;
    const key = `${sid}:${v.currentChannelId}`, last = (v.messages[v.currentChannelId] ?? []).reduce((m, x) => Math.max(m, x.id), 0);
    if (last === 0 || startedAt.current.has(key)) return;
    startedAt.current.set(key, last);
    if (last > (v.readState[v.currentChannelId] ?? 0)) dispatch({ type: "MARK_READ", serverId: sid, payload: { channelId: v.currentChannelId, lastMessageId: last } });
  }

  async function publish() {
    const st = stateRef.current;
    const own = await getOwnPk();
    const messenger = getLayout() === "messenger";
    if (messenger) for (const s of st.serverList) if (st.servers[s.id]?.connected && !asked.current.has(s.id)) { asked.current.add(s.id); void askServer(s.id); void askOthers(s.id); }
    if (messengerOnly()) settleHidden(); else startedAt.current.clear();
    // The buddy list.
    if (await exists("buddy")) {
      const farder = buildBuddyState(st.servers, st.serverList.map((s) => s.id), own, messengerOnly() ? null : st.activeServerId, messenger, getPrefs());
      const mine = messenger ? Object.entries(st.servers).flatMap(([sid, v]) => v.members.filter((m) => publicKeyToString(m.public_key) === own).map((m) => ({ sid, m }))).sort((a, b) => Number(!!b.m.profile_hash) - Number(!!a.m.profile_hash))[0] : undefined;
      // Outside chats (connectors) go above the Farder ones.
      const there = [...others.current].filter(([sid]) => st.servers[sid]).map(([, o]) => o), blocked = there.flatMap((o) => o.blocked);
      const call = getCall();
      const bs = { entries: withoutBlocked([...web.current, ...connectorHub.buddyEntries(), ...farder.entries], messenger ? blocked : []), ...(messenger ? { pending: there.flatMap((o) => o.pending), blocked } : {}), ...(call ? { call } : {}), ...(messenger ? { me: { name: (await api.getDisplayName().catch(() => null)) ?? "You", server_id: mine?.sid ?? "", key: own, profile: mine?.m.profile_hash ?? null } } : {}) };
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
      if (!(await exists(label))) { chats.current.delete(label); lastSent.current.delete(label); loaded.current.delete(label); syncWatched(); continue; }
      // It asked before its server was here (the main window's page has just begun), or the server did not answer: now, then.
      if (!isExternal(ref.serverId) && st.servers[ref.serverId]?.connected && !loaded.current.has(label)) void loadHistory(ref);
      const cs = isExternal(ref.serverId)
        ? connectorHub.chatState(ref.serverId, ref.channelId)
        : buildChatState(st.servers[ref.serverId], ref.serverId, ref.channelId, own);
      const call = getCall();
      if (cs && call && sameCall(call, ref.serverId, ref.channelId)) cs.call = call;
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
    if ((!dm && !channel) || loading.current.has(ref.label)) return;
    loading.current.add(ref.label);
    try {
      await loadChannel(dispatch, ref.serverId, (dm?.channel ?? channel)!, dm ? peerOf(dm) : null);
      loaded.current.add(ref.label);
    } catch (e) {
      console.warn("[chat] could not load the history for", ref.label, e);
    } finally {
      loading.current.delete(ref.label);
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
  useEffect(() => onCall(schedule), []);
  useEffect(() => onPrefs(schedule), []);
  // Blocked or unblocked anywhere in Farder.
  useEffect(() => {
    const f = (e: Event) => { const sid = (e as CustomEvent<string>).detail; if (asked.current.has(sid)) void askOthers(sid); };
    window.addEventListener("farder:blocks", f);
    return () => window.removeEventListener("farder:blocks", f);
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => startSignal(), []);

  useEffect(() => {
    const un: (() => void)[] = [];
    let cancelled = false;
    const keep = (p: Promise<() => void>) => p.then((u) => { if (cancelled) u(); else un.push(u); });
    // Discord's rows: read once, and again whenever they changed.
    const readWeb = () => api.getWebChats().then((w) => { web.current = w.flatMap(webEntries); schedule(); }).catch((e) => console.warn("[buddy] could not read the rows of chat services:", e));
    void readWeb();
    keep(listen(WEB_CHATS_EVENT, () => void readWeb()));
    // Somebody of a server that is not open came, went, changed or wrote for the first time.
    const again = (e: { payload: unknown }) => {
      const sid = (e.payload as { server_id?: unknown } | null)?.server_id;
      if (getLayout() === "messenger" && typeof sid === "string" && sid !== stateRef.current.activeServerId && stateRef.current.servers[sid]) void askServer(sid);
    };
    keep(listen("server:member_joined", again));
    keep(listen("server:member_left", again));
    keep(listen("server:member_profile_updated", again));
    keep(listen("server:dm_created", again));
    keep(listen("server:groups_changed", again));
    keep(listen("server:membership_changed", (e) => { const sid = (e.payload as { server_id?: string }).server_id; if (sid && asked.current.has(sid)) void askOthers(sid); }));
    // Let somebody in or not, block or unblock.
    keep(listen(BUDDY_DO_EVENT, (e) => {
      const r = parseBuddyDo(e.payload), v = r ? stateRef.current.servers[r.server_id] : undefined;
      if (!r || !v) return;
      void (async () => {
        try {
          if (r.action === "block") await api.blockUser(r.server_id, r.key);
          else if (r.action === "unblock") await api.unblockUser(r.server_id, r.key);
          else if (!v.logServerId) throw new Error("this server does not ask before letting people in");
          else await (r.action === "approve" ? api.approveMember : api.denyMember)(r.server_id, v.logServerId, r.key);
        } catch (err) {
          // Somebody else was faster: it is as it should be.
          if (!/not pending|already a member/i.test(String(err))) void emitTo("buddy", BUDDY_ERROR_EVENT, `That did not work: ${err}`);
        }
        await askOthers(r.server_id); await askServer(r.server_id);
      })();
    }));
    // A person without a conversation was clicked: start it, then open its window.
    keep(listen(BUDDY_START_EVENT, (e) => {
      const p = e.payload as { server_id?: unknown; key?: unknown } | null;
      const server = typeof p?.server_id === "string" ? stateRef.current.servers[p.server_id] : undefined;
      const member = server?.members.find((m) => publicKeyToString(m.public_key) === p?.key);
      if (!server || !member) return;
      const sid = p!.server_id as string;
      void (async () => {
        try {
          const { channel } = await api.openDm(sid, p!.key as string);
          dispatch({ type: "SET_DMS", serverId: sid, payload: await api.listDms(sid) });
          await api.chatOpen(sid, channel.id, member.display_name);
        } catch (err) { console.warn("[buddy] could not start the conversation:", err); void emitTo("buddy", BUDDY_ERROR_EVENT, `Could not open a chat with ${member.display_name}: ${err}`); }
      })();
    }));
    const redo = () => { lastSent.current.delete("buddy"); schedule(); };
    window.addEventListener(LAYOUT_CHANGED, redo);
    un.push(() => window.removeEventListener(LAYOUT_CHANGED, redo));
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
    })).then(() => { if (!cancelled) void emit(CHAT_WHO_EVENT); }); // those that were open before this page began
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

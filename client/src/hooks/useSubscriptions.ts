import { getPrefs } from "../lib/channelMarks";
import { isMuted } from "../lib/notifyRules";
import { peerOf } from "../lib/privateChat";
import { useEffect, useRef, useState } from "react";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { catchUp, missedElsewhere, newestArrival, threadChannel, type KnownUntil } from "../lib/history";
import { HELD_IDS } from "../lib/heldMessages";
import { WATCHED_CHANGED_EVENT, subscriptionIds } from "../lib/watchedChannels";

/**
 * Tells every connected server which channels we want live messages for.
 *
 * The server only pushes a channel's messages to clients that subscribed to it,
 * and a subscribe call REPLACES the previous list. Subscribing to just the channel
 * on screen meant a message in any other channel (or a DM, or a channel on another
 * server) never arrived until you clicked into it, so unread badges and the buddy
 * list never moved. So: subscribe to every channel the person can see, plus what
 * is on screen and what small chat windows show. The server drops any channel the
 * caller may not see (`subscriptions::apply_subscribe`), so listing them all is safe.
 *
 * A message sent before the server had the list is pushed to nobody, so once a new
 * list is confirmed the conversations on screen are checked for what they missed. After a lost connection the others are too: what
 * was written meanwhile makes them, and the server, unread.
 */
export function useSubscriptions(): void {
  const { state, dispatch } = useApp();
  const last = useRef(new Map<string, string>());
  /** Since when each server has been telling us everything, and what was known when it stopped (until that is made up for). */
  const since = useRef(new Map<string, number>()), lostAt = useRef(new Map<string, KnownUntil>());
  const latest = useRef(state);
  latest.current = state;
  const [tick, setTick] = useState(0);

  useEffect(() => {
    const bump = () => setTick((n) => n + 1);
    // Also a connection that took the place of one that still worked: nothing here says "lost" then.
    const again = (e: Event) => { last.current.delete((e as CustomEvent<string>).detail); bump(); };
    window.addEventListener(WATCHED_CHANGED_EVENT, bump);
    window.addEventListener(api.CONNECTED_EVENT, again);
    return () => { window.removeEventListener(WATCHED_CHANGED_EVENT, bump); window.removeEventListener(api.CONNECTED_EVENT, again); };
  }, []);

  useEffect(() => {
    for (const sid of state.serverList.map((s) => s.id)) {
      const sv = state.servers[sid];
      // While the connection is down the server forgot us: forget what we sent,
      // so the list goes out again once we are back.
      if (!sv || !sv.connected || sv.connectionLost) {
        const from = since.current.get(sid);
        if (sv && from !== undefined) {
          const id = Object.values(sv.messages).flat().reduce((n, m) => Math.max(n, m.id), newestArrival(sid));
          // On somebody's copy, messages have numbers of their own, which say nothing about the host's.
          if (id < HELD_IDS && !lostAt.current.has(sid)) lostAt.current.set(sid, { id, since: from });
        }
        since.current.delete(sid); last.current.delete(sid);
        continue;
      }
      const ids = subscriptionIds(
        [
          sv.currentChannelId, sv.dmPanelChannelId, sv.threadChannelId,
          sv.currentVoiceChannelId, // games in the call
          ...sv.channels.filter((c) => c.channel_type !== "Voice").map((c) => c.id),
          ...sv.dms.map((d) => d.channel.id),
        ],
        sid,
      );
      if (ids.length === 0) continue;
      const key = JSON.stringify([...ids].sort((a, b) => a - b));
      if (last.current.get(sid) === key) continue;
      const before: number[] = JSON.parse(last.current.get(sid) ?? "[]");
      last.current.set(sid, key);
      api.subscribeChannels(sid, ids).then(async () => {
        if (!since.current.has(sid)) since.current.set(sid, Date.now());
        const known = lostAt.current.get(sid);
        lostAt.current.delete(sid);
        // What is on screen NOW, not when the list went out: at start it goes out before any channel is open.
        const at = latest.current.servers[sid];
        if (!at) return;
        const onScreen = subscriptionIds([at.currentChannelId, at.dmPanelChannelId, at.threadChannelId, at.currentVoiceChannelId], sid);
        for (const id of onScreen.filter((x) => ids.includes(x) && !before.includes(x))) {
          const dm = at.dms.find((d) => d.channel.id === id);
          const channel = dm?.channel ?? (id === at.threadChannelId ? threadChannel(at, id) : at.channels.find((c) => c.id === id));
          if (!channel) continue;
          await catchUp(dispatch, sid, channel, dm ? peerOf(dm) : null)
            .catch((e) => console.warn("[subscribe] could not check for missed messages:", e));
        }
        if (!known) return;
        const seen = sid === latest.current.activeServerId ? onScreen : []; // of a server that is not on screen, nothing is
        const rest = [...at.channels.filter((c) => c.channel_type !== "Voice").map((channel) => ({ channel, peerPk: null as string | null })),
          ...at.dms.map((d) => ({ channel: d.channel, peerPk: peerOf(d) }))].filter(({ channel }) => ids.includes(channel.id) && !seen.includes(channel.id) && !isMuted(getPrefs(), sid, channel.id));
        const missed = await missedElsewhere(dispatch, sid, rest, known);
        console.log(`[subscribe] back after a lost connection: something new in ${missed} channel(s)`);
        if (missed && sid !== latest.current.activeServerId) dispatch({ type: "INCREMENT_UNREAD", serverId: sid });
      }, (e) => {
        last.current.delete(sid); // try again on the next change
        console.error("[subscribe] failed; channels may stop receiving messages:", e);
      });
    }
  }, [state.serverList, state.servers, tick, dispatch]);
}

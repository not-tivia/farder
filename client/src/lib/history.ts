import type { Dispatch } from "react";
import type { AppAction, PerServerState } from "../context/ServerContext";
import * as api from "./tauri-bridge";
import { readPage } from "./privateChat";
import type { ChannelInfo, MessageInfo } from "./types";
import { flattenMessageInfoV2, isE2eeChannel } from "./types";

// Loading a channel's history without losing a message that is sent meanwhile. Two gaps:
//  - the history answer REPLACES what is loaded, so a message that arrived live after the server read the
//    history would be wiped: `loadHistory` passes on which messages arrived during the load, to be kept;
//  - a message sent after the history was read but before the server had our subscription is pushed to nobody:
//    `catchUp`, run once the server has confirmed a subscription (useSubscriptions), asks once more.

/** The latest live arrivals, in order. Only the ones during a load (well under a second) are ever looked up. */
const arrivals: { serverId: string; channelId: number; id: number; n: number }[] = [];
let count = 0;
/** The newest message the server pushed, per server. */
const newest = new Map<string, number>();
export const newestArrival = (serverId: string) => newest.get(serverId) ?? 0;

/** Called for every message the server pushes (useServerEvents), before it is put in the state. */
export function noteArrival(serverId: string, channelId: number, id: number): void {
  newest.set(serverId, Math.max(newest.get(serverId) ?? 0, id));
  arrivals.push({ serverId, channelId, id, n: ++count });
  if (arrivals.length > 1000) arrivals.splice(0, 500);
}

/** How often something changed in a channel's messages: a reaction, an edit, a pin, a deletion. */
const changes = new Map<string, number>();
const changesIn = (serverId: string, channelId: number) => changes.get(`${serverId}/${channelId}`) ?? 0;

/** Called for every such change the server pushes (useServerEvents), also when the message is not loaded (yet). */
export function noteTouched(serverId: string, channelId: number): void {
  changes.set(`${serverId}/${channelId}`, changesIn(serverId, channelId) + 1);
}

const arrivedSince = (serverId: string, channelId: number, mark: number) =>
  arrivals.filter((a) => a.n > mark && a.serverId === serverId && a.channelId === channelId).map((a) => a.id);

/** What loading needs to know about a channel. */
type Loadable = Pick<ChannelInfo, "id" | "class">;

/** A thread as something to load. The server does not list threads, so the app knows only the ones made while it was
 *  open; the others are known by the id on their message. Threads are never encrypted (the server refuses them there). */
export function threadChannel(server: Pick<PerServerState, "channels">, id: number): Loadable {
  return server.channels.find((c) => c.id === id) ?? { id, class: "Plaintext" };
}

/** The newest page of a channel, oldest first, readable (`peerPk`: a private conversation's `Peer`). */
async function fetchLatest(serverId: string, channel: Loadable, peerPk?: string | null, limit?: number): Promise<MessageInfo[]> {
  const msgs = isE2eeChannel(channel)
    ? flattenMessageInfoV2(await api.fetchHistoryV2(serverId, channel.id, undefined, limit))
    : await api.fetchHistory(serverId, channel.id, undefined, limit);
  // A private conversation is stored encrypted.
  const readable = peerPk ? await readPage(peerPk, msgs) : msgs;
  return readable.reverse();
}

/** Load a channel's newest messages into the state. Returns them. */
export async function loadHistory(
  dispatch: Dispatch<AppAction>, serverId: string, channel: Loadable, peerPk?: string | null,
): Promise<MessageInfo[]> {
  const mark = count, changed = changesIn(serverId, channel.id);
  const messages = await fetchLatest(serverId, channel, peerPk);
  dispatch({ type: "SET_MESSAGES", serverId, payload: { channelId: channel.id, messages, keep: arrivedSince(serverId, channel.id, mark) } });
  askAgainIfChanged(dispatch, serverId, channel, peerPk, changed, 3);
  return messages;
}

/** A change that came while the answer was on its way may be missing in it, or be counted twice: then ask once more, a moment later. */
function askAgainIfChanged(dispatch: Dispatch<AppAction>, serverId: string, channel: Loadable, peerPk: string | null | undefined, before: number, times: number): void {
  if (times <= 0) return;
  setTimeout(() => {
    if (changesIn(serverId, channel.id) === before) return;
    catchUp(dispatch, serverId, channel, peerPk, times - 1).catch((e) => console.warn("[history] could not check for changes:", e));
  }, 400);
}

/** Add whatever was missed before the server had our subscription to this channel: messages, and what happened to the ones already there. */
export async function catchUp(
  dispatch: Dispatch<AppAction>, serverId: string, channel: Loadable, peerPk?: string | null, times = 3,
): Promise<void> {
  const mark = count, changed = changesIn(serverId, channel.id);
  const messages = await fetchLatest(serverId, channel, peerPk);
  const keep = arrivedSince(serverId, channel.id, mark);
  // A load that started earlier may still be on its way with an older answer: it must keep these.
  for (const m of messages) noteArrival(serverId, channel.id, m.id);
  dispatch({ type: "CATCH_UP_MESSAGES", serverId, payload: { channelId: channel.id, messages, keep } });
  askAgainIfChanged(dispatch, serverId, channel, peerPk, changed, times);
}

/** What was known of a server when its connection was lost: the newest message, and since when it had told us everything (ms). */
export interface KnownUntil { id: number; since: number }

/**
 * After a lost connection: which of these channels, none of them on screen, got a message meanwhile? Nobody pushed it, so it is added
 * here, and the channel and the server show as unread like after a live one. Asks for one message per channel, one channel at a time.
 */
export async function missedElsewhere(
  dispatch: Dispatch<AppAction>, serverId: string, channels: { channel: Loadable; peerPk?: string | null }[], known: KnownUntil,
): Promise<number> {
  let found = 0;
  for (const { channel, peerPk } of channels) {
    try {
      const [last] = await fetchLatest(serverId, channel, null, 1);
      if (!last || last.id <= known.id || last.timestamp * 1000 < known.since - 60_000 /* two clocks */) continue;
      await catchUp(dispatch, serverId, channel, peerPk);
      found++;
    } catch (e) { console.warn("[subscribe] could not check a channel for missed messages:", e); }
  }
  return found;
}

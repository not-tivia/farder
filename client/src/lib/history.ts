import type { Dispatch } from "react";
import type { AppAction, PerServerState } from "../context/ServerContext";
import * as api from "./tauri-bridge";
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

/** Called for every message the server pushes (useServerEvents), before it is put in the state. */
export function noteArrival(serverId: string, channelId: number, id: number): void {
  arrivals.push({ serverId, channelId, id, n: ++count });
  if (arrivals.length > 1000) arrivals.splice(0, 500);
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

/** The newest page of a channel, oldest first, readable (`peerPk`: a direct message's other person). */
async function fetchLatest(serverId: string, channel: Loadable, peerPk?: string | null): Promise<MessageInfo[]> {
  const msgs = isE2eeChannel(channel)
    ? flattenMessageInfoV2(await api.fetchHistoryV2(serverId, channel.id))
    : await api.fetchHistory(serverId, channel.id);
  // A direct message is stored encrypted; one from before that shows as it is.
  const readable = peerPk
    ? await Promise.all(msgs.map(async (m) => {
        try { return { ...m, content: await api.dmDecrypt(peerPk, m.content) }; } catch { return m; }
      }))
    : msgs;
  return readable.reverse();
}

/** Load a channel's newest messages into the state. Returns them. */
export async function loadHistory(
  dispatch: Dispatch<AppAction>, serverId: string, channel: Loadable, peerPk?: string | null,
): Promise<MessageInfo[]> {
  const mark = count;
  const messages = await fetchLatest(serverId, channel, peerPk);
  dispatch({ type: "SET_MESSAGES", serverId, payload: { channelId: channel.id, messages, keep: arrivedSince(serverId, channel.id, mark) } });
  return messages;
}

/** Add whatever was missed before the server had our subscription to this channel. */
export async function catchUp(
  dispatch: Dispatch<AppAction>, serverId: string, channel: Loadable, peerPk?: string | null,
): Promise<void> {
  const messages = await fetchLatest(serverId, channel, peerPk);
  // A load that started earlier may still be on its way with an older answer: it must keep these.
  for (const m of messages) noteArrival(serverId, channel.id, m.id);
  dispatch({ type: "CATCH_UP_MESSAGES", serverId, payload: { channelId: channel.id, messages } });
}

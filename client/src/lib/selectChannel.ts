import type { Dispatch } from "react";
import type { AppAction } from "../context/ServerContext";
import { loadHistory } from "./history";
import type { ChannelInfo } from "./types";
import { setLastChannel } from "./lastChannel";

/**
 * Open a channel (or a DM, which is a channel too): select it, remember it, load
 * its history and mark it read. Shared by the channel list in the full layout and
 * the conversation list in the small-window layout.
 */
export async function selectChannel(
  dispatch: Dispatch<AppAction>,
  serverId: string,
  channel: ChannelInfo,
  /** For a direct message: the other person's key, so the history is decrypted. */
  peerPk?: string | null,
): Promise<void> {
  dispatch({ type: "SELECT_CHANNEL", serverId, payload: channel.id });
  setLastChannel(serverId, channel.id);
  try {
    const loaded = await loadHistory(dispatch, serverId, channel, peerPk);
    if (loaded.length > 0) {
      const latestId = Math.max(...loaded.map((m) => m.id));
      dispatch({ type: "MARK_READ", serverId, payload: { channelId: channel.id, lastMessageId: latestId } });
    }
  } catch (e) {
    console.error("[channel] failed to load history:", e);
  }
}

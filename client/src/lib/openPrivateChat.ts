import type { Dispatch } from "react";
import type { AppAction } from "../context/ServerContext";
import { getLayout, setPhoneView } from "./layout";
import { chatName, peerOf } from "./privateChat";
import { selectChannel } from "./selectChannel";
import * as api from "./tauri-bridge";

/** Goes to a direct message or group chat, also one the app has not heard of yet: in the main window, or in one of its own in messenger mode. */
export async function openPrivateChat(dispatch: Dispatch<AppAction>, serverId: string, channelId: number): Promise<void> {
  const dms = await api.listDms(serverId);
  dispatch({ type: "SET_DMS", serverId, payload: dms });
  const entry = dms.find((d) => d.channel.id === channelId);
  if (!entry) return;
  if (getLayout() === "messenger") { await api.chatOpen(serverId, channelId, chatName(entry)); return; }
  dispatch({ type: "SET_ACTIVE_SERVER", serverId });
  setPhoneView("chat"); // where one pane at a time is shown
  await selectChannel(dispatch, serverId, entry.channel, peerOf(entry));
}

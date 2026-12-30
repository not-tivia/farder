import type { Dispatch } from "react";
import type { AppAction, ServerState } from "../context/ServerContext";
import { setPhoneView } from "./layout";
import { openPrivateChat } from "./openPrivateChat";
import { selectChannel } from "./selectChannel";

/** Goes to a chat named by its number, private or not. One that is not there any more: only to its server. */
export async function openChatAt(dispatch: Dispatch<AppAction>, server: ServerState | undefined, serverId: string, channelId: number): Promise<void> {
  if (!server) return;
  dispatch({ type: "SET_ACTIVE_SERVER", serverId });
  const channel = server.channels.find((c) => c.id === channelId);
  if (!channel) return openPrivateChat(dispatch, serverId, channelId);
  setPhoneView("chat");
  await selectChannel(dispatch, serverId, channel);
}

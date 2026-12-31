import type { Dispatch } from "react";
import type { AppAction } from "../context/ServerContext";
import { loadFresh, noteChange } from "./freshInfo";
import * as api from "./tauri-bridge";
import { publicKeyToString } from "./types";

const key = (serverId: string, channelId: number) => `${serverId} voice ${channelId}`;

/** Called for everybody who the server says came into a voice channel or left it (useServerEvents), before it is put in the state. */
export const noteVoice = (serverId: string, channelId: number): void => noteChange(key(serverId, channelId));

/** Who is in a voice channel, into the state. The answer REPLACES the list, so somebody who came or left while it was on its way makes it
 *  ask again. Throws when the server does not answer. */
export async function loadVoiceState(dispatch: Dispatch<AppAction>, serverId: string, channelId: number): Promise<void> {
  const there = await loadFresh(key(serverId, channelId), () => api.getVoiceState(serverId, channelId));
  const participants = (there || []).filter((v) => v?.public_key).map((v) => ({
    publicKey: typeof v.public_key === "string" ? v.public_key : publicKeyToString(v.public_key),
    displayName: v.display_name || "Unknown",
  }));
  dispatch({ type: "SET_VOICE_STATE", serverId, payload: { channelId, participants } });
}

import type { Dispatch } from "react";
import type { AppAction } from "../context/ServerContext";
import * as api from "./tauri-bridge";
import { loadVoiceState } from "./voiceState";
import { flattenChannelInfoV2 } from "./types";

/** Switch to a server and load what the screens need (info, members, DMs, voice rosters). */
export async function selectServer(dispatch: Dispatch<AppAction>, serverId: string): Promise<void> {
  dispatch({ type: "SET_ACTIVE_SERVER", serverId });
  dispatch({ type: "CLEAR_UNREAD", serverId });
  void api.setLastServer(serverId);
  try {
    const info = await api.getServerInfoV2(serverId);
    dispatch({ type: "SERVER_REFRESHED", serverId, payload: info });
    const members = await api.getMembers(serverId);
    dispatch({ type: "SET_MEMBERS", serverId, payload: members });
    // DMs on their own: a temporary session member may not use them, and that refusal must not stop the
    // rest (voice rosters) from loading.
    try {
      const dms = await api.listDms(serverId);
      dispatch({ type: "SET_DMS", serverId, payload: dms });
    } catch (e) {
      console.warn("[server] no direct messages here:", e);
    }
    // Load voice states for all voice channels
    const flatChannels = flattenChannelInfoV2(info.channels);
    const voiceChannels = flatChannels.filter((c) => c.channel_type === "Voice");
    for (const vc of voiceChannels) {
      try {
        await loadVoiceState(dispatch, serverId, vc.id);
      } catch {}
    }
  } catch (e) {
    console.error("[server] failed to load server data:", e);
  }
}

import type { Dispatch } from "react";
import * as api from "./tauri-bridge";
import { loadVoiceState } from "./voiceState";
import type { AppAction } from "../context/ServerContext";

/** Whether the microphone and the sound were off in the call that ended. */
export interface VoiceWas { muted: boolean; deafened: boolean }

/**
 * Into a voice channel: presence first, then the sound; the app shows it only once the sound works, or it would leave a zombie: on
 * everyone's list, without working controls. Throws when it did not work, after taking everything back.
 */
export async function enterVoice(dispatch: Dispatch<AppAction>, serverId: string, channelId: number, was?: VoiceWas): Promise<void> {
  const silent = !!was && (was.muted || was.deafened);
  try {
    await api.joinVoice(serverId, channelId);
    if (silent) await api.voiceSetMute(true); // before the microphone starts, so that not one piece of it goes out
    await api.voiceJoin(serverId, channelId);
    if (silent) await api.voiceSetMute(true); // and for the others to see
    if (was?.deafened) await api.voiceSetDeafen(true);
  } catch (e) {
    await api.leaveVoice(serverId, channelId).catch(() => {});
    await api.voiceLeave().catch(() => {});
    throw e;
  }
  dispatch({ type: "JOIN_VOICE_CHANNEL", serverId, payload: channelId });
  try {
    await loadVoiceState(dispatch, serverId, channelId);
  } catch { /* the news of who comes and goes still arrives */ }
}

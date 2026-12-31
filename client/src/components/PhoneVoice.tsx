import { useState } from "react";
import { useApp } from "../context/ServerContext";
import { endCallFirst } from "../hooks/useCalls";
import type { UseVoice } from "../hooks/useVoice";
import { enterVoice } from "../lib/enterVoice";
import { pressable } from "../lib/pressable";
import * as api from "../lib/tauri-bridge";
import { toast } from "../lib/toast";
import type { ChannelInfo } from "../lib/types";
import { loadVoiceState } from "../lib/voiceState";
import HoldToTalk from "./HoldToTalk";
import Icon from "./Icon";
import ServerText from "./ServerText";

/** Out of a voice channel: the sound and the place in the list. */
function useLeave(voice: UseVoice) {
  const { dispatch } = useApp();
  return async (serverId: string, channelId: number) => {
    await voice.leave().catch(() => {});
    await api.leaveVoice(serverId, channelId).catch(() => {});
    dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId });
    await loadVoiceState(dispatch, serverId, channelId).catch(() => {});
  };
}

/** The voice channels in a phone's list, with who is in them. A tap goes in. */
export function PhoneVoiceChannels({ serverId, voice }: { serverId: string; voice: UseVoice }) {
  const { state, dispatch } = useApp(), server = state.servers[serverId], [going, setGoing] = useState<number | null>(null);
  const rooms = (server?.channels ?? []).filter((c) => c.channel_type === "Voice").sort((a, b) => a.position - b.position);
  if (!rooms.length) return null;
  const enter = async (ch: ChannelInfo) => {
    if (going !== null || server.currentVoiceChannelId === ch.id) return;
    setGoing(ch.id);
    try { await endCallFirst(); await enterVoice(dispatch, serverId, ch.id); }
    catch (e) { toast.error(`Couldn't join ${ch.name}: ${e instanceof Error ? e.message : e}`); }
    setGoing(null);
  };
  return (
    <>
      <div className="channel-category">Voice channels</div>
      {rooms.map((ch) => {
        const there = server.voiceStates[ch.id] ?? [], here = server.currentVoiceChannelId === ch.id;
        return (
          <div key={ch.id}>
            <div className={`channel-item voice-channel${here ? " active" : ""}`} {...pressable} onClick={() => void enter(ch)}>
              <span className="channel-prefix"><Icon name="voice-channel" /></span>
              <ServerText serverId={serverId} text={ch.name} />
              {going === ch.id ? <span className="voice-count">joining</span> : there.length > 0 && <span className="voice-count">({there.length})</span>}
            </div>
            {there.length > 0 && <div className="voice-participants">{there.map((p) => {
              const live = voice.peers.find((x) => x.pubkey === p.publicKey);
              // Not among the others: that is oneself.
              const speaks = here && (live ? live.speaking : voice.localSpeaking);
              return (
                <div key={p.publicKey} className={`voice-participant${speaks ? " speaking" : ""}`}>
                  <span className={`voice-avatar${speaks ? " speaking" : ""}`}>{(p.displayName || "?").charAt(0).toUpperCase()}</span>
                  <span className="voice-participant-name">{p.displayName}</span>
                  {live?.deafened ? <span className="voice-participant-status" title="Deafened"><Icon name="headphones" slot="voice-deafened" /></span>
                    : live?.muted ? <span className="voice-participant-status" title="Muted"><Icon name="mic-off" slot="voice-muted" /></span> : null}
                </div>
              );
            })}</div>}
          </div>
        );
      })}
    </>
  );
}

/** The voice channel one is in, on top of whatever a phone shows. */
export function PhoneVoiceBar({ voice }: { voice: UseVoice }) {
  const { state } = useApp(), leave = useLeave(voice);
  const at = Object.entries(state.servers).find(([, s]) => s.currentVoiceChannelId != null);
  if (!at || !voice.inCall) return null;
  const [serverId, server] = at, id = server.currentVoiceChannelId!, people = server.voiceStates[id]?.length ?? 0;
  return (
    <div className="call-bar on" role="status">
      <Icon name="voice-channel" slot="call-bar" />
      <span className="call-words"><b>{server.channels.find((c) => c.id === id)?.name ?? "Voice"}</b>{people > 1 ? ` (${people})` : ""}</span>
      {voice.pushToTalk && !voice.mayNotSpeak && <HoldToTalk on={voice.transmitting} muted={voice.muted} blocked={voice.keysBlocked} short />}
      <button className="call-btn" aria-pressed={voice.muted} aria-label={voice.muted ? "Unmute" : "Mute"} onClick={() => void voice.setMute(!voice.muted)}><Icon name={voice.muted ? "mic-off" : "mic"} slot={voice.muted ? "call-mic-off" : "call-mic"} /></button>
      <button className="call-btn" aria-pressed={voice.deafened} aria-label={voice.deafened ? "Undeafen" : "Deafen"} onClick={() => void voice.setDeafen(!voice.deafened)}><Icon name="headphones" /></button>
      <button className="call-btn no" onClick={() => void leave(serverId, id)}>Leave</button>
      {voice.mayNotSpeak && <p className="hold-talk-note" role="status">This server lets you listen here, but not talk.</p>}
      {voice.soundProblem && <p className="hold-talk-note" role="status">{voice.soundProblem}</p>}
    </div>
  );
}

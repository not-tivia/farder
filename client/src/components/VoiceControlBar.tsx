import Icon from "./Icon";
import { useState } from "react";
import type { UseVoice } from "../hooks/useVoice";
import ShareSetupPopover from "./ShareSetupPopover";
import HoldToTalk from "./HoldToTalk";
import { SoundsButton } from "./Soundboard";
import CallGames from "./CallGames";
import { classifyQuality } from "../lib/connectionQuality";

interface Props {
  voice: UseVoice;
  channelName: string;
  serverId: string;
  channelId: number;
  selfInitial: string;
  // Full leave (audio + presence). Falls back to audio-only voice.leave() if omitted.
  onDisconnect?: () => void;
}

export default function VoiceControlBar({ voice, channelName, serverId, channelId, selfInitial, onDisconnect }: Props) {
  const [sharePopover, setSharePopover] = useState(false);

  if (!voice.inCall) return null;

  const q = voice.connectionQuality;
  const tier = q ? classifyQuality(q.rttMs, q.lossPct) : "unknown";
  const qualityTitle = q
    ? `Ping: ${Math.round(q.rttMs)} ms · Loss: ${q.lossPct.toFixed(1)}%`
    : "Measuring connection…";

  return (
    <div className="voice-control-bar">
      <div className="vcb-head">
        <span className="vcb-dot" /> Voice Connected
        <span className="vcb-channel"> &middot; {channelName}</span>
        <span
          className={`vcb-signal vcb-signal-${tier}`}
          title={qualityTitle}
          aria-label={qualityTitle}
        >
          <span className="vcb-signal-bar vcb-signal-bar-1" />
          <span className="vcb-signal-bar vcb-signal-bar-2" />
          <span className="vcb-signal-bar vcb-signal-bar-3" />
          <span className="vcb-signal-bar vcb-signal-bar-4" />
        </span>
      </div>
      <div className="vcb-self">
        <span className={`voice-avatar${voice.localSpeaking ? " speaking" : ""}`}>{selfInitial}</span>
        <span className="vcb-self-name">You</span>
        {voice.localSpeaking && <span className="vcb-self-status">speaking</span>}
      </div>
      {voice.mayNotSpeak && <p className="hold-talk-note" role="status">This server lets you listen here, but not talk.</p>}
      {voice.soundProblem && <p className="hold-talk-note" role="status">{voice.soundProblem}</p>}
      {voice.pushToTalk && !voice.mayNotSpeak && <HoldToTalk on={voice.transmitting} muted={voice.muted} blocked={voice.keysBlocked} />}
      <div className="vcb-buttons">
        <button
          className={`vcb-btn${voice.muted ? " active" : ""}`}
          title={voice.mayNotSpeak ? "You may not talk here" : voice.muted ? "Unmute" : "Mute"}
          aria-pressed={voice.muted}
          onClick={() => voice.setMute(!voice.muted)}
        ><Icon name={voice.muted ? "mic-off" : "mic"} slot={voice.muted ? "call-mic-off" : "call-mic"} /></button>
        <button
          className={`vcb-btn${voice.deafened ? " active" : ""}`}
          title={voice.deafened ? "Undeafen" : "Deafen"}
          aria-pressed={voice.deafened}
          onClick={() => voice.setDeafen(!voice.deafened)}
        ><Icon name="headphones" /></button>
        <button
          className={`vcb-btn${voice.camera.on ? " active" : ""}`}
          title={voice.camera.on ? "Turn your camera off" : "Turn your camera on"}
          aria-pressed={voice.camera.on || voice.camera.starting}
          onClick={() => void voice.camera.toggle()}
        ><Icon name="camera" slot="call-camera" /></button>
        {voice.isSharing ? (
          <button className={`vcb-btn active${voice.soundOnly ? "" : " vcb-live"}`} title={voice.soundOnly ? "Stop sharing sound" : "Stop sharing your screen"} onClick={() => { void voice.stopShare(); }}>
            {voice.soundOnly ? <Icon name="voice-channel" slot="share-sound" /> : <><span className="vcb-live-dot" /> LIVE</>}
          </button>
        ) : (
          <button
            className="vcb-btn"
            title={voice.someoneElseSharing ? "Someone else is already sharing" : "Share your screen or a sound"}
            disabled={voice.someoneElseSharing}
            onClick={() => setSharePopover((v) => !v)}
          ><Icon name="screen" /></button>
        )}
        {!voice.mayNotSpeak && <SoundsButton className="vcb-btn" />}
        <button className="vcb-btn leave" title="Disconnect" onClick={() => (onDisconnect ? onDisconnect() : voice.leave())}><Icon name="leave" /></button>
      </div>
      {voice.camera.note && <p className="hold-talk-note" role="status">{voice.camera.note}</p>}
      {voice.shareNote && <p className="hold-talk-note" role="status">{voice.shareNote}</p>}
      {voice.isSharing && !voice.soundOnly && voice.shareByProcessor && <p className="hold-talk-note" role="status">Your graphics card can't do the sharing, so the processor does. A game may run slower.</p>}
      <CallGames serverId={serverId} channelId={channelId} />
      <div className="vcb-e2e"><Icon name="lock" slot="call-lock" /> End-to-end encrypted</div>
      {sharePopover && !voice.isSharing && (
        <ShareSetupPopover voice={voice} onClose={() => setSharePopover(false)} />
      )}
    </div>
  );
}

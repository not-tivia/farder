import { useEffect, useState } from "react";
import { emit } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { CALL_DO_EVENT, clock, getCall, onCall, type CallAction, type CallView } from "../lib/calls";
import Icon from "./Icon";
import CallShare from "./CallShare";
import HoldToTalk from "./HoldToTalk";
import { SoundsButton } from "./Soundboard";
import { PHONE } from "../lib/system";

/** A private call, wherever it is shown: in the main window, the buddy list and the chat window of that person. */
export default function CallBar({ call }: { call: CallView }) {
  const [, tick] = useState(0);
  useEffect(() => {
    if (call.phase !== "on") return;
    const t = window.setInterval(() => tick((n) => n + 1), 1000);
    return () => window.clearInterval(t);
  }, [call.phase]);
  const ask = (action: CallAction, volume?: number) => void emit(CALL_DO_EVENT, { action, volume, server_id: call.server_id, channel_id: call.channel_id, name: call.name, apart: getCurrentWebviewWindow().label !== "main" });
  return (
    <div className={`call-bar ${call.phase}`} role="status">
      <Icon name="phone" slot="call-bar" />
      <span className="call-words" title={call.words}>
        {call.phase === "in" && (call.from ? <><b>{call.from}</b> is calling <b>{call.name}</b></> : <><b>{call.name}</b> is calling</>)}
        {call.phase === "out" && <>Calling <b>{call.name}</b>...</>}
        {call.phase === "on" && <><b>{call.name}</b>{call.group && (call.people ?? 0) > 1 ? ` (${call.people})` : ""} {clock(Date.now() - (call.since ?? Date.now()))}</>}
        {call.phase === "over" && call.words}
      </span>
      {call.phase === "on" && call.direct && <span className="call-direct" title={`Sound and pictures go straight to ${call.name}, not through the server. You can see each other's internet address.`}>Direct</span>}
      {call.phase === "on" && call.talking !== undefined && <HoldToTalk on={call.talking} muted={!!call.muted} blocked={call.blocked} short />}
      {call.phase === "in" && <button className="call-btn yes" onClick={() => ask("answer")}>Answer</button>}
      {call.phase === "in" && <button className="call-btn no" onClick={() => ask("hangup")}>Decline</button>}
      {call.phase === "on" && <button className="call-btn" aria-pressed={!!call.muted} aria-label={call.muted ? "Unmute" : "Mute"} title={call.muted ? "Unmute" : "Mute"} onClick={() => ask("mute")}><Icon name={call.muted ? "mic-off" : "mic"} slot={call.muted ? "call-mic-off" : "call-mic"} /></button>}
      {call.phase === "on" && !PHONE && <button className="call-btn" aria-pressed={!!call.camera} aria-label={call.camera ? "Turn your camera off" : "Turn your camera on"} title={call.camera ? "Turn your camera off" : "Turn your camera on"} onClick={() => ask("camera")}><Icon name="camera" slot="call-camera" /></button>}
      {call.phase === "on" && !PHONE && <SoundsButton className="call-btn" />}
      {call.phase === "on" && call.cameras && getCurrentWebviewWindow().label !== "main" && <button className="call-btn yes wide" onClick={() => ask("cameras")}><Icon name="camera" slot="call-camera" />Show their camera</button>}
      {call.phase === "on" && call.problem && <p className="hold-talk-note" role="status" title={call.problem}>{call.problem}</p>}
      {call.phase === "on" && call.cameraNote && <p className="hold-talk-note" role="status">{call.cameraNote}</p>}
      {call.phase === "on" && !PHONE && <CallShare call={call} onWatch={() => ask("watch")} onVolume={(v) => ask("volume", v)} />}
      {(call.phase === "on" || call.phase === "out") && <button className="call-btn no" onClick={() => ask("hangup")}>Hang up</button>}
    </div>
  );
}

/** The call of this Farder, for the main window. */
export function useCall(): CallView | null {
  const [call, set] = useState(getCall);
  useEffect(() => onCall(() => set(getCall())), []);
  return call;
}

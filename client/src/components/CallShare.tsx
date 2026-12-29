import { useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useShareSetup } from "../hooks/useVoice";
import type { CallView } from "../lib/calls";
import Icon from "./Icon";
import ShareSetupPopover from "./ShareSetupPopover";

/** Sharing the screen in a private call, and looking at theirs. One of the two at a time. Works in every window with a call bar. */
export default function CallShare({ call, onWatch, onVolume }: { call: CallView; onWatch: () => void; onVolume: (volume: number) => void }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      {call.shared
        ? <button className="call-btn yes wide" aria-pressed={!!call.watching} onClick={onWatch}><Icon name="screen" />{call.watching ? "Stop watching" : "Watch"}</button>
        : call.sharing
          ? <button className="call-btn wide" aria-pressed="true" title={call.soundOnly ? "Stop sharing sound" : "Stop sharing your screen"} onClick={() => void api.voiceStopScreenShare().catch(() => {})}><Icon name={call.soundOnly ? "voice-channel" : "screen"} slot={call.soundOnly ? "share-sound" : undefined} />Stop sharing</button>
          : <button className="call-btn" aria-label="Share your screen or a sound" title="Share your screen or a sound" onClick={() => setOpen(true)}><Icon name="screen" /></button>}
      {call.sharedVolume !== undefined && <label className="call-sound" title="How loud the shared sound is">
        <Icon name="voice-channel" slot="share-sound" />
        <input type="range" min={0} max={2} step={0.05} aria-label="How loud the shared sound is" value={call.sharedVolume} onChange={(e) => onVolume(Number(e.target.value))} />
      </label>}
      <Chooser open={open && !call.shared && !call.sharing} onClose={() => setOpen(false)} />
    </>
  );
}

function Chooser({ open, onClose }: { open: boolean; onClose: () => void }) {
  const setup = useShareSetup();
  return (
    <>
      {setup.shareNote && <p className="hold-talk-note" role="status">{setup.shareNote}</p>}
      {open && <ShareSetupPopover voice={setup} onClose={onClose} />}
    </>
  );
}

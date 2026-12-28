import { useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useShareSetup } from "../hooks/useVoice";
import type { CallView } from "../lib/calls";
import Icon from "./Icon";
import ShareSetupPopover from "./ShareSetupPopover";

/** Sharing the screen in a private call, and looking at theirs. One of the two at a time. Works in every window with a call bar. */
export default function CallShare({ call, onWatch }: { call: CallView; onWatch: () => void }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      {call.shared
        ? <button className="call-btn yes wide" aria-pressed={!!call.watching} onClick={onWatch}><Icon name="screen" />{call.watching ? "Stop watching" : "Watch"}</button>
        : call.sharing
          ? <button className="call-btn wide" aria-pressed="true" title="Stop sharing your screen" onClick={() => void api.voiceStopScreenShare().catch(() => {})}><Icon name="screen" />Stop sharing</button>
          : <button className="call-btn" aria-label="Share your screen" title="Share your screen" onClick={() => setOpen(true)}><Icon name="screen" /></button>}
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

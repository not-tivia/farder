import { useEffect } from "react";
import { voiceHoldTalk } from "../lib/tauri-bridge";
import { keyName } from "../lib/voiceKeys";
import { useVoiceKeys } from "../hooks/useVoiceKeys";

/** Push-to-talk on screen: says which key to hold, lights up while the microphone is open, and works as a button too. */
export default function HoldToTalk({ on, muted, blocked, short }: { on: boolean; muted: boolean; blocked?: string | null; short?: boolean }) {
  const keys = useVoiceKeys();
  const hold = (v: boolean) => void voiceHoldTalk(v).catch(() => {});
  // Never left open: not by a window that loses the mouse, nor by a bar that disappears.
  useEffect(() => {
    const off = () => hold(false);
    window.addEventListener("blur", off);
    return () => { window.removeEventListener("blur", off); off(); };
  }, []);
  const why = `${blocked || "The program in front"} runs as administrator, so Windows hides your keys from Farder while it is in front. Start it normally, or start Farder as administrator too.`;
  return (
    <>
      <button
        type="button"
        className={`hold-talk${on && !muted ? " on" : ""}`}
        onPointerDown={(e) => { if (e.button === 0) { e.currentTarget.setPointerCapture(e.pointerId); hold(true); } }}
        onLostPointerCapture={() => hold(false)}
        title={keys.everywhere ? "Works while a game is in front too. You can also hold this button." : "Works while Farder is in front. You can also hold this button."}
      >
        <span className="hold-talk-dot" />
        {muted ? "Muted" : on ? "Talking" : `Hold ${keyName(keys.talk)} to talk`}
      </button>
      {blocked != null && (
        <p className={`hold-talk-note${short ? " short" : ""}`} role="status" title={why}>{short ? `Key hidden by ${blocked || "a program"}` : why}</p>
      )}
    </>
  );
}

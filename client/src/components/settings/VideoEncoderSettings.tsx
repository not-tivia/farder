import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import * as api from "../../lib/tauri-bridge";
import SettingsSection from "./SettingsSection";
import RadioOption from "./RadioOption";

/** Who does the work when you share your screen. */
export default function VideoEncoderSettings() {
  const [by, setBy] = useState<api.VideoEncoderChoice | null>(null);
  const [running, setRunning] = useState<api.VideoEncoderRunning | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    api.getVideoEncoder().then(([b, r]) => { setBy(b); setRunning(r); }).catch(() => setFailed(true));
    const un = listen<api.VideoEncoderRunning>("voice://share-encoder", (e) => setRunning(e.payload));
    return () => { void un.then((f) => f()); };
  }, []);
  const pick = (b: api.VideoEncoderChoice) => ({
    selected: by === b,
    onSelect: () => { api.setVideoEncoder(b).then(() => { setBy(b); setFailed(false); }).catch(() => setFailed(true)); },
  });
  return (
    <SettingsSection label="Screen sharing uses">
      <RadioOption {...pick("gpu")} label="Graphics card" description="Best for games: your processor stays free. If your card can't do it, Farder uses the processor and tells you." />
      <RadioOption {...pick("cpu")} label="Processor" description="Try this if friends see a broken picture, or if another program such as a recorder needs your graphics card." />
      <p className="settings-help">A change counts from the next time you share.</p>
      {by === "gpu" && running?.instead && <p className="settings-help" role="status">Your graphics card could not do it this time, so the processor does. The reason: {running.instead}</p>}
      {failed && <div className="error-text" role="alert">That did not work. Try again.</div>}
    </SettingsSection>
  );
}

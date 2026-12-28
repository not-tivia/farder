import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import * as api from "../../lib/tauri-bridge";
import SettingsSection from "./SettingsSection";
import RadioOption from "./RadioOption";
import More from "./More";

const SPOTS = ["top-left", "top-middle", "top-right", "bottom-left", "bottom-middle", "bottom-right"];

/** The small display on top of a game: when, and where on the screen. */
export default function TalkOverlaySettings() {
  const [s, setS] = useState<api.TalkOverlaySettings | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    const read = () => { api.getTalkOverlay().then(setS).catch(() => setFailed(true)); };
    read();
    const un = listen("talk:changed", read);
    return () => { void un.then((f) => f()); };
  }, []);
  const doIt = (p: Promise<void>) => { p.then(() => setFailed(false)).catch((e) => { console.warn("[talk]", e); setFailed(true); }); };
  const when = (w: api.TalkOverlaySettings["when"]) => ({ selected: s?.when === w, onSelect: () => doIt(api.setTalkOverlay({ when: w })) });
  return (
    <SettingsSection label="Show who is talking">
      <RadioOption {...when("game")} label="On top of games" description="During a call, while a game or video fills the screen." />
      <RadioOption {...when("always")} label="During every call" description="Also on top of your desktop and other programs." />
      <RadioOption {...when("off")} label="Never" />
      {s && s.when !== "off" && (
        <div className="talk-where">
          <select className="connect-input" aria-label="Where to show who is talking" value={s.spot} onChange={(e) => doIt(api.setTalkOverlay({ spot: e.target.value }))}>
            {s.spot === "dragged" && <option value="dragged">Where you dragged it</option>}
            {SPOTS.map((x) => <option key={x} value={x}>{(x[0].toUpperCase() + x.slice(1)).replace("-", " ")}</option>)}
          </select>
          <button className="xp-button quiet" onClick={() => doIt(api.startTalkPlace())}>Drag it into place</button>
        </div>
      )}
      <p className="settings-help">Only names and pictures of who is talking right now. Clicks go through it to the game.</p>
      <More>Some games have a setting called exclusive full screen. Windows shows nothing on top of those: choose borderless or windowed full screen in the game. When you share your whole screen, viewers see the names too.</More>
      {failed && <div className="error-text" role="alert">That did not work. Try again.</div>}
    </SettingsSection>
  );
}

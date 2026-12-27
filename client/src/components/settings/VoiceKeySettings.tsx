import { useEffect, useState } from "react";
import { setVoiceKey, type VoiceKeyName } from "../../lib/tauri-bridge";
import { chosenOnDown, chosenOnMouse, chosenOnUp, keyName } from "../../lib/voiceKeys";
import { useVoiceKeys } from "../../hooks/useVoiceKeys";
import KeybindRow from "./KeybindRow";

const ROWS: [VoiceKeyName, string][] = [["talk", "Hold to talk"], ["mute", "Mute or unmute me"], ["deafen", "Stop or start hearing everyone"]];

/** The keys for a call. Each is chosen by pressing it: a key, a combination, or a side button of the mouse. */
export default function VoiceKeySettings({ pushToTalk }: { pushToTalk: boolean }) {
  const keys = useVoiceKeys();
  const [choosing, setChoosing] = useState<VoiceKeyName | null>(null);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    if (!choosing) return;
    // Before everything else, so that the key does nothing but be chosen (Escape would close the settings).
    const keep = (e: Event) => { e.preventDefault(); e.stopPropagation(); };
    const save = (key: string | null) => {
      if (!key) return;
      setChoosing(null);
      setVoiceKey(choosing, key).then(() => setProblem(null), (err) => setProblem(String(err)));
    };
    const down = (e: KeyboardEvent) => { keep(e); if (e.code === "Escape") setChoosing(null); else save(chosenOnDown(e)); };
    const up = (e: KeyboardEvent) => { keep(e); save(chosenOnUp(e)); };
    const mouse = (e: MouseEvent) => { const k = chosenOnMouse(e); if (k) { keep(e); save(k); } };
    const back = (e: MouseEvent) => { if (e.button > 2) keep(e); }; // the side buttons would leave the page
    window.addEventListener("keydown", down, true); window.addEventListener("keyup", up, true);
    window.addEventListener("mousedown", mouse, true); window.addEventListener("mouseup", back, true);
    return () => {
      window.removeEventListener("keydown", down, true); window.removeEventListener("keyup", up, true);
      window.removeEventListener("mousedown", mouse, true); window.setTimeout(() => window.removeEventListener("mouseup", back, true), 500);
    };
  }, [choosing]);

  const rows = ROWS.filter(([which]) => (which === "talk" ? pushToTalk : keys.everywhere));
  return (
    <>
      {rows.map(([which, label]) => (
        <KeybindRow key={which} label={label} keyLabel={keyName(keys[which])} capturing={choosing === which}
          onRebind={() => { setProblem(null); setChoosing(choosing === which ? null : which); }}
          onClear={which !== "talk" && keys[which] ? () => void setVoiceKey(which, null).catch((e) => setProblem(String(e))) : undefined} />
      ))}
      {problem && <p className="settings-help" role="alert">{problem}</p>}
      {rows.length > 0 && (
        <p className="settings-help">
          {keys.everywhere
            ? "These work during a call, also while a game is in front, and the game still gets the key. A side button of the mouse or a combination such as Ctrl+Shift+M is safest: a plain letter also counts when you type it in another program. In Farder's own text boxes letters are just letters. Farder only checks the keys chosen here, only during a call. Escape cancels choosing."
            : "On this computer the key works while Farder is in front, and not while you type."}
        </p>
      )}
    </>
  );
}

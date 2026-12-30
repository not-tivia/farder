import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { openWeb } from "../../lib/phoneFiles";
import SettingsSection from "./SettingsSection";

const SOURCE = "https://github.com/not-tivia/farder";
/** Files inside the app (client/public/licenses, made by scripts/release/make_notices.py). */
const TEXTS = [{ file: "farder.txt", label: "Farder's licence" }, { file: "third-party.txt", label: "Everybody else's work in it" }];

export default function AboutSettings() {
  const [version, setVersion] = useState("");
  const [shown, setShown] = useState<string | null>(null);
  const [text, setText] = useState("");
  useEffect(() => { getVersion().then(setVersion).catch(() => {}); }, []);

  async function show(file: string) {
    if (shown === file) { setShown(null); return; }
    setText(""); setShown(file);
    try {
      const r = await fetch(`/licenses/${file}`);
      if (!r.ok) throw new Error(String(r.status));
      setText(await r.text());
    } catch (e) { setText(`Could not open it: ${e}`); }
  }

  return (
    <div className="settings-panel">
      <h2 className="settings-panel-title">About Farder</h2>
      <SettingsSection label={`Farder ${version}`}>
        <div className="settings-help">A place to talk with your friends, on a server that belongs to one of you.</div>
      </SettingsSection>
      <SettingsSection label="Free, and open to look into">
        <div className="settings-help">You may use, share and change Farder. If you give others a changed one, they must get its source code too. It comes with no warranty.</div>
        <button className="xp-button" onClick={() => void openWeb(SOURCE)}>Source code</button>
      </SettingsSection>
      <SettingsSection label="Licences">
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          {TEXTS.map((t) => <button key={t.file} className="xp-button" aria-expanded={shown === t.file} onClick={() => void show(t.file)}>{shown === t.file ? "Close" : t.label}</button>)}
        </div>
        {shown && <pre className="about-text" tabIndex={0}>{text || "Opening..."}</pre>}
      </SettingsSection>
    </div>
  );
}

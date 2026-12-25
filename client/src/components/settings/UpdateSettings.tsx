import { useState } from "react";
import { useUpdateStatus } from "../../hooks/useUpdateStatus";
import * as api from "../../lib/tauri-bridge";
import RadioOption from "./RadioOption";
import SettingsSection from "./SettingsSection";

const MODES: { id: api.UpdateMode; label: string; description: string }[] = [
  { id: "auto", label: "Automatic", description: "Downloads new versions quietly and puts them in when you quit Farder. It never restarts by itself." },
  { id: "ask", label: "Ask me", description: "Tells you when there is a new version. Nothing is downloaded until you say so." },
  { id: "off", label: "Off", description: "Never looks. You can still check here yourself." },
];

export default function UpdateSettings() {
  const [status, setStatus] = useUpdateStatus();
  const [busy, setBusy] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function run(what: string, job: () => Promise<void>) {
    setBusy(what); setError(null); setNote(null);
    try { await job(); } catch (e) { setError(String(e)); } finally { setBusy(null); }
  }
  const check = () => run("check", async () => {
    const s = await api.checkForUpdates();
    setStatus(s);
    if (s.offers.length === 0) setNote("You have the newest version.");
  });

  if (!status) return <div className="settings-panel"><h2 className="settings-panel-title">Updates</h2></div>;
  const blocked = !!status.unavailable;

  return (
    <div className="settings-panel">
      <h2 className="settings-panel-title">Updates</h2>
      <SettingsSection label={`You have Farder ${status.current}`}>
        {blocked
          ? <div style={{ fontSize: 11, color: "var(--xp-text-muted)" }}>{status.unavailable}</div>
          : <button className="xp-button" disabled={!!busy} onClick={check}>{busy === "check" ? "Checking..." : "Check now"}</button>}
        {note && <div style={{ marginTop: 8 }}>{note}</div>}
        {error && <div className="error-text" style={{ marginTop: 8 }}>{error}</div>}
      </SettingsSection>
      {status.offers.map((o) => (
        <SettingsSection key={`${o.optional}-${o.version}`} label={o.optional ? `Farder ${o.version} (optional)` : `Farder ${o.version}`}>
          {o.optional && <div style={{ marginBottom: 6 }}>This one is not sent to everybody. Take it if you want to try it early.</div>}
          {o.notes && <div style={{ whiteSpace: "pre-wrap", marginBottom: 8 }}>{o.notes}</div>}
          <button className="xp-button" disabled={!!busy} onClick={() => run(o.version, () => api.installUpdate(o.version))}>
            {busy === o.version ? "Updating..." : o.ready ? "Restart now" : "Update now"}
          </button>
          <div style={{ fontSize: 11, color: "var(--xp-text-muted)", marginTop: 6 }}>
            Farder closes, updates and opens again by itself. A call you are in ends, and servers you host on this computer pause until it is back.
          </div>
        </SettingsSection>
      ))}
      <SettingsSection label="New versions">
        {MODES.map((m) => (
          <RadioOption key={m.id} selected={status.mode === m.id} label={m.label} description={m.description}
            onSelect={() => void run("mode", async () => setStatus(await api.setUpdateMode(m.id)))} />
        ))}
        <div style={{ fontSize: 11, color: "var(--xp-text-muted)", marginTop: 6 }}>
          Farder asks farder.xyz for the newest version number. Every update is signed, and a changed or older one is refused.
        </div>
      </SettingsSection>
    </div>
  );
}

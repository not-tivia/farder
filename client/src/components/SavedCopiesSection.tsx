import { useEffect, useState } from "react";
import SettingsSection from "./settings/SettingsSection";
import * as api from "../lib/tauri-bridge";
import { describeSaved } from "../lib/serverCopy";
import { DEVICE } from "../lib/system";

/** The copies of servers on this computer. One of a server that left the list can only be deleted here. */
export default function SavedCopiesSection() {
  const [copies, setCopies] = useState<api.SavedCopy[]>([]);
  const [error, setError] = useState<string | null>(null);
  const look = () => { api.listSavedCopies().then(setCopies).catch((e) => setError(String(e))); };
  useEffect(look, []);
  if (copies.length === 0 && !error) return null;

  async function remove(c: api.SavedCopy) {
    if (!window.confirm(`Delete the copy of ${c.copy.name || "this server"} from this ${DEVICE}? This cannot be undone.`)) return;
    setError(null);
    try { await api.deleteSavedCopy(c.id); } catch (e) { setError(String(e)); }
    look();
  }

  return (
    <SettingsSection label={`Copies of servers on this ${DEVICE}`}>
      {copies.map((c) => (
        <div key={c.id} style={{ display: "flex", alignItems: "center", gap: 8, justifyContent: "space-between", marginBottom: 6 }}>
          <span><b>{c.copy.name || "A server"}</b> <span className="settings-help">{describeSaved(c.copy, Date.now() / 1000)}</span></span>
          {c.in_list
            ? <span className="settings-help">See its settings, Backup copy</span>
            : <button type="button" className="xp-button" onClick={() => void remove(c)}>Delete</button>}
        </div>
      ))}
      {error && <div className="error-text">{error}</div>}
    </SettingsSection>
  );
}

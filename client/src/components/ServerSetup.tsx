import { useRef, useState } from "react";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import type { AddedSetup } from "../lib/tauri-bridge";
import Dialog from "./Dialog";

const list = (names: string[]) => names.length > 12 ? `${names.slice(0, 12).join(", ")} and ${names.length - 12} more` : names.join(", ");

/** Server Settings, General, for the owner: this server's roles and channels for use elsewhere, and those of another server for here
 *  (docs/modules/server-setup.md). */
export default function ServerSetup({ serverId }: { serverId: string }) {
  const { state } = useApp();
  const picker = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [plan, setPlan] = useState<{ setup: string; from: string; would: AddedSetup } | null>(null);
  const [everybody, setEverybody] = useState(true);
  const owner = state.servers[serverId]?.ownerPublicKey ?? null;
  // The other servers of the same owner that are connected.
  const mine = state.serverList.filter((s) => s.id !== serverId && owner && state.servers[s.id]?.connected && state.servers[s.id].ownerPublicKey === owner);

  async function run(what: () => Promise<void>) {
    setBusy(true); setError(null); setNote(null);
    try { await what(); } catch (e) { setError(String(e)); } finally { setBusy(false); }
  }
  const look = (from: string, get: () => Promise<string>) => run(async () => {
    const setup = await get(), would = await api.addSetup(serverId, setup, true, true);
    setEverybody(true); setPlan({ setup, from, would });
  });
  const w = plan?.would;
  const nothing = !!w && !w.roles.length && !w.categories.length && !w.channels.length && !w.everybody && !w.filter;

  return (
    <div className="connect-section">
      <div className="connect-section-title">Copy the setup of a server</div>
      <p className="settings-help">Roles, categories, channels, who may do what in them, and the word filter. No people, no messages, and no encrypted channels.</p>
      <div className="setup-row">
        <button className="xp-button" disabled={busy} onClick={() => void run(async () => { if (await api.saveSetup(serverId)) setNote("Saved."); })}>Save this one as a file</button>
        <button className="xp-button" disabled={busy} onClick={() => picker.current?.click()}>Add one from a file</button>
        {mine.length > 0 && (
          <select className="connect-input" aria-label="Add the setup of another server of yours" disabled={busy} value="" onChange={(e) => {
            const other = mine.find((s) => s.id === e.target.value);
            if (other) void look(other.name, () => api.getSetup(other.id));
          }}>
            <option value="">Add one from my other server...</option>
            {mine.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}
          </select>
        )}
        <input ref={picker} type="file" accept=".json,application/json" hidden aria-label="A setup file" onChange={(e) => {
          const file = e.target.files?.[0];
          e.target.value = ""; // the same file again is a choice too
          if (file) void look(file.name, () => file.text());
        }} />
      </div>
      {error && <div className="error-text">{error}</div>}
      {note && <div className="success-text">{note}</div>}
      {plan && w && (
        <Dialog title={`Add the setup from ${plan.from}`} onClose={() => setPlan(null)}>
          {nothing ? <p>This server has all of it already.</p> : <>
            {w.categories.length > 0 && <p><strong>New categories:</strong> {list(w.categories)}</p>}
            {w.channels.length > 0 && <p><strong>New channels:</strong> {list(w.channels)}</p>}
            {w.roles.length > 0 && <p><strong>New roles:</strong> {list(w.roles)}. Nobody has them until you give them out.</p>}
            {w.powerful.length > 0 && <p><strong>Look at these roles before you give them to somebody,</strong> they have power over other people or the server: {list(w.powerful)}</p>}
            {w.filter && <p>The word filter gets stricter.</p>}
            {w.everybody && <label className="connect-label"><input type="checkbox" checked={everybody} onChange={(e) => setEverybody(e.target.checked)} /> Also change what everybody on this server may do</label>}
          </>}
          {w.kept > 0 && !nothing && <p className="settings-help">{w.kept === 1 ? "One thing is" : `${w.kept} things are`} here already, by name, and will stay as they are.</p>}
          {w.encrypted > 0 && <p className="settings-help">{w.encrypted === 1 ? "One encrypted channel is" : `${w.encrypted} encrypted channels are`} not in it: make those yourself.</p>}
          {error && <div className="error-text">{error}</div>}
          <div className="connect-actions">
            {!nothing && <button className="xp-button" disabled={busy} onClick={() => void run(async () => { await api.addSetup(serverId, plan.setup, everybody, false); setPlan(null); setNote("Added."); })}>{busy ? "Adding..." : "Add"}</button>}
            <button className="xp-button quiet" onClick={() => setPlan(null)}>{nothing ? "Close" : "Cancel"}</button>
          </div>
        </Dialog>
      )}
    </div>
  );
}

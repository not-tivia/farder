import { useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import type { CardInfo } from "../lib/types";
import RoleChecks from "./RoleChecks";
import { ServerChannelSelect } from "./ServerChannelSelect";

/** Posts a menu where people pick roles themselves, or changes `card`. */
export default function RoleMenuForm({ serverId, card, onDone }: { serverId: string; card?: CardInfo; onDone: (a: api.CardAnswer) => void }) {
  const roles = useApp().state.servers[serverId]?.roles ?? [];
  const [channel, setChannel] = useState<number | null>(card?.channel_id ?? null);
  const [title, setTitle] = useState(card?.title ?? "");
  const [text, setText] = useState(card?.text ?? "");
  const [chosen, setChosen] = useState<number[]>(card?.buttons.map((b) => b.id) ?? []);
  const [oneOnly, setOneOnly] = useState(card?.kind === "roles-one");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function post() {
    if (channel == null) return;
    setBusy(true); setError(null);
    try {
      const answer = await api.postRoleMenu(serverId, channel, { title, text, roles: chosen, one_only: oneOnly }, card?.id ?? null);
      if (!card) { setTitle(""); setText(""); setChosen([]); setOneOnly(false); }
      onDone(answer);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  return (
    <>
      {!card && <div className="connect-section">
        <label className="connect-label" htmlFor="menu-channel">Channel</label>
        <ServerChannelSelect id="menu-channel" serverId={serverId} value={channel} onChange={setChannel} none="Choose a channel" />
      </div>}
      <div className="connect-section">
        <label className="connect-label" htmlFor="menu-title">Title</label>
        <input id="menu-title" className="connect-input" maxLength={120} value={title} placeholder="Which games do you play?" onChange={(e) => setTitle(e.target.value)} />
      </div>
      <div className="connect-section">
        <label className="connect-label" htmlFor="menu-text">Text (can stay empty)</label>
        <textarea id="menu-text" className="connect-input" rows={2} maxLength={1000} value={text} onChange={(e) => setText(e.target.value)} />
      </div>
      <div className="connect-section">
        <label className="connect-label">Roles to pick from</label>
        <RoleChecks roles={roles} chosen={chosen} onChange={setChosen} />
        <label className="settings-check"><input type="checkbox" checked={oneOnly} onChange={(e) => setOneOnly(e.target.checked)} /> Only one of them at a time</label>
      </div>
      <div className="connect-actions">
        <button className="xp-button" disabled={busy || channel == null || !title.trim() || !chosen.length} onClick={() => void post()}>{busy ? "Saving..." : card ? "Save" : "Post the menu"}</button>
      </div>
      {error && <div className="error-text">{error}</div>}
    </>
  );
}

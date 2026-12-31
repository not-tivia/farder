import { useCallback, useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import { memberDisplayName, publicKeyToString } from "../lib/types";
import { HOLD } from "../lib/system";

interface Props {
  serverId: string;
  channelName: (id: number) => string;
  /** Look again whenever this is another object. */
  changed: unknown;
  remove: (channelId: number, messageId: number, eventHash: string | null) => Promise<void>;
}

/** What moderators took out of sight. Nobody else sees any of it; from here it comes back or goes for good. */
export default function HiddenMessages({ serverId, channelName, changed, remove }: Props) {
  const members = useApp().state.servers[serverId]?.members ?? [];
  const [list, setList] = useState<api.HiddenMessage[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const name = (key: { bytes: number[] }) => {
    const m = members.find((m) => publicKeyToString(m.public_key) === publicKeyToString(key));
    return m ? memberDisplayName(m.display_name) : "somebody who left";
  };
  const look = useCallback(() => api.listHiddenMessages(serverId).then(setList, (e) => setError(String(e))), [serverId]);
  useEffect(() => { void look(); }, [look, changed]);

  async function act(what: () => Promise<void>) {
    setBusy(true); setError(null);
    try { await what(); } catch (e) { setError(String(e)); }
    await look();
    setBusy(false);
  }

  return (
    <div style={{ marginTop: 14 }}>
      <div className="connect-section-title">Hidden messages ({list.length})</div>
      <p className="settings-help">Taken out of sight, but not deleted. To hide one, {HOLD} it in its channel.</p>
      {error && <div className="error-text">{error}</div>}
      {list.map(({ message: m, hidden_by, hidden_at }) => (
        <div key={m.id} className="connect-section hidden-message" style={{ marginBottom: 10 }}>
          <div className="connect-section-title">{name(m.author)} in #{channelName(m.channel_id)}</div>
          <div style={{ fontSize: 12, marginBottom: 4, overflowWrap: "anywhere" }}>{m.content || "(no words)"}</div>
          <div className="settings-help">
            {m.attachments.length > 0 && <>{m.attachments.length} file(s) · </>}
            hidden by {name(hidden_by)} · {new Date(hidden_at * 1000).toLocaleString()}
          </div>
          <div style={{ display: "flex", gap: 6, marginTop: 8, flexWrap: "wrap" }}>
            <button className="xp-button" disabled={busy} onClick={() => void act(() => api.setMessageHidden(serverId, m.id, false))}>Show again</button>
            <button className="xp-button" disabled={busy} onClick={() => {
              if (window.confirm("Delete this message for good? This cannot be undone.")) void act(() => remove(m.channel_id, m.id, m.event_hash ?? null));
            }}>Delete for good</button>
          </div>
        </div>
      ))}
    </div>
  );
}

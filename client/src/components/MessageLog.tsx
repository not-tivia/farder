import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import { memberDisplayName, publicKeyToString } from "../lib/types";

/** Messages as they were before somebody changed or deleted them, for moderators. Nothing at all while the server keeps none. */
export default function MessageLog({ serverId, channelName }: { serverId: string; channelName: (id: number) => string }) {
  const members = useApp().state.servers[serverId]?.members ?? [];
  const [list, setList] = useState<api.LoggedMessage[]>([]), [days, setDays] = useState(0), [more, setMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const load = (before: number | null) => api.getMessageLog(serverId, before).then((page) => {
    setDays(page.days); setMore(page.entries.length === 50); setError(null);
    setList((l) => (before == null ? page.entries : [...l, ...page.entries]));
  });
  useEffect(() => {
    // An older server has no such thing, which is no error.
    void api.getKeptDays(serverId).then((d) => (d ? load(null) : undefined)).catch((e) => setError(String(e)));
  }, [serverId]); // eslint-disable-line react-hooks/exhaustive-deps
  const name = (key: { bytes: number[] }) => {
    const m = members.find((m) => publicKeyToString(m.public_key) === publicKeyToString(key));
    return m ? memberDisplayName(m.display_name) : "somebody who left";
  };
  if (!days && !error) return null;
  return (
    <div className="message-log">
      <div className="connect-section-title">Edited and deleted messages</div>
      <p className="settings-help">What they said before. Kept for {days} {days === 1 ? "day" : "days"}; every member can see that this is on.</p>
      {error && <div className="error-text">{error}</div>}
      {!error && !list.length && <p className="settings-help">Nothing yet.</p>}
      {list.map((e) => (
        <div key={e.id} className="logged-message">
          <div className="logged-message-head"><strong>{name(e.author)}</strong> in #{channelName(e.channel_id)}, {e.deleted ? "deleted" : "edited"}{publicKeyToString(e.by) !== publicKeyToString(e.author) && <> by {name(e.by)}</>} {new Date(e.at * 1000).toLocaleString()}</div>
          <div className="logged-message-text">{e.text || "(no words)"}</div>
          {e.files > 0 && <div className="settings-help">With {e.files} {e.files === 1 ? "file, which is" : "files, which are"} not kept.</div>}
        </div>
      ))}
      {more && <button className="xp-button quiet" onClick={() => void load(list[list.length - 1].id).catch((e) => setError(String(e)))}>Show older ones</button>}
    </div>
  );
}

import { useCallback, useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import { ConfirmDialog } from "./ConfirmDialog";

const day = (t: number) => new Date(t * 1000).toLocaleDateString([], { dateStyle: "medium" });

/** What happens to a deleted channel, for the question before it. An older server never gives it back. */
export function DeletedChannelText({ serverId, name }: { serverId: string; name: string }) {
  const [kept, setKept] = useState<boolean | null>(null);
  useEffect(() => { void api.serverVersion(serverId).then((v) => setKept(v >= api.KEEPS_DELETED_CHANNELS), () => setKept(false)); }, [serverId]);
  if (kept === null) return null;
  return <>Every message, file and thread in <strong>#{name}</strong> goes with it, for everyone on the server. {kept
    ? <>For 30 days you can bring it back in Server Settings, Channels. After that it is erased.</>
    : <strong>This cannot be undone.</strong>}</>;
}

/** Deleted channels that can still come back (docs/modules/server-safety.md). `version` changes when the list of channels does. */
export default function DeletedChannels({ serverId, version }: { serverId: string; version: number }) {
  const [list, setList] = useState<api.DeletedChannel[]>([]);
  const [erasing, setErasing] = useState<api.DeletedChannel | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => { api.getDeletedChannels(serverId).then(setList, (e) => setError(String(e))); }, [serverId]);
  useEffect(load, [load, version]);

  async function settle(c: api.DeletedChannel, erase: boolean) {
    setBusy(true); setError(null);
    try { await api.settleDeletedChannel(serverId, c.id, erase); setErasing(null); load(); }
    catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  if (list.length === 0 && !error) return null;
  return <div className="connect-section">
    <div className="connect-section-title">Deleted channels</div>
    <p className="settings-help">They can come back with everything in them until the day shown. After that they are erased.</p>
    {list.map((c) => <div key={c.id} className="organizer-row deleted-channel">
      <span className="organizer-name">#{c.name}</span>
      <span className="deleted-until">until {day(c.erase_at)}</span>
      <button className="xp-button" disabled={busy} onClick={() => void settle(c, false)}>Bring back</button>
      <button className="xp-button" disabled={busy} onClick={() => { setError(null); setErasing(c); }}>Erase now</button>
    </div>)}
    {error && !erasing && <div className="error-text">{error}</div>}
    {erasing && <ConfirmDialog title={`Erase #${erasing.name}?`} consequence={<><strong>This cannot be undone.</strong> Every message, file and thread in it is erased now.</>} confirmLabel="Erase"
      busy={busy} error={error} onCancel={() => { setErasing(null); setError(null); }} onConfirm={() => void settle(erasing, true)} />}
  </div>;
}

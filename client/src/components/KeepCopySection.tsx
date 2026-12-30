import { useCallback, useEffect, useState } from "react";
import { listen } from "../lib/events";
import * as api from "../lib/tauri-bridge";
import { DEVICE } from "../lib/system";
import { describeCopy } from "../lib/serverCopy";
import { useActiveServer } from "../context/ServerContext";
import { publicKeyToString, memberDisplayName } from "../lib/types";

/** The switch "Keep a copy of this server on my computer", and how the copy is doing. */
export default function KeepCopySection({ serverId, isOwner }: { serverId: string; isOwner: boolean }) {
  const server = useActiveServer();
  const [view, setView] = useState<api.ServerCopy | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const look = useCallback(() => { api.getServerCopy(serverId).then(setView).catch((e) => setError(String(e))); }, [serverId]);
  useEffect(() => {
    look();
    const off = ["copy:changed", "server:copy_answered"].map((name) =>
      listen<{ server_id: string }>(name, (e) => { if (e.payload.server_id === serverId) look(); }));
    return () => { off.forEach((p) => void p.then((f) => f())); };
  }, [serverId, look]);

  async function run(what: () => Promise<void>) {
    setBusy(true); setError(null);
    try { await what(); } catch (e) { setError(String(e)); }
    finally { setBusy(false); look(); }
  }

  const names = (keys: string[]) => keys.map((pk) => {
    const m = (server?.members ?? []).find((x) => publicKeyToString(x.public_key) === pk);
    return m ? memberDisplayName(m.display_name) : "somebody";
  }).join(", ");
  const kept = view && <>
    {view.holders.length > 0 && <div>The owner lets these people keep a copy: <b>{names(view.holders)}</b>.</div>}
    {view.doors.length > 0 && <div>While the host is off, everybody can go on here through: <b>{names(view.doors)}</b>.</div>}
  </>;

  if (!view) return error ? <div className="error-text">{error}</div> : null;
  if (view.hosted_here) {
    return <div className="connect-section"><div>This server runs on this computer, so everything is here already.</div>{kept}</div>;
  }
  const { text, problem } = describeCopy(view, Date.now() / 1000);
  return (
    <div className="connect-section">
      <label>
        <input type="checkbox" checked={view.on} disabled={busy || (!view.on && !view.supported)}
          onChange={(e) => { const on = e.target.checked; void run(() => api.setKeepCopy(serverId, on)); }} />
        <span>Keep a copy of this server on my {DEVICE}</span>
      </label>
      <div className="connect-hint">
        If the host is switched off or breaks, you can still read everything here. The copy is refreshed every half hour
        while you are connected; a very big server less often, to spare your disk.
      </div>
      <div className="connect-hint">
        {!isOwner && <>The owner is asked first, and nothing is copied before they say yes. </>}
        The copy holds <b>everything</b> on the server, also channels {isOwner ? "others" : "you"} cannot open and private
        messages between others. Only encrypted channels and locked private messages stay unreadable. It is not locked:
        whoever can use this {DEVICE} can read it.
      </div>
      {text && <div role="status">{text}</div>}
      {view.on && (view.allowed || view.open) && <>
        <label>
          <input type="checkbox" checked={view.open} disabled={busy || (!view.open && !view.can_open)}
            onChange={(e) => { const on = e.target.checked; void run(() => api.setCopyOpen(serverId, on)); }} />
          <span>Let the others use it while the host is off</span>
        </label>
        <div className="connect-hint">
          When the host does not answer and Farder is open here, everybody on the server can read it through your {DEVICE}, and
          write in ordinary channels. What they write is kept here and given to the host when it is back. They do not get to see
          your internet address. Somebody who was taken out of the server after your last copy can still
          get in there and write; the host does not take what they wrote.
        </div>
      </>}
      {kept}
      {(error ?? problem) && <div className="error-text">{error ?? problem}</div>}
      <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
        {view.on && view.allowed && view.supported && view.progress === null && (
          <button type="button" className="xp-button" disabled={busy} onClick={() => run(() => api.saveServerCopyNow(serverId))}>Save a copy now</button>
        )}
        {!view.on && view.copy && (
          <button type="button" className="xp-button" disabled={busy} onClick={() => {
            if (window.confirm(`Delete the copy of this server from this ${DEVICE}? This cannot be undone.`)) void run(() => api.deleteServerCopy(serverId));
          }}>Delete the copy</button>
        )}
      </div>
    </div>
  );
}

import { useEffect, useState } from "react";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { ConfirmDialog } from "./ConfirmDialog";
import { DEVICE } from "../lib/system";

/** In place of the chat: a server that has not answered since Farder started. `useReconnect` keeps trying. */
export default function UnreachableServer({ serverId, name }: { serverId: string; name: string }) {
  const { dispatch } = useApp();
  const [mine, setMine] = useState(true); // until known: a server that runs on this computer must not be removed here
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setMine(true); setAsking(false); setError(null);
    let here = true;
    api.getSavedServers().then((all) => { if (here) setMine(!!all.find((s) => s.id === serverId)?.local); }).catch(() => {});
    return () => { here = false; };
  }, [serverId]);

  async function remove() {
    setBusy(true); setError(null);
    try {
      await api.disconnectServer(serverId);
      dispatch({ type: "SERVER_REMOVED", serverId });
    } catch (e) { setError(String(e)); setBusy(false); }
  }

  return (
    <div className="waiting-approval-panel" role="status">
      <div className="waiting-approval-heading">Can't reach {name} right now</div>
      <div className="waiting-approval-text">
        {mine
          ? "This server runs on this computer, but it is not answering. Farder keeps trying. If it stays like this, restart Farder."
          : "The computer it runs on may be off or offline. Farder keeps trying, and opens it here by itself as soon as it is back."}
      </div>
      {!mine && <button className="xp-button quiet" onClick={() => setAsking(true)}>Remove it from my list</button>}
      {asking && (
        <ConfirmDialog
          title="Remove server"
          consequence={<>Farder stops looking for <strong>{name}</strong> and takes it off your list. To get back in you will need its invite link again. A copy of it on this {DEVICE} stays: Settings, Privacy &amp; Data.</>}
          confirmLabel="Remove"
          busy={busy}
          error={error}
          onCancel={() => setAsking(false)}
          onConfirm={() => void remove()}
        />
      )}
    </div>
  );
}

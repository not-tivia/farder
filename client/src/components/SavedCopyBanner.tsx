import { DEVICE, PHONE } from "../lib/system";
import { useEffect, useState } from "react";
import { useActiveServer, useActiveServerId } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { ConfirmDialog } from "./ConfirmDialog";
import { describeSaved } from "../lib/serverCopy";
import { publicKeyToString, memberDisplayName } from "../lib/types";

/**
 * Shown while this server is reached through a backup address instead of the host: the host is offline and
 * you are at a saved copy. The app keeps asking the host and switches back by itself. A copy an app keeps also takes
 * messages for the host (docs/modules/stand-in.md); one at a backup address is only read.
 */
export default function SavedCopyBanner() {
  const server = useActiveServer();
  const serverId = useActiveServerId();
  const [route, setRoute] = useState<string | null>(null);
  const [moved, setMoved] = useState<string | null>(null);
  const [owner, setOwner] = useState(false);
  const [asking, setAsking] = useState<string | null>(null); // how old the copy is
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const live = !!server?.connected && !server?.connectionLost;

  useEffect(() => {
    if (!serverId || !live) { setRoute(null); setMoved(null); return; }
    let cancelled = false;
    const look = () => {
      api.getConnectionRoute(serverId).then((r) => { if (!cancelled) setRoute(r); }).catch(() => {});
      api.getMovedHost(serverId).then((m) => { if (!cancelled) setMoved(m); }).catch(() => {});
    };
    look();
    const t = window.setInterval(look, 4000);
    return () => { cancelled = true; window.clearInterval(t); };
  }, [serverId, live]);

  const ownerKey = server?.ownerPublicKey ?? null;
  useEffect(() => { api.getPublicKey().then((pk) => setOwner(!!pk && pk === ownerKey)).catch(() => setOwner(false)); }, [ownerKey]);

  async function ask() {
    setError(null);
    const copy = (await api.getServerCopy(serverId!).catch(() => null))?.copy;
    setAsking(copy ? describeSaved(copy, Date.now() / 1000) : "of unknown age");
  }
  async function takeOver() {
    setBusy(true); setError(null);
    try { await api.runServerHere(serverId!); setAsking(null); } catch (e) { setError(String(e)); }
    setBusy(false);
  }

  if (moved) {
    return (
      <div className="recovery-banner" role="status">
        This server moved to a new host (<b>{moved}</b>). This computer is the old host: you can read here, but
        messages go to the new host only (the app keeps trying it and switches by itself).
      </div>
    );
  }
  if (!route) return null;
  if (route === "this computer") {
    return (
      <>
        <div className="recovery-banner" role="status">
          The host is offline. This is the copy kept on <b>this {DEVICE}</b>. Messages you write in ordinary channels wait here and
          go to the host when it is back; everything else has to wait. The app switches back by itself.
          {owner && !PHONE && serverId?.startsWith("farder://") && (
            <div style={{ marginTop: 6 }}>
              <button type="button" className="xp-button" onClick={() => void ask()}>Run the server from this computer</button>
            </div>
          )}
        </div>
        {asking && (
          <ConfirmDialog
            title="Run the server from this computer"
            consequence={<>
              Do this only if the old computer will not be back soon. <b>{server?.serverName}</b> then runs here, from this
              copy ({asking}): anything written after it was saved is not in it. Everybody&apos;s links go on working. People can
              use the server while Farder is open on this computer. If the old computer comes back, its server stops by itself
              and its files stay there.
            </>}
            confirmLabel="Run it here"
            busy={busy}
            error={error}
            onCancel={() => setAsking(null)}
            onConfirm={() => void takeOver()}
          />
        )}
      </>
    );
  }
  if (route.startsWith("copy:")) {
    const m = (server?.members ?? []).find((x) => publicKeyToString(x.public_key) === route.slice(5));
    return (
      <div className="recovery-banner" role="status">
        The host is offline. You are at the copy <b>{m ? memberDisplayName(m.display_name) : "another member"}</b> keeps, through their
        computer: the newest messages may be missing. Messages in ordinary channels go to the host when it is back; everything
        else has to wait. The app switches back by itself.
      </div>
    );
  }
  return (
    <div className="recovery-banner" role="status">
      The host is offline. You are reading a saved copy kept at <b>{route}</b>: you can read the history, but
      sending waits until the host is back (the app keeps checking and switches back by itself).
    </div>
  );
}

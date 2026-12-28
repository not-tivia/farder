import { useEffect, useState } from "react";
import { useActiveServer, useActiveServerId } from "../context/ServerContext";
import { getOwnPk } from "../hooks/useServerEvents";
import { publicKeyToString, memberDisplayName } from "../lib/types";
import * as api from "../lib/tauri-bridge";
import { toast } from "../lib/toast";

/** To the owner: a member asks to keep a copy of the server on their computer. Stays until it is answered. */
export default function CopyRequestBanner() {
  const server = useActiveServer();
  const serverId = useActiveServerId();
  const [ownPk, setOwnPk] = useState<string | null>(null);
  const [asking, setAsking] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const mine = !!ownPk && ownPk === (server?.ownerPublicKey ?? null) && !!server?.connected && !server?.connectionLost;

  useEffect(() => { void getOwnPk().then(setOwnPk); }, []);
  useEffect(() => {
    setAsking([]);
    if (!serverId || !mine) return;
    let gone = false;
    const look = () => { api.listReplicas(serverId).then((r) => { if (!gone) setAsking(r.asking); }).catch(() => {}); };
    look();
    window.addEventListener("farder:copy-asked", look);
    return () => { gone = true; window.removeEventListener("farder:copy-asked", look); };
  }, [serverId, mine]);

  const pk = asking[0];
  if (!serverId || !pk) return null;
  const who = (server?.members ?? []).find((m) => publicKeyToString(m.public_key) === pk);

  async function answer(yes: boolean) {
    setBusy(true);
    try { await api.setReplica(serverId!, pk, yes); setAsking((a) => a.filter((k) => k !== pk)); }
    catch (e) { toast.error(String(e)); }
    finally { setBusy(false); }
  }

  return (
    <div className="session-banner" role="status">
      <span>
        <b>{who ? memberDisplayName(who.display_name) : "A member"}</b> asks to keep a copy of this server on their
        computer. They could then read <b>everything</b> on it, also channels they cannot open, private
        messages between others and invite codes. Only encrypted channels and locked private messages stay unreadable. A copy once made cannot be taken back.
      </span>
      <button className="xp-button" type="button" disabled={busy} onClick={() => answer(true)}>Allow the copy</button>
      <button className="xp-button" type="button" disabled={busy} onClick={() => answer(false)}>No</button>
    </div>
  );
}

import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useActiveServer, useActiveServerId } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";

/** Messages written while the host was off that it did not take. The words stay until the person has seen them. */
export default function RefusedMessagesBanner() {
  const server = useActiveServer();
  const serverId = useActiveServerId();
  const log = server?.logServerId ?? null;
  const [list, setList] = useState<api.RefusedMessage[]>([]);

  useEffect(() => {
    if (!log) { setList([]); return; }
    let off = false;
    const look = () => { api.getRefusedMessages(log).then((l) => { if (!off) setList(l); }).catch(() => {}); };
    look();
    const stop = listen<{ server_id: string }>("held:refused", (e) => { if (e.payload.server_id === serverId) look(); });
    return () => { off = true; void stop.then((f) => f()); };
  }, [log, serverId]);

  if (!log || list.length === 0) return null;
  return (
    <div className="recovery-banner" role="alert">
      The host did not take {list.length === 1 ? "a message" : `${list.length} messages`} you wrote while it was off:
      <ul className="refused-messages">
        {list.map((m, i) => <li key={i}><q>{m.content}</q> ({m.reason})</li>)}
      </ul>
      <button type="button" className="xp-button" onClick={() => { void api.forgetRefusedMessages(log).then(() => setList([])); }}>OK, remove them</button>
    </div>
  );
}

import { useEffect, useRef, useState } from "react";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { backupWarningText } from "../lib/accountBackup";
import { toast } from "../lib/toast";

/**
 * Watches the locked copy of the account that a server keeps (Settings > Account recovery). At every connect the
 * app compares it with what it remembers; anything it did not do itself is said here until it is read. Checked for
 * every connected server, whichever is on screen.
 */
export default function AccountBackupBanner() {
  const { state } = useApp();
  const [found, setFound] = useState<Record<string, api.AccountBackupStatus>>({});
  const checked = useRef(new Set<string>());
  const live = Object.entries(state.servers).filter(([, s]) => s.connected && !s.connectionLost).map(([id]) => id).sort().join("\n");

  useEffect(() => {
    const now = new Set(live ? live.split("\n") : []);
    for (const id of [...checked.current]) if (!now.has(id)) checked.current.delete(id); // look again after a reconnect
    for (const id of now) {
      if (checked.current.has(id)) continue;
      checked.current.add(id);
      // The answer is kept even if another server connects meanwhile, or its warning would be lost.
      void api.accountBackupMayAsk(id)
        .then((ok) => (ok ? api.accountBackupStatus(id).then((s) => setFound((f) => ({ ...f, [id]: s }))) : undefined))
        .catch(() => { /* looked at again after a reconnect */ });
    }
  }, [live]);

  useEffect(() => {
    const opened = (e: Event) => {
      const { serverId } = (e as CustomEvent<{ serverId: string }>).detail;
      api.accountBackupStatus(serverId).then((s) => setFound((f) => ({ ...f, [serverId]: s }))).catch(() => { /* seen at the next connect */ });
    };
    window.addEventListener("farder:account-backup-opened", opened);
    return () => window.removeEventListener("farder:account-backup-opened", opened);
  }, []);

  const [id, s] = Object.entries(found).find(([, v]) => v.warning) ?? [];
  if (!id || !s?.warning) return null;

  async function read() {
    try { const after = await api.accountBackupAcknowledge(id!); setFound((f) => ({ ...f, [id!]: after })); }
    catch (e) { toast.error(String(e)); }
  }
  return (
    <div className="session-banner account-backup-banner" role="alert">
      <span><b>Your account:</b> {backupWarningText(s.warning, state.servers[id]?.serverName ?? "a server", s.last_opened)}</span>
      <button className="xp-button" onClick={read}>I have read this</button>
    </div>
  );
}

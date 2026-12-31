import { useState, type Dispatch } from "react";
import { useApp, type AppAction, type AppState } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { ConfirmDialog } from "./ConfirmDialog";
import Dialog from "./Dialog";

const nameOf = (state: AppState, id: string) => state.serverList.find((s) => s.id === id)?.name ?? state.servers[id]?.serverName ?? "this server";

/** Out of the call there, out of the server, and off the list. */
async function leaveOne(state: AppState, dispatch: Dispatch<AppAction>, serverId: string, gone: () => void) {
  const server = state.servers[serverId];
  if (server?.currentVoiceChannelId != null) { await api.voiceLeave().catch(() => {}); dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId }); }
  await api.leaveServer(serverId, server?.logServerId ?? null);
  await api.disconnectServer(serverId).catch(() => {});
  gone();
  dispatch({ type: "SERVER_REMOVED", serverId });
}

/** Asks first, then takes us out of the server and off the list. Not for the owner: the server would be without one. */
export default function LeaveServer({ serverId, onClose }: { serverId: string; onClose: () => void }) {
  const { state, dispatch } = useApp();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function leave() {
    setBusy(true); setError(null);
    try { await leaveOne(state, dispatch, serverId, onClose); } catch (e) { setError(String(e)); setBusy(false); }
  }

  return (
    <ConfirmDialog
      title="Leave server"
      consequence={<>You are no longer a member of <strong>{nameOf(state, serverId)}</strong>, and it goes off your list. What you wrote stays there. To come back you need an invite.</>}
      confirmLabel="Leave"
      busy={busy}
      error={error}
      onCancel={onClose}
      onConfirm={() => void leave()}
    />
  );
}

/** The same for several at once. `ids`: the servers one can leave. One that refuses stays on the list, with the reason. */
export function LeaveServers({ ids, onClose }: { ids: string[]; onClose: () => void }) {
  const { state, dispatch } = useApp();
  const [picked, setPicked] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<Record<string, string>>({});
  const n = picked.filter((id) => ids.includes(id)).length;

  async function leave() {
    setBusy(true); setFailed({});
    const no: Record<string, string> = {};
    for (const id of picked) { if (!ids.includes(id)) continue; try { await leaveOne(state, dispatch, id, () => {}); } catch (e) { no[id] = String(e); } }
    if (Object.keys(no).length === 0) { onClose(); return; }
    setFailed(no); setPicked(Object.keys(no)); setBusy(false);
  }

  return (
    <Dialog title="Leave several servers" onClose={busy ? undefined : onClose}>
      <p className="settings-help">Choose the servers you want to leave. What you wrote stays there, and to come back you need an invite. Your own servers, and servers that do not answer at the moment, are not in this list.</p>
      <div className="leave-list">
        {ids.map((id) => <div key={id}>
          <label className="tick-row"><input type="checkbox" disabled={busy} checked={picked.includes(id)} onChange={(e) => setPicked(e.target.checked ? [...picked, id] : picked.filter((x) => x !== id))} /><span>{nameOf(state, id)}</span></label>
          {failed[id] && <div className="error-text">{failed[id]}</div>}
        </div>)}
      </div>
      <div className="connect-actions">
        <button className="xp-button" disabled={busy} onClick={onClose}>Cancel</button>
        <button className="xp-button" disabled={busy || n === 0} onClick={() => void leave()}>{busy ? "Leaving…" : n === 1 ? "Leave 1 server" : `Leave ${n} servers`}</button>
      </div>
    </Dialog>
  );
}

import { useState } from "react";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { ConfirmDialog } from "./ConfirmDialog";

/** Asks first, then takes us out of the server and off the list. Not for the owner: the server would be without one. */
export default function LeaveServer({ serverId, onClose }: { serverId: string; onClose: () => void }) {
  const { state, dispatch } = useApp();
  const server = state.servers[serverId], name = state.serverList.find((s) => s.id === serverId)?.name ?? server?.serverName ?? "this server";
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function leave() {
    setBusy(true); setError(null);
    try {
      if (server?.currentVoiceChannelId != null) { await api.voiceLeave().catch(() => {}); dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId }); }
      await api.leaveServer(serverId, server?.logServerId ?? null);
      await api.disconnectServer(serverId).catch(() => {});
      onClose();
      dispatch({ type: "SERVER_REMOVED", serverId });
    } catch (e) { setError(String(e)); setBusy(false); }
  }

  return (
    <ConfirmDialog
      title="Leave server"
      consequence={<>You are no longer a member of <strong>{name}</strong>, and it goes off your list. What you wrote stays there. To come back you need an invite.</>}
      confirmLabel="Leave"
      busy={busy}
      error={error}
      onCancel={onClose}
      onConfirm={() => void leave()}
    />
  );
}

import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";

/** Above a group chat that is a ticket: who can read it, and the button that closes it. Nothing for any other group. */
export default function TicketBar({ serverId, channelId, name, people }: { serverId: string; channelId: number; name: string; people: number }) {
  const [ticket, setTicket] = useState<api.TicketInfo | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Its name changes when somebody closes it or opens it again.
  useEffect(() => {
    let here = true;
    setTicket(null);
    void api.listTickets(serverId).then((all) => { if (here) setTicket(all.find((t) => t.channel_id === channelId) ?? null); }).catch(() => {});
    return () => { here = false; };
  }, [serverId, channelId, name]);
  if (!ticket) return null;
  const closed = ticket.closed_at != null;
  async function set(open: boolean) {
    setBusy(true); setError(null);
    try { await api.setTicket(serverId, channelId, open); } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }
  return (
    <div className="ticket-bar" role="status">
      <span className="ticket-bar-text">
        {closed ? `This ticket is closed. It is deleted on ${new Date((ticket.closed_at! + 7 * 86400) * 1000).toLocaleDateString()}.` : `Only the ${people} people in this ticket can read it.`}
      </span>
      <button className="xp-button quiet" disabled={busy} onClick={() => void set(closed)}>{closed ? "Open it again" : "Close the ticket"}</button>
      {error && <span className="error-text">{error}</span>}
    </div>
  );
}

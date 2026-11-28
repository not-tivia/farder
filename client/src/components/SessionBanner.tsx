import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import type { SessionInfo } from "../lib/tauri-bridge";
import { publicKeyToString } from "../lib/types";
import { toast } from "../lib/toast";

function timeLeft(endsAt: number, now: number): string {
  const s = Math.max(0, endsAt - now);
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), sec = s % 60;
  return h > 0 ? `${h} h ${m} min` : m > 0 ? `${m} min ${sec.toString().padStart(2, "0")} s` : `${sec} s`;
}

/**
 * Shown in a temporary session's channel: how it ends, the time left, and End session for its creator or the
 * server owner. Says plainly that the channel is not encrypted.
 */
export default function SessionBanner({ serverId, session, ownPk, isOwner }: {
  serverId: string; session: SessionInfo; ownPk: string | null; isOwner: boolean;
}) {
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000));
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (session.end_mode !== "Timed") return;
    const t = window.setInterval(() => setNow(Math.floor(Date.now() / 1000)), 1000);
    return () => window.clearInterval(t);
  }, [session.end_mode]);
  const canEnd = isOwner || (!!ownPk && publicKeyToString(session.creator) === ownPk);
  const how = session.end_mode === "Empty" ? "ends when everyone has left the voice channel"
    : session.end_mode === "Manual" ? "ends when the person who started it ends it"
    : session.ends_at ? `ends in ${timeLeft(session.ends_at, now)}` : "ends at a set time";

  async function end() {
    if (!window.confirm(`End the session "${session.name}"? Its channel goes away and the people who joined just for it are signed out.`)) return;
    setBusy(true);
    try { await api.endSession(serverId, session.id); }
    catch (e) { toast.error(`Couldn't end the session: ${e}`); }
    finally { setBusy(false); }
  }

  return (
    <div className="session-banner" role="status" aria-label="Session">
      <span><b>Session: {session.name}</b> &mdash; {how}</span>
      <span className="session-banner-note">Not encrypted: the server can read this channel.</span>
      {canEnd && <button className="xp-button" disabled={busy} onClick={end}>{busy ? "Ending..." : "End session"}</button>}
    </div>
  );
}

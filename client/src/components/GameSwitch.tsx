import { useState } from "react";
import * as api from "../lib/tauri-bridge";

/** Whether members can roll dice and play games (docs/modules/games.md). */
export default function GameSwitch({ serverId, start }: { serverId: string; start: boolean }) {
  const [on, setOn] = useState(start);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function change(next: boolean) {
    setBusy(true); setError(null);
    try { setOn((await api.setHelper(serverId, { Games: { on: next } })).games ?? next); }
    catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  return <>
    <p className="settings-help">Members can write /roll, /coin or /pick to leave something to chance, and play /tictactoe, /four or /rps with each other. The server rolls the dice, so nobody can cheat.</p>
    <label className="tick-row"><input type="checkbox" checked={on} disabled={busy} onChange={(e) => void change(e.target.checked)} /><span>Allow dice and games on this server</span></label>
    {error && <div className="error-text">{error}</div>}
  </>;
}

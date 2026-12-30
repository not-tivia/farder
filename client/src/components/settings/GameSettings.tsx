import { useCallback, useEffect, useState } from "react";
import * as api from "../../lib/tauri-bridge";
import { SYSTEM } from "../../lib/system";

/** Which game friends see, and the person's own say about it. Only shown while sharing games is on. */
export default function GameSettings() {
  const [g, setG] = useState<api.Games | null>(null);
  const [failed, setFailed] = useState(false);
  const read = useCallback(() => { api.getGames().then(setG).catch(() => setFailed(true)); }, []);
  useEffect(() => {
    read();
    const t = setInterval(read, 4000); // a game is opened or closed while this is on screen
    return () => clearInterval(t);
  }, [read]);
  const set = (path: string, name: string | null, forget = false) => {
    api.setGame(path, name, forget).then(() => { setFailed(false); read(); }).catch(() => setFailed(true));
  };
  if (!g) return null;
  return (
    <div className="game-settings">
      <div className="game-now" role="status">
        <span>{g.now ? <>Friends see now: <b>Playing {g.now.name}</b></> : "No game is open right now, or Farder does not know it."}</span>
        {g.now && <button className="xp-button quiet" onClick={() => set(g.now!.path, null)}>Never show this one</button>}
      </div>
      {g.says.map((s) => (
        <div key={s.path} className="game-row" title={s.path}>
          {s.name === null
            ? <span>{s.path.split(/[\\/]/).pop()}: never shown</span>
            : <label>Shown as <input className="connect-input" defaultValue={s.name} maxLength={80} aria-label={`Name for ${s.path.split(/[\\/]/).pop()}`}
                onBlur={(e) => { const n = e.target.value.trim(); if (n && n !== s.name) set(s.path, n); else e.target.value = s.name ?? ""; }}
                onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }} /></label>}
          <button className="xp-button quiet" onClick={() => set(s.path, null, true)}>Remove</button>
        </div>
      ))}
      <select className="connect-input" aria-label="Add a game" value="" onChange={(e) => { const o = g.open.find((x) => x.path === e.target.value); if (o) set(o.path, o.name); }}>
        <option value="">Add a game that is open now...</option>
        {g.open.map((o) => <option key={o.path} value={o.path}>{o.name}</option>)}
      </select>
      <p className="settings-help">{SYSTEM === "Windows" ? "Farder knows games from Steam, Epic and Xbox, and the ones Windows recognises." : "Farder knows games from Steam and a few others."} Friends only see the name. Other programs are never shown unless you add them here.</p>
      {failed && <div className="error-text" role="alert">That did not work. Try again.</div>}
    </div>
  );
}

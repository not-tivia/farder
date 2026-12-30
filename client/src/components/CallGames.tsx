import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { loadHistory } from "../lib/history";
import type { MessageInfo } from "../lib/types";
import CardWidget from "./CardWidget";
import Icon from "./Icon";

const GAMES = [["tictactoe", "Tic-tac-toe"], ["four", "Four in a row"], ["rps", "Rock, paper, scissors"], ["roll", "Roll a die"], ["coin", "Flip a coin"]] as const;

function cardOf(m: MessageInfo): number | null {
  try { const w = JSON.parse(m.widget ?? "null"); return w?.type === "card" && typeof w.id === "number" ? w.id : null; } catch { return null; }
}

/** Games between the people in a voice channel (docs/modules/games.md), below the buttons of the call. */
export default function CallGames({ serverId, channelId }: { serverId: string; channelId: number }) {
  const { state, dispatch } = useApp();
  const [here, setHere] = useState<string[]>([]);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** The newest game there was when I last looked. */
  const [seen, setSeen] = useState<number | null>(null);

  useEffect(() => {
    let current = true;
    setHere([]); setSeen(null); setOpen(false);
    // A server without games, or with them switched off, does not list them.
    api.listCommands(serverId).then((l) => { if (current) setHere(l.filter((c) => c.kind === "game").map((c) => c.trigger)); }).catch(() => {});
    loadHistory(dispatch, serverId, { id: channelId }).then((l) => { if (current) setSeen((s) => s ?? l[l.length - 1]?.id ?? 0); }).catch(() => { if (current) setSeen(0); });
    return () => { current = false; };
  }, [serverId, channelId, dispatch]);

  const games = (state.servers[serverId]?.messages[channelId] ?? []).filter((m) => cardOf(m) != null).slice(-3).reverse();
  const newest = games[0];
  useEffect(() => { if (open && newest) setSeen(newest.id); }, [open, newest?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!here.length) return null;
  const fresh = !open && seen !== null && newest && newest.id > seen;

  async function start(trigger: string) {
    setBusy(true); setError(null);
    try { await api.runCommand(serverId, trigger, channelId, ""); }
    catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  return (
    <>
      <button type="button" className={`call-games${fresh ? " fresh" : ""}`} aria-expanded={open} onClick={() => setOpen(true)}>
        <Icon name="game" slot="call-games" /><span>{fresh ? newest.content.split("\n")[0] : "Play a game"}</span>
      </button>
      <span className="call-games-say" role="status">{fresh ? newest.content.split("\n")[0] : ""}</span>
      {open && createPortal(
        <div className="share-modal-backdrop" onClick={() => setOpen(false)}>
          <div className="share-popover call-games-box" role="dialog" aria-label="Games in this call" onClick={(e) => e.stopPropagation()}>
            <div className="share-popover-head"><span>Games in this call</span><button className="share-popover-refresh" title="Close" aria-label="Close" onClick={() => setOpen(false)}><Icon name="leave" slot="close" /></button></div>
            <div className="call-games-pick">{GAMES.filter(([t]) => here.includes(t)).map(([t, name]) => <button key={t} type="button" className="xp-button quiet" disabled={busy} onClick={() => void start(t)}>{name}</button>)}</div>
            {error && <div className="error-text" role="alert">{error}</div>}
            {games.length ? games.map((m) => <CardWidget key={m.id} serverId={serverId} cardId={cardOf(m)!} onUnavailable={() => {}} />) : <p className="settings-help">Start one: everybody in this call sees it and can join.</p>}
          </div>
        </div>, document.body)}
    </>
  );
}

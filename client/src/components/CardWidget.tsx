import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { getActorPermissions, hasPermission, PERMISSIONS } from "../lib/permissions";
import { toast } from "../lib/toast";
import Icon from "./Icon";
import CardForm from "./CardForm";
import GameBoard, { onBoard } from "./GameBoard";
import Formatted from "./Formatted";
import { openPrivateChat } from "../lib/openPrivateChat";

let ownPk: string | null = null;

/** A message of the server with buttons (docs/modules/helpers.md): it shows what the server says and knows nothing of what it is about. */
export default function CardWidget({ serverId, cardId, onUnavailable }: { serverId: string; cardId: number; onUnavailable: () => void }) {
  const { state, dispatch } = useApp();
  const server = state.servers[serverId];
  const card = server?.cards[cardId];
  const [mine, setMine] = useState<number[]>([]);
  const [me, setMe] = useState(ownPk);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [changing, setChanging] = useState(false);
  const [asked, setAsked] = useState<{ id: number; words: string[] } | null>(null);

  const show = (a: api.CardAnswer) => { dispatch({ type: "CARD", serverId, payload: a.card }); setMine(a.mine); };
  // Always asked again: which buttons are ours is not in what everybody is told.
  useEffect(() => {
    let here = true;
    api.getCard(serverId, cardId).then((a) => { if (here) show(a); }).catch(() => { if (here) onUnavailable(); });
    if (!ownPk) void api.getPublicKey().then((pk) => { ownPk = pk; if (here) setMe(pk); });
    return () => { here = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [serverId, cardId]);

  if (!card) return null;
  const { bits } = me ? getActorPermissions(server.members, server.roles, me, server.ownerPublicKey) : { bits: 0n };
  const roles = card.kind.startsWith("roles");

  async function press(id: number, words: string[] = []) {
    setBusy(true); setError(null);
    try {
      const a = await api.pressCard(serverId, cardId, id, words);
      show(a);
      setAsked(null);
      if (a.said) toast.success(a.said);
      if (a.go_to != null) await openPrivateChat(dispatch, serverId, a.go_to);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  return (
    <div className="server-card">
      {card.title && <div className="server-card-title">{card.title}</div>}
      <GameBoard card={card} busy={busy} press={(id) => void press(id)} />
      {card.text && card.kind !== "four" && <div className="server-card-text"><Formatted text={card.text} /></div>}
      {card.buttons.length > 0 && <div className="server-card-buttons">
        {card.buttons.filter((b) => !onBoard(card, b.id)).filter((b) => !b.staff || hasPermission(bits, PERMISSIONS.MANAGE_SERVER)).map((b) => (
          <button key={b.id} type="button" className={`server-card-button${mine.includes(b.id) ? " on" : ""}`} aria-pressed={mine.includes(b.id)} disabled={busy} onClick={() => { if (b.ask.length) setAsked(asked ? null : { id: b.id, words: b.ask.map(() => "") }); else void press(b.id); }}>
            {b.colour && <span className="server-card-dot" style={{ background: b.colour }} />}
            <span className="server-card-label">{b.label}</span>
            {b.count != null && <span className="server-card-count">{b.count}</span>}
          </button>
        ))}
      </div>}
      {asked && card.buttons.some((b) => b.id === asked.id) && (
        <form className="server-card-ask" onSubmit={(e) => { e.preventDefault(); void press(asked.id, asked.words); }}>
          {card.buttons.find((b) => b.id === asked.id)?.ask.map((q, i) => (
            <label key={i}>{q}
              <textarea className="connect-input" rows={3} maxLength={1000} autoFocus={i === 0} value={asked.words[i] ?? ""} onChange={(e) => setAsked({ ...asked, words: asked.words.map((w, n) => (n === i ? e.target.value : w)) })} />
            </label>
          ))}
          <div className="connect-actions"><button type="button" className="xp-button quiet" onClick={() => setAsked(null)}>Cancel</button><button type="submit" className="xp-button" disabled={busy || asked.words.some((w) => !w.trim())}>Send</button></div>
        </form>
      )}
      {error && <div className="error-text">{error}</div>}
      {(card.status || roles) && <div className="server-card-foot">
        <span>{card.status}</span>
        {roles && hasPermission(bits, PERMISSIONS.MANAGE_ROLES) && (
          <button type="button" className="organizer-btn" title="Change this menu" onClick={() => setChanging(true)}><Icon name="settings" slot="change-card" /></button>
        )}
      </div>}
      {changing && createPortal(
        <div className="modal-overlay" onClick={() => setChanging(false)}>
          <div className="modal-dialog" role="dialog" aria-label="Change this menu" onClick={(e) => e.stopPropagation()}>
            <div className="modal-titlebar">
              <span>Change this menu</span>
              <button className="modal-close" onClick={() => setChanging(false)} aria-label="Close"><Icon name="leave" slot="close" /></button>
            </div>
            <div className="modal-body"><CardForm kind="roles" serverId={serverId} card={card} onDone={(a) => { show(a); setChanging(false); }} /></div>
          </div>
        </div>, document.body)}
    </div>
  );
}

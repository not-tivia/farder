import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { getActorPermissions, hasPermission, PERMISSIONS } from "../lib/permissions";
import { toast } from "../lib/toast";
import Icon from "./Icon";
import RoleMenuForm from "./RoleMenuForm";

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

  async function press(id: number) {
    setBusy(true); setError(null);
    try {
      const a = await api.pressCard(serverId, cardId, id);
      show(a);
      if (a.said) toast.success(a.said);
    } catch (e) { setError(String(e)); }
    finally { setBusy(false); }
  }

  return (
    <div className="server-card">
      {card.title && <div className="server-card-title">{card.title}</div>}
      {card.text && <div className="server-card-text">{card.text}</div>}
      <div className="server-card-buttons">
        {card.buttons.filter((b) => !b.staff || hasPermission(bits, PERMISSIONS.MANAGE_SERVER)).map((b) => (
          <button key={b.id} type="button" className={`server-card-button${mine.includes(b.id) ? " on" : ""}`} aria-pressed={mine.includes(b.id)} disabled={busy} onClick={() => void press(b.id)}>
            {b.colour && <span className="server-card-dot" style={{ background: b.colour }} />}
            <span className="server-card-label">{b.label}</span>
            {b.count != null && <span className="server-card-count">{b.count}</span>}
          </button>
        ))}
      </div>
      {error && <div className="error-text">{error}</div>}
      <div className="server-card-foot">
        <span>{card.status}</span>
        {roles && hasPermission(bits, PERMISSIONS.MANAGE_ROLES) && (
          <button type="button" className="organizer-btn" title="Change this menu" onClick={() => setChanging(true)}><Icon name="settings" slot="change-card" /></button>
        )}
      </div>
      {changing && createPortal(
        <div className="modal-overlay" onClick={() => setChanging(false)}>
          <div className="modal-dialog" role="dialog" aria-label="Change this menu" onClick={(e) => e.stopPropagation()}>
            <div className="modal-titlebar">
              <span>Change this menu</span>
              <button className="modal-close" onClick={() => setChanging(false)} aria-label="Close"><Icon name="leave" slot="close" /></button>
            </div>
            <div className="modal-body"><RoleMenuForm serverId={serverId} card={card} onDone={(a) => { show(a); setChanging(false); }} /></div>
          </div>
        </div>, document.body)}
    </div>
  );
}

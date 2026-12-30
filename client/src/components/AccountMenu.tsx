import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import * as api from "../lib/tauri-bridge";
import { editIcons } from "../lib/iconPictures";
import { useAccounts } from "../lib/accounts";
import { useClickAnchoredPosition } from "../lib/useClickAnchoredPosition";
import { ConfirmDialog } from "./ConfirmDialog";
import StatusItems from "./StatusItems";
import { menuItem } from "../lib/pressable";

/** The menu on your own name: online, away or busy, profile and status, switch accounts, log out. */
export default function AccountMenu({ position, onProfile, onClose }: {
  position: { x: number; y: number };
  /** null when no server is open, so there is no profile to show. */
  onProfile: (() => void) | null;
  onClose: () => void;
}) {
  const all = useAccounts();
  const ref = useRef<HTMLDivElement>(null);
  const [listing, setListing] = useState(false);
  const [ask, setAsk] = useState<{ id: string | null; out: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const style = useClickAnchoredPosition(ref, position);

  useEffect(() => {
    if (ask) return;
    const away = (e: MouseEvent) => { if (!ref.current?.contains(e.target as Node)) onClose(); };
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") onClose(); };
    document.addEventListener("mousedown", away);
    document.addEventListener("keydown", key);
    return () => { document.removeEventListener("mousedown", away); document.removeEventListener("keydown", key); };
  }, [ask, onClose]);

  function go(id: string | null) {
    setBusy(true); setError(null);
    api.switchAccount(id).catch((e) => { setError(String(e)); setBusy(false); setAsk((a) => a ?? { id, out: false }); });
  }
  /** Servers hosted here stop with the account, which other people notice: say so first. */
  const start = (id: string | null, out = false) => { if (all?.hosting) setAsk({ id, out }); else go(id); };
  const current = all?.accounts.find((a) => a.current);
  /** "Log out" chosen before the accounts were read: it waits for them, else the click would do nothing. */
  const [leaving, setLeaving] = useState(false);
  useEffect(() => { if (leaving && current) { setLeaving(false); start(current.id, true); } }, [leaving, current]);

  if (ask) return createPortal(
    <ConfirmDialog
      title={ask.out ? "Log out?" : "Switch accounts?"}
      consequence={all?.hosting
        ? "This account hosts a server on this computer. It goes offline for everybody until you open this account again. Farder closes and opens again."
        : "Farder closes and opens again."}
      confirmLabel={ask.out ? "Log out" : "Switch"} busy={busy} error={error} onCancel={onClose} onConfirm={() => go(ask.id)}
    />, document.body);

  return createPortal(
    <div ref={ref} className="context-menu account-menu" role="menu" aria-label="Your account" style={style}>
      <StatusItems onDone={onClose} />
      <div className="context-menu-separator" />
      {onProfile && <div className="context-menu-item" {...menuItem} onClick={onProfile}>Your profile</div>}
      <div className="context-menu-item" {...menuItem} aria-expanded={listing} onClick={() => setListing(!listing)}>Switch accounts</div>
      {listing && all && (
        <>
          {all.accounts.map((a) => (
            <div key={a.id} className="context-menu-item" {...menuItem} style={{ paddingLeft: 24 }} aria-current={a.current || undefined}
              onClick={() => (a.current ? onClose() : start(a.id))}>
              {a.name ?? "Account without a name"}{a.current ? " (open now)" : ""}
            </div>
          ))}
          <div className="context-menu-item" {...menuItem} style={{ paddingLeft: 24 }} onClick={() => start(null)}>+ Add an account</div>
        </>
      )}
      <div className="context-menu-item" {...menuItem} onClick={() => { onClose(); editIcons(); }}>Change icons</div>
      <div className="context-menu-separator" />
      <div className="context-menu-item" {...menuItem} onClick={() => setLeaving(true)}>Log out</div>
    </div>, document.body);
}

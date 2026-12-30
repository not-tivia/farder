import { useCallback, useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import { useApp } from "../context/ServerContext";
import { LEVELS_CHANGED, towardsNext, untilNext } from "../lib/levels";
import { memberDisplayName, publicKeyToString } from "../lib/types";
import Dialog from "./Dialog";
import Icon from "./Icon";
import MemberAvatar from "./MemberAvatar";

/** The button above the member list. Not there while the server has no levels. */
export function LevelsButton({ serverId }: { serverId: string }) {
  const [on, setOn] = useState(false), [open, setOpen] = useState(false);
  useEffect(() => {
    let gone = false;
    const look = () => { api.getLevels(serverId, null).then((l) => { if (!gone) setOn(l.on); }).catch(() => { if (!gone) setOn(false); }); };
    const changed = (e: Event) => { if ((e as CustomEvent<string>).detail === serverId) look(); };
    setOn(false); setOpen(false); look();
    window.addEventListener(LEVELS_CHANGED, changed);
    return () => { gone = true; window.removeEventListener(LEVELS_CHANGED, changed); };
  }, [serverId]);
  if (!on) return null;
  return <><button className="server-invite-btn levels-button" title="Levels" aria-label="Levels" onClick={() => setOpen(true)}><Icon name="trophy" slot="levels" /></button>
    {open && <LevelsDialog serverId={serverId} onClose={() => setOpen(false)} />}</>;
}

/** Who took part how much (docs/modules/levels.md). */
export default function LevelsDialog({ serverId, onClose }: { serverId: string; onClose: () => void }) {
  const members = useApp().state.servers[serverId]?.members ?? [];
  const [levels, setLevels] = useState<api.Levels | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => api.getLevels(serverId, null).then(setLevels).catch((e) => setError(String(e))), [serverId]);
  useEffect(() => { void load(); }, [load]);

  async function hide(hidden: boolean) {
    setBusy(true); setError(null);
    try { await api.hideMyLevel(serverId, hidden); await load(); } catch (e) { setError(String(e)); } finally { setBusy(false); }
  }

  const mine = levels?.about ? publicKeyToString(levels.about.who) : null;
  return (
    <Dialog title="Levels" onClose={onClose}>
      {!levels && !error && <p className="settings-help">Loading...</p>}
      {levels && levels.top.length === 0 && <p className="settings-help">Nobody has written anything since levels were switched on.</p>}
      {levels && levels.top.length > 0 && <ol className="levels-list">
        {levels.top.map((row) => {
          const key = publicKeyToString(row.who), m = members.find((x) => publicKeyToString(x.public_key) === key), name = m ? memberDisplayName(m.display_name) : "Somebody";
          return <li key={key} className={key === mine ? "me" : undefined}>
            <span className="levels-place">{row.place}</span>
            <MemberAvatar className="member-avatar-mini" serverId={serverId} publicKey={key} profileHash={m?.profile_hash} name={name} />
            <span className="levels-who"><span>{name}</span><span className="levels-bar" role="img" aria-label={untilNext(row)} title={untilNext(row)}><span style={{ width: `${Math.round(towardsNext(row) * 100)}%` }} /></span></span>
            <span className="levels-level">Level {row.level}</span>
          </li>;
        })}
      </ol>}
      {levels?.about && <p className="settings-help">You: level {levels.about.level}, place {levels.about.place}. {untilNext(levels.about)}. A minute counts when you write something in it.</p>}
      {levels && <label className="tick-row"><input type="checkbox" disabled={busy} checked={levels.hidden} onChange={(e) => void hide(e.target.checked)} /><span>Do not count me</span></label>}
      {levels && <p className="settings-help">{levels.hidden ? "You are not in the list, and nothing is counted for you." : "Then you are not in the list, and what was counted for you is erased."}</p>}
      {error && <div className="error-text">{error}</div>}
    </Dialog>
  );
}

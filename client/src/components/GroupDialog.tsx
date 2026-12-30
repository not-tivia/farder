import { useState } from "react";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { groupName } from "../lib/buddy";
import { GROUP_MAX } from "../lib/privateChat";
import { openPrivateChat } from "../lib/openPrivateChat";
import { isDeletedUser, memberDisplayName, publicKeyToString, type DmEntry, type MemberInfo } from "../lib/types";
import Dialog from "./Dialog";
import MemberAvatar from "./MemberAvatar";

function Person({ serverId, m, children, pick }: { serverId: string; m: MemberInfo; children?: React.ReactNode; pick?: boolean }) {
  const face = <><MemberAvatar className="dm-avatar-mini" serverId={serverId} publicKey={publicKeyToString(m.public_key)} profileHash={m.profile_hash} name={m.display_name} /><span className="group-name">{memberDisplayName(m.display_name)}</span>{children}</>;
  return pick ? <label className="group-person">{face}</label> : <div className="group-person">{face}</div>;
}

/** Makes a group chat, or (`channelId`) shows who is in one: add, take out, name, leave. */
export default function GroupDialog({ serverId: from, channelId, own, onClose }: { serverId: string; channelId: number | null; own: string | null; onClose: () => void }) {
  const { state, dispatch } = useApp();
  const [serverId, setServerId] = useState(from);
  const server = state.servers[serverId];
  const group = channelId === null ? undefined : server?.dms.find((d) => d.channel.id === channelId && d.group)?.group;
  const [name, setName] = useState(group?.name ?? ""), [picked, setPicked] = useState<string[]>([]), [find, setFind] = useState("");
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null), [leaving, setLeaving] = useState(false), [alsoLeave, setAlsoLeave] = useState<string[]>([]);
  if (channelId !== null && !group) return <Dialog title="Group chat" onClose={onClose}><p className="settings-help">You are not in this group any more.</p></Dialog>;

  const inside = new Set(group?.members.map((m) => publicKeyToString(m.public_key)) ?? (own ? [own] : []));
  const key = (m: MemberInfo) => publicKeyToString(m.public_key);
  const others = (server?.members ?? []).filter((m) => !m.is_bot && m.session_id == null && !isDeletedUser(m.public_key) && !inside.has(key(m)))
    .sort((a, b) => memberDisplayName(a.display_name).localeCompare(memberDisplayName(b.display_name)));
  const shown = others.filter((m) => picked.includes(key(m)) || memberDisplayName(m.display_name).toLowerCase().includes(find.trim().toLowerCase())).slice(0, 60);
  const room = GROUP_MAX - Math.max(inside.size, 1) - picked.length;
  const servers = state.serverList.filter((s) => state.servers[s.id]?.connected);

  /** Does it, and shows how it is afterwards. */
  const run = (what: () => Promise<DmEntry | void>, after?: () => void) => void (async () => {
    setBusy(true); setError(null);
    try {
      const made = await what();
      if (made) await openPrivateChat(dispatch, serverId, made.channel.id);
      else dispatch({ type: "SET_DMS", serverId, payload: await api.listDms(serverId) });
      after?.();
    } catch (e) { setError(String(e)); }
    setBusy(false);
  })();
  const add = async () => { for (const pk of picked) { await api.changeGroup(serverId, channelId!, { add: pk }); setPicked((all) => all.filter((k) => k !== pk)); } };

  const choose = (
    <>
      {others.length > 7 && <input className="connect-input" type="search" aria-label="Find someone" placeholder="Find someone" value={find} onChange={(e) => setFind(e.target.value)} />}
      <div className="group-list">
        {shown.map((m) => (
          <Person key={key(m)} serverId={serverId} m={m} pick>
            <input type="checkbox" checked={picked.includes(key(m))} disabled={busy || (room <= 0 && !picked.includes(key(m)))} onChange={(e) => setPicked(e.target.checked ? [...picked, key(m)] : picked.filter((k) => k !== key(m)))} />
          </Person>
        ))}
        {others.length === 0 && <p className="settings-help">{group ? "Everybody here is in it already." : "Nobody else is here yet. Invite somebody first."}</p>}
      </div>
      {room <= 0 && <p className="settings-help" role="status">A group has at most {GROUP_MAX} people.</p>}
    </>
  );
  const naming = <input className="connect-input" aria-label="Name of the group" placeholder="Name (you can leave it empty)" maxLength={60} value={name} disabled={busy} onChange={(e) => setName(e.target.value)} />;

  if (!group) return (
    <Dialog title="New group chat" onClose={onClose} width={440}>
      <div className="group-dialog">
        {servers.length > 1 && (
          <label className="group-row">People from <select className="connect-input" value={serverId} disabled={busy} onChange={(e) => { setServerId(e.target.value); setPicked([]); }}>{servers.map((s) => <option key={s.id} value={s.id}>{s.name}</option>)}</select></label>
        )}
        {naming}
        {choose}
        <p className="settings-help">What you write can be read only by the people in the group. Everybody in it must be on the same server.</p>
        {error && <div className="error-text" role="alert">{error}</div>}
        <div className="group-foot"><button className="xp-button quiet" disabled={busy} onClick={onClose}>Cancel</button><button className="xp-button" disabled={busy || picked.length === 0} onClick={() => run(() => api.createGroup(serverId, name, picked), onClose)}>Make the group</button></div>
      </div>
    </Dialog>
  );

  const mine = group.owner === group.me, ticket = !inside.has(group.owner); // a ticket belongs to nobody in it (TicketBar.tsx)
  // Other groups to leave in one go, on any server. Not tickets: those are closed, not left.
  const more = servers.flatMap((s) => (state.servers[s.id]?.dms ?? []).flatMap((d) => d.group && !(s.id === serverId && d.channel.id === channelId) && d.group.members.some((m) => key(m) === d.group!.owner)
    ? [{ id: `${s.id} ${d.channel.id}`, server: s, channel: d.channel.id, me: d.group.me, name: groupName(d.group) }] : []));
  const leave = async () => {
    for (const g of more.filter((x) => alsoLeave.includes(x.id))) {
      await api.changeGroup(g.server.id, g.channel, { remove: g.me }); setAlsoLeave((all) => all.filter((id) => id !== g.id));
      if (g.server.id !== serverId) dispatch({ type: "SET_DMS", serverId: g.server.id, payload: await api.listDms(g.server.id) });
    }
    return api.changeGroup(serverId, channelId!, { remove: group.me });
  };
  if (leaving) return (
    <Dialog title="Leave this group?" onClose={() => setLeaving(false)}>
      <div className="group-dialog">
        <p>It goes away from your list and you cannot read it any more. Somebody in it can add you again; you will then see only what is written after that.</p>
        {more.length > 0 && <><h3>Leave others too</h3><div className="leave-list">{more.map((g) => (
          <label key={g.id} className="tick-row"><input type="checkbox" disabled={busy} checked={alsoLeave.includes(g.id)} onChange={(e) => setAlsoLeave(e.target.checked ? [...alsoLeave, g.id] : alsoLeave.filter((x) => x !== g.id))} />
            <span>{g.name}{servers.length > 1 && ` (${g.server.name})`}</span></label>))}</div></>}
        {error && <div className="error-text" role="alert">{error}</div>}
        <div className="group-foot"><button className="xp-button quiet" disabled={busy} onClick={() => setLeaving(false)}>Stay</button><button className="xp-button" disabled={busy} onClick={() => run(leave, onClose)}>{alsoLeave.length > 0 ? `Leave ${alsoLeave.length + 1} groups` : "Leave"}</button></div>
      </div>
    </Dialog>
  );
  return (
    <Dialog title="Group chat" onClose={onClose} width={440}>
      <div className="group-dialog">
        {ticket ? <p>{group.name}</p> : <div className="group-row">{naming}<button className="xp-button" disabled={busy || name.trim() === group.name} onClick={() => run(() => api.changeGroup(serverId, channelId!, { name }))}>Save</button></div>}
        <h3>In it ({group.members.length})</h3>
        <div className="group-list">
          {group.members.map((m) => (
            <Person key={key(m)} serverId={serverId} m={m}>
              {key(m) === group.me ? <span className="settings-help">You</span> : mine && <button className="call-btn" disabled={busy} onClick={() => run(() => api.changeGroup(serverId, channelId!, { remove: key(m) }))}>Take out</button>}
            </Person>
          ))}
        </div>
        <h3>Add people</h3>
        {choose}
        <p className="settings-help">Whoever you add sees only what is written from then on.</p>
        {error && <div className="error-text" role="alert">{error}</div>}
        <div className="group-foot"><button className="xp-button quiet" disabled={busy} onClick={() => setLeaving(true)}>Leave the group</button><button className="xp-button" disabled={busy || picked.length === 0} onClick={() => run(add, () => setPicked([]))}>Add</button></div>
      </div>
    </Dialog>
  );
}

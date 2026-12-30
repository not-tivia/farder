import { roleInk } from "../../lib/roleInk";
import { useEffect, useState } from "react";
import * as api from "../../lib/tauri-bridge";
import type { RoleInfo } from "../../lib/types";
import { hasPermission, PERMISSIONS as P, withParts } from "../../lib/permissions";

interface Power { bit: bigint; label: string; what?: string; fine?: true }
const POWERS: { name: string; powers: Power[] }[] = [
  { name: "Channels", powers: [
    { bit: 3n, label: "See and read channels" },
    { bit: 1n << 2n, label: "Write" },
    { bit: P.CREATE_CHANNELS, label: "Make channels", fine: true },
    { bit: P.EDIT_CHANNELS, label: "Change channels", what: "Name, topic, order, slow mode.", fine: true },
    { bit: P.DELETE_CHANNELS, label: "Delete channels, and bring them back", fine: true },
    { bit: P.MANAGE_CHANNEL, label: "Everything about channels", what: "Also who may do what in each of them." },
  ] },
  { name: "Messages", powers: [
    { bit: P.PIN_MESSAGES, label: "Pin messages", fine: true },
    { bit: P.MANAGE_MESSAGES, label: "Look after messages", what: "Pin, hide and delete what others wrote, and answer reports." },
  ] },
  { name: "People", powers: [
    { bit: P.TIMEOUT_MEMBERS, label: "Silence people for a while" },
    { bit: P.MANAGE_ROLES, label: "Give and change roles", what: "Only roles below their own, and only powers they have themselves." },
  ] },
  { name: "The server", powers: [
    { bit: P.MANAGE_SERVER, label: "Look after the server", what: "Categories, helpers, commands, word filter, audit log." },
    { bit: P.ADMIN, label: "Everything", what: "All of the above. Give it only to people you trust with the whole server." },
  ] },
];
/** On a server with a signed history these three come from the page Powers instead. */
const OLD_SERVER: Power[] = [
  { bit: 1n << 13n, label: "Invite people" },
  { bit: P.KICK_MEMBERS, label: "Remove people" },
  { bit: P.BAN_MEMBERS, label: "Ban people" },
];

/** What each role may do on the whole server. `mine`: what the person looking may do; nobody gives more than that. */
export default function RolePowers({ serverId, roles, mine, signed, onChange }: { serverId: string; roles: RoleInfo[]; mine: bigint; signed: boolean; onChange: (role: RoleInfo, permissions: number) => Promise<unknown> }) {
  // What was just clicked, until the server has said it to everybody, or refused.
  const [asked, setAsked] = useState<Record<number, number>>({});
  useEffect(() => { setAsked({}); }, [roles]);
  const [version, setVersion] = useState<number | null>(null);
  useEffect(() => { void api.serverVersion(serverId).then(setVersion, () => setVersion(0)); }, [serverId]);
  const everyone = roles.find((r) => r.name === "@everyone");
  if (!everyone || version === null) return null;
  const rows = [everyone, ...roles.filter((r) => r !== everyone).sort((a, b) => b.position - a.position)];
  const all = withParts(BigInt(everyone.permissions));
  return (
    <div className="connect-section">
      <div className="connect-section-title">What each role may do</div>
      <p className="settings-option-desc">
        Somebody may do what everyone may, plus what any of their roles may. {signed && "Inviting, removing and banning people is given to single people instead, on the page Powers."}
      </p>
      {rows.map((r) => {
        const own = BigInt(asked[r.id] ?? r.permissions), comes = withParts(own);
        return <details key={r.id} className="helper role-powers">
          <summary className="helper-title" style={{ color: roleInk(r.color) }}>{r === everyone ? "Everyone" : r.name}</summary>
          {POWERS.map((g) => <div key={g.name} role="group" aria-label={g.name}>
            <div className="role-powers-group">{g.name}</div>
            {[...g.powers, ...(g.name === "People" && !signed ? OLD_SERVER : [])].filter((p) => !p.fine || version >= api.KNOWS_FINER_POWERS).map((p) => {
              const has = hasPermission(own, p.bit), whole = !has && hasPermission(comes, p.bit), others = !has && !whole && r !== everyone && hasPermission(all, p.bit);
              const mayNot = !has && !hasPermission(mine, p.bit), given = whole || others;
              return <label key={p.label} className="settings-check">
                <input type="checkbox" checked={has || given} disabled={given || mayNot} onChange={(e) => {
                  const now = Number(e.target.checked ? own | p.bit : own & ~p.bit);
                  setAsked((a) => ({ ...a, [r.id]: now }));
                  onChange(r, now).catch(() => setAsked(({ [r.id]: _, ...rest }) => rest));
                }} />
                <span>{p.label}<span className="role-powers-what">{given ? (whole ? "Comes with another power of this role." : "Everyone may already.") : mayNot ? "You cannot give this: you do not have it yourself." : p.what}</span></span>
              </label>;
            })}
          </div>)}
        </details>;
      })}
    </div>
  );
}

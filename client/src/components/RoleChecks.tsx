import type { RoleInfo } from "../lib/types";
import { isFreeRole } from "../lib/permissions";

/** Picks some of the roles that people may get without being given them by a person. A chosen one stays listed when it is no longer
 *  free, so it can be taken out. `any`: all roles but @everyone, where they are only named and not given. */
export default function RoleChecks({ roles, chosen, onChange, any = false }: { roles: RoleInfo[]; chosen: number[]; onChange: (ids: number[]) => void; any?: boolean }) {
  const shown = roles.filter((r) => (any ? r.name !== "@everyone" : isFreeRole(r)) || (chosen.includes(r.id) && r.name !== "@everyone")).sort((a, b) => b.position - a.position);
  if (!shown.length) return <p className="settings-help">There is no role for this yet. Make one under Roles.{!any && " Roles with power over other people, like removing members, are never given out automatically."}</p>;
  return (
    <>
      <div className="role-checks">
        {shown.map((r) => (
          <label key={r.id} className="settings-check">
            <input type="checkbox" checked={chosen.includes(r.id)} onChange={(e) => onChange(e.target.checked ? [...chosen, r.id] : chosen.filter((id) => id !== r.id))} />
            {r.color && <span className="server-card-dot" style={{ background: r.color }} />}
            <span>{r.name}</span>
          </label>
        ))}
      </div>
      {!any && <p className="settings-help">Roles with power over other people, like removing members, are not in this list: they are never given out automatically.</p>}
    </>
  );
}

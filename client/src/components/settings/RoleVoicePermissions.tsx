import { roleInk } from "../../lib/roleInk";
import type { RoleInfo } from "../../lib/types";
import { hasPermission, PERMISSIONS } from "../../lib/permissions";

const POWERS = [
  { bit: PERMISSIONS.SPEAK, label: "Talk" },
  { bit: PERMISSIONS.STREAM, label: "Show their screen or camera" },
];

/** Who may talk and who may share in the voice channels, per role. Roles only add: what everyone may, each role may. */
export default function RoleVoicePermissions({ roles, onChange }: { roles: RoleInfo[]; onChange: (role: RoleInfo, permissions: number) => void }) {
  const everyone = roles.find((r) => r.name === "@everyone");
  if (!everyone) return null;
  const rows = [everyone, ...roles.filter((r) => r !== everyone).sort((a, b) => b.position - a.position)];
  return (
    <div className="connect-section">
      <label className="connect-label">In voice channels</label>
      <p className="settings-option-desc">
        Somebody may do what everyone may, plus what any of their roles may. To let only some people talk, switch Talk
        off for everyone and on for their role. Whoever may not talk can still join and listen. It takes effect at once,
        also for people who are already in a call. Private calls are not affected.
      </p>
      {rows.map((r) => (
        <div key={r.id} className="organizer-row">
          <span className="organizer-name" style={{ color: roleInk(r.color) }}>{r === everyone ? "Everyone" : r.name}</span>
          <div className="role-voice-checks">
            {POWERS.map(({ bit, label }) => {
              const own = BigInt(r.permissions);
              const given = hasPermission(own, PERMISSIONS.ADMIN) || (r !== everyone && hasPermission(BigInt(everyone.permissions), bit));
              return (
                <label key={label} className="settings-check" title={given ? (r === everyone || hasPermission(own, PERMISSIONS.ADMIN) ? "Administrators may do everything" : "Everyone may already") : undefined}>
                  <input
                    type="checkbox"
                    checked={given || hasPermission(own, bit)}
                    disabled={given}
                    onChange={(e) => onChange(r, Number(e.target.checked ? own | bit : own & ~bit))}
                  />
                  <span>{label}</span>
                </label>
              );
            })}
          </div>
        </div>
      ))}
    </div>
  );
}

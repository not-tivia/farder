import { roleInk } from "../../lib/roleInk";
import { useEffect, useState } from "react";
import * as api from "../../lib/tauri-bridge";
import type { ChannelInfo, RoleInfo } from "../../lib/types";
import { hasPermission, PERMISSIONS } from "../../lib/permissions";

const VIEW = 1 | 2, SEND = 4, CONNECT = 16, SPEAK = 32, SHARE = 64;
const SEE = { bits: VIEW, label: "See it" };
const TEXT = [SEE, { bits: SEND, label: "Write" }];
const VOICE = [SEE, { bits: CONNECT, label: "Join" }, { bits: SPEAK, label: "Talk" }, { bits: SHARE, label: "Show screen or camera" }];

type Rule = { allow: number; deny: number };
const NONE: Rule = { allow: 0, deny: 0 };

/** What each role may do in one channel, apart from the server's own rules. Every choice counts at once. */
export default function ChannelPermissions({ serverId, channel, roles }: { serverId: string; channel: ChannelInfo; roles: RoleInfo[] }) {
  const [rules, setRules] = useState<Record<number, Rule> | null>(null);
  const [saving, setSaving] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Never shown before it is known what is stored: a choice replaces all of a role's rules, so a guess would wipe the others.
  useEffect(() => {
    let gone = false;
    setRules(null);
    setError(null);
    api.getChannelOverrides(serverId, channel.id).then(
      (all) => { if (!gone) setRules(Object.fromEntries(all.map((o) => [o.role_id, { allow: o.allow, deny: o.deny }]))); },
      (e) => { if (!gone) setError(`Could not read what is set for this channel: ${e}`); },
    );
    return () => { gone = true; };
  }, [serverId, channel.id]);

  const choose = async (role: RoleInfo, bits: number, to: string) => {
    const now = rules?.[role.id] ?? NONE;
    const next = { allow: to === "allow" ? now.allow | bits : now.allow & ~bits, deny: to === "deny" ? now.deny | bits : now.deny & ~bits };
    setSaving(role.id);
    setError(null);
    try {
      await api.setChannelOverride(serverId, channel.id, role.id, next.allow, next.deny);
      setRules((r) => ({ ...r, [role.id]: next }));
    } catch (e) { setError(String(e)); }
    setSaving(null);
  };

  const everyone = roles.find((r) => r.name === "@everyone");
  const rows = [...(everyone ? [everyone] : []), ...roles.filter((r) => r !== everyone).sort((a, b) => b.position - a.position)];
  const powers = channel.channel_type === "Voice" ? VOICE : TEXT;
  return (
    <div className="settings-tab-content">
      <p className="settings-help">
        What each role may do in this channel. “As on the server” leaves it to the server's own rules. When two roles of one person
        disagree, Yes wins. It counts at once{channel.channel_type === "Voice" && ": whoever may not join any more is taken out of the call"}.
      </p>
      {error && <p className="error-text" role="alert">{error}</p>}
      {!rules && !error && <p className="settings-help">Loading...</p>}
      {rules && rows.map((role) => {
        const rule = rules[role.id] ?? NONE, all = hasPermission(BigInt(role.permissions), PERMISSIONS.ADMIN);
        const name = role === everyone ? "Everyone" : role.name;
        return (
          <div key={role.id} className="permission-row channel-rule">
            <div className="permission-role-name" style={{ color: roleInk(role.color) }}>{name}</div>
            {all ? <span className="settings-help">Administrators may do everything.</span> : (
              <div className="permission-checks">
                {powers.map(({ bits, label }) => (
                  <label key={label} className="permission-check">
                    <span>{label}</span>
                    <select
                      aria-label={`${name}: ${label}`}
                      disabled={saving !== null}
                      value={(rule.allow & bits) === bits ? "allow" : rule.deny & bits ? "deny" : "inherit"}
                      onChange={(e) => void choose(role, bits, e.target.value)}
                    >
                      <option value="inherit">As on the server</option>
                      <option value="allow">Yes</option>
                      <option value="deny">No</option>
                    </select>
                  </label>
                ))}
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
}

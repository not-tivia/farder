import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import * as api from "../lib/tauri-bridge";
import type { MemberInfo } from "../lib/types";
import { publicKeyToString, memberDisplayName } from "../lib/types";
import { useActiveServer } from "../context/ServerContext";
import Icon from "./Icon";
import { getActorPermissions, hasPermission, PERMISSIONS } from "../lib/permissions";

interface Props {
  serverId: string;
}

export default function PendingApprovals({ serverId }: Props) {
  const activeServer = useActiveServer();
  const members = activeServer?.members ?? [];
  const roles = activeServer?.roles ?? [];
  const ownerPublicKey = activeServer?.ownerPublicKey ?? null;
  const logServerId = activeServer?.logServerId ?? null;

  // Mirror MemberContextMenu.tsx lines 79-86: resolve viewer permissions.
  // ownPk is loaded asynchronously.
  const [resolvedOwnPk, setResolvedOwnPk] = useState<string | null>(null);
  useEffect(() => {
    api.getPublicKey().then((pk) => setResolvedOwnPk(pk)).catch(() => {});
  }, []);

  const { bits } = resolvedOwnPk
    ? getActorPermissions(members, roles, resolvedOwnPk, ownerPublicKey)
    : { bits: 0n };

  const isOwner = resolvedOwnPk !== null && resolvedOwnPk === ownerPublicKey;
  const canApprove = isOwner || hasPermission(bits, PERMISSIONS.KICK_MEMBERS);

  const [pending, setPending] = useState<MemberInfo[]>([]);
  const [answers, setAnswers] = useState<Record<string, [string, string][]>>({});
  const [reading, setReading] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  function fetchPending() {
    api.getPendingMembers(serverId)
      .then((list) => setPending(list))
      .catch((e) => setError(String(e)));
    // A server that is too old to ask questions has no answers either.
    api.getJoinAnswers(serverId)
      .then((all) => setAnswers(Object.fromEntries(all.map((a) => [publicKeyToString(a.public_key), a.answers]))))
      .catch(() => setAnswers({}));
  }

  // Fetch on mount (and whenever serverId / canApprove flips true).
  useEffect(() => {
    if (!canApprove) return;
    fetchPending();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [serverId, canApprove]);

  // Re-fetch when a membership change fires for this server.
  useEffect(() => {
    if (!canApprove) return;
    const unlistenPromise = listen<{ server_id: string }>(
      "server:membership_changed",
      (e) => {
        if (e.payload.server_id === serverId) fetchPending();
      },
    );
    return () => {
      unlistenPromise.then((u) => u()).catch(() => {});
    };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [serverId, canApprove]);

  // Not an approver, or nothing pending — render nothing.
  if (!canApprove || pending.length === 0) return null;

  // A race (another approver acted first, or the target already transitioned)
  // surfaces as "not pending"/"already a member" — the outcome is already correct,
  // so swallow those rather than show a scary error. The queue refreshes via the
  // membership_changed broadcast either way.
  function isBenignRace(msg: string): boolean {
    return /not pending|already a member|is not a member|neither a member nor pending/i.test(msg);
  }

  async function handleApprove(m: MemberInfo) {
    if (!logServerId) return;
    const pk = publicKeyToString(m.public_key);
    try {
      await api.approveMember(serverId, logServerId, pk);
    } catch (e) {
      if (!isBenignRace(String(e))) setError(String(e));
    }
  }

  async function handleDeny(m: MemberInfo) {
    if (!logServerId) return;
    const pk = publicKeyToString(m.public_key);
    try {
      await api.denyMember(serverId, logServerId, pk);
    } catch (e) {
      if (!isBenignRace(String(e))) setError(String(e));
    }
  }

  return (
    <div className="pending-approvals-section">
      <div className="member-role-group">
        Pending requests ({pending.length})
      </div>
      {pending.map((m) => {
        const pkStr = publicKeyToString(m.public_key);
        return (
          <div key={pkStr}>
          <div className="member-item pending-approval-item">
            <span className="member-name" style={{ flex: 1, minWidth: 0 }}>
              {memberDisplayName(m.display_name)}
            </span>
            <span className="pending-approval-actions">
              <button
                className="pending-approve-btn"
                title="Let them in" aria-label={`Let ${memberDisplayName(m.display_name)} in`}
                onClick={() => void handleApprove(m)}
              >
                <Icon name="check" slot="approve" />
              </button>
              <button
                className="pending-deny-btn"
                title="Refuse" aria-label={`Refuse ${memberDisplayName(m.display_name)}`}
                onClick={() => void handleDeny(m)}
              >
                <Icon name="leave" slot="refuse" />
              </button>
            </span>
          </div>
          {answers[pkStr] && (
            <div className="pending-answers">
              <button className="pending-answers-toggle" aria-expanded={reading === pkStr} onClick={() => setReading(reading === pkStr ? null : pkStr)}>
                {reading === pkStr ? "Hide the answers" : "Read the answers"}
              </button>
              {reading === pkStr && <dl className="pending-answers-list">{answers[pkStr].map(([q, a], i) => <div key={i}><dt>{q}</dt><dd>{a}</dd></div>)}</dl>}
            </div>
          )}
          </div>
        );
      })}
      {error && (
        <div style={{ color: "var(--f-danger)", fontSize: 10, padding: "2px 10px" }}>
          {error}
        </div>
      )}
    </div>
  );
}

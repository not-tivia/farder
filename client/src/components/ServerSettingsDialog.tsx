import { roleInk } from "../lib/roleInk";
import RolePowers from "./settings/RolePowers";
import DeletedChannels, { DeletedChannelText } from "./DeletedChannels";
import { useState, useEffect } from "react";
import * as api from "../lib/tauri-bridge";
import { useActiveServer, useActiveServerId } from "../context/ServerContext";
import { ConfirmDialog, E2eeConfirmDialog } from "./ConfirmDialog";
import ReportsTab from "./ReportsTab";
import type { ChannelInfo } from "../lib/types";
import BannedMembersTab from "./BannedMembersTab";
import WordFilterTab from "./WordFilterTab";
import HelpersTab from "./HelpersTab";
import StatisticsTab from "./StatisticsTab";
import ServerSetup from "./ServerSetup";
import LeaveServer from "./LeaveServer";
import AuditLogTab from "./AuditLogTab";
import BotsTab from "./BotsTab";
import PowersTab from "./PowersTab";
import BackupCopyTab from "./BackupCopyTab";
import RecoveryTab from "./RecoveryTab";
import { getActorPermissions, hasPermission, PERMISSIONS } from "../lib/permissions";
import Icon from "./Icon";
import RoleVoicePermissions from "./settings/RoleVoicePermissions";

// Module-level cache for own public key (same pattern as MemberSidebar)
let cachedOwnPk: string | null = null;

interface Props { onClose: () => void; }

type Tab = "general" | "channels" | "roles" | "banned" | "reports" | "audit" | "bots" | "powers" | "recovery" | "backup" | "filter" | "helpers" | "statistics";
const TABS: { name: string; tabs: { id: Tab; label: string }[] }[] = [
  { name: "Server", tabs: [{ id: "general", label: "General" }, { id: "channels", label: "Channels" }, { id: "roles", label: "Roles" }, { id: "helpers", label: "Helpers" }, { id: "bots", label: "Bots" }, { id: "statistics", label: "Statistics" }] },
  { name: "People", tabs: [{ id: "powers", label: "Powers" }, { id: "reports", label: "Reports" }, { id: "banned", label: "Banned Members" }, { id: "audit", label: "Audit Log" }] },
  { name: "Safety", tabs: [{ id: "filter", label: "Word filter" }, { id: "recovery", label: "Recovery" }, { id: "backup", label: "Backup copy" }] },
];

export default function ServerSettingsDialog({ onClose }: Props) {
  const activeServer = useActiveServer();
  const serverId = useActiveServerId();
  // Named in the title bar: "Server Settings" and "Your Settings" sitting behind
  // two near-identical gears is the confusion this is fixing.
  const serverName = activeServer?.serverName ?? null;

  /** Destructive list actions, which all used to fire on one click with their
   *  errors swallowed by `catch {}` — so a delete that the server refused looked
   *  exactly like one that succeeded. */
  const [pendingDelete, setPendingDelete] = useState<
    { kind: "channel" | "category" | "role"; id: number; name: string } | null
  >(null);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [leaving, setLeaving] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);

  async function runPendingDelete() {
    if (!serverId || !pendingDelete) return;
    setDeleteBusy(true);
    setDeleteError(null);
    try {
      if (pendingDelete.kind === "channel") await api.deleteChannel(serverId, pendingDelete.id);
      else if (pendingDelete.kind === "category") await api.deleteCategory(serverId, pendingDelete.id);
      else await api.deleteRole(serverId, pendingDelete.id);
      setPendingDelete(null);
    } catch (e) {
      setDeleteError(String(e));
    } finally {
      setDeleteBusy(false);
    }
  }
  const [newChName, setNewChName] = useState("");
  const [newChType, setNewChType] = useState("Text");
  const [newChCatId, setNewChCatId] = useState<number | undefined>(undefined);
  const [newChE2ee, setNewChE2ee] = useState(false);
  const [newCatName, setNewCatName] = useState("");
  const [newRoleName, setNewRoleName] = useState("");
  const [newRoleColor, setNewRoleColor] = useState("#3169C6");
  const [error, setError] = useState<string | null>(null);
  const [serverAvatarUrl, setServerAvatarUrl] = useState<string | null>(null);
  const [activeTab, setActiveTab] = useState<Tab>("general");
  // -- Retire this device (sub-5b G4) -------------------------------------
  const logServerId = activeServer?.logServerId ?? null;
  const [showRetire, setShowRetire] = useState(false);
  const [retireBusy, setRetireBusy] = useState(false);
  const [retireError, setRetireError] = useState<string | null>(null);
  const [retireNote, setRetireNote] = useState<string | null>(null);

  async function retireThisDevice() {
    if (!serverId || !logServerId) return;
    setRetireBusy(true);
    setRetireError(null);
    try {
      await api.revokeOwnDevice(serverId, logServerId);
      setRetireNote("This device has been retired. It can no longer read new encrypted messages on this server.");
      setShowRetire(false);
    } catch (e) {
      setRetireError(String(e));
    } finally {
      setRetireBusy(false);
    }
  }
  const [ownPk, setOwnPk] = useState(cachedOwnPk);

  useEffect(() => {
    if (!cachedOwnPk) {
      api.getPublicKey().then(pk => { cachedOwnPk = pk; setOwnPk(pk); });
    }
  }, []);

  const members = activeServer?.members ?? [];
  const roles = activeServer?.roles ?? [];
  const { bits } = ownPk
    ? getActorPermissions(members, roles, ownPk, activeServer?.ownerPublicKey ?? null)
    : { bits: 0n };
  const canBan = hasPermission(bits, PERMISSIONS.BAN_MEMBERS);
  const canManageServer = hasPermission(bits, PERMISSIONS.MANAGE_SERVER);
  // The report queue is a moderation surface, not a server-config one: whoever
  // can delete a message should be able to see what was reported.
  const canManageMessages = hasPermission(bits, PERMISSIONS.MANAGE_MESSAGES);

  useEffect(() => {
    if (serverId) {
      api.getServerAvatar(serverId).then(url => setServerAvatarUrl(url));
    }
  }, [serverId]);

  async function handleChangeServerIcon() {
    if (!serverId) return;
    const path = await api.pickFile();
    if (path) {
      try {
        const url = await api.setServerAvatar(serverId, path);
        setServerAvatarUrl(url);
      } catch (e) { setError(String(e)); }
    }
  }

  async function handleRemoveServerIcon() {
    if (!serverId) return;
    setServerAvatarUrl(null);
  }

  const categories = activeServer?.categories ?? [];
  const channels = activeServer?.channels ?? [];

  const sortedCategories = [...categories].sort((a, b) => a.position - b.position);
  const allChannels = channels.filter(c => c.channel_type !== "Thread");
  const uncategorized = allChannels.filter(c => c.category_id === null).sort((a, b) => a.position - b.position);

  function channelsInCategory(catId: number) {
    return allChannels.filter(c => c.category_id === catId).sort((a, b) => a.position - b.position);
  }

  async function swapChannels(chList: ChannelInfo[], index: number, direction: -1 | 1) {
    if (!serverId) return;
    const target = index + direction;
    if (target < 0 || target >= chList.length) return;
    try {
      for (let i = 0; i < chList.length; i++) {
        if (chList[i].position !== i) {
          await api.updateChannel(serverId, chList[i].id, { position: i });
        }
      }
      await api.updateChannel(serverId, chList[index].id, { position: target });
      await api.updateChannel(serverId, chList[target].id, { position: index });
    } catch (e) { setError(String(e)); }
  }

  async function swapCategories(index: number, direction: -1 | 1) {
    if (!serverId) return;
    const target = index + direction;
    if (target < 0 || target >= sortedCategories.length) return;
    try {
      for (let i = 0; i < sortedCategories.length; i++) {
        if (sortedCategories[i].position !== i) {
          await api.updateCategory(serverId, sortedCategories[i].id, { position: i });
        }
      }
      await api.updateCategory(serverId, sortedCategories[index].id, { position: target });
      await api.updateCategory(serverId, sortedCategories[target].id, { position: index });
    } catch (e) { setError(String(e)); }
  }

  async function moveChannelToCategory(channelId: number, categoryId: number | null) {
    if (!serverId) return;
    try {
      await api.updateChannel(serverId, channelId, { categoryId, position: 0 });
    } catch (e) { setError(String(e)); }
  }

  async function handleCreateChannel() {
    if (!newChName.trim() || !serverId) return;
    try {
      if (newChE2ee) {
        const logServerId = activeServer?.logServerId ?? null;
        if (!logServerId) { setError("This server has no event log"); return; }
        await api.createE2eeChannel(serverId, logServerId, newChName.trim());
      } else {
        await (newChType === "Forum" ? api.createForum(serverId, newChName.trim(), newChCatId) : api.createChannel(serverId, newChName.trim(), newChType, newChCatId));
      }
      setNewChName("");
      setNewChE2ee(false);
    } catch (e) { setError(String(e)); }
  }

  async function handleCreateCategory() {
    if (!newCatName.trim() || !serverId) return;
    try {
      await api.createCategory(serverId, newCatName.trim());
      setNewCatName("");
    } catch (e) { setError(String(e)); }
  }

  async function handleCreateRole() {
    if (!newRoleName.trim() || !serverId) return;
    try {
      await api.createRole(serverId, newRoleName.trim(), 0x2007, newRoleColor);
      setNewRoleName("");
    } catch (e) { setError(String(e)); }
  }

  function renderChannelRow(ch: ChannelInfo, siblings: ChannelInfo[], index: number) {
    const prefix = ch.channel_type === "Announcement" ? "!" : ch.channel_type === "Voice" ? "~" : "#";
    return (
      <div key={ch.id} className="organizer-row organizer-channel">
        <span className="organizer-name">{prefix} {ch.name}</span>
        <div className="organizer-actions">
          <button className="organizer-btn" disabled={index === 0} onClick={() => swapChannels(siblings, index, -1)} title="Move up"><Icon name="up" /></button>
          <button className="organizer-btn" disabled={index === siblings.length - 1} onClick={() => swapChannels(siblings, index, 1)} title="Move down"><Icon name="down" /></button>
          <select className="organizer-move" aria-label="Move to a category" value="" onChange={(e) => {
            if (e.target.value === "__none__") moveChannelToCategory(ch.id, null);
            else if (e.target.value) moveChannelToCategory(ch.id, Number(e.target.value));
          }}>
            <option value="">Move...</option>
            {ch.category_id !== null && <option value="__none__">Uncategorized</option>}
            {sortedCategories.filter(c => c.id !== ch.category_id).map(c => (
              <option key={c.id} value={c.id}>{c.name}</option>
            ))}
          </select>
          <button className="organizer-btn organizer-delete" onClick={() => {
            setPendingDelete({ kind: "channel", id: ch.id, name: ch.name });
          }} title="Delete"><Icon name="remove" /></button>
        </div>
      </div>
    );
  }

  const isOwner = !!ownPk && ownPk === (activeServer?.ownerPublicKey ?? null);
  const shown: Partial<Record<Tab, boolean>> = {
    banned: canBan, reports: canManageMessages, audit: canManageServer, bots: canManageServer, statistics: canManageServer, filter: canManageServer, powers: !!logServerId && isOwner, recovery: !!logServerId,
  };

  return (
    <div className="modal-overlay" onClick={onClose}>
      <div className="modal-dialog settings-modal" onClick={(e) => e.stopPropagation()}>
        {pendingDelete && (
          <ConfirmDialog
            title={
              pendingDelete.kind === "channel" ? `Delete #${pendingDelete.name}?`
              : pendingDelete.kind === "category" ? `Delete the category "${pendingDelete.name}"?`
              : `Delete the role "${pendingDelete.name}"?`
            }
            consequence={
              pendingDelete.kind === "channel" ? (
                <DeletedChannelText serverId={serverId!} name={pendingDelete.name} />
              ) : pendingDelete.kind === "category" ? (
                <>
                  The category is removed. Channels inside it are <em>not</em>
                  deleted — they move out to the top level.
                </>
              ) : (
                <>
                  Every member who has <strong>{pendingDelete.name}</strong>
                  loses it, and any permissions it granted them go with it. The
                  members themselves are not affected otherwise.
                </>
              )
            }
            confirmLabel="Delete"
            busy={deleteBusy}
            error={deleteError}
            onCancel={() => { setPendingDelete(null); setDeleteError(null); }}
            onConfirm={() => { void runPendingDelete(); }}
          />
        )}
        <div className="modal-titlebar">
          <span>{serverName ? `${serverName}: settings` : "Server settings"}</span>
          <button className="modal-close" onClick={onClose} aria-label="Close"><Icon name="leave" slot="close" /></button>
        </div>
        <div className="settings-layout">
          <nav className="settings-sidebar">
            {TABS.map((g) => {
              const tabs = g.tabs.filter((t) => shown[t.id] !== false);
              return tabs.length > 0 && (
                <div key={g.name} role="group" aria-label={g.name}>
                  <div className="settings-nav-group-label">{g.name}</div>
                  {tabs.map((t) => (
                    <button key={t.id} className={`settings-tab settings-nav-item${activeTab === t.id ? " active" : ""}`} onClick={() => setActiveTab(t.id)}>{t.label}</button>
                  ))}
                </div>
              );
            })}
          </nav>

        <div className="modal-body settings-content server-settings">
          <h2 className="settings-panel-title">{TABS.flatMap((g) => g.tabs).find((t) => t.id === activeTab)!.label}</h2>
          {activeTab === "banned" && serverId && (
            <BannedMembersTab serverId={serverId} />
          )}
          {activeTab === "reports" && serverId && (
            <ReportsTab serverId={serverId} />
          )}
          {activeTab === "helpers" && serverId && (
            <HelpersTab serverId={serverId} />
          )}
          {activeTab === "statistics" && serverId && <StatisticsTab serverId={serverId} />}
          {activeTab === "filter" && serverId && (
            <WordFilterTab serverId={serverId} />
          )}
          {activeTab === "audit" && serverId && (
            <AuditLogTab serverId={serverId} />
          )}
          {activeTab === "bots" && serverId && (
            <BotsTab serverId={serverId} />
          )}
          {activeTab === "powers" && serverId && logServerId && (
            <PowersTab serverId={serverId} logServerId={logServerId} />
          )}
          {activeTab === "backup" && serverId && (
            <BackupCopyTab serverId={serverId} isOwner={!!ownPk && ownPk === (activeServer?.ownerPublicKey ?? null)} />
          )}
          {activeTab === "recovery" && serverId && logServerId && (
            <RecoveryTab
              serverId={serverId}
              logServerId={logServerId}
              isOwner={!!ownPk && ownPk === (activeServer?.ownerPublicKey ?? null)}
              ownPk={ownPk ?? null}
            />
          )}
          {(activeTab === "general" || activeTab === "channels" || activeTab === "roles") && error && <div className="error-text" style={{ marginBottom: 8 }}>{error}</div>}
          {activeTab === "general" && <>
            {/* Encryption & devices (sub-5b G4). Per-server, because device
                revocation is recorded in THAT server's log. */}
            {logServerId && (
              <div className="connect-section">
                <div className="connect-section-title">Encryption and devices</div>
                <div className="settings-help">
                  Encrypted channels are read by <em>devices</em>, not accounts. If you lose a
                  machine, retire its access here — your account and your other devices are
                  unaffected.
                </div>
                {retireNote && <div className="success-text" style={{ marginBottom: 8 }}>{retireNote}</div>}
                <button className="xp-button" onClick={() => { setRetireNote(null); setShowRetire(true); }}>
                  Retire this device…
                </button>
              </div>
            )}

          {/* Server Icon */}
          <div className="connect-section">
            <div className="connect-section-title">Server icon</div>
            <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
              <div className="server-avatar-preview">
                {serverAvatarUrl ? (
                  <img src={serverAvatarUrl} alt="Server icon" style={{ width: "100%", height: "100%", borderRadius: 6, objectFit: "cover" }} />
                ) : (
                  <span>{activeServer?.serverName?.charAt(0)?.toUpperCase() ?? "?"}</span>
                )}
              </div>
              <div>
                <button className="xp-button" onClick={handleChangeServerIcon}>Change Icon</button>
                {serverAvatarUrl && (
                  <button className="xp-button" onClick={handleRemoveServerIcon} style={{ marginLeft: 4 }}>Remove</button>
                )}
              </div>
            </div>
          </div>

          {serverId && isOwner && <ServerSetup serverId={serverId} />}

          {serverId && ownPk && ownPk !== (activeServer?.ownerPublicKey ?? null) && (
            <div className="connect-section">
              <div className="connect-section-title">Leave this server</div>
              <p className="settings-help">You are no longer a member then. What you wrote stays, and you need an invite to come back.</p>
              <button className="xp-button" onClick={() => setLeaving(true)}>Leave this server</button>
            </div>
          )}

          </>}
          {activeTab === "channels" && <>
          <div className="organizer-section">
            {uncategorized.length > 0 && (
              <div className="organizer-group">
                <div className="organizer-group-header">No category</div>
                {uncategorized.map((ch, i) => renderChannelRow(ch, uncategorized, i))}
              </div>
            )}

            {sortedCategories.map((cat, catIdx) => {
              const catChannels = channelsInCategory(cat.id);
              return (
                <div key={cat.id} className="organizer-group">
                  <div className="organizer-row organizer-category-row">
                    <span className="organizer-category-name">{cat.name}</span>
                    <div className="organizer-actions">
                      <button className="organizer-btn" disabled={catIdx === 0} onClick={() => swapCategories(catIdx, -1)} title="Move up"><Icon name="up" /></button>
                      <button className="organizer-btn" disabled={catIdx === sortedCategories.length - 1} onClick={() => swapCategories(catIdx, 1)} title="Move down"><Icon name="down" /></button>
                      <button className="organizer-btn organizer-delete" onClick={() => {
                        setPendingDelete({ kind: "category", id: cat.id, name: cat.name });
                      }} title="Delete"><Icon name="remove" /></button>
                    </div>
                  </div>
                  {catChannels.map((ch, i) => renderChannelRow(ch, catChannels, i))}
                  {catChannels.length === 0 && (
                    <div className="organizer-empty">No channels</div>
                  )}
                </div>
              );
            })}
          </div>

          {serverId && <DeletedChannels serverId={serverId} version={channels.length} />}

          <div className="organizer-create connect-section">
            <div style={{ display: "flex", flexWrap: "wrap", gap: 6, marginBottom: 8, alignItems: "flex-end" }}>
              <div style={{ flex: "1 1 160px" }}>
                <label className="connect-label">New Channel</label>
                <input className="connect-input" value={newChName} onChange={(e) => setNewChName(e.target.value)} placeholder="Channel name" />
              </div>
              <select className="connect-input" aria-label="Kind of channel" style={{ width: 100 }} value={newChType} disabled={newChE2ee} title={newChE2ee ? "Encrypted channels are text-only" : undefined} onChange={(e) => setNewChType(e.target.value)}>
                <option value="Text">Text</option>
                <option value="Announcement">Announce</option>
                <option value="Voice">Voice</option>
                <option value="Forum">Forum</option>
              </select>
              <select className="connect-input" aria-label="Category" style={{ width: 120 }} value={newChCatId ?? ""} disabled={newChE2ee} title={newChE2ee ? "Encrypted channels can't be categorized yet" : undefined} onChange={(e) => setNewChCatId(e.target.value ? Number(e.target.value) : undefined)}>
                <option value="">No category</option>
                {sortedCategories.map(c => <option key={c.id} value={c.id}>{c.name}</option>)}
              </select>
              <label className="connect-label" style={{ display: "flex", alignItems: "center", gap: 4, margin: 0, whiteSpace: "nowrap" }} title="End-to-end encrypted — the server can't read messages">
                <input type="checkbox" checked={newChE2ee} onChange={(e) => setNewChE2ee(e.target.checked)} />
                Encrypted
              </label>
              <button className="xp-button" onClick={handleCreateChannel} disabled={!newChName.trim()}>Add</button>
            </div>
            {/* The owner's 2026-08-28 decision: a server is NOT fully encrypted;
                specific channels are. That is only defensible if the difference is
                legible AT THE POINT OF CHOICE, so this explains whichever option is
                currently selected — including what a normal channel already
                protects, which the old copy never said. */}
            <div className="channel-class-explainer" style={{ marginBottom: 8 }}>
              {newChE2ee ? (
                <>
                  <strong>Encrypted channel — only the people in it can read the messages.</strong>
                  <br />
                  <span className="channel-class-who">
                    Messages are scrambled on your device and only unscrambled on the devices of
                    the people in this channel. <strong>Whoever runs this server cannot read
                    them</strong>, even with full access to the machine — and neither can a relay
                    or anyone watching the network.
                  </span>
                  <br />
                  <span className="channel-class-cost">
                    The cost: polls, reactions, threads, bots, link previews and server-side
                    search do not work here, because those all need the server to read messages.
                  </span>
                </>
              ) : (
                <>
                  <strong>Normal channel — the person running this server can read the messages.</strong>
                  <br />
                  <span className="channel-class-who">
                    Messages are protected in transit and stored on your own server rather than a
                    company&apos;s, and a relay never sees their contents — but they are stored
                    unscrambled, so <strong>whoever administers this server can read them</strong>.
                    On your own server that is you; on someone else&apos;s, it is them.
                  </span>
                  <br />
                  <span className="channel-class-cost">
                    In exchange, everything works: polls, reactions, threads, bots, link previews
                    and search.
                  </span>
                </>
              )}
            </div>
          </div>
          <div className="organizer-create connect-section">
            <div style={{ display: "flex", gap: 6, alignItems: "flex-end" }}>
              <div style={{ flex: 1 }}>
                <label className="connect-label">New Category</label>
                <input className="connect-input" value={newCatName} onChange={(e) => setNewCatName(e.target.value)} placeholder="Category name" />
              </div>
              <button className="xp-button" onClick={handleCreateCategory} disabled={!newCatName.trim()}>Add</button>
            </div>
          </div>

          </>}
          {activeTab === "roles" && <>
          {serverId && <RolePowers serverId={serverId} roles={activeServer?.roles ?? []} mine={bits} signed={!!logServerId} onChange={(r, permissions) => {
            setError(null);
            return api.updateRole(serverId, r.id, { permissions }).catch((e) => { setError(String(e)); throw e; });
          }} />}
          <RoleVoicePermissions roles={activeServer?.roles ?? []} onChange={(r, permissions) => {
            if (!serverId) return;
            setError(null);
            api.updateRole(serverId, r.id, { permissions }).catch((e) => setError(String(e)));
          }} />
          <div className="organizer-create connect-section">

            {/* Existing roles — sorted by position descending (highest rank at top) */}
            {(() => {
              const sortedRoles = (activeServer?.roles ?? [])
                .filter(r => r.name !== "@everyone")
                .sort((a, b) => b.position - a.position);
              return sortedRoles.map((r, index) => (
                <div key={r.id} className="organizer-row">
                  <span className="organizer-name" style={{ color: roleInk(r.color) }}>
                    {r.name}
                  </span>
                  <div className="organizer-actions">
                    <label className="connect-label" style={{ display: "flex", alignItems: "center", gap: 4, margin: 0, whiteSpace: "nowrap" }}>
                      <input
                        type="checkbox"
                        checked={r.hoist}
                        onChange={async (e) => {
                          if (serverId) try { await api.updateRole(serverId, r.id, { hoist: e.target.checked }); } catch (e) { setError(String(e)); }
                        }}
                      />
                      Display separately
                    </label>
                    <button
                      className="organizer-btn"
                      disabled={index === 0}
                      onClick={async () => {
                        if (!serverId) return;
                        try {
                          const newOrder = [...sortedRoles];
                          [newOrder[index], newOrder[index - 1]] = [newOrder[index - 1], newOrder[index]];
                          for (let j = 0; j < newOrder.length; j++) {
                            const newPosition = (newOrder.length - 1) - j;
                            if (newOrder[j].position !== newPosition) {
                              await api.updateRole(serverId, newOrder[j].id, { position: newPosition });
                            }
                          }
                        } catch (e) { setError(String(e)); }
                      }}
                      title="Move up"
                    ><Icon name="up" /></button>
                    <button
                      className="organizer-btn"
                      disabled={index === sortedRoles.length - 1}
                      onClick={async () => {
                        if (!serverId) return;
                        try {
                          const newOrder = [...sortedRoles];
                          [newOrder[index], newOrder[index + 1]] = [newOrder[index + 1], newOrder[index]];
                          for (let j = 0; j < newOrder.length; j++) {
                            const newPosition = (newOrder.length - 1) - j;
                            if (newOrder[j].position !== newPosition) {
                              await api.updateRole(serverId, newOrder[j].id, { position: newPosition });
                            }
                          }
                        } catch (e) { setError(String(e)); }
                      }}
                      title="Move down"
                    ><Icon name="down" /></button>
                    <button className="organizer-btn" onClick={async () => {
                      if (serverId) try { setError(null); await api.copyRole(serverId, r.id); } catch (e) { setError(String(e)); }
                    }} title="Copy this role"><Icon name="copy" slot="copy-role" /></button>
                    <button className="organizer-btn organizer-delete" onClick={() => {
                      setPendingDelete({ kind: "role", id: r.id, name: r.name });
                    }} title="Delete"><Icon name="remove" /></button>
                  </div>
                </div>
              ));
            })()}

            {/* Create new role */}
            <div style={{ display: "flex", gap: 6, marginTop: 8, alignItems: "flex-end" }}>
              <div style={{ flex: 1 }}>
                <label className="connect-label">New Role</label>
                <input className="connect-input" value={newRoleName} onChange={(e) => setNewRoleName(e.target.value)} placeholder="Role name" />
              </div>
              <div>
                <label className="connect-label">Color</label>
                <input type="color" aria-label="Colour of the role" value={newRoleColor} onChange={(e) => setNewRoleColor(e.target.value)} style={{ width: 30, height: 24, padding: 0, border: "1px solid var(--xp-border)" }} />
              </div>
              <button className="xp-button" onClick={handleCreateRole} disabled={!newRoleName.trim()}>Add</button>
            </div>
          </div>
          </>}
        </div>
        </div>
      </div>

      {leaving && serverId && <LeaveServer serverId={serverId} onClose={() => setLeaving(false)} />}
      {showRetire && (
        <E2eeConfirmDialog
          title="Retire this device?"
          consequence={
            <>
              <strong>This cannot be undone.</strong> This device will no longer be able to read
              new messages in encrypted channels on this server, and it can never be re-enabled —
              a retired device stays retired permanently.
              <br /><br />
              Your account is <em>not</em> affected: your other devices keep working, and you can
              set this machine up again as a new device.
              <br /><br />
              Encrypted messages already saved on this machine stay readable here.
            </>
          }
          confirmLabel="Retire this device"
          busy={retireBusy}
          error={retireError}
          onCancel={() => setShowRetire(false)}
          onConfirm={retireThisDevice}
        />
      )}
    </div>
  );
}

import { chatName, peerOf } from "../lib/privateChat";
import { showGroup } from "./GroupHost";
import ServerText from "./ServerText";
import { useVoiceKeys } from "../hooks/useVoiceKeys";
import { useState, useEffect, useRef, useCallback, useMemo } from "react";
import { useApp, useActiveServer, useActiveServerId } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { loadVoiceState } from "../lib/voiceState";
import { toast } from "../lib/toast";
import type { ChannelInfo, CategoryInfo, DmEntry, MemberInfo } from "../lib/types";
import { publicKeyToString, isE2eeChannel } from "../lib/types";
import ChannelMenu, { MarkItems, type MenuAt } from "./ChannelMenu";
import { usePrefs } from "../lib/channelMarks";
import { isMuted, isPinned, markKey, splitPinned } from "../lib/notifyRules";

import Icon from "./Icon";
import MemberAvatar from "./MemberAvatar";
import InviteDialog from "./InviteDialog";
import ServerSettingsDialog from "./ServerSettingsDialog";
import ChannelSettingsDialog from "./ChannelSettingsDialog";
import { useClickAnchoredPosition } from "../lib/useClickAnchoredPosition";
import UserProfilePopup from "./UserProfilePopup";
import AccountMenu from "./AccountMenu";
import StatusDot from "./StatusDot";
import { useMyStatus } from "../lib/myStatus";
import SettingsModal from "./settings/SettingsModal";
import { getActorPermissions, hasPermission, PERMISSIONS } from "../lib/permissions";
import { DeletedChannelText } from "./DeletedChannels";
import { ConfirmDialog } from "./ConfirmDialog";
import VoiceControlBar from "./VoiceControlBar";
import { endCallFirst } from "../hooks/useCalls";
import { enterVoice } from "../lib/enterVoice";
import VoiceParticipantContextMenu from "./VoiceParticipantContextMenu";
import { getLastChannel } from "../lib/lastChannel";
import { selectChannel } from "../lib/selectChannel";
import type { UseVoice } from "../hooks/useVoice";
import { useSessions } from "../hooks/useSessions";
import { menuItem, pressable } from "../lib/pressable";
import { useEscape } from "../hooks/useEscape";
import NewRoom, { type NewRoomAt } from "./NewRoom";

function UserFooter({ members, roles }: { members: MemberInfo[]; roles: import("../lib/types").RoleInfo[] }) {
  const serverId = useActiveServerId();
  const [name, setName] = useState<string | null>(null);
  const [ownPk, setOwnPk] = useState<string | null>(null);
  const [profilePopup, setProfilePopup] = useState<{ x: number; y: number } | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const status = useMyStatus();
  const [showSettings, setShowSettings] = useState(false);

  useEffect(() => {
    api.getDisplayName().then((n) => setName(n)).catch(() => {});
    api.getPublicKey().then((pk) => setOwnPk(pk)).catch(() => {});
  }, []);

  const ownMember = ownPk ? members.find(m => publicKeyToString(m.public_key) === ownPk) ?? null : null;

  return (
    <>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", width: "100%" }}>
        <span
          role="button"
          aria-haspopup="menu"
          aria-label="Your account"
          className="user-footer-me"
          onClick={(e) => setMenu({ x: e.clientX, y: e.clientY })}
          title="Your account: online, away or busy, your profile, switch accounts, log out"
        >
          <span className="buddy-face"><MemberAvatar className="dm-avatar-mini" serverId={serverId ?? ""} publicKey={ownPk ?? undefined} profileHash={ownMember?.profile_hash} name={name ?? "?"} /><StatusDot is={status} className="buddy-dot" /></span>
          <span className="user-footer-name">{name ?? "Unknown"}</span>
        </span>
        {/* YOUR settings. It sits next to your own name on purpose — the other
            gear, in the server header, is the SERVER's. The tooltip says which
            one this is, because two gear icons a few pixels apart did not. */}
        <button
          className="server-invite-btn"
          onClick={() => setShowSettings(true)}
          title="Your settings — appearance, voice, notifications, privacy"
          aria-label="Your settings"
        ><Icon name="settings" /></button>
      </div>
      {menu && (
        <AccountMenu
          position={menu}
          onProfile={ownMember && serverId ? () => { setProfilePopup(menu); setMenu(null); } : null}
          onClose={() => setMenu(null)}
        />
      )}
      {profilePopup && ownMember && serverId && (
        <UserProfilePopup
          member={ownMember}
          roles={roles}
          position={profilePopup}
          onClose={() => setProfilePopup(null)}
          isSelf={true}
          serverId={serverId}
        />
      )}
      {showSettings && <SettingsModal onClose={() => setShowSettings(false)} />}
    </>
  );
}

function CategoryEditForm({ category, onClose, serverId }: { category: CategoryInfo; onClose: () => void; serverId: string }) {
  const [name, setName] = useState(category.name);
  const [position, setPosition] = useState(String(category.position));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function handleSave() {
    setSaving(true);
    setError(null);
    try {
      const pos = parseInt(position, 10);
      await api.updateCategory(serverId, category.id, {
        name: name !== category.name ? name : undefined,
        position: !isNaN(pos) && pos !== category.position ? pos : undefined,
      });
      onClose();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div>
      <div className="connect-section">
        <label className="connect-label">Category Name</label>
        <input className="connect-input" aria-label="Category Name" value={name} onChange={(e) => setName(e.target.value)} />
      </div>
      <div className="connect-section">
        <label className="connect-label">Position</label>
        <input className="connect-input" aria-label="Position" type="number" min="0" value={position} onChange={(e) => setPosition(e.target.value)} />
      </div>
      {error && <div className="error-text">{error}</div>}
      <div className="connect-actions">
        <button className="xp-button" onClick={handleSave} disabled={saving}>
          {saving ? "Saving..." : "Save Changes"}
        </button>
      </div>
    </div>
  );
}

export default function ChannelSidebar({ voice }: { voice: UseVoice }) {
  const { dispatch } = useApp();
  const activeServer = useActiveServer();
  const serverId = useActiveServerId();
  const [showInvite, setShowInvite] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [contextMenu, setContextMenu] = useState<{ x: number; y: number; channelId: number; type: "channel" | "category" | "list"; categoryId?: number } | null>(null);
  const [newRoom, setNewRoom] = useState<NewRoomAt | null>(null);
  useEscape(!!contextMenu, () => setContextMenu(null));
  /** A destructive action waiting on the user. Deleting a channel takes every
   *  message in it and cannot be undone, so it goes through a dialog that says
   *  so — and, unlike the old one-click path, reports failure instead of
   *  swallowing it. */
  const [pendingDelete, setPendingDelete] = useState<
    { kind: "channel" | "category"; id: number; name: string } | null
  >(null);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);

  async function runPendingDelete() {
    if (!serverId || !pendingDelete) return;
    setDeleteBusy(true);
    setDeleteError(null);
    try {
      if (pendingDelete.kind === "channel") {
        await api.deleteChannel(serverId, pendingDelete.id);
      } else {
        await api.deleteCategory(serverId, pendingDelete.id);
      }
      setPendingDelete(null);
    } catch (e) {
      setDeleteError(String(e));
    } finally {
      setDeleteBusy(false);
    }
  }
  const [voiceMenu, setVoiceMenu] = useState<{ x: number; y: number; pubkeyHex: string; displayName: string } | null>(null);
  const contextMenuRef = useRef<HTMLDivElement | null>(null);
  const contextMenuPos = useClickAnchoredPosition(contextMenuRef, contextMenu ?? { x: 0, y: 0 }, { anchor: "auto" });
  const [editChannel, setEditChannel] = useState<ChannelInfo | null>(null);
  const [editCategory, setEditCategory] = useState<CategoryInfo | null>(null);

  // Self display-name initial, for the voice control bar avatar.
  const [selfName, setSelfName] = useState<string>("");
  useEffect(() => { void api.getDisplayName().then((n) => setSelfName(n ?? "")).catch(() => {}); }, []);
  // Own pubkey, to identify our own row in the voice participant list (our
  // speaking comes from voice.localSpeaking, not voice.peers which is others).
  const [ownPk, setOwnPk] = useState<string | null>(null);
  // What a menu offers. The server has the last word.
  const bits = activeServer && ownPk ? getActorPermissions(activeServer.members, activeServer.roles, ownPk, activeServer.ownerPublicKey).bits : 0n;
  const may = (power: bigint) => hasPermission(bits, power), mayEdit = may(PERMISSIONS.EDIT_CHANNELS);
  const mayMake = may(PERMISSIONS.CREATE_CHANNELS), maySort = may(PERMISSIONS.MANAGE_SERVER);
  useEffect(() => { void api.getPublicKey().then(setOwnPk).catch(() => {}); }, []);

  // Outside Windows the talk key is only heard here, in Farder's own window (voice/keys.rs has the rest).
  const { inCall, pushToTalk } = voice;
  const voiceKeys = useVoiceKeys();
  useEffect(() => {
    if (!inCall || !pushToTalk || voiceKeys.everywhere) return;
    const hold = (on: boolean) => void api.voiceHoldTalk(on).catch(() => {});
    const down = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      if (e.repeat || t?.tagName === "INPUT" || t?.tagName === "TEXTAREA" || t?.isContentEditable) return;
      if (e.code === voiceKeys.talk) { e.preventDefault(); hold(true); }
    };
    const up = (e: KeyboardEvent) => { if (e.code === voiceKeys.talk) hold(false); };
    const off = () => hold(false);
    window.addEventListener("keydown", down); window.addEventListener("keyup", up); window.addEventListener("blur", off);
    return () => { window.removeEventListener("keydown", down); window.removeEventListener("keyup", up); window.removeEventListener("blur", off); off(); };
  }, [inCall, pushToTalk, voiceKeys]);

  // Full voice-channel teardown: stop the audio engine AND clear presence
  // state. Shared by the channel-row toggle and the control-bar disconnect so
  // both paths leave the channel completely (not just stop audio).
  const leaveVoiceChannel = async (channelId: number) => {
    if (!serverId) return;
    await voice.leave().catch(() => {});
    await api.leaveVoice(serverId, channelId).catch(() => {});
    dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId });
    // Re-sync the roster so we're removed from the participant list. A leaver
    // doesn't reliably receive their own MediaLeft broadcast, and
    // LEAVE_VOICE_CHANNEL only clears currentVoiceChannelId; without this the
    // server thinks we left but the list still shows us.
    try {
      await loadVoiceState(dispatch, serverId, channelId);
    } catch {}
  };

  const channels = activeServer?.channels ?? [];
  const categories = activeServer?.categories ?? [];
  const currentChannelId = activeServer?.currentChannelId ?? null;
  const readState = activeServer?.readState ?? {};
  const messages = activeServer?.messages ?? {};
  const dms = activeServer?.dms ?? [];
  const members = activeServer?.members ?? [];
  const roles = activeServer?.roles ?? [];
  // Temporary sessions: their voice channel also carries the session's chat (docs/modules/sessions.md).
  const { sessions } = useSessions(serverId);
  const sessionChannelIds = useMemo(() => new Set(sessions.map((s) => s.channel_id)), [sessions]);

  // Auto-open a text channel whenever a server has channels but none is selected
  // (fresh connect, server switch, or after a disconnect cleared the selection):
  // the last channel you were in for this server (remembered client-side), else
  // the first text channel. The `currentChannelId != null` guard makes this fire
  // exactly once per selection — the SELECT_CHANNEL dispatch is synchronous, so
  // the effect re-runs with a non-null id and early-returns (no loop).
  useEffect(() => {
    if (!serverId || channels.length === 0) return;
    if (currentChannelId != null) return;
    const textChannels = channels.filter(
      (c) => c.channel_type === "Text" || c.channel_type === "Announcement",
    );
    // A temporary member's only channel is the session's (a voice channel with its own chat): open it.
    const sessionChannel = channels.find((c) => sessionChannelIds.has(c.id));
    if (textChannels.length === 0 && sessionChannel) { void handleSelectChannel(sessionChannel); return; }
    if (textChannels.length === 0) return;
    const remembered = getLastChannel(serverId);
    const target = textChannels.find((c) => c.id === remembered) ?? textChannels[0];
    void handleSelectChannel(target);
  }, [serverId, currentChannelId, channels, sessionChannelIds]); // eslint-disable-line react-hooks/exhaustive-deps

  const prefs = usePrefs(), [dmMenu, setDmMenu] = useState<MenuAt | null>(null);

  // ── Drag state ────────────────────────────────────────────
  const dragRef = useRef<{ type: "channel" | "category"; id: number; startY: number } | null>(null);
  const [dragOverId, setDragOverId] = useState<number | null>(null);
  const [isDragging, setIsDragging] = useState(false);
  const isDraggingRef = useRef(false);
  const dragOverIdRef = useRef<number | null>(null);

  useEffect(() => { isDraggingRef.current = isDragging; }, [isDragging]);
  useEffect(() => { dragOverIdRef.current = dragOverId; }, [dragOverId]);

  const channelsRef = useRef(channels);
  channelsRef.current = channels;
  const categoriesRef = useRef(categories);
  categoriesRef.current = categories;

  // ── Swap helpers ──────────────────────────────────────────
  async function performChannelSwap(draggedId: number, targetId: number) {
    if (!serverId) return;
    const allChannels = channelsRef.current;
    const dragged = allChannels.find((c) => c.id === draggedId);
    const target = allChannels.find((c) => c.id === targetId);
    if (!dragged || !target) return;

    const targetIsCategory = categoriesRef.current.some((cat) => cat.id === targetId);
    if (targetIsCategory) {
      try { await api.updateChannel(serverId, draggedId, { categoryId: targetId, position: 0 }); } catch {}
      return;
    }

    if (dragged.category_id !== target.category_id) {
      try { await api.updateChannel(serverId, draggedId, { categoryId: target.category_id, position: target.position }); } catch {}
      return;
    }

    const siblings = allChannels
      .filter((c) => c.category_id === dragged.category_id)
      .sort((a, b) => a.position - b.position);

    try {
      for (let i = 0; i < siblings.length; i++) {
        if (siblings[i].position !== i) {
          await api.updateChannel(serverId, siblings[i].id, { position: i });
        }
      }
      const dragIdx = siblings.findIndex((c) => c.id === draggedId);
      const targetIdx = siblings.findIndex((c) => c.id === targetId);
      if (dragIdx !== -1 && targetIdx !== -1) {
        await api.updateChannel(serverId, draggedId, { position: targetIdx });
        await api.updateChannel(serverId, targetId, { position: dragIdx });
      }
    } catch {}
  }

  async function performCategorySwap(draggedId: number, targetId: number) {
    if (!serverId) return;
    const allCategories = categoriesRef.current;
    const sorted = [...allCategories].sort((a, b) => a.position - b.position);

    try {
      for (let i = 0; i < sorted.length; i++) {
        if (sorted[i].position !== i) {
          await api.updateCategory(serverId, sorted[i].id, { position: i });
        }
      }
      const dragIdx = sorted.findIndex((c) => c.id === draggedId);
      const targetIdx = sorted.findIndex((c) => c.id === targetId);
      if (dragIdx !== -1 && targetIdx !== -1) {
        await api.updateCategory(serverId, draggedId, { position: targetIdx });
        await api.updateCategory(serverId, sorted[targetIdx].id, { position: dragIdx });
      }
    } catch {}
  }

  // ── Global mousemove handler ───────────────────────────────
  const onMouseMove = useCallback((e: MouseEvent) => {
    if (!dragRef.current) return;
    if (!isDraggingRef.current && Math.abs(e.clientY - dragRef.current.startY) < 5) return;
    if (!isDraggingRef.current) setIsDragging(true);

    const elements = document.querySelectorAll("[data-drag-id]");
    let hoveredId: number | null = null;
    for (const el of elements) {
      const rect = (el as HTMLElement).getBoundingClientRect();
      if (e.clientY >= rect.top && e.clientY <= rect.bottom) {
        hoveredId = Number(el.getAttribute("data-drag-id"));
        break;
      }
    }
    if (hoveredId !== dragOverIdRef.current) setDragOverId(hoveredId);
  }, []);

  // ── Global mouseup handler ─────────────────────────────────
  const onMouseUp = useCallback(() => {
    document.removeEventListener("mousemove", onMouseMove);
    document.removeEventListener("mouseup", onMouseUp);

    const drag = dragRef.current;
    const overId = dragOverIdRef.current;
    const wasDragging = isDraggingRef.current;

    dragRef.current = null;
    setIsDragging(false);
    setDragOverId(null);

    if (!drag || !wasDragging || overId === null || overId === drag.id) return;

    if (drag.type === "channel") {
      performChannelSwap(drag.id, overId);
    } else {
      const targetIsCategory = categoriesRef.current.some((cat) => cat.id === overId);
      if (targetIsCategory) {
        performCategorySwap(drag.id, overId);
      }
    }
  }, [onMouseMove]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    return () => {
      document.removeEventListener("mousemove", onMouseMove);
      document.removeEventListener("mouseup", onMouseUp);
    };
  }, [onMouseMove, onMouseUp]);

  function startDrag(e: React.MouseEvent, type: "channel" | "category", id: number) {
    if (e.button !== 0) return;
    e.preventDefault();
    dragRef.current = { type, id, startY: e.clientY };
    document.addEventListener("mousemove", onMouseMove);
    document.addEventListener("mouseup", onMouseUp);
  }

  async function handleSelectChannel(channel: ChannelInfo) {
    if (!serverId) return;
    const dm = dms.find((d) => d.channel.id === channel.id);
    await selectChannel(dispatch, serverId, channel, dm ? peerOf(dm) : null);
  }

  async function handleMoveChannel(channelId: number, targetCategoryId: number | null, targetPosition: number) {
    if (!serverId) return;
    try { await api.updateChannel(serverId, channelId, { categoryId: targetCategoryId, position: targetPosition }); } catch {}
  }

  if (!activeServer || !serverId) {
    return <div className="channel-sidebar" />;
  }

  const visibleChannels = channels.filter((c) => c.channel_type !== "Thread" && c.channel_type !== "Dm");
  const sortedCategories = [...categories].sort((a, b) => a.position - b.position);
  // Pinned ones stand on top, once: not again in their category.
  const markOf = (c: ChannelInfo) => markKey(serverId!, c.id);
  const top = splitPinned([...visibleChannels, ...dms.map((d) => d.channel)], markOf, prefs).pinned;
  const listed = splitPinned(visibleChannels, markOf, prefs).rest;
  const marks = (id: number) => isMuted(prefs, serverId!, id) && <span className="channel-mark" title="Muted"><Icon name="bell-off" slot="muted-channel" /></span>;
  const uncategorized = listed
    .filter((c) => c.category_id === null)
    .sort((a, b) => a.position - b.position);

  function renderVoiceChannel(ch: ChannelInfo) {
    const isInThisChannel = activeServer?.currentVoiceChannelId === ch.id;
    const participants = activeServer?.voiceStates[ch.id] ?? [];
    const liveByPk = new Map(voice.peers.map((p) => [p.pubkey, p]));
    return (
      <div key={ch.id}>
        <div
          data-drag-id={ch.id}
          data-drag-type="channel"
          className={`channel-item voice-channel${isInThisChannel ? " active" : ""}${dragOverId === ch.id ? " drag-over" : ""}`} {...pressable}
          onClick={async () => {
            if (!serverId) return;
            // A session's voice channel is also its chat: show that chat as well as joining the call.
            if (sessionChannelIds.has(ch.id) && ch.id !== currentChannelId) void handleSelectChannel(ch);
            if (isInThisChannel) {
              await leaveVoiceChannel(ch.id);
            } else {
              try {
                await endCallFirst();
                await enterVoice(dispatch, serverId, ch.id);
              } catch (err) {
                console.error("[voice] join failed", err);
                toast.error(`Couldn't join voice channel: ${err}`);
              }
            }
          }}
          onMouseDown={(e) => startDrag(e, "channel", ch.id)}
          onContextMenu={(e) => {
            e.preventDefault();
            setContextMenu({ x: e.clientX, y: e.clientY, channelId: ch.id, type: "channel" });
          }}
        >
          <span className="channel-prefix"><Icon name="voice-channel" /></span>
          <ServerText serverId={serverId} text={ch.name} />
          {sessionChannelIds.has(ch.id) && <span className="message-edited" title="A temporary session: it ends, and its guests are signed out">session</span>}
          {participants.length > 0 && (
            <span className="voice-count">({participants.length})</span>
          )}
        </div>
        {participants.length > 0 && (
          <div className="voice-participants">
            {participants.map((p) => {
              const live = liveByPk.get(p.publicKey);
              // Self speaks via localSpeaking; peers via their live peer state.
              const isSelf = ownPk != null && p.publicKey === ownPk;
              const isSpeaking = isSelf ? voice.localSpeaking : (live?.speaking ?? false);
              const initial = (p.displayName || "?").charAt(0).toUpperCase();
              return (
                <div
                  key={p.publicKey}
                  className={`voice-participant${isSpeaking ? " speaking" : ""}`}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    setVoiceMenu({ x: e.clientX, y: e.clientY, pubkeyHex: p.publicKey, displayName: p.displayName });
                  }}
                >
                  <span className={`voice-avatar${isSpeaking ? " speaking" : ""}`}>{initial}</span>
                  <span className="voice-participant-name">{p.displayName}</span>
                  {members.some((m) => m.program && publicKeyToString(m.public_key) === p.publicKey) && <span className="member-bot-badge" title="A program runs this account">BOT</span>}
                  {live?.deafened
                    ? <span className="voice-participant-status" title="Deafened"><Icon name="headphones" slot="voice-deafened" /></span>
                    : live?.muted
                    ? <span className="voice-participant-status" title="Muted"><Icon name="mic-off" slot="voice-muted" /></span>
                    : null}
                  {isSelf && voice.isSharing ? (
                    <span className="voice-live-badge" title={voice.soundOnly ? "You're sharing sound" : "You're sharing"}>{voice.soundOnly ? "SOUND" : "LIVE"}</span>
                  ) : (!isSelf && voice.sharingPeers.has(p.publicKey)) ? (
                    <button
                      className={`voice-join-badge${voice.watching.has(p.publicKey) ? " watching" : ""}`}
                      title={voice.watching.has(p.publicKey) ? "Stop watching" : "Join screen share"}
                      onClick={() => voice.toggleWatch(p.publicKey)}
                    >{voice.watching.has(p.publicKey) ? "WATCHING" : "JOIN"}</button>
                  ) : (!isSelf && voice.soundPeers.has(p.publicKey)) ? (
                    <button
                      className="voice-join-badge"
                      title="Shares sound. Click to change how loud it is."
                      onClick={(e) => setVoiceMenu({ x: e.clientX, y: e.clientY, pubkeyHex: p.publicKey, displayName: p.displayName })}
                    >SOUND</button>
                  ) : null}
                </div>
              );
            })}
          </div>
        )}
      </div>
    );
  }

  function renderChannel(ch: ChannelInfo) {
    if (ch.channel_type === "Voice") return renderVoiceChannel(ch);
    const isActive = ch.id === currentChannelId;
    const lastRead = readState?.[ch.id] ?? 0;
    const channelMsgs = messages[ch.id] ?? [];
    const muted = isMuted(prefs, serverId!, ch.id);
    const forum = !!activeServer?.forums.includes(ch.id);
    const hasUnread = !muted && (channelMsgs.some((m) => m.id > lastRead) || !!activeServer?.forumNews.includes(ch.id)) && ch.id !== currentChannelId;
    return (
      <div
        key={ch.id}
        data-drag-id={ch.id}
        data-drag-type="channel"
        className={`channel-item${isActive ? " active" : ""}${hasUnread ? " unread" : ""}${muted ? " muted" : ""}${dragOverId === ch.id ? " drag-over" : ""}`} {...pressable} aria-current={isActive || undefined}
        onClick={() => handleSelectChannel(ch)}
        onMouseDown={(e) => startDrag(e, "channel", ch.id)}
        onContextMenu={(e) => {
          e.preventDefault();
          setContextMenu({ x: e.clientX, y: e.clientY, channelId: ch.id, type: "channel" });
        }}
      >
        <span className="channel-prefix">{forum ? <Icon name="message" slot="forum" /> : <Icon name={ch.channel_type === "Announcement" ? "news" : "channel"} />}</span>
        <ServerText serverId={serverId} text={ch.name} />
        {isE2eeChannel(ch) && (
          <span className="channel-e2ee-lock" title="Encrypted channel"><Icon name="lock" /></span>
        )}
        {marks(ch.id)}
      </div>
    );
  }

  function renderDm(dm: DmEntry) {
    const isActive = currentChannelId === dm.channel.id;
    const lastRead = readState?.[dm.channel.id] ?? 0;
    const dmMsgs = messages[dm.channel.id] ?? [];
    const muted = isMuted(prefs, serverId!, dm.channel.id), hasUnread = !muted && dmMsgs.some(m => m.id > lastRead) && !isActive;
    return (
      <div
        key={dm.channel.id}
        className={`channel-item dm-item${isActive ? " active" : ""}${hasUnread ? " unread" : ""}${muted ? " muted" : ""}`} {...pressable} aria-current={isActive || undefined}
        onClick={() => handleSelectChannel(dm.channel)}
        onContextMenu={(e) => { e.preventDefault(); setDmMenu({ x: e.clientX, y: e.clientY, serverId: serverId!, channelId: dm.channel.id }); }}
      >
        {dm.group ? <span className="group-face"><Icon name="people" /></span> : <MemberAvatar className="dm-avatar-mini" serverId={serverId!} publicKey={publicKeyToString(dm.participant.public_key)} profileHash={dm.participant.profile_hash} name={dm.participant.display_name} />}
        <span>{chatName(dm)}</span>
        {marks(dm.channel.id)}
      </div>
    );
  }

  /** Make something new right here: a channel lands in the category that was clicked. */
  const makeItems = (categoryId: number | null) => <>
    {mayMake && <div className="context-menu-item" {...menuItem} onClick={() => { setContextMenu(null); setNewRoom({ what: "channel", categoryId }); }}>New channel...</div>}
    {maySort && <div className="context-menu-item" {...menuItem} onClick={() => { setContextMenu(null); setNewRoom({ what: "category", categoryId: null }); }}>New category...</div>}
  </>;

  function renderCategory(cat: CategoryInfo) {
    const catChannels = listed
      .filter((c) => c.category_id === cat.id)
      .sort((a, b) => a.position - b.position);
    return (
      <div key={cat.id}>
        <div
          data-drag-id={cat.id}
          data-drag-type="category"
          className={`channel-category${dragOverId === cat.id ? " drag-over" : ""}`}
          onMouseDown={(e) => startDrag(e, "category", cat.id)}
          onContextMenu={(e) => {
            e.preventDefault();
            if (maySort || mayMake) setContextMenu({ x: e.clientX, y: e.clientY, channelId: 0, type: "category", categoryId: cat.id });
          }}
        ><ServerText serverId={serverId} text={cat.name} /></div>
        {catChannels.map(renderChannel)}
      </div>
    );
  }

  return (
    <>
      <div className={`channel-sidebar${isDragging ? " dragging" : ""}`}>
        <div className="server-header">
          <div className="server-name">{activeServer.serverName}</div>
          <div style={{ display: "flex", gap: "4px" }}>
            <button className="server-invite-btn" onClick={() => setShowSettings(true)} title="Server Settings"><Icon name="settings" slot="server-settings" /></button>
            <button className="server-invite-btn" onClick={() => setShowInvite(true)} title="Create Invite"><Icon name="plus" slot="invite" /></button>
          </div>
        </div>
        <div className="channel-list" onContextMenu={(e) => {
          // Anywhere beside the rows, which have menus of their own.
          if (e.defaultPrevented) return;
          e.preventDefault();
          setContextMenu({ x: e.clientX, y: e.clientY, channelId: 0, type: "list" });
        }}>
          {top.length > 0 && <div className="channel-category">Pinned</div>}
          {top.map((c) => { const dm = dms.find((d) => d.channel.id === c.id); return dm ? renderDm(dm) : renderChannel(c); })}
          {top.length > 0 && uncategorized.length > 0 && <div className="channel-category">Channels</div>}
          {uncategorized.map(renderChannel)}
          {sortedCategories.map(renderCategory)}
          {/* Direct Messages */}
          {(dms.length > 0 || members.length > 1) && (
            <>
              <div className="channel-category with-new" style={{ marginTop: 8 }}><span>Direct messages</span><button className="group-new" title="New group chat" aria-label="New group chat" onClick={() => showGroup(serverId, null)}><Icon name="plus" /></button></div>
              {dms.filter((d) => !isPinned(prefs, serverId!, d.channel.id)).map(renderDm)}
            </>
          )}
        </div>
        {activeServer?.currentVoiceChannelId != null && (
          <VoiceControlBar
            voice={voice}
            channelName={channels.find((c) => c.id === activeServer.currentVoiceChannelId)?.name ?? "Voice"}
            serverId={serverId!}
            channelId={activeServer.currentVoiceChannelId}
            selfInitial={(selfName || "Y").charAt(0).toUpperCase()}
            onDisconnect={() => leaveVoiceChannel(activeServer.currentVoiceChannelId!)}
          />
        )}
        <div className="user-footer">
          <UserFooter members={members} roles={roles} />
        </div>
      </div>
      {pendingDelete && (
        <ConfirmDialog
          title={pendingDelete.kind === "channel"
            ? `Delete #${pendingDelete.name}?`
            : `Delete the category "${pendingDelete.name}"?`}
          consequence={pendingDelete.kind === "channel" ? (
            <DeletedChannelText serverId={serverId!} name={pendingDelete.name} />
          ) : (
            <>
              The category <strong>{pendingDelete.name}</strong> is removed.
              Channels inside it are <em>not</em> deleted — they move out to the
              top level, where you can sort them again.
            </>
          )}
          confirmLabel={pendingDelete.kind === "channel" ? "Delete channel" : "Delete category"}
          busy={deleteBusy}
          error={deleteError}
          onCancel={() => { setPendingDelete(null); setDeleteError(null); }}
          onConfirm={() => { void runPendingDelete(); }}
        />
      )}
      {showInvite && <InviteDialog onClose={() => setShowInvite(false)} />}
      {showSettings && <ServerSettingsDialog onClose={() => setShowSettings(false)} />}
      {editChannel && <ChannelSettingsDialog channel={editChannel} onClose={() => setEditChannel(null)} />}
      {editCategory && serverId && (
        <div className="modal-overlay" onClick={() => setEditCategory(null)}>
          <div className="modal-dialog" onClick={(e) => e.stopPropagation()} style={{ minWidth: 300 }}>
            <div className="modal-titlebar">
              <span>Edit Category</span>
              <button className="modal-close" onClick={() => setEditCategory(null)} aria-label="Close"><Icon name="leave" slot="close" /></button>
            </div>
            <div className="modal-body">
              <CategoryEditForm category={editCategory} onClose={() => setEditCategory(null)} serverId={serverId} />
            </div>
          </div>
        </div>
      )}
      {newRoom && serverId && <NewRoom serverId={serverId} at={newRoom} onClose={() => setNewRoom(null)} />}
      {dmMenu && <ChannelMenu at={dmMenu} onClose={() => setDmMenu(null)} />}
      {contextMenu && (
        <>
          <div style={{ position: "fixed", inset: 0, zIndex: 999 }} onClick={() => setContextMenu(null)} />
          <div ref={contextMenuRef} className="context-menu" role="menu" style={contextMenuPos}>
            {contextMenu.type === "channel" && (() => {
              const ch = channels.find(c => c.id === contextMenu.channelId);
              const siblingsInCategory = visibleChannels
                .filter(c => c.category_id === (ch?.category_id ?? null))
                .sort((a, b) => a.position - b.position);
              const currentIndex = siblingsInCategory.findIndex(c => c.id === contextMenu.channelId);
              return (
                <>
                  {serverId && <MarkItems serverId={serverId} channelId={contextMenu.channelId} onDone={() => setContextMenu(null)} />}
                  {mayEdit && <>
                  <div className="context-menu-separator" />
                  <div className="context-menu-item" {...menuItem} onClick={() => { if (ch) setEditChannel(ch); setContextMenu(null); }}>Edit Channel</div>
                  {currentIndex > 0 && (
                    <div className="context-menu-item" {...menuItem} onClick={async () => {
                      if (!serverId) return;
                      try {
                        for (let i = 0; i < siblingsInCategory.length; i++) {
                          if (siblingsInCategory[i].position !== i) {
                            await api.updateChannel(serverId, siblingsInCategory[i].id, { position: i });
                          }
                        }
                        await api.updateChannel(serverId, contextMenu.channelId, { position: currentIndex - 1 });
                        await api.updateChannel(serverId, siblingsInCategory[currentIndex - 1].id, { position: currentIndex });
                      } catch {}
                      setContextMenu(null);
                    }}>Move Up</div>
                  )}
                  {currentIndex < siblingsInCategory.length - 1 && (
                    <div className="context-menu-item" {...menuItem} onClick={async () => {
                      if (!serverId) return;
                      try {
                        for (let i = 0; i < siblingsInCategory.length; i++) {
                          if (siblingsInCategory[i].position !== i) {
                            await api.updateChannel(serverId, siblingsInCategory[i].id, { position: i });
                          }
                        }
                        await api.updateChannel(serverId, contextMenu.channelId, { position: currentIndex + 1 });
                        await api.updateChannel(serverId, siblingsInCategory[currentIndex + 1].id, { position: currentIndex });
                      } catch {}
                      setContextMenu(null);
                    }}>Move Down</div>
                  )}
                  {categories.length > 0 && (
                    <>
                      <div className="context-menu-separator" />
                      {categories
                        .filter(cat => cat.id !== ch?.category_id)
                        .map(cat => (
                          <div key={cat.id} className="context-menu-item" {...menuItem} onClick={async () => {
                            await handleMoveChannel(contextMenu.channelId, cat.id, 0);
                            setContextMenu(null);
                          }}>Move to {cat.name}</div>
                        ))
                      }
                      {ch?.category_id !== null && (
                        <div className="context-menu-item" {...menuItem} onClick={async () => {
                          await handleMoveChannel(contextMenu.channelId, null, 0);
                          setContextMenu(null);
                        }}>Remove from Category</div>
                      )}
                    </>
                  )}
                  </>}
                  {may(PERMISSIONS.DELETE_CHANNELS) && <><div className="context-menu-separator" />
                  <div className="context-menu-item delete" {...menuItem} onClick={() => {
                    setPendingDelete({ kind: "channel", id: contextMenu.channelId, name: ch?.name ?? "this channel" });
                    setContextMenu(null);
                  }}>Delete Channel</div></>}
                  {(mayMake || maySort) && <div className="context-menu-separator" />}
                  {makeItems(ch?.category_id ?? null)}
                </>
              );
            })()}
            {contextMenu.type === "category" && (() => {
              const catIndex = sortedCategories.findIndex(c => c.id === contextMenu.categoryId);
              return (
                <>
                  {makeItems(contextMenu.categoryId ?? null)}
                  {maySort && <>
                  <div className="context-menu-separator" />
                  <div className="context-menu-item" {...menuItem} onClick={() => {
                    const cat = categories.find(c => c.id === contextMenu.categoryId);
                    if (cat) setEditCategory(cat);
                    setContextMenu(null);
                  }}>Edit Category</div>
                  {catIndex > 0 && (
                    <div className="context-menu-item" {...menuItem} onClick={async () => {
                      if (!serverId) return;
                      try {
                        for (let i = 0; i < sortedCategories.length; i++) {
                          if (sortedCategories[i].position !== i) {
                            await api.updateCategory(serverId, sortedCategories[i].id, { position: i });
                          }
                        }
                        await api.updateCategory(serverId, contextMenu.categoryId!, { position: catIndex - 1 });
                        await api.updateCategory(serverId, sortedCategories[catIndex - 1].id, { position: catIndex });
                      } catch {}
                      setContextMenu(null);
                    }}>Move Up</div>
                  )}
                  {catIndex < sortedCategories.length - 1 && (
                    <div className="context-menu-item" {...menuItem} onClick={async () => {
                      if (!serverId) return;
                      try {
                        for (let i = 0; i < sortedCategories.length; i++) {
                          if (sortedCategories[i].position !== i) {
                            await api.updateCategory(serverId, sortedCategories[i].id, { position: i });
                          }
                        }
                        await api.updateCategory(serverId, contextMenu.categoryId!, { position: catIndex + 1 });
                        await api.updateCategory(serverId, sortedCategories[catIndex + 1].id, { position: catIndex });
                      } catch {}
                      setContextMenu(null);
                    }}>Move Down</div>
                  )}
                  <div className="context-menu-separator" />
                  <div className="context-menu-item delete" {...menuItem} onClick={() => {
                    const cat = sortedCategories.find(c => c.id === contextMenu.categoryId);
                    setPendingDelete({ kind: "category", id: contextMenu.categoryId!, name: cat?.name ?? "this category" });
                    setContextMenu(null);
                  }}>Delete Category</div>
                  </>}
                </>
              );
            })()}
            {contextMenu.type === "list" && <>
              {makeItems(null)}
              {(mayMake || maySort) && <div className="context-menu-separator" />}
              <div className="context-menu-item" {...menuItem} onClick={() => { setContextMenu(null); setShowInvite(true); }}>Invite people...</div>
              <div className="context-menu-item" {...menuItem} onClick={() => { setContextMenu(null); setShowSettings(true); }}>Server settings...</div>
            </>}
          </div>
        </>
      )}
      {voiceMenu && (
        <VoiceParticipantContextMenu
          pubkeyHex={voiceMenu.pubkeyHex}
          displayName={voiceMenu.displayName}
          position={{ x: voiceMenu.x, y: voiceMenu.y }}
          currentVolume={voice.peerVolume(voiceMenu.pubkeyHex)}
          onSetVolume={(v) => { void voice.setPeerVolume(voiceMenu.pubkeyHex, v); }}
          sharedVolume={voice.soundPeers.has(voiceMenu.pubkeyHex) ? voice.sharedVolume(voiceMenu.pubkeyHex) : undefined}
          onSetSharedVolume={(v) => voice.setGameAudioVolume(voiceMenu.pubkeyHex, v)}
          onClose={() => setVoiceMenu(null)}
        />
      )}
    </>
  );
}

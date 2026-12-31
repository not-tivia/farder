import { chatName, peerOf } from "../lib/privateChat";
import { showGroup } from "./GroupHost";
import ServerText from "./ServerText";
import Icon from "./Icon";
import MemberAvatar from "./MemberAvatar";
import { useState } from "react";
import { useApp, useActiveServer, useActiveServerId } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";
import { isE2eeChannel, publicKeyToString } from "../lib/types";
import type { ChannelInfo } from "../lib/types";
import { selectChannel } from "../lib/selectChannel";
import { selectServer } from "../lib/selectServer";
import { changeLayout } from "../lib/layoutWindow";
import { setPhoneView } from "../lib/layout";
import { PHONE } from "../lib/phone";
import { PhoneVoiceChannels } from "./PhoneVoice";
import LeaveServer from "./LeaveServer";
import { PointMenu } from "./ChannelMenu";
import type { UseVoice } from "../hooks/useVoice";
import SettingsModal from "./settings/SettingsModal";
import ChannelMenu, { type MenuAt } from "./ChannelMenu";
import { usePrefs } from "../lib/channelMarks";
import { isMuted, isPinned, markKey, splitPinned } from "../lib/notifyRules";
import AddServerModal from "./AddServerModal";
import { pressable } from "../lib/pressable";

/**
 * The conversation list of the small-window layout: people (direct messages) and
 * channels of the current server in one narrow column, with a server switcher on
 * top. It REUSES the channel list's classes so it looks like the sidebar in every
 * theme. The full sidebar stays mounted (hidden by CSS) because it also keeps the
 * selected channel valid and the voice/reconnect logic running.
 */
export default function CompactList({ voice }: { voice: UseVoice }) {
  const { state, dispatch } = useApp();
  const server = useActiveServer();
  const serverId = useActiveServerId();
  const [pickServer, setPickServer] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [showAdd, setShowAdd] = useState(false);
  const [serverMenu, setServerMenu] = useState<{ x: number; y: number; id: string } | null>(null), [leaving, setLeaving] = useState<string | null>(null);

  const channels = server?.channels ?? [];
  const messages = server?.messages ?? {};
  const readState = server?.readState ?? {};
  const currentChannelId = server?.currentChannelId ?? null;

  const textChannels = channels
    .filter((c) => c.channel_type === "Text" || c.channel_type === "Announcement")
    .sort((a, b) => a.position - b.position);
  // People first, the one who wrote last on top.
  const lastId = (id: number) => (messages[id] ?? []).reduce((m, x) => Math.max(m, x.id), 0);
  const dms = [...(server?.dms ?? [])].sort((a, b) => lastId(b.channel.id) - lastId(a.channel.id));

  // Pinned ones first, in both lists.
  const prefs = usePrefs(), [menu, setMenu] = useState<MenuAt | null>(null);
  const first = <T,>(items: T[], id: (x: T) => number) => { const p = splitPinned(items, (x) => markKey(serverId ?? "", id(x)), prefs); return [...p.pinned, ...p.rest]; };
  const muted = (id: number) => isMuted(prefs, serverId ?? "", id);
  const row = (id: number) => ({
    className: `${currentChannelId === id ? " active" : ""}${unread(id) ? " unread" : ""}${muted(id) ? " muted" : ""}`,
    onContextMenu: (e: React.MouseEvent) => { e.preventDefault(); if (serverId) setMenu({ x: e.clientX, y: e.clientY, serverId, channelId: id }); },
    marks: <>{isPinned(prefs, serverId ?? "", id) && <span className="channel-mark" title="Pinned"><Icon name="pin" /></span>}{muted(id) && <span className="channel-mark" title="Muted"><Icon name="bell-off" slot="muted-channel" /></span>}</>,
  });

  const unread = (id: number) => id !== currentChannelId && !muted(id) && ((messages[id] ?? []).some((m) => m.id > (readState[id] ?? 0)) || !!server?.forumNews.includes(id));

  function open(ch: ChannelInfo) {
    const dm = dms.find((d) => d.channel.id === ch.id);
    if (serverId) void selectChannel(dispatch, serverId, ch, dm ? peerOf(dm) : null);
    setPhoneView("chat");   // on a phone-width screen the chat replaces the list
  }

  async function leaveVoice() {
    if (!serverId || server?.currentVoiceChannelId == null) return;
    const channelId = server.currentVoiceChannelId;
    await voice.leave().catch(() => {});
    await api.leaveVoice(serverId, channelId).catch(() => {});
    dispatch({ type: "LEAVE_VOICE_CHANNEL", serverId });
  }

  return (
    <div className="channel-sidebar compact-list" data-picking={pickServer || undefined}>
      <div className="server-header">
        <div
          className="server-name"
          style={{ cursor: "pointer", flex: 1, minWidth: 0 }}
          role="button"
          tabIndex={0}
          title="Switch server"
          onClick={() => setPickServer((v) => !v)}
          onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); setPickServer((v) => !v); } }}
        >
          {server?.serverName ?? "Farder"} <Icon name={pickServer ? "up" : "down"} />
        </div>
        <button className="server-invite-btn" onClick={() => setShowSettings(true)} title="Settings"><Icon name="settings" /></button>
      </div>
      <div className="channel-list">
        {pickServer && (
          <>
            <div className="channel-category">Servers</div>
            {state.serverList.map((s) => (
              <div
                key={s.id}
                className={`channel-item${s.id === serverId ? " active" : ""}${s.unreadCount > 0 && s.id !== serverId ? " unread" : ""}`} {...pressable}
                onClick={() => { setPickServer(false); void selectServer(dispatch, s.id); }}
                onContextMenu={(e) => { e.preventDefault(); setServerMenu({ x: e.clientX, y: e.clientY, id: s.id }); }}
              >
                <span>{s.name}</span>
              </div>
            ))}
            <div className="channel-item" {...pressable} onClick={() => { setPickServer(false); setShowAdd(true); }}>
              <span className="channel-prefix"><Icon name="plus" /></span><span>Add server</span>
            </div>
          </>
        )}
        {!pickServer && (dms.length > 0 || (server?.members.length ?? 0) > 1) && (
          <>
            <div className="channel-category with-new"><span>Direct messages</span><button className="group-new" title="New group chat" aria-label="New group chat" onClick={() => showGroup(serverId, null)}><Icon name="plus" /></button></div>
            {first(dms, (d) => d.channel.id).map((dm) => (
              <div
                key={dm.channel.id}
                className={`channel-item dm-item${row(dm.channel.id).className}`} {...pressable}
                onContextMenu={row(dm.channel.id).onContextMenu}
                onClick={() => open(dm.channel)}
                title={dm.group ? undefined : publicKeyToString(dm.participant.public_key).slice(0, 12)}
              >
                {dm.group ? <span className="group-face"><Icon name="people" /></span> : <MemberAvatar className="dm-avatar-mini" serverId={serverId!} publicKey={publicKeyToString(dm.participant.public_key)} profileHash={dm.participant.profile_hash} name={dm.participant.display_name} />}
                <span>{chatName(dm)}</span>
                {row(dm.channel.id).marks}
              </div>
            ))}
          </>
        )}
        {!pickServer && (
          <>
            <div className="channel-category">Channels</div>
            {first(textChannels, (c) => c.id).map((ch) => (
              <div
                key={ch.id}
                className={`channel-item${row(ch.id).className}`} {...pressable}
                onContextMenu={row(ch.id).onContextMenu}
                onClick={() => open(ch)}
              >
                <span className="channel-prefix">{server?.forums.includes(ch.id) ? <Icon name="message" slot="forum" /> : <Icon name={isE2eeChannel(ch) ? "lock" : "channel"} />}</span>
                <ServerText serverId={state.activeServerId} text={ch.name} />
                {row(ch.id).marks}
              </div>
            ))}
            {PHONE && serverId && <PhoneVoiceChannels serverId={serverId} voice={voice} />}
          </>
        )}
      </div>
      <div style={{ display: "flex", flexDirection: "column", gap: 4, padding: 6 }}>
        {!PHONE && server?.currentVoiceChannelId != null && (
          <button className="xp-button" onClick={() => void leaveVoice()}>Leave voice</button>
        )}
        {!PHONE && <button className="xp-button" onClick={() => changeLayout("full")} title="Back to the full window">Full window</button>}
      </div>
      {menu && <ChannelMenu at={menu} onClose={() => setMenu(null)} />}
      {serverMenu && <PointMenu at={serverMenu} label="This server" onClose={() => setServerMenu(null)}><button role="menuitem" className="context-menu-item" onClick={() => { setLeaving(serverMenu.id); setServerMenu(null); }}>Leave server</button></PointMenu>}
      {leaving && <LeaveServer serverId={leaving} onClose={() => setLeaving(null)} />}
      {showSettings && <SettingsModal onClose={() => setShowSettings(false)} />}
      {showAdd && <AddServerModal onClose={() => setShowAdd(false)} />}
    </div>
  );
}

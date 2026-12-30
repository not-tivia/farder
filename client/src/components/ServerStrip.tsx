import Icon from "./Icon";
import { useState, useEffect } from "react";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";

import { selectServer } from "../lib/selectServer";
import AddServerModal from "./AddServerModal";
import LeaveServer, { LeaveServers } from "./LeaveServer";
import { PointMenu } from "./ChannelMenu";
import { menuItem, pressable } from "../lib/pressable";

export default function ServerStrip() {
  const { state, dispatch } = useApp();
  const [showAdd, setShowAdd] = useState(false);
  const [menu, setMenu] = useState<{ x: number; y: number; id: string } | null>(null);
  const [leaving, setLeaving] = useState<string | null>(null);
  const [leavingSeveral, setLeavingSeveral] = useState(false);
  const [me, setMe] = useState<string | null>(null);
  useEffect(() => { api.getPublicKey().then(setMe).catch(() => {}); }, []);
  /** Nobody leaves their own server, and one that has not answered yet says nothing about whose it is (`UnreachableServer` removes it). */
  const canLeave = (id: string) => { const s = state.servers[id]; return !!me && !!s?.ownerPublicKey && s.ownerPublicKey !== me; };
  const canGo = state.serverList.map((s) => s.id).filter(canLeave);
  const [avatars, setAvatars] = useState<Record<string, string>>({});

  useEffect(() => {
    async function loadAvatars() {
      const avs: Record<string, string> = {};
      for (const s of state.serverList) {
        try {
          const url = await api.getServerAvatar(s.id);
          if (url) avs[s.id] = url;
        } catch {}
      }
      setAvatars(avs);
    }
    loadAvatars();
  }, [state.serverList.length]);

  function handleSelectServer(serverId: string) {
    void selectServer(dispatch, serverId);
  }

  return (
    <div className="server-strip">
      {state.serverList.map((s) => {
        const isActive = s.id === state.activeServerId;
        return (
          <div
            key={s.id}
            className={`server-icon${isActive ? " active" : ""}`} {...pressable} aria-label={s.name} aria-current={isActive || undefined}
            onClick={() => handleSelectServer(s.id)}
            onContextMenu={(e) => { e.preventDefault(); if (canLeave(s.id)) setMenu({ x: e.clientX, y: e.clientY, id: s.id }); }}
            title={s.name}
          >
            {avatars[s.id] ? (
              <img src={avatars[s.id]} alt={s.name} style={{ width: "100%", height: "100%", borderRadius: "inherit", objectFit: "cover" }} />
            ) : (
              (s.name || "?").charAt(0).toUpperCase()
            )}
            {s.unreadCount > 0 && !isActive && <span className="server-unread-dot" />}
            {s.hasMention && !isActive && <span className="server-mention-badge" />}
          </div>
        );
      })}
      <div className="server-strip-separator" />
      <div className="server-icon add-server" {...pressable} aria-label="Add Server" onClick={() => setShowAdd(true)} title="Add Server"><Icon name="plus" slot="add-server" /></div>
      {menu && <PointMenu at={menu} label="This server" onClose={() => setMenu(null)}><button {...menuItem} className="context-menu-item" onClick={() => { setLeaving(menu.id); setMenu(null); }}>Leave server</button>
        {canGo.length > 1 && <button {...menuItem} className="context-menu-item" onClick={() => { setLeavingSeveral(true); setMenu(null); }}>Leave several servers…</button>}</PointMenu>}
      {leaving && <LeaveServer serverId={leaving} onClose={() => setLeaving(null)} />}
      {leavingSeveral && <LeaveServers ids={canGo} onClose={() => setLeavingSeveral(false)} />}
      {showAdd && <AddServerModal onClose={() => setShowAdd(false)} />}
    </div>
  );
}

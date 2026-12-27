import Icon from "./Icon";
import { useState, useEffect } from "react";
import { useApp } from "../context/ServerContext";
import * as api from "../lib/tauri-bridge";

import { selectServer } from "../lib/selectServer";
import AddServerModal from "./AddServerModal";

export default function ServerStrip() {
  const { state, dispatch } = useApp();
  const [showAdd, setShowAdd] = useState(false);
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
            className={`server-icon${isActive ? " active" : ""}`}
            onClick={() => handleSelectServer(s.id)}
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
      <div className="server-icon add-server" onClick={() => setShowAdd(true)} title="Add Server"><Icon name="plus" slot="add-server" /></div>
      {showAdd && <AddServerModal onClose={() => setShowAdd(false)} />}
    </div>
  );
}

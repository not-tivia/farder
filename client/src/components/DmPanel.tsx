import { chatName, peerOf } from "../lib/privateChat";
import { useEffect, useRef } from "react";
import { useApp, useActiveServer, useActiveServerId } from "../context/ServerContext";
import { publicKeyToString } from "../lib/types";
import { loadHistory } from "../lib/history";
import Message from "./Message";
import { messageList } from "../lib/aloud";
import MessageInput from "./MessageInput";
import Icon from "./Icon";

export default function DmPanel() {
  const { dispatch } = useApp();
  const activeServer = useActiveServer();
  const serverId = useActiveServerId();
  const channelId = activeServer?.dmPanelChannelId ?? null;
  const bottomRef = useRef<HTMLDivElement>(null);

  const dms = activeServer?.dms ?? [];
  const messages = activeServer?.messages ?? {};
  const members = activeServer?.members ?? [];

  const dm = dms.find(d => d.channel.id === channelId);
  const dmMessages = channelId ? (messages[channelId] ?? []) : [];

  const memberNames: Record<string, string> = {};
  for (const m of members) {
    memberNames[publicKeyToString(m.public_key)] = m.display_name;
  }
  for (const m of dm ? dm.group?.members ?? [dm.participant!] : []) memberNames[publicKeyToString(m.public_key)] = m.display_name;

  useEffect(() => {
    if (!channelId || !serverId || !dm) return;
    loadHistory(dispatch, serverId, dm.channel, peerOf(dm))
      .catch((e) => console.error("[dm] failed to load history:", e));
  }, [channelId, serverId]);

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [dmMessages.length]);

  if (!channelId || !dm || !serverId) return null;

  return (
    <div className="dm-panel">
      <div className="dm-panel-header">
        <span>{chatName(dm)}</span>
        <button className="modal-close" onClick={() => dispatch({ type: "CLOSE_DM_PANEL", serverId: serverId! })} aria-label="Close"><Icon name="leave" slot="close" /></button>
      </div>
      <div className="dm-panel-messages" {...messageList}>
        {dmMessages.map((msg, i) => {
          const prev = i > 0 ? dmMessages[i - 1] : null;
          const sameAuthor = prev && JSON.stringify(prev.author.bytes) === JSON.stringify(msg.author.bytes);
          const withinWindow = prev && (msg.timestamp - prev.timestamp) < 300;
          const grouped = !!(sameAuthor && withinWindow);
          return <Message key={msg.id} message={msg} memberNames={memberNames} grouped={grouped} serverId={serverId} />;
        })}
        <div ref={bottomRef} />
      </div>
      <MessageInput channelId={channelId} serverId={serverId} />
    </div>
  );
}

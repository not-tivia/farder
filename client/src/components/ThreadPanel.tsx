import { hideSpoilers } from "../lib/spoiler";
import ChatNotices from "./ChatNotices";
import { useEffect, useRef } from "react";
import { useApp, useActiveServer, useActiveServerId } from "../context/ServerContext";
import { loadHistory, threadChannel } from "../lib/history";
import { toast } from "../lib/toast";
import { publicKeyToString } from "../lib/types";
import Message from "./Message";
import MessageInput from "./MessageInput";

export default function ThreadPanel() {
  const { dispatch } = useApp();
  const activeServer = useActiveServer();
  const serverId = useActiveServerId();
  const bottomRef = useRef<HTMLDivElement>(null);

  const threadChannelId = activeServer?.threadChannelId ?? null;
  const members = activeServer?.members ?? [];
  const messages = activeServer?.messages ?? {};
  const channels = activeServer?.channels ?? [];

  const memberNames: Record<string, string> = {};
  for (const m of members) {
    memberNames[publicKeyToString(m.public_key)] = m.display_name;
  }

  useEffect(() => {
    if (threadChannelId === null || !serverId) return;
    // `channels` only tells which thread this is: a change in the list is no reason to load again.
    loadHistory(dispatch, serverId, threadChannel({ channels }, threadChannelId))
      .catch((e) => toast.error(`Couldn't load the thread: ${e}`));
  }, [threadChannelId, serverId, dispatch]);

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [threadChannelId === null ? null : (messages[threadChannelId!]?.length ?? 0)]);

  if (threadChannelId === null || !serverId) return null;

  const threadMessages = messages[threadChannelId] ?? [];
  // Threads made before the app was opened are not in `channels`: name them after their message, as the server does.
  const threadName = channels.find((c) => c.id === threadChannelId)?.name
    ?? hideSpoilers(Object.values(messages).flat().find((m) => m.thread_id === threadChannelId)?.content ?? "").slice(0, 50);

  function handleBack() {
    if (serverId) dispatch({ type: "VIEW_THREAD", serverId, payload: null });
  }

  return (
    <div className="chat-panel">
      <div className="thread-back-btn" onClick={handleBack}>
        ← Back
      </div>
      <ChatNotices />
      <div className="channel-header">
        <span className="channel-header-name">
          # {threadName || "Thread"}
        </span>
      </div>
      <div className="message-list">
        {threadMessages.map((msg) => (
          <Message key={msg.id} message={msg} memberNames={memberNames} serverId={serverId} />
        ))}
        <div ref={bottomRef} />
      </div>
      <MessageInput channelId={threadChannelId} serverId={serverId} />
    </div>
  );
}

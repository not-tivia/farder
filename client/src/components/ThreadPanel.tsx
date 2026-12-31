import { useEffect, useRef, useState } from "react";
import { hideSpoilers } from "../lib/spoiler";
import { useApp, useActiveServer, useActiveServerId } from "../context/ServerContext";
import { postParts } from "../lib/forum";
import { loadHistory, threadChannel } from "../lib/history";
import { getActorPermissions, hasPermission, PERMISSIONS } from "../lib/permissions";
import { seePost } from "../lib/postsSeen";
import * as api from "../lib/tauri-bridge";
import { toast } from "../lib/toast";
import { publicKeyToString } from "../lib/types";
import ChatNotices from "./ChatNotices";
import Icon from "./Icon";
import Message from "./Message";
import { messageList } from "../lib/aloud";
import NewMessagesAloud from "./NewMessagesAloud";
import MessageInput from "./MessageInput";
import { PostBar } from "./PostLabels";
import ServerText from "./ServerText";

/** The answers to one message: a thread in a channel, or a post in a forum. */
export default function ThreadPanel() {
  const { dispatch } = useApp();
  const activeServer = useActiveServer();
  const serverId = useActiveServerId();
  const bottomRef = useRef<HTMLDivElement>(null);
  const [ownPk, setOwnPk] = useState<string | null>(null);
  const [older, setOlder] = useState<"some" | "loading" | "none">("some");
  useEffect(() => { api.getPublicKey().then(setOwnPk).catch(() => {}); }, []);

  const threadChannelId = activeServer?.threadChannelId ?? null;
  const members = activeServer?.members ?? [];
  const messages = activeServer?.messages ?? {};
  const channels = activeServer?.channels ?? [];

  const memberNames: Record<string, string> = {};
  for (const m of members) memberNames[publicKeyToString(m.public_key)] = m.display_name;

  useEffect(() => {
    if (threadChannelId === null || !serverId) return;
    setOlder("some");
    // `channels` only tells which thread this is: a change in the list is no reason to load again.
    loadHistory(dispatch, serverId, threadChannel({ channels }, threadChannelId))
      .catch((e) => toast.error(`Couldn't load the thread: ${e}`));
  }, [threadChannelId, serverId, dispatch]);

  const threadMessages = threadChannelId === null ? [] : messages[threadChannelId] ?? [];
  const last = threadMessages[threadMessages.length - 1];
  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [threadChannelId, last?.id]);

  // The message everything here is an answer to.
  const start = threadChannelId === null ? undefined : Object.values(messages).flat().find((m) => m.thread_id === threadChannelId);
  const forum = start && activeServer?.forums.includes(start.channel_id) ? channels.find((c) => c.id === start.channel_id) : undefined;
  useEffect(() => {
    if (serverId && forum && threadChannelId !== null && last) seePost(serverId, forum.id, threadChannelId, last.timestamp);
  }, [serverId, forum?.id, threadChannelId, last?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  if (threadChannelId === null || !serverId) return null;

  // Threads made before the app was opened are not in `channels`: name them after their message, as the server does.
  const name = forum && start ? postParts(start).title
    : channels.find((c) => c.id === threadChannelId)?.name ?? hideSpoilers(start?.content ?? "").slice(0, 50);
  const { bits } = ownPk ? getActorPermissions(members, activeServer?.roles ?? [], ownPk, activeServer?.ownerPublicKey ?? null) : { bits: 0n };
  const moderates = hasPermission(bits, PERMISSIONS.MANAGE_MESSAGES);
  const closed = !!activeServer?.closedPosts[threadChannelId];

  async function loadOlder(e: React.UIEvent<HTMLDivElement>) {
    const list = e.currentTarget, first = threadMessages[0];
    if (list.scrollTop > 0 || older !== "some" || !first || threadChannelId === null) return;
    setOlder("loading");
    try {
      const page = await api.fetchHistory(serverId!, threadChannelId, first.id, 50);
      const before = list.scrollHeight;
      if (page.length > 0) dispatch({ type: "PREPEND_MESSAGES", serverId: serverId!, payload: { channelId: threadChannelId, messages: page.reverse() } });
      setOlder(page.length > 0 ? "some" : "none");
      // What was being read stays where it is.
      requestAnimationFrame(() => { list.scrollTop = list.scrollHeight - before; });
    } catch (err) { setOlder("some"); toast.error(`Couldn't load older answers: ${err}`); }
  }

  return (
    <div className="chat-panel">
      <button className="thread-back-btn" onClick={() => dispatch({ type: "VIEW_THREAD", serverId, payload: null })} aria-label="Back"><Icon name="back" /> {forum ? <ServerText serverId={serverId} text={forum.name} /> : "Back"}</button>
      <div className="channel-header">
        <span className="channel-header-name thread-name">{closed && <span title="Closed"><Icon name="lock" slot="closed-post" />{"\u00a0"}</span>}{name || "Thread"}</span>
        {forum && start && (moderates || publicKeyToString(start.author) === ownPk) && (
          <button className="xp-button thread-close" onClick={() => void api.setPostClosed(serverId, threadChannelId, !closed).catch((e) => toast.error(`That didn't work: ${e}`))}>{closed ? "Open again" : "Close post"}</button>
        )}
      </div>
      {forum && start && <PostBar serverId={serverId} forumId={forum.id} threadId={threadChannelId} tick={activeServer?.postTicks[forum.id] ?? 0} moderates={moderates} mine={publicKeyToString(start.author) === ownPk} />}
      <ChatNotices />
      <NewMessagesAloud where={`${serverId}/${threadChannelId}`} messages={activeServer?.messages[threadChannelId]} names={memberNames} ownPk={ownPk} />
      <div className="message-list" {...messageList} onScroll={(e) => void loadOlder(e)}>
        {older === "loading" && <div className="load-more-indicator">Loading...</div>}
        {start && <div className="thread-start"><Message message={{ ...start, thread_id: null }} memberNames={memberNames} serverId={serverId} highlighted={start.id === activeServer?.highlightMessageId} /></div>}
        {threadMessages.map((msg) => (
          <Message key={msg.id} message={msg} memberNames={memberNames} serverId={serverId} highlighted={msg.id === activeServer?.highlightMessageId} />
        ))}
        <div ref={bottomRef} />
      </div>
      {closed && <div className="thread-closed">This post is closed.{moderates && " You can still answer, because you are a moderator."}</div>}
      {(!closed || moderates) && <MessageInput channelId={threadChannelId} serverId={serverId} />}
    </div>
  );
}

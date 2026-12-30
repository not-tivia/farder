import { togglePicked, wordsOf } from "../lib/replies";
import { plainWords } from "../lib/format";
import { NOT_FOR_YOU, chatName, peerOf, readPage } from "../lib/privateChat";
import { showGroup } from "./GroupHost";
import ServerText from "./ServerText";
import { CALL_DO_EVENT, inGroupCall, sameCall } from "../lib/calls";
import { useCall } from "./CallBar";
import { emit } from "@tauri-apps/api/event";
import Icon from "./Icon";
import TicketBar from "./TicketBar";
import ChatNotices from "./ChatNotices";
import SessionBanner from "./SessionBanner";
import { useSessions } from "../hooks/useSessions";
import React, { useEffect, useRef, useState } from "react";
let cachedOwnPk: string | null = null;
import { useApp, useActiveServer, useActiveServerId } from "../context/ServerContext";
import { publicKeyToString, flattenMessageInfoV2, isE2eeChannel, isSealedBeforeJoined } from "../lib/types";
import type { MessageInfo } from "../lib/types";
import * as api from "../lib/tauri-bridge";
import Message from "./Message";
import MessageInput from "./MessageInput";
import ThreadPanel from "./ThreadPanel";
import ForumView from "./ForumView";
import ActiveWidgetsBar from "./ActiveWidgetsBar";
import NewMessagesAloud from "./NewMessagesAloud";
import { messageList } from "../lib/aloud";
import { openMessageSearch } from "./AppShell";
import { E2eeLeafNotice } from "./E2eeLeafNotice";
import { setPhoneView } from "../lib/layout";
import { PHONE } from "../lib/phone";
import { useLayout } from "../hooks/useLayout";

export default function ChatPanel() {
  const { dispatch } = useApp();
  const layout = useLayout();
  const activeServer = useActiveServer();
  const serverId = useActiveServerId();
  const bottomRef = useRef<HTMLDivElement>(null);
  const { sessions } = useSessions(serverId);
  const [ownPk, setOwnPk] = useState(cachedOwnPk);
  const [loadingMore, setLoadingMore] = useState(false);
  const [hasMore, setHasMore] = useState(true);
  const onScreen = useRef("");
  const [replyTo, setReplyTo] = useState<MessageInfo[]>([]);

  const members = activeServer?.members ?? [];
  const channels = activeServer?.channels ?? [];
  const messages = activeServer?.messages ?? {};
  const dms = activeServer?.dms ?? [];
  const openDm = dms.find((d) => d.channel.id === activeServer?.currentChannelId);
  const call = useCall();
  // Others are talking in this group, and you are not with them.
  const calling = serverId && openDm && !sameCall(call, serverId, openDm.channel.id) ? inGroupCall(openDm, activeServer?.voiceStates[openDm.channel.id]) : 0;
  const currentChannelId = activeServer?.currentChannelId ?? null;
  const threadChannelId = activeServer?.threadChannelId ?? null;

  useEffect(() => {
    if (!cachedOwnPk) {
      api.getPublicKey().then(pk => { cachedOwnPk = pk; setOwnPk(pk); });
    }
  }, []);

  const memberNames: Record<string, string> = {};
  for (const m of members) {
    memberNames[publicKeyToString(m.public_key)] = m.display_name;
  }

  const typingUsers = activeServer?.typingUsers?.[currentChannelId!] ?? [];
  const othersTyping = typingUsers.filter(t => t.publicKey !== ownPk);

  const currentChannel = currentChannelId !== null
    ? channels.find((c) => c.id === currentChannelId)
      ?? dms.find((d) => d.channel.id === currentChannelId)?.channel
      ?? null
    : null;

  const channelMessages = currentChannelId !== null ? (messages[currentChannelId] ?? []) : [];
  // Messages sealed before this device joined are expected, not suspicious: they get their own calm label
  // in the message and are not counted here.
  const undecryptableCount = channelMessages.filter((m) => {
    const d = activeServer?.sealedDecrypts?.[m.id];
    return d?.kind === "undecryptable" && !isSealedBeforeJoined(d);
  }).length;
  // Leaf-change transparency notices for this channel (G1), oldest-first.
  const channelNotices = (currentChannelId !== null ? activeServer?.notices?.[currentChannelId] : undefined) ?? [];

  const highlightMessageId = activeServer?.highlightMessageId ?? null;
  useEffect(() => {
    if (highlightMessageId === null) return;
    // Wait one tick so the message is in the DOM if the channel just switched.
    const t = setTimeout(() => {
      const el = document.getElementById(`msg-${highlightMessageId}`);
      el?.scrollIntoView({ block: "center", behavior: "smooth" });
    }, 50);
    // Clear after the flash animation completes (1.2s in CSS).
    const clear = setTimeout(() => {
      if (!serverId) return;
      dispatch({ type: "HIGHLIGHT_MESSAGE", serverId, payload: { messageId: null } });
    }, 1300);
    return () => {
      clearTimeout(t);
      clearTimeout(clear);
    };
  }, [highlightMessageId, serverId, dispatch]);

  useEffect(() => {
    stuckToBottom.current = true;
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [channelMessages.length]);

  // Stick to the bottom while content GROWS after it arrived (a link card, a picture
  // or a video loading in): scrolling only on a new message left those half below
  // the edge, so a trusted video never reached the "half on screen" autoplay rule.
  // Only scrolling UP unsticks, so reading history never jumps, and the smooth
  // scroll above (which moves down) cannot unstick it halfway.
  const stuckToBottom = useRef(true);
  const lastScrollTop = useRef(0);
  const listRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const list = listRef.current;
    if (!list || typeof ResizeObserver === "undefined") return;
    const follow = () => { if (stuckToBottom.current) list.scrollTop = list.scrollHeight; };
    const ro = new ResizeObserver(follow);
    for (const child of Array.from(list.children)) ro.observe(child);
    const mo = new MutationObserver((records) => {
      for (const r of records) r.addedNodes.forEach((n) => { if (n instanceof Element) ro.observe(n); });
    });
    mo.observe(list, { childList: true });
    return () => { ro.disconnect(); mo.disconnect(); };
  }, [serverId, currentChannelId]);

  useEffect(() => {
    onScreen.current = `${serverId}/${currentChannelId}`;
    setHasMore(true);
    setReplyTo([]);
  }, [serverId, currentChannelId]); // two servers have channels with the same number: #general is always 1

  async function handleScroll(e: React.UIEvent<HTMLDivElement>) {
    const el = e.currentTarget;
    const gap = el.scrollHeight - el.scrollTop - el.clientHeight;
    if (gap < 80) stuckToBottom.current = true;
    else if (el.scrollTop < lastScrollTop.current) stuckToBottom.current = false;
    lastScrollTop.current = el.scrollTop;
    if (el.scrollTop === 0 && !loadingMore && hasMore && currentChannelId && serverId) {
      const oldest = channelMessages[0];
      if (!oldest) return;
      // Before that, nothing was written for you.
      if (openDm?.group && oldest.content === NOT_FOR_YOU) { setHasMore(false); return; }
      setLoadingMore(true);
      const here = `${serverId}/${currentChannelId}`; // the answer may come after somebody went elsewhere
      try {
        const older = currentChannel?.class === "E2ee"
          ? flattenMessageInfoV2(await api.fetchHistoryV2(serverId, currentChannelId, oldest.id, 50))
          : await api.fetchHistory(serverId, currentChannelId, oldest.id, 50);
        if (older.length === 0) {
          if (onScreen.current === here) setHasMore(false);
        } else {
          const readable = openDm ? await readPage(peerOf(openDm), older) : older;
          dispatch({ type: "PREPEND_MESSAGES", serverId, payload: { channelId: currentChannelId, messages: readable.reverse() } });
        }
      } catch {}
      setLoadingMore(false);
    }
  }

  if (!activeServer || !serverId) {
    return (
      <div className="chat-panel">
        <div className="message-list-placeholder">Select a server to start chatting.</div>
      </div>
    );
  }

  if (threadChannelId !== null) {
    return <ThreadPanel />;
  }

  if (currentChannelId === null) {
    return (
      <div className="chat-panel">
        <ChatNotices />
        <div className="message-list-placeholder">
          Select a channel to start chatting.
        </div>
      </div>
    );
  }

  if (currentChannel && activeServer.forums.includes(currentChannel.id)) return <ForumView serverId={serverId} channel={currentChannel} />;

  const isE2ee = isE2eeChannel(currentChannel);
  const mlsState = activeServer?.mlsStates?.[currentChannelId];
  const equivocated = isE2ee && mlsState != null && mlsState.outcome === "equivocation";

  // Equivocation is terminal (F4): it takes precedence over every other E2EE
  // state, so it is checked first and never mistaken for "waiting for keys".
  if (isE2ee && mlsState != null && !equivocated && mlsState.confirmed === false) {
    return (
      <div className="chat-panel">
        <div className="channel-header">
          <span className="channel-header-name">{"#\u00a0"}<ServerText serverId={serverId} text={currentChannel?.name ?? "unknown"} /></span>
          <span className="channel-header-e2ee" title="End-to-end encrypted channel"><Icon name="lock" /> Encrypted</span>
        </div>
        <ChatNotices />
        <div className="e2ee-interstitial">
          <div className="e2ee-interstitial-heading">Waiting for keys</div>
          <div className="e2ee-interstitial-text">
            This channel is end-to-end encrypted. You'll be able to read and send messages once a member who already holds the channel's keys is online to add you.
          </div>
        </div>
      </div>
    );
  }

  // An empty encrypted channel shows the no-history explainer as a BANNER inside
  // the normal panel (see the render below) — never as a replacement for it.
  //
  // It used to return its own panel with no `MessageInput`, which meant every
  // encrypted channel with zero messages had nowhere to type. A freshly created
  // channel always has zero messages, so the first message could never be sent
  // and the feature was unusable end to end. The "waiting for keys" state above
  // DOES still replace the panel, and correctly so: until this device's leaf is
  // confirmed a send is genuinely impossible, so hiding the composer is honest
  // rather than merely tidy.
  const showNoHistoryBanner =
    isE2ee && mlsState != null && !equivocated && mlsState.confirmed === true && channelMessages.length === 0;

  return (
    <div className="chat-panel">
      <div className="channel-header">
        {/* Phone-width screens show the list OR the chat; this goes back to the list
            (hidden by lib/layout.ts's stylesheet everywhere else). */}
        {layout === "small" && (
          <button className="xp-button phone-back" type="button" aria-label="Back to conversations" onClick={() => setPhoneView("list")}><Icon name="back" /></button>
        )}
        <span className="channel-header-name">
          {currentChannel?.channel_type === "Dm"
            ? openDm ? chatName(openDm) : "DM"
            : <>{"#\u00a0"}<ServerText serverId={serverId} text={currentChannel?.name ?? "unknown"} /></>}
        </span>
        {isE2eeChannel(currentChannel) && (
          <span className="channel-header-e2ee" title="End-to-end encrypted channel"><Icon name="lock" /> Encrypted</span>
        )}
        {currentChannel?.topic && (
          <ServerText className="channel-header-topic" serverId={serverId} text={currentChannel.topic} />
        )}
        {openDm?.group && <button className="search-toggle group-count" title="Who is in this group" onClick={() => showGroup(serverId, openDm.channel.id)}><Icon name="people" />{openDm.group.members.length}</button>}
        {!PHONE && currentChannel?.channel_type === "Dm" && (
          <button className={`search-toggle${calling ? " calling" : ""}`} title={calling ? `${calling} in the call now` : openDm?.group ? "Call everybody in this group" : "Call"} aria-label={calling ? "Join the call" : "Call"} onClick={() => void emit(CALL_DO_EVENT, { action: "call", server_id: serverId, channel_id: currentChannelId, name: "" })}><Icon name="phone" slot="call" />{calling ? "Join" : null}</button>
        )}
        {!PHONE && currentChannel?.channel_type === "Dm" && (
          <button className="xp-button" style={{ fontSize: 10, marginLeft: 8, padding: "2px 8px" }}
            onClick={() => {
              dispatch({ type: "OPEN_DM_PANEL", serverId, payload: currentChannelId! });
              const firstServerCh = channels.find(c => c.channel_type !== "Dm" && c.channel_type !== "Thread");
              if (firstServerCh) {
                dispatch({ type: "SELECT_CHANNEL", serverId, payload: firstServerCh.id });
              }
            }}
          >Pop Out</button>
        )}
        <button
          className="search-toggle"
          onClick={() => openMessageSearch()}
          title={PHONE ? "Search messages" : "Search messages (Ctrl+K)"}
          aria-label="Search messages"
        >
          <Icon name="search" />
        </button>
        {PHONE && currentChannel?.channel_type !== "Dm" && <button className="search-toggle" title="Members" aria-label="Members" onClick={() => setPhoneView("members")}><Icon name="people" /></button>}
      </div>
      {/* Server-wide notices sit in the page flow under the header, pushing the messages down rather than
          covering the channel name or the first message. */}
      <ChatNotices />
      {openDm?.group && <TicketBar serverId={serverId} channelId={openDm.channel.id} name={openDm.group.name} people={openDm.group.members.length} />}
      {(() => {
        const session = sessions.find((s) => s.channel_id === currentChannelId);
        return session && serverId ? (
          <div className="chat-notices">
            <SessionBanner serverId={serverId} session={session} ownPk={ownPk}
              isOwner={!!ownPk && ownPk === (activeServer?.ownerPublicKey ?? null)}
              inSession={members.some((m) => m.session_id === session.id && publicKeyToString(m.public_key) === ownPk)} />
          </div>
        ) : null;
      })()}
      {equivocated && (
        <div className="e2ee-equivocation-banner">
          <strong>Channel state could not be confirmed.</strong>{" "}This channel's encryption keys failed verification{mlsState && mlsState.reason ? `: ${mlsState.reason}` : ""}. It has been frozen to protect you.
        </div>
      )}
      <ActiveWidgetsBar serverId={serverId} channelId={currentChannelId} />
      <NewMessagesAloud where={`${serverId}/${currentChannelId}`} messages={currentChannelId !== null ? messages[currentChannelId] : undefined} names={memberNames} ownPk={ownPk} sealed={activeServer?.sealedDecrypts} />
      <div className="message-list" {...messageList} ref={listRef} onScroll={handleScroll}>
        {loadingMore && <div className="load-more-indicator">Loading...</div>}
        {showNoHistoryBanner && (
          <div className="e2ee-no-history-banner">
            <div className="e2ee-interstitial-heading">No history before you joined</div>
            <div className="e2ee-interstitial-text">
              Messages sent before you joined this encrypted channel are not visible to you. New messages will appear here as they arrive.
            </div>
          </div>
        )}
        {undecryptableCount > 0 && (
          <div className="e2ee-unverified-marker">
            {undecryptableCount} message{undecryptableCount === 1 ? "" : "s"} could not be verified
          </div>
        )}
        {channelMessages.map((msg, i) => {
          const prev = i > 0 ? channelMessages[i - 1] : null;
          const sameAuthor = prev &&
            JSON.stringify(prev.author.bytes) === JSON.stringify(msg.author.bytes);
          const withinWindow = prev &&
            (msg.timestamp - prev.timestamp) < 300;
          const grouped = !!(sameAuthor && withinWindow);
          // Transparency notices (G1) sit at the point in the timeline where the
          // leaf change happened, so "who could read this when" reads in order.
          const before = channelNotices.filter(
            (n) => n.timestamp <= msg.timestamp && (!prev || n.timestamp > prev.timestamp),
          );
          return (
            <React.Fragment key={msg.id}>
              {before.map((n) => (
                <E2eeLeafNotice key={n.id} notice={n} memberName={memberNames[n.identity]} />
              ))}
              <Message message={msg} memberNames={memberNames} grouped={grouped} serverId={serverId} highlighted={msg.id === highlightMessageId} sealedDecrypt={activeServer.sealedDecrypts?.[msg.id]} onReply={(msg) => setReplyTo([msg])} onReplyAlso={replyTo.length > 0 ? (msg) => setReplyTo((all) => togglePicked(all, msg)) : undefined} replyPicked={replyTo.some((m) => m.id === msg.id)} />
            </React.Fragment>
          );
        })}
        {/* Anything newer than the last message (or every notice in an empty
            channel) still has to appear — a notice must never be swallowed. */}
        {channelNotices
          .filter((n) => {
            const last = channelMessages[channelMessages.length - 1];
            return !last || n.timestamp > last.timestamp;
          })
          .map((n) => (
            <E2eeLeafNotice key={n.id} notice={n} memberName={memberNames[n.identity]} />
          ))}
        <div ref={bottomRef} />
      </div>
      {othersTyping.length > 0 && (
        <div className="typing-indicator">
          {othersTyping.length === 1
            ? `${memberNames[othersTyping[0].publicKey] ?? "Someone"} is typing...`
            : othersTyping.length === 2
              ? `${memberNames[othersTyping[0].publicKey] ?? "Someone"} and ${memberNames[othersTyping[1].publicKey] ?? "someone"} are typing...`
              : `${othersTyping.length} people are typing...`
          }
        </div>
      )}
      {replyTo.length > 0 && <div className="reply-list">{replyTo.map((r, i) => {
        const words = plainWords(wordsOf(r.content));
        return <div className="reply-preview" key={r.id}>
          <span>{i === 0 ? "Replying to" : "and to"} <strong>{memberNames[publicKeyToString(r.author)] ?? "someone"}</strong></span>
          <span className="reply-preview-text">{words.slice(0, 80)}{words.length > 80 ? "..." : ""}</span>
          <button className="reply-cancel" aria-label="Do not reply to this" title="Do not reply to this" onClick={() => setReplyTo((all) => all.filter((x) => x.id !== r.id))}><Icon name="leave" slot="close" /></button>
        </div>;
      })}</div>}
      <MessageInput channelId={currentChannelId} serverId={serverId} replyTo={replyTo[0]?.id} replyAlso={replyTo.slice(1).map((r) => ({ id: r.id, name: memberNames[publicKeyToString(r.author)] ?? "someone" }))} onSent={() => setReplyTo([])} />
    </div>
  );
}

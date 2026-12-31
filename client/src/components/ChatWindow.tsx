import Formatted from "./Formatted";
import { withoutFilesMark } from "../lib/spoiler";
import { showGroup } from "./GroupHost";
import TicketBar from "./TicketBar";
import { showForward } from "./ForwardDialog";
import { unmark } from "../lib/forward";
import { LinesAloud } from "./NewMessagesAloud";
import { useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { emit } from "@tauri-apps/api/event";
import { listen } from "../lib/events";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useReplySender } from "../hooks/useReplySender";
import { MAX_REPLY_CHARS } from "../lib/quickReply";
import { shortClock } from "../lib/density";
import Icon from "./Icon";
import MemberAvatar, { hueOf } from "./MemberAvatar";
import { useMemberProfile } from "../hooks/useMemberProfile";
import CallBar from "./CallBar";
import { availabilityName } from "../lib/myStatus";
import { CALL_DO_EVENT } from "../lib/calls";
import { CHAT_READ_EVENT, CHAT_READY_EVENT, CHAT_STATE_EVENT, CHAT_WHO_EVENT, type ChatState } from "../lib/buddy";

// The view rendered inside one chat window (see src-tauri/src/buddy.rs): the recent
// messages of one conversation and a box to reply, in the ACTIVE THEME's look. The
// main window pushes the transcript (`chat:state`, addressed to this window only);
// this page draws it, asks the main window to mark it read, and sends a line by
// ASKING the main window (the same `notify:reply` path as the pop-up), so a DM is
// encrypted before it leaves and an encrypted channel is refused.

/** Under the name: online or not, then what they do or say about themselves. */
function PersonLine({ serverId, who }: { serverId: string; who: NonNullable<ChatState["who"]> }) {
  const { status } = useMemberProfile(serverId, who.key, who.profile);
  const words = [who.online === undefined ? null : who.online ? availabilityName(who.availability ?? "online") : "Offline", who.doing ?? status].filter(Boolean).join(" \u00b7 ");
  return words ? <span className="mini-chat-state">{words}</span> : null;
}

export default function ChatWindow() {
  const params = new URLSearchParams(window.location.search);
  const serverId = params.get("s") ?? "";
  const channelId = Number(params.get("c"));
  const [chat, setChat] = useState<ChatState | null | undefined>(undefined);
  const [text, setText] = useState("");
  const logRef = useRef<HTMLDivElement>(null);
  const markedRef = useRef(0);
  const chatRef = useRef<ChatState | null | undefined>(undefined);
  chatRef.current = chat;
  const resetRef = useRef<() => void>(() => {});
  const { state, error, send, reset } = useReplySender(() => { setText(""); resetRef.current(); }, 0);
  resetRef.current = reset;
  const busy = state === "sending" || state === "sent";

  function sendLine() {
    if (chat) void send({ server_id: chat.server_id, channel_id: chat.channel_id }, text.trim());
  }

  function markRead() {
    const c = chatRef.current;
    if (!c || c.last_id <= markedRef.current) return;
    markedRef.current = c.last_id;
    const label = getCurrentWebviewWindow().label;
    void emit(CHAT_READ_EVENT, { label, server_id: serverId, channel_id: channelId, last_id: c.last_id });
  }

  useEffect(() => {
    const win = getCurrentWebviewWindow();
    let unlisten: (() => void) | null = null;
    let cancelled = false;
    win.listen<ChatState | null>(CHAT_STATE_EVENT, (e) => {
      setChat(e.payload ?? null);
    }).then((u) => { if (cancelled) u(); else unlisten = u; });
    // Ask for the conversation, and keep asking until it arrives.
    const ask = () => void emit(CHAT_READY_EVENT, { label: win.label, server_id: serverId, channel_id: channelId });
    ask();
    let noWho: (() => void) | null = null;
    listen(CHAT_WHO_EVENT, ask).then((u) => { if (cancelled) u(); else noWho = u; });
    const retry = window.setInterval(() => { if (chatRef.current === undefined) ask(); else window.clearInterval(retry); }, 2000);
    const onFocus = () => markRead();
    window.addEventListener("focus", onFocus);
    return () => { cancelled = true; unlisten?.(); noWho?.(); window.clearInterval(retry); window.removeEventListener("focus", onFocus); };
  }, []);

  // Keep the newest message in view, and count what is on screen as read while
  // the window is the one being looked at.
  useEffect(() => {
    const el = logRef.current;
    if (el) el.scrollTop = el.scrollHeight;
    if (document.hasFocus()) markRead();
  }, [chat]);

  const heard = useMemo(() => chat?.lines.map((l) => ({ id: l.id, mine: l.mine, who: l.author, text: l.wait ? null : withoutFilesMark(unmark(l.text) ?? l.text) })), [chat]);

  return (
    <div className={`mini-chat${serverId.startsWith("ext:") ? " outside" : ""}`}>
      <div className="mini-chat-head">
        {chat?.who && <MemberAvatar className="mini-chat-face" serverId={chat.server_id} publicKey={chat.who.key} profileHash={chat.who.profile} name={chat.title} />}
        <span className="mini-chat-who">
          <span>{chat === undefined ? "..." : chat === null ? "Conversation not found" : chat.title}</span>
          {chat?.who && <PersonLine serverId={chat.server_id} who={chat.who} />}
        </span>
        {chat?.group && <button className="composer-btn group-count" title="Who is in this group" onClick={() => showGroup(chat.server_id, chat.channel_id)}><Icon name="people" />{chat.group}</button>}
        {chat?.group && !chat.call && <button className={chat.calling ? "call-btn yes" : "composer-btn"} aria-label={chat.calling ? "Join the call" : "Call"} title={chat.calling ? `${chat.calling} in the call now` : `Call everybody in ${chat.title}`} onClick={() => void emit(CALL_DO_EVENT, { action: "call", server_id: chat.server_id, channel_id: chat.channel_id, name: chat.title })}><Icon name="phone" slot="call" />{chat.calling ? "Join" : null}</button>}
        {chat?.who && !chat.call && <button className="composer-btn" aria-label="Call" title={`Call ${chat.title}`} onClick={() => void emit(CALL_DO_EVENT, { action: "call", server_id: chat.server_id, channel_id: chat.channel_id, name: chat.title })}><Icon name="phone" slot="call" /></button>}
      </div>
      {chat?.call && <CallBar call={chat.call} />}
      {chat?.group && <TicketBar serverId={chat.server_id} channelId={chat.channel_id} name={chat.title} people={chat.group} />}
      <LinesAloud where={`${serverId}/${channelId}`} lines={heard} />
      <div className="mini-chat-log" role="log" aria-live="off" aria-label="Messages" tabIndex={0} ref={logRef}>
        {chat === undefined && <div className="mini-chat-note">Loading... (if this stays, make sure the main Farder window is open and unlocked)</div>}
        {chat === null && <div className="mini-chat-note">This conversation is not available any more. Open Farder and check you are still connected.</div>}
        {chat && chat.lines.length === 0 && <div className="mini-chat-note">No messages yet.</div>}
        {chat && chat.lines.map((l, i) => {
          const before = chat.lines[i - 1], first = !before || before.author !== l.author || before.mine !== l.mine;
          return (
            <div key={l.id} className={`mini-chat-line${l.mine ? " mine" : ""}${first ? " first" : ""}`}>
              {first && !l.mine && l.author !== chat.title && <span className="mini-chat-author" style={{ "--hue": hueOf(l.author) } as CSSProperties}>{l.author}</span>}
              {unmark(l.text) !== null && <span className="forwarded"><Icon name="right" />Forwarded</span>}
              <span className="mini-chat-text"><Formatted text={withoutFilesMark(unmark(l.text) ?? l.text)} /></span>
              {l.go && <button className="mini-chat-go" title="Forward" aria-label="Forward" onClick={() => showForward({ server_id: chat.server_id, channel_id: chat.channel_id, message_id: l.id })}><Icon name="right" /></button>}
              <span className="mini-chat-time">{shortClock(l.time)}</span>
            </div>
          );
        })}
      </div>
      <div className="mini-chat-foot">
        {chat && !chat.can_send && <div className="mini-chat-note">{chat.reason}</div>}
        {chat?.notice && <div className="mini-chat-note">{chat.notice}</div>}
        <div className="mini-chat-box">
        <input
          className="mini-chat-input"
          maxLength={MAX_REPLY_CHARS}
          value={text}
          autoFocus
          readOnly={busy /* not disabled: that would take the cursor out of the box after every line */}
          disabled={chat === null || chat?.can_send === false}
          placeholder={chat?.can_send ? "Type a message" : ""}
          aria-label="Message"
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); sendLine(); } }}
        />
        <button className="composer-btn composer-send" aria-label="Send" title="Send" disabled={busy || !chat?.can_send || !text.trim()} onClick={sendLine}><Icon name="send" /></button>
        </div>
        {state === "sending" && <div className="mini-chat-note">Sending...</div>}
        {state === "error" && <div className="mini-chat-note mini-chat-error">{error}</div>}
      </div>
    </div>
  );
}

import { useCallback, useEffect, useRef, useState } from "react";
import { useActiveServer, useApp } from "../context/ServerContext";
import { useLayout } from "../hooks/useLayout";
import { answersText, isNewSince, postParts, sinceText } from "../lib/forum";
import { postsSeen, seePost } from "../lib/postsSeen";
import { setPhoneView } from "../lib/layout";
import * as api from "../lib/tauri-bridge";
import { getActorPermissions, hasPermission, PERMISSIONS } from "../lib/permissions";
import { toast } from "../lib/toast";
import type { ChannelInfo, ForumInfo, PostInfo } from "../lib/types";
import { knownNames } from "../lib/knownNames";
import { publicKeyToString } from "../lib/types";
import { openMessageSearch } from "./AppShell";
import ChatNotices from "./ChatNotices";
import Icon from "./Icon";
import MemberAvatar from "./MemberAvatar";
import MessageInput from "./MessageInput";
import { LabelNames, LabelPicker } from "./PostLabels";
import ServerText from "./ServerText";

const PAGE = 50;

/** A forum channel: its posts, each with a title and the answers in a thread of its own (docs/modules/forums.md). */
export default function ForumView({ serverId, channel }: { serverId: string; channel: ChannelInfo }) {
  const { dispatch } = useApp();
  const server = useActiveServer();
  const layout = useLayout();
  const [newest, setNewest] = useState(false);
  const [posts, setPosts] = useState<PostInfo[] | null>(null);
  const [more, setMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [writing, setWriting] = useState(false);
  const [title, setTitle] = useState("");
  const [forum, setForum] = useState<ForumInfo>({ labels: [], staff_posts: false }), [only, setOnly] = useState<number | null>(null), [picked, setPicked] = useState<number[]>([]);
  const [ownPk, setOwnPk] = useState<string | null>(null);
  useEffect(() => { api.getPublicKey().then(setOwnPk).catch(() => {}); }, []);
  const moderates = !!server && !!ownPk && hasPermission(getActorPermissions(server.members, server.roles, ownPk, server.ownerPublicKey).bits, PERMISSIONS.MANAGE_MESSAGES);
  const tick = server?.postTicks[channel.id] ?? 0;
  const seen = postsSeen(serverId, channel.id);
  const shown = useRef(PAGE), latest = useRef(0);

  const load = useCallback(async () => {
    const mine = ++latest.current;
    try {
      // As many as are on the screen, so that a change does not throw the reader back to the first page.
      const info = await api.getForum(serverId, channel.id);
      if (mine !== latest.current) return;
      setForum(info);
      if (only !== null && !info.labels.some((l) => l.id === only)) { setOnly(null); return; }
      const all: PostInfo[] = [];
      let full = true;
      while (full && all.length < shown.current) {
        const page = await api.listPosts(serverId, channel.id, newest, all.length, PAGE, only);
        all.push(...page.filter((p) => !all.some((x) => x.message.id === p.message.id)));
        full = page.length === PAGE;
      }
      if (mine !== latest.current) return;
      setPosts(all); setMore(full); setError(null);
    } catch (e) { if (mine === latest.current) setError(String(e)); }
  }, [serverId, channel.id, newest, only]);

  useEffect(() => { shown.current = PAGE; setPosts(null); }, [serverId, channel.id, newest, only]);
  useEffect(() => { setWriting(false); setTitle(""); setPicked([]); setOnly(null); }, [serverId, channel.id]);
  // Several changes at once (somebody writes an answer) are one question to the server. Coming back after a lost connection asks too.
  useEffect(() => {
    if (server?.connectionLost) return;
    const t = window.setTimeout(() => void load(), tick ? 250 : 0);
    return () => window.clearTimeout(t);
  }, [load, tick, server?.connectionLost]);
  useEffect(() => () => { latest.current++; }, []);

  const nameOf = (p: PostInfo) => p.message.author_name_override ?? server?.members.find((m) => publicKeyToString(m.public_key) === publicKeyToString(p.message.author))?.display_name ?? knownNames(serverId)[publicKeyToString(p.message.author)] ?? "Somebody";

  /** Sending does not say which post it became: it is my newest one with this title. */
  async function sent() {
    const labels = picked, name = postParts({ content: title, attachments: [] }).title;
    setWriting(false); setTitle(""); setPicked([]);
    if (labels.length === 0) return;
    try {
      const mine = (await api.listPosts(serverId, channel.id, true, 0, PAGE)).filter((p) => publicKeyToString(p.message.author) === ownPk && postParts(p.message).title === name);
      if (mine.length === 0) throw new Error("the post was not found");
      await api.labelPost(serverId, Math.max(...mine.map((p) => p.message.id)), labels);
    } catch (e) { toast.error(`Your post is there, but without its labels: ${e instanceof Error ? e.message : e}`); }
  }

  function open(p: PostInfo) {
    if (p.message.thread_id == null) return;
    seePost(serverId, channel.id, p.message.thread_id, p.last_at);
    dispatch({ type: "VIEW_THREAD", serverId, payload: p.message.thread_id, post: p.message, closed: p.closed });
  }

  return (
    <div className="chat-panel">
      <div className="channel-header">
        {layout === "small" && <button className="xp-button phone-back" type="button" aria-label="Back to conversations" onClick={() => setPhoneView("list")}><Icon name="back" /></button>}
        <span className="channel-header-name"><Icon name="message" slot="forum" />{"\u00a0"}<ServerText serverId={serverId} text={channel.name} /></span>
        {channel.topic && <ServerText className="channel-header-topic" serverId={serverId} text={channel.topic} />}
        <button className="search-toggle" onClick={() => openMessageSearch()} title="Search messages (Ctrl+K)" aria-label="Search messages"><Icon name="search" /></button>
      </div>
      <ChatNotices />
      <div className="forum-bar">
        {forum.staff_posts && !moderates ? <span className="settings-help">Only moderators start posts here. You can answer in them.</span>
          : <button className="xp-button" onClick={() => setWriting((w) => !w)}>{writing ? "Cancel" : "New post"}</button>}
        {forum.labels.length > 0 && <label className="forum-sort">Show <select className="connect-input" value={only ?? ""} onChange={(e) => setOnly(e.target.value ? Number(e.target.value) : null)}>
          <option value="">All posts</option>{forum.labels.map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}
        </select></label>}
        <label className="forum-sort">Sort by <select className="connect-input" value={newest ? "new" : "active"} onChange={(e) => setNewest(e.target.value === "new")}>
          <option value="active">Latest answer</option><option value="new">Newest post</option>
        </select></label>
      </div>
      {writing && <div className="forum-new">
        <input className="connect-input" autoFocus aria-label="Title" placeholder="Title" maxLength={100} value={title} onChange={(e) => setTitle(e.target.value)} />
        <LabelPicker labels={forum.labels} picked={picked} moderates={moderates} onChange={setPicked} />
        <MessageInput channelId={channel.id} serverId={serverId} title={title} onSent={() => void sent()} />
      </div>}
      <div className="message-list forum-list">
        {error && <div className="error-text">{error} <button className="xp-button" onClick={() => void load()}>Try again</button></div>}
        {!posts && !error && <div className="message-list-placeholder">Loading...</div>}
        {posts?.length === 0 && <div className="message-list-placeholder">{only !== null ? "No post has this label." : forum.staff_posts && !moderates ? "Nothing here yet." : "Nothing here yet. Write the first post."}</div>}
        {posts?.map((p) => {
          const { title: name, rest } = postParts(p.message);
          const fresh = isNewSince(seen, p);
          return (
            <button key={p.message.id} className={`post-row${fresh ? " fresh" : ""}`} onClick={() => open(p)}>
              <MemberAvatar className="post-face" serverId={serverId} publicKey={publicKeyToString(p.message.author)} name={nameOf(p)} profileHash={server?.members.find((m) => publicKeyToString(m.public_key) === publicKeyToString(p.message.author))?.profile_hash} />
              <span className="post-what">
                <span className="post-title">
                  {p.message.pinned && <span title="Pinned"><Icon name="pin" /></span>}
                  {p.closed && <span title="Closed"><Icon name="lock" slot="closed-post" /></span>}
                  <span className="post-name">{name}</span>
                  <LabelNames labels={forum.labels} ids={p.labels} />
                </span>
                {rest && <span className="post-rest">{rest}</span>}
                <span className="post-facts">{nameOf(p)}, {answersText(p.message.thread_message_count)}, {sinceText(p.last_at, Date.now() / 1000)}{p.message.attachments.length > 0 && <span title="With files"><Icon name="attach" /></span>}</span>
              </span>
            </button>
          );
        })}
        {more && <button className="xp-button" onClick={() => { shown.current += PAGE; void load(); }}>Show more</button>}
      </div>
    </div>
  );
}

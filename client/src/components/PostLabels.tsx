import { useEffect, useState } from "react";
import * as api from "../lib/tauri-bridge";
import { toast } from "../lib/toast";
import type { ForumInfo, PostInfo, PostLabel } from "../lib/types";
import Icon from "./Icon";

const MOST = 5;

export function LabelNames({ labels, ids }: { labels: PostLabel[]; ids: number[] }) {
  return <>{labels.filter((l) => ids.includes(l.id)).map((l) => <span key={l.id} className="post-label">{l.name}</span>)}</>;
}

/** Labels to switch on and off. One that only moderators give is shown to the others, but stays as it is. */
export function LabelPicker({ labels, picked, moderates, onChange }: { labels: PostLabel[]; picked: number[]; moderates: boolean; onChange: (ids: number[]) => void }) {
  return <div className="post-labels" role="group" aria-label="Labels">{labels.map((l) => {
    const on = picked.includes(l.id), locked = l.staff && !moderates;
    if (locked && !on) return null;
    return <button key={l.id} type="button" className="post-label pick" aria-pressed={on} disabled={locked || (!on && picked.length >= MOST)}
      title={locked ? "Only moderators change this one" : undefined} onClick={() => onChange(on ? picked.filter((id) => id !== l.id) : [...picked, l.id])}>{l.name}</button>;
  })}</div>;
}

/** Under the title of an open post: its labels, and whether I hear of new answers. `tick` moves when something about the post changed. */
export function PostBar({ serverId, forumId, threadId, tick, moderates, mine }: { serverId: string; forumId: number; threadId: number; tick: number; moderates: boolean; mine: boolean }) {
  const [post, setPost] = useState<PostInfo | null>(null), [forum, setForum] = useState<ForumInfo | null>(null);
  const [again, setAgain] = useState(0);
  useEffect(() => { setPost(null); }, [threadId]);
  useEffect(() => {
    let here = true;
    const t = window.setTimeout(() => void Promise.all([api.getForum(serverId, forumId), api.getPost(serverId, threadId)])
      .then(([f, p]) => { if (here) { setForum(f); setPost(p); } }, () => { /* The post is gone or may not be read any more: the panel says so itself. */ }), tick || again ? 250 : 0);
    return () => { here = false; window.clearTimeout(t); };
  }, [serverId, forumId, threadId, tick, again]);
  if (!post || !forum) return null;
  const change = (now: Partial<PostInfo>, ask: Promise<void>) => { setPost({ ...post, ...now }); ask.catch((e) => { toast.error(`That didn't work: ${e}`); setAgain((n) => n + 1); }); };
  return <div className="post-bar">
    {moderates || mine
      ? <LabelPicker labels={forum.labels} picked={post.labels} moderates={moderates} onChange={(labels) => change({ labels }, api.labelPost(serverId, post.message.id, labels))} />
      : <div className="post-labels"><LabelNames labels={forum.labels} ids={post.labels} /></div>}
    <button type="button" className="xp-button quiet" aria-pressed={post.following} title={post.following ? "You hear of new answers here" : "Hear of new answers here"}
      onClick={() => change({ following: !post.following }, api.followPost(serverId, threadId, !post.following))}><Icon name="bell" slot="follow-post" /> {post.following ? "Following" : "Follow"}</button>
  </div>;
}

/** In the channel settings of a forum. */
export function ForumSettings({ serverId, channelId }: { serverId: string; channelId: number }) {
  const [forum, setForum] = useState<ForumInfo | null>(null), [version, setVersion] = useState(0);
  const [busy, setBusy] = useState(false), [said, setSaid] = useState<{ ok: boolean; text: string } | null>(null);
  useEffect(() => {
    void api.serverVersion(serverId).then(setVersion, () => {});
    api.getForum(serverId, channelId).then(setForum, (e) => setSaid({ ok: false, text: String(e) }));
  }, [serverId, channelId]);
  if (version < api.KNOWS_POST_LABELS) return null;
  if (!forum) return said && <div className="error-text">{said.text}</div>;
  const set = (now: Partial<ForumInfo>) => { setSaid(null); setForum({ ...forum, ...now }); };
  const at = (i: number, now: Partial<PostLabel>) => set({ labels: forum.labels.map((l, n) => n === i ? { ...l, ...now } : l) });
  const save = async () => {
    setBusy(true); setSaid(null);
    try { setForum(await api.changeForum(serverId, channelId, { ...forum, labels: forum.labels.filter((l) => l.id !== 0 || l.name.trim()) })); setSaid({ ok: true, text: "Saved!" }); }
    catch (e) { setSaid({ ok: false, text: String(e) }); } finally { setBusy(false); }
  };
  return <div className="connect-section forum-settings">
    <div className="connect-section-title">Posts in this forum</div>
    <label className="settings-check"><input type="checkbox" checked={forum.staff_posts} onChange={(e) => set({ staff_posts: e.target.checked })} /><span>Only moderators start posts<span className="settings-help">Everybody who may write here can still answer.</span></span></label>
    <p className="settings-help">Labels sort the posts, for example "Question" or "Solved". A post has up to 5.</p>
    {forum.labels.map((l, i) => <div key={l.id || `new ${i}`} className="helper-line label-line">
      <input className="connect-input" aria-label={`Label ${i + 1}`} maxLength={30} value={l.name} onChange={(e) => at(i, { name: e.target.value })} />
      <label className="settings-check"><input type="checkbox" checked={l.staff} onChange={(e) => at(i, { staff: e.target.checked })} /><span>Only moderators give it</span></label>
      <button type="button" className="xp-button quiet" aria-label={`Remove label ${l.name || i + 1}`} onClick={() => set({ labels: forum.labels.filter((_, n) => n !== i) })}>Remove</button>
    </div>)}
    {said && <div className={said.ok ? "success-text" : "error-text"} role="status">{said.text}</div>}
    <div className="connect-actions">
      {forum.labels.length < 20 && <button type="button" className="xp-button quiet" onClick={() => set({ labels: [...forum.labels, { id: 0, name: "", staff: false }] })}>Add a label</button>}
      <button type="button" className="xp-button" disabled={busy} onClick={() => void save()}>Save posts and labels</button>
    </div>
  </div>;
}

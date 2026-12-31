// The buddy list and its chat windows (MSN-style), the pure part.
//
// Both are separate small windows. The MAIN window owns every conversation and
// decides what they say; it pushes finished text to them (`buddy:state`,
// `chat:state`) and they only ASK for things (open a conversation, send a line,
// mark it read). Nothing here touches the DOM or Tauri, so it can be tested.

import { wordsOf } from "./replies";
import { availabilityOf } from "./myStatus";
import type { AttachmentInfo, ChannelInfo, DmEntry, MemberInfo, MessageInfo, SealedDecryptEntry } from "./types";
import { isDeletedUser, memberDisplayName, publicKeyToString } from "./types";
import { displayGarble } from "./garble";
import { formatPresence } from "./presence";
import { forwardOf, unmark } from "./forward";
import { inGroupCall, type CallView } from "./calls";
import type { NotificationPrefs } from "./tauri-bridge";
import { isMuted, isPinned, markKey, splitPinned } from "./notifyRules";

export const BUDDY_STATE_EVENT = "buddy:state";
export const BUDDY_READY_EVENT = "buddy:ready";
export const CHAT_STATE_EVENT = "chat:state";
export const CHAT_READY_EVENT = "chat:ready";
/** The main window's page has begun (again): it knows of no chat window, so each one asks once more. */
export const CHAT_WHO_EVENT = "chat:who";
export const CHAT_READ_EVENT = "chat:read";

/** Newest messages a chat window shows. */
export const CHAT_HISTORY = 60;
/** Unread counts stop at this ("99+"). */
export const UNREAD_CAP = 99;

/** The slice of one server's state these builders read. */
export interface ServerView {
  serverName: string;
  channels: ChannelInfo[];
  dms: DmEntry[];
  members: MemberInfo[];
  messages: Record<number, MessageInfo[]>;
  readState: Record<number, number>;
  currentChannelId: number | null;
  forums?: number[];
  sealedDecrypts?: Record<number, SealedDecryptEntry>;
  voiceStates?: Record<number, { publicKey: string }[]>;
}

export interface BuddyEntry {
  server_id: string;
  channel_id: number;
  label: string;
  kind: "person" | "channel";
  server_name: string;
  unread: number;
  /** Something new, but nobody knows how much (a person from Discord). */
  news?: boolean;
  /** Not in the list as it stands, only found by its search. */
  hidden?: boolean;
  encrypted: boolean;
  /** Not a Farder conversation: a click opens a chat service's website, at this saved person or (null) at its start. */
  web?: { service: string; person: string | null; picture?: string };
  /** A Farder person, for their picture. */
  who?: { key: string; profile: string | null };
  /** Connected right now; missing when nobody knows. */
  online?: boolean;
  /** Connected, but away or busy. */
  availability?: "away" | "busy";
  /** What they are doing (the song or game they share). */
  doing?: string;
  /** Somebody from a server you never wrote to: there is no conversation yet, a click starts one (`channel_id` is 0). */
  fresh?: boolean;
  /** A group chat: how many people are in it. */
  group?: number;
  /** On top of the list, in the order they were pinned. */
  pinned?: boolean;
  /** Muted: its number does not draw the eye. */
  muted?: boolean;
}

export interface BuddyState {
  entries: BuddyEntry[];
  /** Messenger mode: the list is the whole app, with you on top. */
  me?: { name: string; server_id: string; key: string | null; profile: string | null };
  /** Messenger mode: who waits for your yes, and whom you blocked. */
  pending?: BuddyOther[];
  blocked?: BuddyOther[];
  /** A private call, ringing or going on. */
  call?: CallView;
}

/** Somebody the list shows in the tabs Pending and Blocked. */
export interface BuddyOther { server_id: string; key: string; name: string; server_name: string }

/** What the list may ask about a person (`buddy:do`). */
export const BUDDY_DO_EVENT = "buddy:do";
export type BuddyAction = "approve" | "deny" | "block" | "unblock";
export function parseBuddyDo(v: unknown): { action: BuddyAction; server_id: string; key: string } | null {
  const o = v as Record<string, unknown> | null;
  const action = (["approve", "deny", "block", "unblock"] as const).find((a) => a === o?.action);
  return action && typeof o?.server_id === "string" && o.server_id.length <= 1024 && typeof o.key === "string" && /^vk_[0-9a-f]{64}$/.test(o.key) ? { action, server_id: o.server_id, key: o.key } : null;
}

export const BUDDY_TABS = [["online", "Online"], ["all", "All"], ["pending", "Pending"], ["blocked", "Blocked"]] as const;
export type BuddyTab = (typeof BUDDY_TABS)[number][0];
/** `online`: only who is there for sure, and who wrote. Nobody knows that about the people of other apps, so they are under All. */
export function tabGroups(groups: BuddyGroup[], tab: BuddyTab): BuddyGroup[] {
  return tab === "online" ? groups.filter((g) => g.id === "pinned" || g.id === "new" || g.id === "online" || g.id === "groups") : tab === "all" ? groups : [];
}
/** Blocked people are under Blocked and nowhere else. */
export function withoutBlocked(entries: BuddyEntry[], blocked: BuddyOther[]): BuddyEntry[] {
  return entries.filter((e) => !e.who || !blocked.some((b) => b.key === e.who!.key && b.server_id === e.server_id));
}

/** The buddy list asks the main window for one of its screens (`messenger:show`), or to start a conversation. */
export const MESSENGER_SHOW_EVENT = "messenger:show";
export const BUDDY_START_EVENT = "buddy:start";
/** ... and hears when that did not work. */
export const BUDDY_ERROR_EVENT = "buddy:error";
export type MessengerScreen = "nothing" | "settings" | "apps" | "look" | "add" | "dialog" | "everything";
export function parseScreen(v: unknown): MessengerScreen | null {
  return (["nothing", "settings", "apps", "look", "add", "dialog", "everything"] as const).find((s) => s === v) ?? null;
}
/** Servers bigger than this only show the people you wrote with; the others are found by the search. */
export const SMALL_CIRCLE = 60;

/** `viewing`: this server is the one on screen in the main window, so its current
 *  channel is being read. Another server's last-opened channel is NOT on screen. */
function unreadCount(view: ServerView, channelId: number, ownPk: string | null, viewing: boolean): number {
  if (viewing && channelId === view.currentChannelId) return 0;
  const seen = view.readState[channelId] ?? 0;
  let n = 0;
  for (const m of view.messages[channelId] ?? []) {
    if (m.id > seen && (!ownPk || publicKeyToString(m.author) !== ownPk)) n++;
  }
  return Math.min(n, UNREAD_CAP);
}

/** The read marks after the user stops looking at `channelId` (or starts): everything
 *  loaded in it so far counts as read. Messages that arrive WHILE a channel is on screen
 *  are read, but nothing else marks them, so without this they came back as unread
 *  once the user moved to another channel or server. Never moves a mark backwards. */
export function markChannelSeen(
  readState: Record<number, number>,
  messages: Record<number, { id: number }[]>,
  channelId: number | null,
): Record<number, number> {
  if (channelId === null) return readState;
  const latest = (messages[channelId] ?? []).reduce((m, x) => Math.max(m, x.id), 0);
  if (latest <= (readState[channelId] ?? 0)) return readState;
  return { ...readState, [channelId]: latest };
}

/** Its name; without one, its people but you. */
export function groupName(g: NonNullable<DmEntry["group"]>): string {
  return g.name || g.members.filter((m) => publicKeyToString(m.public_key) !== g.me).map((m) => memberDisplayName(m.display_name)).join(", ") || "Only you";
}

function lastId(view: ServerView, channelId: number): number {
  return (view.messages[channelId] ?? []).reduce((m, x) => Math.max(m, x.id), 0);
}

/** Whether they are online, and what they are doing, as far as the server says. */
function stateOf(m: MemberInfo): { online?: boolean; availability?: "away" | "busy"; doing?: string } {
  const a = m.online ? availabilityOf(m.availability) : "online";
  return { ...(a !== "online" ? { availability: a } : {}), ...(typeof m.online === "boolean" ? { online: m.online } : {}), ...(m.presence ? { doing: formatPresence(m.presence) } : {}) };
}

/** Every person (direct message) and text channel across the connected servers. */
export function buildBuddyState(servers: Record<string, ServerView>, order: string[], ownPk: string | null, activeServerId: string | null = null, everybody = false, prefs: NotificationPrefs | null = null): BuddyState {
  const people: (BuddyEntry & { last: number })[] = [];
  const channels: BuddyEntry[] = [];
  const known = new Set(everybody ? order.flatMap((sid) => (servers[sid]?.dms ?? []).flatMap((d) => (d.group ? [] : [publicKeyToString(d.participant.public_key)]))) : []);
  const fresh: BuddyEntry[] = [];
  for (const sid of order) {
    const v = servers[sid];
    if (!v) continue;
    const byKey = new Map(v.members.map((m) => [publicKeyToString(m.public_key), m]));
    for (const dm of v.dms) {
      if (dm.group) {
        people.push({
          server_id: sid, channel_id: dm.channel.id, label: groupName(dm.group), kind: "person", server_name: v.serverName, encrypted: false,
          unread: unreadCount(v, dm.channel.id, ownPk, sid === activeServerId), group: dm.group.members.length, last: lastId(v, dm.channel.id),
        });
        continue;
      }
      people.push({
        server_id: sid,
        channel_id: dm.channel.id,
        label: memberDisplayName(dm.participant.display_name),
        kind: "person",
        server_name: v.serverName,
        unread: unreadCount(v, dm.channel.id, ownPk, sid === activeServerId),
        encrypted: false,
        who: { key: publicKeyToString(dm.participant.public_key), profile: dm.participant.profile_hash ?? null },
        ...stateOf(byKey.get(publicKeyToString(dm.participant.public_key)) ?? dm.participant),
        last: lastId(v, dm.channel.id),
      });
    }
    if (everybody) for (const [key, m] of byKey) {
      if (key === ownPk || known.has(key) || m.is_bot || m.program || isDeletedUser(m.public_key)) continue;
      known.add(key);
      fresh.push({
        server_id: sid, channel_id: 0, label: memberDisplayName(m.display_name), kind: "person", server_name: v.serverName, unread: 0, encrypted: false,
        fresh: true, who: { key, profile: m.profile_hash ?? null }, ...(v.members.length > SMALL_CIRCLE ? { hidden: true } : {}), ...stateOf(m),
      });
    }
    for (const ch of [...v.channels].sort((a, b) => a.position - b.position)) {
      if (ch.channel_type !== "Text" && ch.channel_type !== "Announcement") continue;
      if (v.forums?.includes(ch.id)) continue; // every line in it would be a new post
      channels.push({
        server_id: sid,
        channel_id: ch.id,
        label: ch.name,
        kind: "channel",
        server_name: v.serverName,
        unread: unreadCount(v, ch.id, ownPk, sid === activeServerId),
        encrypted: (ch.class ?? "Plaintext") === "E2ee",
      });
    }
  }
  // People first, the one who wrote last on top; then channels in server order.
  people.sort((a, b) => b.last - a.last);
  const marked = <E extends BuddyEntry>(e: E): E => ({ ...e, ...(isPinned(prefs, e.server_id, e.channel_id) ? { pinned: true } : {}), ...(isMuted(prefs, e.server_id, e.channel_id) ? { muted: true } : {}) });
  const talks = splitPinned([...people.map(({ last: _l, ...e }) => e), ...channels].map(marked), (e) => markKey(e.server_id, e.channel_id), prefs);
  return { entries: [...talks.pinned, ...talks.rest.filter((e) => e.kind === "person"), ...fresh.sort((a, b) => a.label.localeCompare(b.label)), ...talks.rest.filter((e) => e.kind === "channel")] };
}

export const WEB_CHATS_EVENT = "web-chats:changed";

/** A chat service and the people from it (web_chats/mod.rs), as rows. Only the service's total is known, so only its row
 *  counts; a person's row says whether they wrote. */
export function webEntries(w: { service: string; service_name: string; enabled: boolean; show_all: boolean; recent: number; people: { id: string; name: string; always: boolean; picture?: string }[]; unread: number; news: string[]; waiting: { id: string; name: string; news: boolean }[] }): BuddyEntry[] {
  if (!w.enabled) return [];
  const row = (n: number, label: string, person: string | null, unread: number): BuddyEntry => ({
    server_id: `web:${w.service}`, channel_id: n, label, kind: "person", server_name: w.service_name, unread, encrypted: false, web: { service: w.service, person },
  });
  return [
    row(0, w.service_name, null, Math.min(w.unread, UNREAD_CAP)),
    // Wrote just now, but their conversation was never opened here: a row until it is.
    ...[...w.waiting].reverse().map((p, i) => ({ ...row(w.people.length + i + 1, `${p.name} (${w.service_name})`, p.id, 0), news: p.news, hidden: !w.show_all && !p.news })),
    // As Rust keeps them: the newest conversation first.
    ...w.people.map((p, i) => ({ ...row(i + 1, `${p.name} (${w.service_name})`, p.id, 0), web: { service: w.service, person: p.id, picture: p.picture }, news: w.news.includes(p.id), hidden: !w.show_all && i >= w.recent && !p.always && !w.news.includes(p.id) })),
  ];
}

/** Letters as somebody would type them: no accents, no fancy alphabets (many Discord names use them), no capitals. */
function plain(s: string): string {
  return s.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase().trim();
}

/** The rows the list shows: with nothing searched all but the hidden ones, otherwise everything whose name (or server) fits. */
export function findEntries(entries: BuddyEntry[], query: string): BuddyEntry[] {
  const words = plain(query).split(/\s+/).filter(Boolean);
  if (words.length === 0) return entries.filter((e) => !e.hidden);
  const starts = (e: BuddyEntry) => plain(e.label).startsWith(words[0]);
  const hits = entries.filter((e) => { const t = plain(`${e.label} ${e.server_name}`); return words.every((w) => t.includes(w)); });
  // Names that begin with it first; otherwise the list's own order. Nobody reads more than 50.
  return [...hits.filter(starts), ...hits.filter((e) => !starts(e))].slice(0, 50);
}

export interface BuddyGroup { id: string; name: string; rows: BuddyEntry[] }

/** Messenger mode's groups, in order: who wrote, each chat service, who is online, who is not, and (when wanted) the servers' channels.
 *  A person with something new stands on top once, not in two places. */
export function buddyGroups(rows: BuddyEntry[], channels: boolean): BuddyGroup[] {
  const isNew = (e: BuddyEntry) => e.kind === "person" && !e.muted && !e.pinned && (e.unread > 0 || !!e.news);
  const rest = rows.filter((e) => !isNew(e) && !e.pinned), people = rest.filter((e) => e.kind === "person" && !e.web && !e.group);
  const by = (list: BuddyEntry[], prefix: string) => [...new Set(list.map((e) => e.server_name))].map((name) => ({ id: prefix + name, name, rows: list.filter((e) => e.server_name === name) }));
  return [
    { id: "pinned", name: "Pinned", rows: rows.filter((e) => e.pinned) },
    { id: "new", name: "New messages", rows: rows.filter(isNew) },
    { id: "online", name: "Online", rows: people.filter((e) => e.online) },
    { id: "groups", name: "Group chats", rows: rest.filter((e) => e.group) },
    ...by(rest.filter((e) => e.web || e.server_id.startsWith("ext:")), "app:"),
    { id: "people", name: "People", rows: people.filter((e) => e.online === undefined && !e.server_id.startsWith("ext:")) },
    { id: "offline", name: "Offline", rows: people.filter((e) => e.online === false) },
    ...(channels ? by(rest.filter((e) => e.kind === "channel"), "server:") : []),
  ].filter((g) => g.rows.length > 0);
}

// --- chat windows -----------------------------------------------------------

export interface ChatLine {
  id: number;
  author: string;
  mine: boolean;
  /** Unix seconds, as stored. */
  time: number;
  text: string;
  /** Not decrypted yet: `text` only says so. */
  wait?: boolean;
  /** Can be forwarded. */
  go?: boolean;
}

export interface ChatState {
  server_id: string;
  channel_id: number;
  title: string;
  kind: "person" | "channel";
  /** False for a conversation that cannot be answered from here (with `reason`). */
  can_send: boolean;
  reason: string | null;
  /** A standing note about the conversation, shown above the message box. */
  notice?: string;
  /** Who it is with, when that is one Farder person. */
  who?: { key: string; profile: string | null; online?: boolean; availability?: "away" | "busy"; doing?: string };
  /** A group chat: how many people are in it. */
  group?: number;
  /** A group: how many others are in its call now. */
  calling?: number;
  /** The call with them, ringing or going on. */
  call?: CallView;
  lines: ChatLine[];
  /** Highest message id in the conversation (the window asks to mark up to it as read). */
  last_id: number;
}

function attachmentNote(a: AttachmentInfo[]): string {
  if (a.length === 0) return "";
  return a.map((x) => `[file: ${x.name}]`).join(" ");
}

/** An encrypted message that is still being decrypted. */
export const notYet = (m: MessageInfo, sealed: SealedDecryptEntry | undefined) => m.is_e2ee === true && m.sealed != null && m.content === "" && !sealed;

/** What one message says, the way the main window would draw it. */
export function lineText(m: MessageInfo, isOwn: boolean, sealed: SealedDecryptEntry | undefined): string {
  if (isDeletedUser(m.author)) return "This message has been deleted.";
  const isSealedRow = m.is_e2ee === true && m.sealed != null && m.content === "";
  let text: string;
  if (isSealedRow) {
    if (sealed?.kind === "decrypted") text = sealed.content;
    else if (sealed?.kind === "undecryptable") return "(encrypted message, could not be decrypted)";
    else return "(encrypted message)";
  } else {
    text = m.content;
  }
  // A garble rule that covered the author draws other people's copy garbled; the
  // author keeps their own words. A small window must not undo that.
  text = wordsOf(text);
  if (m.garble && !isOwn) text = displayGarble(text, m.garble, m.event_hash ?? `m${m.id}`);
  const files = attachmentNote(m.attachments ?? []);
  // Only files, forwarded: the mark keeps a line of its own.
  return [text, files].filter(Boolean).join(unmark(text) === "" ? "\n" : " ");
}

/** The transcript of one conversation, or null when it does not exist (any more). */
export function buildChatState(view: ServerView | undefined, serverId: string, channelId: number, ownPk: string | null): ChatState | null {
  if (!view) return null;
  const dm = view.dms.find((d) => d.channel.id === channelId);
  const channel = view.channels.find((c) => c.id === channelId);
  if (!dm && !channel) return null;
  const encrypted = !dm && (channel?.class ?? "Plaintext") === "E2ee";
  const names = new Map(view.members.map((m) => [publicKeyToString(m.public_key), memberDisplayName(m.display_name)]));
  const msgs = [...(view.messages[channelId] ?? [])].sort((a, b) => a.id - b.id).slice(-CHAT_HISTORY);
  const lines: ChatLine[] = msgs.map((m) => {
    const pk = publicKeyToString(m.author);
    const mine = !!ownPk && pk === ownPk;
    return {
      id: m.id,
      author: m.author_name_override || (mine ? "You" : names.get(pk) ?? "Someone"),
      mine,
      time: m.timestamp,
      text: lineText(m, mine, view.sealedDecrypts?.[m.id]),
      ...(notYet(m, view.sealedDecrypts?.[m.id]) ? { wait: true } : {}),
      ...(forwardOf(serverId, m, mine, view.sealedDecrypts?.[m.id], !!dm) ? { go: true } : {}),
    };
  });
  return {
    server_id: serverId,
    channel_id: channelId,
    title: dm ? (dm.group ? groupName(dm.group) : memberDisplayName(dm.participant.display_name)) : `#${channel!.name}`,
    kind: dm ? "person" : "channel",
    ...(dm?.group ? { group: dm.group.members.length, calling: inGroupCall(dm, view.voiceStates?.[channelId]) } : {}),
    ...(dm && !dm.group ? { who: { key: publicKeyToString(dm.participant.public_key), profile: dm.participant.profile_hash ?? null, ...stateOf(view.members.find((m) => publicKeyToString(m.public_key) === publicKeyToString(dm.participant.public_key)) ?? dm.participant) } } : {}),
    can_send: !encrypted,
    reason: encrypted ? "This channel is encrypted. Reply from the Farder window." : null,
    lines,
    last_id: msgs.reduce((m, x) => Math.max(m, x.id), 0),
  };
}

// --- untrusted requests from the small windows --------------------------------

/** Chat windows are labelled `chat-<8 hex>-<channel id>` (see buddy.rs). */
export function isChatLabel(label: unknown): label is string {
  return typeof label === "string" && /^chat-[0-9a-f]{8}-\d{1,15}$/.test(label);
}

export interface ChatRef { label: string; serverId: string; channelId: number }

/** `chat:ready` / `chat:read` payloads come from another window: check them. */
export function parseChatRef(p: unknown): ChatRef | null {
  const o = p as { label?: unknown; server_id?: unknown; channel_id?: unknown } | null;
  if (!o || !isChatLabel(o.label)) return null;
  if (typeof o.server_id !== "string" || o.server_id.length === 0 || o.server_id.length > 1024) return null;
  if (typeof o.channel_id !== "number" || !Number.isInteger(o.channel_id) || o.channel_id < 0) return null;
  return { label: o.label, serverId: o.server_id, channelId: o.channel_id };
}

export function parseChatRead(p: unknown): (ChatRef & { lastId: number }) | null {
  const ref = parseChatRef(p);
  const last = (p as { last_id?: unknown } | null)?.last_id;
  if (!ref || typeof last !== "number" || !Number.isInteger(last) || last < 0) return null;
  return { ...ref, lastId: last };
}

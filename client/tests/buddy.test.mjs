import test from "node:test";
import assert from "node:assert/strict";
const b = await import(process.env.BUDDY_JS);

const pk = (n) => ({ bytes: Array.from({ length: 32 }, () => n) });
const hex = (n) => "vk_" + Array.from({ length: 32 }, () => n.toString(16).padStart(2, "0")).join("");
const ME = pk(1), MARA = pk(2);
const msg = (id, channel, author, content, over = {}) => ({
  id, channel_id: channel, author, content, timestamp: 1000 + id, edited_at: null, reply_to: null,
  pinned: false, attachments: [], reactions: [], thread_id: null, thread_message_count: 0, ...over,
});
const view = (over = {}) => ({
  serverName: "Home",
  channels: [
    { id: 1, name: "general", position: 1, channel_type: "Text" },
    { id: 2, name: "voice", position: 2, channel_type: "Voice" },
    { id: 3, name: "secret", position: 3, channel_type: "Text", class: "E2ee" },
  ],
  dms: [{ channel: { id: 10 }, participant: { public_key: MARA, display_name: "Mara" }, last_message: null }],
  members: [{ public_key: MARA, display_name: "Mara" }, { public_key: ME, display_name: "chris" }],
  messages: {
    1: [msg(1, 1, MARA, "hi"), msg(2, 1, ME, "yo"), msg(3, 1, MARA, "there")],
    10: [msg(5, 10, MARA, "dm one"), msg(6, 10, MARA, "dm two")],
  },
  readState: { 1: 1 },
  currentChannelId: null,
  ...over,
});

test("the list has people first, then text channels, and skips voice channels", () => {
  const s = b.buildBuddyState({ a: view() }, ["a"], hex(1));
  assert.deepEqual(s.entries.map((e) => [e.kind, e.label]), [["person", "Mara"], ["channel", "general"], ["channel", "secret"]]);
  assert.equal(s.entries[2].encrypted, true);
});

test("unread counts other people's newer messages only, and not the channel being viewed", () => {
  const s = b.buildBuddyState({ a: view() }, ["a"], hex(1));
  const by = Object.fromEntries(s.entries.map((e) => [e.label, e.unread]));
  assert.equal(by.Mara, 2);      // both DM messages are unread
  assert.equal(by.general, 1);   // message 2 is mine, 1 is read, 3 is new
  const viewing = b.buildBuddyState({ a: view({ currentChannelId: 10 }) }, ["a"], hex(1), "a");
  assert.equal(viewing.entries.find((e) => e.label === "Mara").unread, 0);
});

test("another server's last-opened channel is not on screen, so its new messages count", () => {
  // The bug: a server left on #general kept every later #general message at 0 unread.
  const servers = { a: view(), b: view({ serverName: "Other", currentChannelId: 1 }) };
  const s = b.buildBuddyState(servers, ["a", "b"], hex(1), "a");
  const other = s.entries.find((e) => e.server_id === "b" && e.label === "general");
  assert.equal(other.unread, 1);
  // ...but once that server is the one on screen, its open channel is being read.
  const s2 = b.buildBuddyState(servers, ["a", "b"], hex(1), "b");
  assert.equal(s2.entries.find((e) => e.server_id === "b" && e.label === "general").unread, 0);
});

test("leaving a channel marks what arrived while it was on screen as read, never backwards", () => {
  const msgs = { 1: [msg(1, 1, MARA, "a"), msg(7, 1, MARA, "b")], 2: [] };
  assert.deepEqual(b.markChannelSeen({ 1: 1 }, msgs, 1), { 1: 7 });
  const rs = { 1: 9 };
  assert.equal(b.markChannelSeen(rs, msgs, 1), rs);          // already further: unchanged object
  assert.equal(b.markChannelSeen(rs, msgs, 2), rs);          // nothing loaded
  assert.equal(b.markChannelSeen(rs, msgs, null), rs);       // no channel open
});

test("unread stops at 99", () => {
  const many = Array.from({ length: 150 }, (_, i) => msg(i + 1, 1, MARA, "x"));
  const s = b.buildBuddyState({ a: view({ messages: { 1: many }, readState: {} }) }, ["a"], hex(1));
  assert.equal(s.entries.find((e) => e.label === "general").unread, 99);
});

test("people from every server are listed, the one who wrote last on top", () => {
  const a = view({ serverName: "A", messages: { 10: [msg(5, 10, MARA, "old")] } });
  const c = view({ serverName: "C", dms: [{ channel: { id: 20 }, participant: { public_key: pk(3), display_name: "Dev" }, last_message: null }], messages: { 20: [msg(50, 20, pk(3), "new")] } });
  const s = b.buildBuddyState({ a, c }, ["a", "c"], hex(1));
  assert.deepEqual(s.entries.filter((e) => e.kind === "person").map((e) => e.label), ["Dev", "Mara"]);
});

test("a transcript names people, marks my lines and ends at the newest message", () => {
  const c = b.buildChatState(view(), "a", 1, hex(1));
  assert.equal(c.title, "#general");
  assert.deepEqual(c.lines.map((l) => [l.author, l.mine, l.text]), [["Mara", false, "hi"], ["You", true, "yo"], ["Mara", false, "there"]]);
  assert.equal(c.last_id, 3);
  assert.equal(c.can_send, true);
});

test("an encrypted channel can be read but not answered from a small window", () => {
  const c = b.buildChatState(view(), "a", 3, hex(1));
  assert.equal(c.can_send, false);
  assert.match(c.reason, /encrypted/);
});

test("a conversation that does not exist gives null, not a guess", () => {
  assert.equal(b.buildChatState(view(), "a", 999, hex(1)), null);
  assert.equal(b.buildChatState(undefined, "a", 1, hex(1)), null);
});

test("only the newest messages are kept", () => {
  const many = Array.from({ length: 200 }, (_, i) => msg(i + 1, 1, MARA, `m${i + 1}`));
  const c = b.buildChatState(view({ messages: { 1: many } }), "a", 1, hex(1));
  assert.equal(c.lines.length, b.CHAT_HISTORY);
  assert.equal(c.lines.at(-1).text, "m200");
});

test("an encrypted message shows what the main window shows: its decrypted text, or a note", () => {
  const sealedRow = (id) => msg(id, 3, MARA, "", { is_e2ee: true, sealed: [1, 2, 3] });
  const v = view({
    messages: { 3: [sealedRow(1), sealedRow(2), sealedRow(3)] },
    sealedDecrypts: { 1: { kind: "decrypted", content: "the plan" }, 2: { kind: "undecryptable", reason: "x" } },
  });
  const c = b.buildChatState(v, "a", 3, hex(1));
  assert.deepEqual(c.lines.map((l) => l.text), ["the plan", "(encrypted message, could not be decrypted)", "(encrypted message)"]);
});

test("a garble rule is not undone: other people's garbled words stay garbled, mine do not", () => {
  const mark = { mode: "bark", phrase: "", moderation: true };
  const v = view({ messages: { 1: [msg(1, 1, MARA, "hello world", { garble: mark }), msg(2, 1, ME, "hello world", { garble: mark })] } });
  const c = b.buildChatState(v, "a", 1, hex(1));
  assert.notEqual(c.lines[0].text, "hello world", "someone else's garbled message must not be shown as written");
  assert.equal(c.lines[1].text, "hello world");
});

test("attachments are named, not loaded", () => {
  const v = view({ messages: { 1: [msg(1, 1, MARA, "look", { attachments: [{ name: "cat.png" }] })] } });
  assert.equal(b.buildChatState(v, "a", 1, hex(1)).lines[0].text, "look [file: cat.png]");
});

test("requests from another window are checked", () => {
  const ok = { label: "chat-0badf00d-12", server_id: "s", channel_id: 12, last_id: 5 };
  assert.deepEqual(b.parseChatRef(ok), { label: "chat-0badf00d-12", serverId: "s", channelId: 12 });
  // A relay server id is a long link (address + id + certificate fingerprint): it must pass.
  assert.equal(b.parseChatRef({ ...ok, server_id: "farder://relay/45.61.136.29:4433/" + "a".repeat(32) + "/" + "b".repeat(64) }).channelId, 12);
  assert.equal(b.parseChatRead(ok).lastId, 5);
  for (const bad of [
    null, {}, { ...ok, label: "main" }, { ...ok, label: "chat-XYZ-1" }, { ...ok, label: "chat-0badf00d-" },
    { ...ok, server_id: "" }, { ...ok, server_id: "x".repeat(1025) }, { ...ok, channel_id: -1 }, { ...ok, channel_id: 1.5 }, { ...ok, channel_id: "1" },
  ]) assert.equal(b.parseChatRef(bad), null, JSON.stringify(bad));
  assert.equal(b.parseChatRead({ ...ok, last_id: -1 }), null);
  assert.equal(b.parseChatRead({ ...ok, last_id: "5" }), null);
});

test("messenger mode lists everybody of a server once, never me, a bot, or somebody already written with", () => {
  const BO = pk(3), ROBOT = pk(4);
  const members = [{ public_key: MARA, display_name: "Mara", online: true }, { public_key: ME, display_name: "chris", online: true }, { public_key: BO, display_name: "Bo", online: false }, { public_key: ROBOT, display_name: "Robo", is_bot: true, online: true }];
  const servers = { a: view({ members }), b: view({ serverName: "Other", members, dms: [], channels: [] }) };
  const people = b.buildBuddyState(servers, ["a", "b"], hex(1), null, true).entries.filter((e) => e.kind === "person");
  assert.deepEqual(people.map((e) => [e.label, e.online, !!e.fresh]), [["Mara", true, false], ["Bo", false, true]]);
  assert.deepEqual(b.buildBuddyState(servers, ["a", "b"], hex(1)).entries.filter((e) => e.kind === "person").map((e) => e.label), ["Mara"]);
});

test("in a big server the people you never wrote with are only found by searching", () => {
  const members = Array.from({ length: b.SMALL_CIRCLE + 1 }, (_, i) => ({ public_key: pk(i + 20), display_name: `Person ${i}`, online: true }));
  const all = b.buildBuddyState({ a: view({ members, dms: [] }) }, ["a"], hex(1), null, true).entries;
  assert.equal(b.findEntries(all, "").filter((e) => e.kind === "person").length, 0);
  assert.ok(b.findEntries(all, "person 7").some((e) => e.label === "Person 7"));
});

test("messenger mode's groups: new first, nobody twice, channels only when wanted", () => {
  const row = (label, x) => ({ server_id: "a", channel_id: 1, label, kind: "person", server_name: "Home", unread: 0, encrypted: false, ...x });
  const rows = [row("Tw", { web: { service: "twitter", person: "1" }, server_name: "Twitter", server_id: "web:twitter" }), row("On", { online: true }), row("Off", { online: false }), row("Wrote", { online: false, unread: 2 }), row("Unknown"), row("general", { kind: "channel", unread: 3 })];
  const names = (c) => b.buddyGroups(rows, c).map((g) => [g.name, g.rows.map((r) => r.label).join()]);
  assert.deepEqual(names(false), [["New messages", "Wrote"], ["Online", "On"], ["Twitter", "Tw"], ["People", "Unknown"], ["Offline", "Off"]]);
  assert.deepEqual(names(true).at(-1), ["Home", "general"]);
});

test("only the known screens can be asked for", () => {
  assert.equal(b.parseScreen("settings"), "settings");
  for (const bad of ["", "Settings", null, {}, "constructor"]) assert.equal(b.parseScreen(bad), null);
});

test("the tabs: Online only holds who is there for sure and who wrote; blocked people are nowhere else", () => {
  const row = (label, x) => ({ server_id: "a", channel_id: 1, label, kind: "person", server_name: "Home", unread: 0, encrypted: false, ...x });
  const rows = [row("Tw", { web: { service: "twitter", person: "1" }, server_id: "web:twitter" }), row("On", { online: true, who: { key: hex(5), profile: null } }), row("Off", { online: false }), row("Wrote", { online: false, unread: 1 })];
  const groups = b.buddyGroups(rows, true), ids = (t) => b.tabGroups(groups, t).map((g) => g.id);
  assert.deepEqual(ids("online"), ["new", "online"]);
  assert.equal(b.tabGroups(groups, "all").length, groups.length);
  assert.deepEqual([ids("pending"), ids("blocked")], [[], []]);
  const names = (server_id) => b.withoutBlocked(rows, [{ server_id, key: hex(5), name: "On", server_name: "Home" }]).map((e) => e.label);
  assert.deepEqual(names("a"), ["Tw", "Off", "Wrote"]);
  assert.equal(names("other").length, 4, "a block counts on its own server only");
});

test("what a small window asks about a person is checked", () => {
  assert.deepEqual(b.parseBuddyDo({ action: "block", server_id: "a", key: hex(5) }), { action: "block", server_id: "a", key: hex(5) });
  for (const bad of [null, {}, { action: "ban", server_id: "a", key: hex(5) }, { action: "block", server_id: "a", key: "vk_1" }, { action: "block", key: hex(5) }]) assert.equal(b.parseBuddyDo(bad), null);
});

test("a group chat is in the list and in the Online tab, not among the people, and its window says who wrote", () => {
  const g = { channel: { id: 11 }, participant: null, last_message: null, group: { name: "", owner: hex(1), me: hex(1), members: [{ public_key: ME, display_name: "chris" }, { public_key: MARA, display_name: "Mara" }] } };
  const v = view({ dms: [g], messages: { 11: [msg(7, 11, MARA, "hello all")] }, readState: { 11: 7 } });
  const row = b.buildBuddyState({ a: v }, ["a"], hex(1), null, true).entries.find((e) => e.group);
  assert.deepEqual([row.label, row.group, row.who], ["Mara", 2, undefined]);
  // Mara is still there as a person without a conversation.
  assert.ok(b.buildBuddyState({ a: v }, ["a"], hex(1), null, true).entries.some((e) => e.fresh && e.label === "Mara"));
  assert.deepEqual(b.tabGroups(b.buddyGroups([row], false), "online").map((x) => x.name), ["Group chats"]);
  const c = b.buildChatState(v, "a", 11, hex(1));
  assert.deepEqual([c.title, c.group, c.who, c.lines[0].author], ["Mara", 2, undefined, "Mara"]);
});

test("pinned ones stand on top once, in their order; a muted one does not count as new", () => {
  const prefs = { pinnedChannels: ["a/3", "a/10"], mutedChannels: ["a/1", "a/10"] };
  const s = b.buildBuddyState({ a: view() }, ["a"], hex(1), null, false, prefs);
  assert.deepEqual(s.entries.map((e) => [e.label, !!e.pinned, !!e.muted]), [["secret", true, false], ["Mara", true, true], ["general", false, true]]);
  const g = b.buddyGroups(s.entries, true);
  assert.deepEqual(g.map((x) => [x.id, x.rows.map((r) => r.label)]), [["pinned", ["secret", "Mara"]], ["server:Home", ["general"]]]);
  const muted = b.buildBuddyState({ a: view() }, ["a"], hex(1), null, false, { mutedChannels: ["a/10"] });
  assert.ok(!b.buddyGroups(muted.entries, false).some((x) => x.id === "new"));
});

import test from "node:test";
import assert from "node:assert/strict";
const t = await import(process.env.TALK_JS);
const ids = (x, now) => x.shown(now).map((s) => s.id + (s.talking ? "!" : ""));
const p = (pubkey, speaking = false) => ({ pubkey, speaking });

test("a name stays for a moment after the last word, and does not jump when they go on", () => {
  const x = new t.Talkers();
  x.roster([p("a"), p("b")], true, false, 0);
  assert.deepEqual(ids(x, 0), []);
  x.set("a", true, 0); x.set("b", true, 100); x.set("a", false, 200);
  assert.deepEqual(ids(x, 900), ["a", "b!"]);
  assert.equal(x.next(900), 300);
  x.set("a", true, 1000);
  assert.deepEqual(ids(x, 5000), ["a!", "b!"]);
  assert.equal(x.next(5000), null);
  x.set("a", false, 5000);
  assert.deepEqual(ids(x, 5999), ["a", "b!"]);
  assert.deepEqual(ids(x, 6000), ["b!"]);
});

test("the voice engine's list repeats what is known without starting the moment again", () => {
  const x = new t.Talkers();
  x.roster([p("a", true)], true, false, 0); x.set("a", false, 0);
  x.roster([p("a")], true, false, 800);
  assert.deepEqual(ids(x, 1000), []);
});

test("who left, and everybody after the call, is gone at once; muting silences yourself", () => {
  const x = new t.Talkers();
  x.set(t.ME, true, 0); x.roster([p("a", true), p("b", true)], true, false, 0);
  assert.deepEqual(ids(x, 0), ["me!", "a!", "b!"]);
  x.roster([p("b", true)], true, true, 10);
  assert.deepEqual(ids(x, 10), ["me", "b!"]);
  x.roster([], false, false, 20);
  assert.deepEqual(ids(x, 20), []);
});

test("names come from the server of the call first, then from any other", () => {
  const k = (n) => ({ bytes: Array(32).fill(n) });
  const sv = (members, voiceStates = {}) => ({ members, voiceStates });
  const all = Array.from({ length: 9 }, (_, n) => t.keyOf(k(n)));
  const servers = {
    one: sv([{ public_key: k(1), display_name: "Ann at work" }, { public_key: k(2), display_name: "Ben" }]),
    two: sv([{ public_key: k(1), display_name: "Ann", profile_hash: "h" }], { 4: [{ publicKey: all[3], displayName: "Guest" }] }),
  };
  const r = t.talkPeople(servers, "two", [all[1], all[3], all[5]], all[2]);
  assert.equal(r[all[1]].name, "Ann"); assert.equal(r[all[1]].profile, "h");
  assert.equal(r.me.name, "Ben"); assert.equal(r[all[3]].name, "Guest");
  assert.equal(r[all[5]], undefined);
  assert.deepEqual(Object.keys(t.talkPeople(servers, null, [], null)), []);
});

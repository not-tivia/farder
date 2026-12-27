import test from "node:test";
import assert from "node:assert/strict";
const l = await import(process.env.LAYOUT_JS);

test("only the known layouts are accepted", () => {
  assert.deepEqual([...l.LAYOUTS], ["full", "small", "messenger"]);
  for (const bad of [null, undefined, "", "Small", "tiny", 1, {}]) assert.equal(l.isLayout(bad), false);
  assert.equal(l.isLayout("full"), true);
  assert.equal(l.isLayout("small"), true);
});

test("with storage unavailable the app stays in the full layout", () => {
  assert.equal(l.getLayout(), "full"); // node has no localStorage: same path as a blocked store
  assert.equal(l.DEFAULT_LAYOUT, "full");
});

test("applying a layout sets the attribute the stylesheet keys on", () => {
  const root = { dataset: {} };
  l.applyLayout("small", root);
  assert.equal(root.dataset.layout, "small");
});

test("the stylesheet hides the wide-layout parts only in the small layout, and keeps the new list", () => {
  const css = l.LAYOUT_CSS;
  for (const sel of [".server-strip", ".member-sidebar", ".dm-panel"]) assert.ok(css.includes(sel), sel);
  // The compact list is itself a `.channel-sidebar`, so the hide rule must exclude it.
  assert.ok(css.includes(".channel-sidebar:not(.compact-list)"));
  // Everything is scoped to the small layout: nothing may change the full layout.
  for (const line of css.split("\n").filter((x) => x.includes("{") || x.includes(","))) {
    if (line.trim().startsWith("@media")) continue;   // the media query only narrows WHEN the rules inside apply
    if (line.trim() === 'html[data-layout="messenger"] .main-layout { display: none; }') continue; // the buddy list is a window of its own
    if (line.trim()) assert.ok(line.includes('html[data-layout="small"]'), line);
  }
  // On a phone-width screen the chat and the list never show together.
  assert.ok(css.includes('[data-phone-view="chat"] .compact-list { display: none; }'));
  // ...and the typing box gets its own full-width row there.
  assert.ok(css.includes(".message-input-textwrap { flex: 1 1 100% !important; order: -1; }"));
  // Theme-compatibility rule: no literal colours.
  assert.equal(/#[0-9a-fA-F]{3,8}\b|rgba?\(|hsla?\(/.test(css), false);
});

test("each layout has a label and a description", () => {
  for (const k of l.LAYOUTS) {
    assert.ok(l.LAYOUT_INFO[k].label.length > 0);
    assert.ok(l.LAYOUT_INFO[k].description.length > 0);
  }
});

test("in the small window the message box gets its own line and the buttons wrap under it", () => {
  // Seen in the two-app suite at 560x380: the box was a sliver and Send was cut off.
  assert.match(l.LAYOUT_CSS, /html\[data-layout="small"\] \.message-input-row \{[^}]*flex-wrap: wrap/);
  assert.match(l.LAYOUT_CSS, /html\[data-layout="small"\] \.message-input-textwrap \{[^}]*flex: 1 0 100% !important/);
});

test("messenger mode stays itself at any width, and shows the full window only when asked", () => {
  assert.equal(l.effectiveLayout("messenger", 400), "messenger");
  assert.equal(l.effectiveLayout("messenger", 1200), "messenger");
  assert.equal(l.effectiveLayout("messenger", 1200, true), "full");
  assert.equal(l.effectiveLayout("messenger", 400, true), "small");
  assert.equal(l.effectiveLayout("full", 1200, true), "full");
});

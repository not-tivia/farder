import test from "node:test";
import assert from "node:assert/strict";
const { calendarFile } = await import(process.env.CALENDAR_JS);
const event = { id: 7, title: "Film; popcorn, and more", location: null, description: null, starts_at: 1798761600, remind_lead: null };

test("the time is the same moment everywhere, and nothing a person wrote becomes a line of its own", () => {
  const f = calendarFile({ ...event, description: "one\nEND:VEVENT\r\nback\\slash", remind_lead: 3600 }, "a", 0);
  assert.ok(f.startsWith("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n") && f.endsWith("END:VCALENDAR\r\n"));
  assert.match(f, /\r\nDTSTART:20270101T000000Z\r\n/); assert.match(f, /\r\nDTSTAMP:19700101T000000Z\r\n/);
  assert.ok(f.includes("SUMMARY:Film\\; popcorn\\, and more\r\n"));
  assert.ok(f.includes("DESCRIPTION:one\\nEND:VEVENT\\nback\\\\slash\r\n"));
  assert.equal(f.match(/^END:VEVENT\r$/gm).length, 1); assert.ok(f.includes("TRIGGER:-PT60M\r\n"));
  assert.ok(!calendarFile(event, "a").includes("VALARM"));
});
test("long lines are folded at 75 bytes without cutting a letter", () => {
  const long = "\u00e9\u{1f3ac}x".repeat(80), f = calendarFile({ ...event, description: long }, "a");
  for (const l of f.split("\r\n")) assert.ok(Buffer.byteLength(l) <= 75);
  assert.ok(f.replace(/\r\n /g, "").includes("DESCRIPTION:" + long));
});
test("the same event keeps its mark, and another server has another one", () => {
  const uid = (p) => calendarFile(event, p).match(/UID:(.*)\r/)[1];
  assert.equal(uid("one"), uid("one")); assert.notEqual(uid("one"), uid("two"));
});

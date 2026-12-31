import { test } from "node:test";
import assert from "node:assert/strict";
process.env.TZ = "Europe/Amsterdam"; // clocks change on 28 March and 31 October 2027
const { timesFor, momentOf } = await import(process.env.REPEAT_JS);

const words = (s) => { const d = new Date(s * 1000); return `${d.getFullYear()}-${d.getMonth() + 1}-${d.getDate()} ${d.getHours()}:${String(d.getMinutes()).padStart(2, "0")}`; };

test("nine o'clock stays nine o'clock when the clocks change", () => {
  const t = timesFor(new Date("2027-03-01T09:00"), "Day");
  assert.equal(t.length, 366); // 2028 has a 29 February
  assert.ok(t.every((s) => words(s).endsWith(" 9:00")));
  assert.ok(t.every((s, i) => i === 0 || s - t[i - 1] >= 23 * 3600));
});

test("weekdays, weeks and two weeks", () => {
  const w = timesFor(new Date("2027-01-02T20:30"), "Weekday"); // a Saturday
  assert.equal(words(w[0]), "2027-1-4 20:30");
  assert.ok(w.every((s) => ![0, 6].includes(new Date(s * 1000).getDay())));
  assert.deepEqual(timesFor(new Date("2027-03-20T20:00"), "Week").slice(0, 3).map(words), ["2027-3-20 20:00", "2027-3-27 20:00", "2027-4-3 20:00"]);
  assert.equal(timesFor(new Date("2027-03-20T20:00"), "TwoWeeks").length, 27);
});

test("the 31st falls on the last day of a shorter month", () => {
  assert.deepEqual(timesFor(new Date("2027-01-31T08:00"), "Month").map(words).slice(0, 5), ["2027-1-31 8:00", "2027-2-28 8:00", "2027-3-31 8:00", "2027-4-30 8:00", "2027-5-31 8:00"]);
  assert.equal(timesFor(new Date("2027-01-31T08:00"), "Month").length, 12);
});

test("a year is never more than the server takes", () => {
  for (const every of ["Day", "Weekday", "Week", "TwoWeeks", "Month"]) { const t = timesFor(new Date("2027-12-31T23:59"), every); assert.ok(t.length >= 2 && t.length <= 400 && t.at(-1) - t[0] <= 365 * 86400); }
});

test("a moment needs a date and a time", () => {
  assert.equal(momentOf("", "09:00"), null); assert.equal(momentOf("2027-01-01", ""), null);
  assert.equal(words(momentOf("2027-01-01", "09:05").getTime() / 1000), "2027-1-1 9:05");
});

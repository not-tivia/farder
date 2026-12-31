import type { EventInfo } from "./types";

const text = (s: string) => s.replace(/\\/g, "\\\\").replace(/([;,])/g, "\\$1").replace(/\r\n|\r|\n/g, "\\n").replace(/[\u0000-\u001f\u007f]/g, "");
const stamp = (secs: number) => new Date(secs * 1000).toISOString().replace(/[-:]|\.\d+/g, "");

/** A line may have 75 bytes; the rest goes on the next one, after a space. */
function fold(line: string): string {
  const out: string[] = [];
  let cur = "", size = 0;
  for (const c of line) {
    const n = new TextEncoder().encode(c).length;
    if (size + n > 73) { out.push(cur); cur = " "; size = 1; }
    cur += c; size += n;
  }
  return [...out, cur].join("\r\n");
}

/** The event as a calendar file (RFC 5545), one hour long, since events have no end. `place` tells servers apart, so that events of two
 *  servers do not replace each other in a calendar; it goes in as a short number, not as an address. */
export function calendarFile(event: EventInfo, place: string, now = Date.now() / 1000): string {
  let mark = 0;
  for (const c of place) mark = (Math.imul(mark, 31) + c.codePointAt(0)!) >>> 0;
  return ["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Farder//Events//EN", "BEGIN:VEVENT", `UID:event-${event.id}-${mark.toString(36)}@farder`, `DTSTAMP:${stamp(now)}`,
    `DTSTART:${stamp(event.starts_at)}`, "DURATION:PT1H", `SUMMARY:${text(event.title)}`, event.location && `LOCATION:${text(event.location)}`, event.description && `DESCRIPTION:${text(event.description)}`,
    ...(event.remind_lead ? ["BEGIN:VALARM", "ACTION:DISPLAY", `DESCRIPTION:${text(event.title)}`, `TRIGGER:-PT${event.remind_lead / 60}M`, "END:VALARM"] : []),
    "END:VEVENT", "END:VCALENDAR"].filter((l): l is string => !!l).map(fold).join("\r\n") + "\r\n";
}

import type { Every } from "./tauri-bridge";

/** In the order they are offered. */
export const EVERY: [Every, string][] = [["Day", "Every day"], ["Weekday", "Every weekday, Monday to Friday"], ["Week", "Every week"], ["TwoWeeks", "Every two weeks"], ["Month", "Every month"]];

/** Every moment something repeats, in seconds, for a year from the first. Worked out here and not by the server, so that nine o'clock stays
 *  nine o'clock when the clocks change, and the server does not learn where anybody lives. */
export function timesFor(first: Date, every: Every): number[] {
  const end = new Date(first); end.setFullYear(end.getFullYear() + 1);
  const at = (days: number, months = 0) => {
    const d = new Date(first.getFullYear(), first.getMonth() + months, months ? 1 : first.getDate() + days, first.getHours(), first.getMinutes());
    // The 31st, in a month that has no such day: its last one.
    if (months) d.setDate(Math.min(first.getDate(), new Date(d.getFullYear(), d.getMonth() + 1, 0).getDate()));
    return d;
  };
  const step = every === "Week" ? 7 : every === "TwoWeeks" ? 14 : 1, out: number[] = [];
  for (let i = 0; ; i++) {
    const d = every === "Month" ? at(0, i) : at(i * step);
    if (d >= end) return out;
    if (every !== "Weekday" || (d.getDay() !== 0 && d.getDay() !== 6)) out.push(Math.floor(d.getTime() / 1000));
  }
}

/** From a date and a time field. Not a time zone, which is what `new Date(date)` alone would guess at. Null when one is empty. */
export const momentOf = (date: string, time: string): Date | null => { const d = new Date(`${date}T${time}`); return date && time && !Number.isNaN(d.getTime()) ? d : null; };

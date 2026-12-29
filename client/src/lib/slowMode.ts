/** The waits slow mode offers, in seconds. The server takes at most 6 hours. */
export const SLOW_STEPS = [0, 5, 10, 30, 60, 300, 900, 3600, 21600];

/** "30 seconds", "5 minutes", "1 hour". */
export function waitWords(secs: number): string {
  const [n, word] = secs >= 3600 ? [secs / 3600, "hour"] : secs >= 60 ? [secs / 60, "minute"] : [secs, "second"];
  const r = Math.round(n * 10) / 10;
  return `${r} ${word}${r === 1 ? "" : "s"}`;
}

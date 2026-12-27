import type { Presence } from "./types";

/** What somebody is doing, on one line. The icon in front of it is drawn by `PresenceLine`. */
export function formatPresence(p: Presence): string {
  if (p.kind === "Ticker") return p.details;
  if (p.kind === "Music") return p.state ? `Listening to ${p.details} \u2013 ${p.state}` : `Listening to ${p.details}`;
  return `Playing ${p.details}`;
}

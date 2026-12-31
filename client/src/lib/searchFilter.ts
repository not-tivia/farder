// What the search looks for besides words: who wrote it, when, and whether there is a file with it (docs/modules/frontend-bridge.md).

import type { SearchFilter } from "./tauri-bridge";

/** As chosen in the search panel; days are "2026-12-29". */
export interface Chosen { author: string; from: string; to: string; files: boolean }
export const NOTHING: Chosen = { author: "", from: "", to: "", files: false };

/** Midnight of that day on this computer, `later` days on. */
function second(day: string, later: number): number | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day);
  return m ? Math.floor(new Date(+m[1], +m[2] - 1, +m[3] + later).getTime() / 1000) : null;
}

/** Null: nothing is chosen. The last day counts whole. */
export function toFilter(c: Chosen): SearchFilter | null {
  const f = { author: c.author || null, since: second(c.from, 0), until: second(c.to, 1), files: c.files };
  return f.author || f.since !== null || f.until !== null || f.files ? f : null;
}

/** The same rule as the server's, for what only this computer can search. */
export function fits(f: SearchFilter | null, m: { author: string; timestamp: number; files: number }): boolean {
  return !f || ((!f.author || f.author === m.author) && (f.since === null || m.timestamp >= f.since) && (f.until === null || m.timestamp < f.until) && (!f.files || m.files > 0));
}

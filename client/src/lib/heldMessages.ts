/** Messages written while the host is off have ids from here on until the host gives them their real ones
 *  (docs/modules/stand-in.md; the same number as `HELD_IDS` in crates/farder-server/src/stand_in.rs). */
export const HELD_IDS = 2 ** 52;

type Row = { id: number };

/** What was on screen came from a copy, or this page does: ids of one place mean nothing in another, so the page replaces it all. */
export const fromAnotherPlace = (existing: Row[], page: Row[]) => existing.some((m) => m.id >= HELD_IDS) || page.some((m) => m.id >= HELD_IDS);

/** Read up to here. A mark left at a held message would hide every real one from now on: it moves to the newest real one. */
export function realReadMark(mark: number | undefined, page: Row[]): number | undefined {
  if (mark === undefined || mark < HELD_IDS || page.some((m) => m.id >= HELD_IDS)) return mark;
  return page.reduce((n, m) => Math.max(n, m.id), 0);
}

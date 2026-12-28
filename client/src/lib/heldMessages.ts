/** Messages written while the host is off have ids from here on until the host gives them their real ones
 *  (docs/modules/stand-in.md; the same number as `HELD_IDS` in crates/farder-server/src/stand_in.rs). */
export const HELD_IDS = 2 ** 52;

type Row = { id: number };

/** What was on screen came from a copy, or this page does: ids of one place mean nothing in another, so the page replaces it all. */
export const fromAnotherPlace = (existing: Row[], page: Row[]) => existing.some((m) => m.id >= HELD_IDS) || page.some((m) => m.id >= HELD_IDS);

/** Connected again, maybe somewhere else: the held rows go (the page that is loaded next has them, under their number there), and a read
 *  mark at one of them goes to the newest real one. Left alone it would hide every real message from now on. */
export function withoutHeld<M extends Row>(messages: Record<number, M[]>, readState: Record<number, number>): { messages: Record<number, M[]>; readState: Record<number, number> } {
  const kept: Record<number, M[]> = {}, marks = { ...readState };
  for (const [id, rows] of Object.entries(messages)) kept[Number(id)] = rows.some((m) => m.id >= HELD_IDS) ? rows.filter((m) => m.id < HELD_IDS) : rows;
  for (const [id, mark] of Object.entries(readState)) if (mark >= HELD_IDS) marks[Number(id)] = (kept[Number(id)] ?? []).reduce((n, m) => Math.max(n, m.id), 0);
  return { messages: kept, readState: marks };
}

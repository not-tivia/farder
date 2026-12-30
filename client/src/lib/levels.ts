/** A window event with the id of the server whose levels were switched on or off, or started over. */
export const LEVELS_CHANGED = "farder:levels-changed";

/** How far it is from this level to the next, from 0 to 1. The same numbers as `needed` in crates/farder-server/src/levels.rs. */
export function towardsNext(row: { points: number; level: number; next: number }): number {
  const from = 5 * row.level * (row.level + 1);
  return row.next > from ? Math.min(1, Math.max(0, (row.points - from) / (row.next - from))) : 1;
}

/** "14 minutes to level 3" */
export function untilNext(row: { points: number; level: number; next: number }): string {
  const n = Math.max(0, row.next - row.points);
  return `${n} ${n === 1 ? "minute" : "minutes"} to level ${row.level + 1}`;
}

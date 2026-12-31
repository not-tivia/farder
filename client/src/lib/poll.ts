/** What is picked after a press on option `index`; null when that would be one too many. With one choice a press moves the vote. */
export function pick(mine: number[], index: number, choices: number): number[] | null {
  if (mine.includes(index)) return mine.filter((i) => i !== index);
  if (choices === 1) return [index];
  return mine.length < choices ? [...mine, index].sort((a, b) => a - b) : null;
}

/** What stands for the parts of a poll that were not asked for yet. */
export const UNKNOWN = { mine: [] as number[], more: null };

/** An answer of the server, except for what changed while it was asked: that came later and is newer. `before`: what was known when asking. */
export function merged<T extends object>(before: Partial<T>, now: T | undefined, answer: T): T {
  if (!now) return answer;
  const out = { ...answer };
  for (const k of Object.keys(answer) as (keyof T)[]) if (now[k] !== before[k]) out[k] = now[k];
  return out;
}

/** "Alice, Bob and 3 more" for the first names of `count` votes. */
export function namesLine(names: string[], count: number, show = 8): string {
  const first = names.slice(0, show), rest = count - first.length;
  if (rest > 0) return `${first.join(", ")} and ${rest} more`;
  return first.length > 1 ? `${first.slice(0, -1).join(", ")} and ${first[first.length - 1]}` : first[0] ?? "";
}

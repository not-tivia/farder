/** The top of a scale: the next 1, 2 or 5 with zeros behind it that is not below the largest value, and even, so that the middle is a whole number too. */
export function niceTop(values: number[]): number {
  const most = Math.max(0, ...values);
  if (most <= 2) return 2;
  const ten = 10 ** Math.floor(Math.log10(most));
  return [1, 2, 4, 6, 8, 10].map((n) => n * ten).find((n) => n >= most && n % 2 === 0) ?? 10 * ten;
}

/** "12 more than in the 30 days before", or nothing to compare with. */
export function compared(now: number, before: number, days: number): string {
  if (!before) return "";
  const d = now - before;
  return `${d === 0 ? "as many as" : `${Math.abs(d).toLocaleString()} ${d > 0 ? "more" : "fewer"} than`} in the ${days} days before`;
}

/** The dates of the last `count` days, today last. By the calendar, so a day with 23 or 25 hours is one day too. */
export function lastDays(count: number, today = new Date()): Date[] {
  return Array.from({ length: count }, (_, i) => new Date(today.getFullYear(), today.getMonth(), today.getDate() - (count - 1 - i)));
}

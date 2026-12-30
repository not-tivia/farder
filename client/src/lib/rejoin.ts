/** After a longer absence nobody expects to be heard again: a microphone does not come back on by itself then. */
export const REJOIN_MS = 120_000;
/** Longer than the once a minute at which a hidden window's timers may run. */
const ASLEEP_MS = 90_000;
/** The connection of a computer that wakes up is reported lost only then, so the loss itself does not show how long it slept. */
const BEFORE_MS = 45_000;

/** Decides whether Farder goes back into a voice channel by itself after its connection was lost. */
export class Rejoin {
  private since = 0;
  constructor(private last: number) {}

  /** Call it every few seconds: a long silence between two calls means the computer slept. */
  tick(now: number): void {
    if (now - this.last > ASLEEP_MS) this.since = now;
    this.last = now;
  }

  may(lostAt: number, now: number): boolean {
    this.tick(now);
    return now - lostAt <= REJOIN_MS && lostAt - this.since >= BEFORE_MS;
  }
}

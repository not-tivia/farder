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

/** Whether the microphone and the sound were off in the call that ended. */
export interface VoiceWas { muted: boolean; deafened: boolean }

let last: VoiceWas | null = null;
/** Called with every news of my own voice (useVoice): once the call has ended with its connection, nobody can be asked any more. */
export function noteOwnVoice(s: VoiceWas & { channel_id: unknown }): void { if (s.channel_id !== null) last = { muted: s.muted, deafened: s.deafened }; }
/** How it was in the call, asked while or after it ended. Not known: muted, never the other way round. */
export function voiceWas(s: (VoiceWas & { channel_id: unknown }) | null): VoiceWas {
  if (s && s.channel_id !== null) return { muted: s.muted, deafened: s.deafened };
  return last ?? { muted: true, deafened: false };
}

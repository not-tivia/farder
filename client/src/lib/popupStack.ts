import type { ReplyTarget } from "./quickReply";

// What the pop-up window shows, without the window: one card per conversation with a count, never more than a few,
// and a conversation that does not stop writing is taken off the screen until it does.

export interface Card {
  id: number;
  title: string;
  body: string;
  /** A direct video/image link to preview (only sent for a trusted sender). */
  mediaUrl: string | null;
  /** Where a typed reply goes; absent when replying is not allowed for this card. */
  reply: ReplyTarget | null;
  /** From a chat service's website: a click opens that window (at this saved person), not Farder's. */
  web: { service: string; person: string | null } | null;
  /** A game fills the screen: one line, and clicks go through it. */
  small: boolean;
  count: number;
  since: number;
  /** When the newest message came. */
  last: number;
}
export type Push = Pick<Card, "title" | "body" | "mediaUrl" | "reply" | "web" | "small">;

export const SHOW_MS = 6000;
/** The longest one conversation stays on the screen by writing more and more. */
export const LONGEST_MS = 12_000;
/** Fewer messages than this in that time is talking, not spamming: the next one shows as always. */
export const MANY = 4;
/** It comes back after being silent for this long... */
export const SILENT_MS = 20_000;
/** ...or in any case after this long. */
export const REST_MS = 120_000;

const keyOf = (c: Push) => JSON.stringify([c.title, c.reply && [c.reply.server_id, c.reply.channel_id], c.web && c.web.service]);

export class PopupStack {
  cards: Card[] = [];
  private nextId = 1;
  private resting = new Map<string, { from: number; last: number }>();

  /** The card to show it on, or null when this conversation is resting. `held`: being replied to, or read under the mouse. */
  push(p: Push, now: number, most: number, held: number | null = null): Card | null {
    const key = keyOf(p), rest = this.resting.get(key);
    for (const [k, r] of this.resting) if (now - r.last >= SILENT_MS || now - r.from >= REST_MS) this.resting.delete(k);
    if (rest && this.resting.has(key)) { rest.last = now; return null; }
    const same = this.cards.find((c) => keyOf(c) === key);
    if (same) {
      const next = { ...same, ...p, count: same.count + 1, last: now };
      this.cards = this.cards.map((c) => (c === same ? next : c));
      return next;
    }
    const card: Card = { ...p, id: this.nextId++, count: 1, since: now, last: now };
    const cap = p.small ? 1 : Math.max(1, most);
    let kept = this.cards;
    while (kept.length >= cap) {
      const oldest = kept.find((c) => c.id !== held);
      if (!oldest) break;
      kept = kept.filter((c) => c !== oldest);
    }
    this.cards = [...kept, card];
    return card;
  }

  /** How much longer a card may stay from now. */
  left(id: number, now: number): number {
    const c = this.cards.find((x) => x.id === id);
    return c ? Math.max(Math.min(SHOW_MS, c.since + LONGEST_MS - now), 1000) : 0;
  }

  /** A conversation that was still writing when its time was up, or that the person closed (`rest`), is left out for a while. */
  remove(id: number, now: number, rest = false): void {
    const c = this.cards.find((x) => x.id === id);
    if (!c) return;
    if (rest || (c.count >= MANY && now - c.last < SHOW_MS - 500)) this.resting.set(keyOf(c), { from: now, last: now });
    this.cards = this.cards.filter((x) => x !== c);
  }
}

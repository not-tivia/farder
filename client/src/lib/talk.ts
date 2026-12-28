// Who is talking, for the window on top of a game. No Tauri and no DOM in here, so it can be tested.
import { memberDisplayName, publicKeyToString } from "./types";
import type { ServerState } from "../context/ServerContext";

export const TALK_PEOPLE_EVENT = "talk:people";
export const TALK_READY_EVENT = "talk:ready";
/** Yourself, whatever your key is. */
export const ME = "me";
export const keyOf = publicKeyToString;
/** A name stays this long after the last word, so it does not flicker between two of them. */
export const LINGER_MS = 1000;
export const MOST_ROWS = 6;

export interface TalkPerson { name: string; server_id: string; key: string; profile: string | null }
export type TalkPeople = Record<string, TalkPerson>;

export class Talkers {
  /** When they fell silent; null while they talk. In the order they began. */
  private who = new Map<string, number | null>();

  set(id: string, talking: boolean, now: number): void {
    if (talking) this.who.set(id, null); // keeps the place of somebody who is still shown
    else if (this.who.get(id) === null) this.who.set(id, now);
  }

  /** Everybody in the call, as the voice engine knows them. Who is not in it is gone at once. */
  roster(peers: { pubkey: string; speaking: boolean }[], inCall: boolean, meSilent: boolean, now: number): void {
    const there = new Set(inCall ? [ME, ...peers.map((p) => p.pubkey)] : []);
    for (const id of [...this.who.keys()]) if (!there.has(id)) this.who.delete(id);
    if (!inCall) return;
    for (const p of peers) this.set(p.pubkey, p.speaking, now);
    if (meSilent) this.set(ME, false, now);
  }

  shown(now: number): { id: string; talking: boolean }[] {
    for (const [id, since] of [...this.who]) if (since !== null && now - since >= LINGER_MS) this.who.delete(id);
    return [...this.who].map(([id, since]) => ({ id, talking: since === null }));
  }

  /** How long until somebody has to go; null when nobody does. */
  next(now: number): number | null {
    const ends = [...this.who.values()].flatMap((s) => (s === null ? [] : [s + LINGER_MS - now]));
    return ends.length ? Math.max(0, Math.min(...ends)) : null;
  }
}

/** Names and pictures for these keys: from the server of the call first, then from any other they are in. */
export function talkPeople(servers: Record<string, ServerState>, callServer: string | null, keys: string[], own: string | null): TalkPeople {
  const order = Object.keys(servers).sort((a, b) => Number(b === callServer) - Number(a === callServer));
  const find = (key: string): TalkPerson | null => {
    for (const sid of order) {
      const m = servers[sid].members.find((x) => publicKeyToString(x.public_key) === key);
      if (m) return { name: memberDisplayName(m.display_name), server_id: sid, key, profile: m.profile_hash ?? null };
    }
    for (const sid of order) {
      const v = Object.values(servers[sid].voiceStates).flat().find((x) => x.publicKey === key);
      if (v) return { name: v.displayName, server_id: sid, key, profile: null };
    }
    return null;
  };
  const people: TalkPeople = {};
  for (const [id, key] of [[ME, own ?? ""], ...keys.map((k) => [k, k])]) {
    const p = key ? find(key) : null;
    if (p) people[id] = p;
  }
  return people;
}

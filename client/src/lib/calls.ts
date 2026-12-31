// Private calls: what is going on, and the rules for it. No Tauri and no DOM in here, so it can be tested.
// `hooks/useCalls.ts` does the work in the main window; every window draws `CallView` and asks with `CALL_DO_EVENT`.

import { publicKeyToString, type DmEntry } from "./types";

export const CALL_DO_EVENT = "call:do";
/** Nobody picks up: give up after this. The one who is called stops a little later, in case the caller vanished. */
export const RING_MS = 45_000;

/** `out`: ringing at theirs. `in`: they call you. `on`: talking. `over`: a last word about why it ended. */
export type CallPhase = "out" | "in" | "on" | "over";
export interface CallView {
  server_id: string;
  channel_id: number;
  name: string;
  phase: CallPhase;
  /** The call of a group chat, whose name `name` is. */
  group?: boolean;
  /** Group, `in`: who calls. `on`: how many are in it, you too. */
  from?: string;
  people?: number;
  /** Milliseconds, when they picked up. */
  since?: number;
  muted?: boolean;
  /** Push-to-talk: is the key held? Not there with Open Mic. */
  talking?: boolean;
  blocked?: string | null;
  /** The microphone or loudspeaker is missing: the sentence to show. */
  problem?: string | null;
  /** You share your screen; they share theirs; you look at it. */
  sharing?: boolean;
  shared?: boolean;
  /** What you share is only sound. */
  soundOnly?: boolean;
  /** Somebody shares sound without a picture: how loud it is here (1: as it comes). */
  sharedVolume?: number;
  watching?: boolean;
  /** Your camera is on; theirs is. */
  camera?: boolean;
  cameras?: boolean;
  cameraNote?: string | null;
  /** Between two: who the other one is (`vk_...`), and whether the sound goes straight to them. */
  peer?: string;
  direct?: boolean;
  /** With `over`: what happened. */
  words?: string;
}

export type CallAction = "call" | "answer" | "hangup" | "mute" | "watch" | "camera" | "cameras" | "volume";
/** `camera` turns yours on or off, `cameras` shows them. `apart`: asked in a small window, so the picture gets a window of its own. `volume`: how loud their shared sound is to be (0 to 2). `channel_id` 0 with a `key`: somebody without a conversation yet. */
export interface CallRequest { action: CallAction; server_id: string; channel_id: number; key?: string; name: string; apart?: boolean; volume?: number }

/** Requests come from other windows: check them. */
export function parseCallRequest(v: unknown): CallRequest | null {
  const o = v as Record<string, unknown> | null;
  if (!o || typeof o.server_id !== "string" || !o.server_id || o.server_id.length > 1024) return null;
  if (typeof o.channel_id !== "number" || !Number.isInteger(o.channel_id) || o.channel_id < 0) return null;
  const action = (["call", "answer", "hangup", "mute", "watch", "camera", "cameras", "volume"] as const).find((a) => a === o.action);
  if (!action || (o.channel_id === 0 && typeof o.key !== "string")) return null;
  const volume = typeof o.volume === "number" && o.volume >= 0 && o.volume <= 2 ? o.volume : undefined;
  if (action === "volume" && volume === undefined) return null;
  return { ...(volume !== undefined ? { volume } : {}), action, server_id: o.server_id, channel_id: o.channel_id, name: typeof o.name === "string" ? o.name.slice(0, 80) : "", ...(typeof o.key === "string" ? { key: o.key } : {}), ...(o.apart === true ? { apart: true } : {}) };
}

export const sameCall = (c: CallView | null | undefined, server_id: string, channel_id: number): boolean => !!c && c.server_id === server_id && c.channel_id === channel_id;
/** Ringing or talking: nobody else gets through, and no second call is started. */
export const isBusy = (c: CallView | null | undefined): boolean => !!c && c.phase !== "over";

/** How many of a group's people are in its call right now, but you: 0 means there is none to join. `voice`: who the server says is in it. */
export function inGroupCall(dm: DmEntry | undefined, voice: { publicKey: string }[] | undefined): number {
  if (!dm?.group || !voice) return 0;
  const { me } = dm.group, people = dm.group.members.map((m) => publicKeyToString(m.public_key));
  return voice.filter((v) => v.publicKey !== me && people.includes(v.publicKey)).length;
}

/** Why it ended, in the words of the one who is still there. */
export function overWords(c: CallView): string {
  if (c.phase === "out") return c.group ? "Nobody picked up." : `${c.name} did not pick up.`;
  if (c.phase === "in") return `You missed a call from ${c.from ? `${c.from} in ${c.name}` : c.name}.`;
  return c.group ? "Everybody else has left the call." : "The call has ended.";
}

export function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000)), h = Math.floor(s / 3600), two = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${two(Math.floor((s % 3600) / 60))}:${two(s % 60)}` : `${Math.floor(s / 60)}:${two(s % 60)}`;
}

// The one call of this Farder.
let now: CallView | null = null;
const watchers = new Set<() => void>();
export const getCall = (): CallView | null => now;
export function setCall(c: CallView | null): void { now = c; watchers.forEach((f) => f()); }
export function onCall(f: () => void): () => void { watchers.add(f); return () => { watchers.delete(f); }; }

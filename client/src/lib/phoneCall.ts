// Calls on a phone (docs/modules/phone.md): the phone has to allow the microphone, and be told that a call is on, or it puts Farder to sleep with it.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "./events";
import { askPhone } from "./phoneFiles";
import { PHONE } from "./system";

/** Until when the phone goes on believing in the call although the connection is lost: it lets nobody begin one from the background. */
let heldUntil = 0;

/** Before the microphone is opened; asks for it the first time. Throws, in words for people, when the phone does not allow it. */
export async function beginPhoneCall(): Promise<void> {
  if (!PHONE) return;
  const { where, error } = await askPhone("call", { on: true });
  if (where !== "on") throw new Error(error ?? "the phone did not allow it");
}

/** The call is over: no microphone, no notification. Not while one waits for its connection. */
export function endPhoneCall(): void {
  if (PHONE && Date.now() >= heldUntil) void askPhone("call", { on: false });
}

const inCall = async () => (await invoke<{ channel_id: unknown }>("voice_get_state")).channel_id !== null;

/** The connection is lost and the call may come back. Returns what to do when that is decided. */
export function holdPhoneCall(ms: number): () => void {
  if (!PHONE) return () => {};
  const until = heldUntil = Date.now() + ms;
  let over = false;
  const release = () => {
    if (over) return;
    over = true; window.clearTimeout(t);
    if (heldUntil !== until) return; // another one since
    heldUntil = 0;
    void inCall().then((on) => { if (!on) endPhoneCall(); }).catch(endPhoneCall);
  };
  const t = window.setTimeout(release, ms);
  return release;
}

declare global { interface Window { __farderHangUp?: () => void } }

/** `hangUp`: the button in the notification. Returns the way to stop. */
export function initPhoneCall(hangUp: () => void): () => void {
  if (!PHONE) return () => {};
  window.__farderHangUp = hangUp;
  let gone = false, stop = () => {};
  // Ended without being asked (the server is gone, taken out of the channel). Changing the channel looks like that too, for a moment.
  void listen<{ channel_id: unknown }>("voice://state-changed", (e) => {
    if (e.payload.channel_id === null) window.setTimeout(() => { void inCall().then((on) => { if (!on) endPhoneCall(); }).catch(() => {}); }, 1500);
  }).then((u) => { if (gone) u(); else stop = u; });
  return () => { gone = true; stop(); };
}

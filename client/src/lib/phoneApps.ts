// What other apps on this phone tell, passed on to one's own computer (docs/modules/phone-notes.md). Off, and every app off, until chosen.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "./events";
import { askPhone } from "./phoneFiles";
import { PHONE } from "./system";

const KEY = "farder.phoneApps";
export interface PhoneApps { on: boolean; apps: string[]; /** The computer may answer. */ answers: boolean }
export interface PhoneApp { id: string; name: string }

export function phoneApps(): PhoneApps {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? "null");
    return { on: v?.on === true, apps: Array.isArray(v?.apps) ? v.apps.filter((a: unknown) => typeof a === "string") : [], answers: v?.answers === true };
  } catch { return { on: false, apps: [], answers: false }; }
}

/** "on"; "ask": the phone has to be told first that Farder may read notifications. Only chosen apps are ever handed to this page. */
export async function setPhoneApps(next: PhoneApps): Promise<"on" | "off" | "ask"> {
  localStorage.setItem(KEY, JSON.stringify(next));
  const { where, error } = await askPhone("hear", { on: next.on, apps: next.apps, answers: next.answers });
  if (!where) throw new Error(error ?? "the phone did not allow it");
  return where as "on" | "off" | "ask";
}

/** Opens the phone's own page where one allows it. */
export async function askForNotes(): Promise<void> {
  const { where, error } = await askPhone("hearing", {});
  if (!where) throw new Error(error ?? "the phone's settings could not be opened");
}

export async function installedApps(): Promise<PhoneApp[]> {
  const { where, error } = await askPhone("apps", {});
  if (!where) throw new Error(error ?? "the list could not be read");
  return JSON.parse(where) as PhoneApp[];
}

/** The newest answer to "did it arrive", for the settings page. */
let last = "";
export const lastPhoneNote = (): string => last;

/** At most this many in a minute: an app gone wild does not fill the computer. */
const MOST = 30;
let sent: number[] = [];

export async function passOn(n: Heard): Promise<void> {
  const now = Date.now();
  sent = sent.filter((t) => now - t < 60_000);
  if (sent.length >= MOST) return;
  sent.push(now);
  try {
    const devices = await invoke<number>("send_phone_note", { appName: n.app, title: n.title, text: n.text, answer: n.answer ?? null });
    last = devices > 0 ? "The last one reached your computer." : "For the last one, no computer of yours was connected.";
  } catch (e) { last = `The last one was not sent: ${e}`; }
}

interface Heard { app: string; title: string; text: string; /** What an answer has to name. */ answer?: string }
declare global { interface Window { __farderHeard?: (n: Heard) => void } }

/** An answer typed on the computer. The phone says what became of it, and only that is believed there. */
async function answered(a: { id: string; to: string; text: string }): Promise<void> {
  const { where, error } = await askPhone("answer", { to: a.to, text: a.text });
  if (where !== "another") await invoke("phone_note_answered", { id: a.id, why: where === "sent" ? null : error ?? "Your phone could not send it." });
}

// ---- the computer's half ----

const ON_PHONE = "phone:";
/** A pop-up's reply that goes to the phone, not to a Farder server (`own_letters.rs`). */
export const isOnPhone = (serverId: unknown): serverId is string => typeof serverId === "string" && serverId.startsWith(ON_PHONE);
export const answerOnPhone = (serverId: string, text: string) => invoke<void>("answer_phone_note", { to: serverId.slice(ON_PHONE.length), text });

/** Once the PIN is right: nothing is passed on before that. */
export function initPhoneApps(): void {
  if (!PHONE) return;
  window.__farderHeard = (n) => void passOn(n);
  void listen<{ id: string; to: string; text: string }>("own:answer", (e) => void answered(e.payload).catch((x) => console.warn("[phone] an answer:", x)));
  const now = phoneApps();
  if (now.on) setPhoneApps(now).catch((e) => console.warn("[phone] not passing notifications on:", e));
}

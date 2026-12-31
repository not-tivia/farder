// Messages while Farder is in the background of a phone (docs/modules/phone.md): "Stay connected", its notifications, and answers written in them.
import { emit } from "@tauri-apps/api/event";
import { listen } from "./events";
import { askPhone } from "./phoneFiles";
import { REPLY_EVENT, REPLY_RESULT_EVENT, type ReplyRequest, type ReplyResult, type ReplyTarget } from "./quickReply";
import { PHONE } from "./system";

const KEY = "farder.phoneStayConnected";
export const staysConnected = (): boolean => PHONE && localStorage.getItem(KEY) === "1";

/** Switches it on or off; throws when the phone does not allow it, and then it is off. */
export async function stayConnected(on: boolean): Promise<void> {
  const { where, error } = await askPhone("stay", { on });
  const works = on && where === "on";
  if (works) localStorage.setItem(KEY, "1"); else localStorage.removeItem(KEY);
  if (on && !works) throw new Error(error ?? "the phone did not allow it");
}

/** The name of a chat in a notification, and back. */
export const chatKey = (t: ReplyTarget): string => `${t.server_id}|${t.channel_id}`;
export function chatOf(key: string): ReplyTarget | null {
  const at = key.lastIndexOf("|"), channel_id = Number(key.slice(at + 1));
  return at > 0 && /^\d+$/.test(key.slice(at + 1)) && Number.isSafeInteger(channel_id) ? { server_id: key.slice(0, at), channel_id } : null;
}

const tell = (m: object) => window.farderPhone?.postMessage(JSON.stringify(m));

export function noteOnPhone(title: string, text: string, chat: ReplyTarget | null, quiet = false, ms?: number): void {
  if (staysConnected()) tell({ note: { title, text, chat: chat ? chatKey(chat) : "", reply: !!chat, quiet, ms } });
}

/** The same way as from the pop-up on a computer: the page that owns the chats checks it, locks it if need be, and sends it. */
async function answer(key: string, text: string): Promise<void> {
  const chat = chatOf(key);
  if (!chat) return;
  const id = `n${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;
  let over = false;
  const done = (error: string | null) => {
    if (over) return;
    over = true; window.clearTimeout(timer); stop();
    if (error === null) noteOnPhone("Sent", text, chat, true, 4000); else noteOnPhone(`Not sent: ${error}`, text, chat, true);
  };
  let stop = () => {};
  const timer = window.setTimeout(() => done("Farder did not answer. Open it and try again."), 15_000);
  stop = await listen<ReplyResult>(REPLY_RESULT_EVENT, (e) => { if (e.payload.id === id) done(e.payload.ok ? null : e.payload.error ?? "it could not be sent"); });
  const req: ReplyRequest = { id, serverId: chat.server_id, channelId: chat.channel_id, text };
  await emit(REPLY_EVENT, req);
}

declare global { interface Window { __farderReply?: (chat: string, text: string) => void; __farderChat?: (chat: string) => void } }

export function initPhoneNotes(open: (chat: ReplyTarget) => void): void {
  if (!PHONE) return;
  window.__farderReply = (chat, text) => void answer(chat, text);
  window.__farderChat = (key) => { const c = chatOf(key); if (c) open(c); };
  // As before, without asking again: it was allowed once.
  if (staysConnected()) stayConnected(true).catch((e) => console.warn("[phone] not staying connected:", e));
}

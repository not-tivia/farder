// Choosing and saving files on a phone, and opening links there (docs/modules/phone.md): the phone's own file chooser, downloads folder and browser.
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-shell";
import { PHONE } from "./system";

const PIECE = 768 * 1024; // a multiple of three: every piece is whole base64

async function base64(b: Blob): Promise<string> {
  const url = await new Promise<string>((ok, no) => { const r = new FileReader(); r.onload = () => ok(r.result as string); r.onerror = () => no(new Error("The file could not be read.")); r.readAsDataURL(b); });
  return url.slice(url.indexOf(",") + 1);
}

/** Lets somebody choose a file and hands it to the app piece by piece. Null: they chose none. */
export async function pickOnPhone(): Promise<string | null> {
  const input = document.createElement("input");
  input.type = "file";
  const file = await new Promise<File | null>((done) => {
    input.onchange = () => done(input.files?.[0] ?? null);
    input.addEventListener("cancel", () => done(null));
    input.click();
  });
  if (!file) return null;
  let path = "";
  for (let at = 0; at === 0 || at < file.size; at += PIECE) path = await invoke<string>("keep_picked_file", { name: file.name, part: await base64(file.slice(at, at + PIECE)), more: at > 0 });
  return path;
}

type Saved = { saved_path: string | null; mime_type: string };
let asked = 0;
const waiting = new Map<number, (m: { where?: string; error?: string }) => void>();

/** Asks `MainActivity` for something and waits for its answer. */
export function askPhone(what: "save" | "open" | "stay" | "call" | "hear" | "hearing" | "apps" | "answer", about: object): Promise<{ where?: string; error?: string }> {
  const phone = window.farderPhone;
  if (!phone) return Promise.resolve({ error: "this phone's web view is too old for that" });
  phone.onmessage = (e) => { const m = JSON.parse(e.data); waiting.get(m.id)?.(m); waiting.delete(m.id); };
  const id = ++asked, said = new Promise<{ where?: string; error?: string }>((ok) => waiting.set(id, ok));
  phone.postMessage(JSON.stringify({ [what]: { id, ...about } }));
  return said;
}

/** Opens a web address in the browser. */
export async function openWeb(url: string): Promise<void> {
  if (!PHONE) return open(url);
  const { where, error } = await askPhone("open", { url });
  if (!where) throw new Error(error ?? "the link could not be opened");
}

/** On a phone a download first lands in the app's own folder. This puts it in the phone's downloads folder, and `saved_path` says so. */
export async function toDownloads<T extends Saved>(r: T): Promise<T> {
  if (!PHONE || !r.saved_path) return r;
  const { where, error } = await askPhone("save", { path: r.saved_path, type: r.mime_type });
  if (!where) throw new Error(error ?? "the file could not be saved");
  return { ...r, saved_path: where };
}

import * as api from "./tauri-bridge";
import { toast } from "./toast";

/** How long "Undo" is there. */
const UNDO_MS = 8000;
const KEY = "farder:deleting";

type Target = Parameters<typeof api.deleteMessageAnywhere>[0];
interface Waiting { target: Target; at: number }

const waiting = (): Waiting[] => { try { return JSON.parse(localStorage.getItem(KEY) ?? "[]") as Waiting[]; } catch { return []; } };
const keep = (list: Waiting[]) => localStorage.setItem(KEY, JSON.stringify(list));
const same = (a: Target, b: Target) => a.serverId === b.serverId && a.messageId === b.messageId;
const forget = (t: Target) => keep(waiting().filter((w) => !same(w.target, t)));

/** Really delete it. It stays on the list until the server has said yes, or that it is gone already. */
async function finish(t: Target) {
  try { await api.deleteMessageAnywhere(t); forget(t); }
  catch (e) { if (/not found|has not derived/.test(String(e))) forget(t); else throw e; }
}

/** What an app that was closed too early, or a server that did not answer, left behind. */
export async function finishDeletes() {
  for (const w of waiting()) if (Date.now() - w.at > UNDO_MS * 2) await finish(w.target).catch(() => {});
}

/**
 * Delete a message: it is out of sight for everybody at once, and gone for good a few seconds later, unless the person takes it
 * back. Where the server cannot hide one (`canHide` false: encrypted channels, polls; or an older server) it is gone at once.
 */
export async function deleteWithUndo(target: Target, canHide: boolean) {
  const fail = (e: unknown) => toast.error(`Couldn't delete the message: ${e}`);
  if (!canHide || !(await api.setMessageHidden(target.serverId, target.messageId, true).then(() => true, () => false))) {
    return api.deleteMessageAnywhere(target).catch(fail);
  }
  keep([...waiting(), { target, at: Date.now() }]);
  const timer = window.setTimeout(() => { finish(target).catch(fail); }, UNDO_MS);
  const days = await api.getKeptDays(target.serverId).catch(() => 0);
  toast.info(days ? `Message deleted. This server keeps a copy for its moderators for ${days === 1 ? "a day" : `${days} days`}.` : "Message deleted", {
    label: "Undo",
    ms: UNDO_MS,
    run: () => {
      window.clearTimeout(timer);
      forget(target);
      api.setMessageHidden(target.serverId, target.messageId, false).catch((e) => toast.error(`Couldn't bring the message back: ${e}`));
    },
  });
}

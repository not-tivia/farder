import type { KeyboardEvent } from "react";
import { byKeys } from "./pressable";

// Messages for somebody who hears them (docs/modules/accessibility.md): what came in is read out, and the keys go from message to message.

/** More at once than this are only counted. */
export const MOST_ALOUD = 3;

/** What to read out of a list that grew: `upTo` is the newest id heard so far, null when this list was just opened (nothing old is read).
 *  Ends before the first one that is not there yet (still being decrypted), so that it is heard later. */
export function newToHear<T extends { id: number }>(upTo: number | null, list: T[], ready: (m: T) => boolean, own: (m: T) => boolean): { upTo: number; say: T[]; more: number } {
  const last = list.reduce((n, m) => Math.max(n, m.id), 0);
  if (upTo === null) return { upTo: last, say: [], more: 0 };
  const came = list.filter((m) => m.id > upTo), wait = came.findIndex((m) => !ready(m)), there = wait < 0 ? came : came.slice(0, wait);
  const heard = there.reduce((n, m) => Math.max(n, m.id), upTo), others = there.filter((m) => !own(m));
  return others.length > MOST_ALOUD ? { upTo: heard, say: [], more: others.length } : { upTo: heard, say: others, more: 0 };
}

/** The message to go to; -1: not a key for this. From the list itself it is the newest. Not round the ends: above the oldest there may be more to load. */
export function nextMessage(key: string, at: number, count: number): number {
  if (count === 0) return -1;
  if (key === "End") return count - 1;
  if (key === "Home") return 0;
  if (key === "ArrowUp") return at < 0 ? count - 1 : Math.max(0, at - 1);
  if (key === "ArrowDown") return at < 0 ? count - 1 : Math.min(count - 1, at + 1);
  return -1;
}

function onKeyDown(e: KeyboardEvent<HTMLElement>): void {
  const on = e.target as HTMLElement, list = e.currentTarget;
  // Reached with the mouse the keys scroll, as ever; in a button or a box inside a message they are not for this.
  if (!byKeys() || e.ctrlKey || e.altKey || e.metaKey || (on !== list && !on.matches(".message"))) return;
  if (e.key === "Enter" && on !== list) {
    e.preventDefault();
    const r = on.getBoundingClientRect();
    on.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.left + Math.min(60, r.width / 2), clientY: r.top + Math.min(20, r.height / 2) }));
    return;
  }
  const all = [...list.querySelectorAll<HTMLElement>(".message")], to = nextMessage(e.key, all.indexOf(on), all.length);
  if (to < 0) return;
  e.preventDefault();
  all[to].focus();
}

/** For the element around a list of messages: one stop for Tab, then the arrows. */
export const messageList = { role: "log", "aria-live": "off", "aria-label": "Messages", tabIndex: 0, onKeyDown } as const;

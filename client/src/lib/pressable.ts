import type { KeyboardEvent } from "react";

// Lists and menus whose rows are not <button>s: with these they can be reached with Tab and used with Enter or Space, and a screen reader says
// that they can be pressed. Spread them into the element that has the onClick: <div className="channel-item" {...pressable} onClick=...>.

// A click leaves the focus on the row. The keys must do nothing there: with Space as the key to talk, the voice channel just joined would be
// left again.
let byKeyboard = false, reachedByKeyboard = false;
if (typeof document !== "undefined") {
  document.addEventListener("keydown", () => { byKeyboard = true; }, true);
  document.addEventListener("pointerdown", () => { byKeyboard = reachedByKeyboard = false; }, true);
  document.addEventListener("focusin", () => { reachedByKeyboard = byKeyboard; }, true);
}

/** The focus was put where it is with the keyboard. */
export const byKeys = () => reachedByKeyboard;

function press(e: KeyboardEvent<HTMLElement>): boolean {
  if (e.target !== e.currentTarget || (e.key !== "Enter" && e.key !== " ")) return false; // a button or a box inside the row
  if (!reachedByKeyboard || e.repeat) return false;
  e.preventDefault();
  // Where the row is: some of them open a card or a menu at the place of the click.
  const r = e.currentTarget.getBoundingClientRect();
  e.currentTarget.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, clientX: r.left + Math.min(40, r.width / 2), clientY: r.top + r.height / 2 }));
  return true;
}

export const pressable = { role: "button", tabIndex: 0, onKeyDown: (e: KeyboardEvent<HTMLElement>) => { press(e); } } as const;

/** The one to go to from `at` with this key, round the ends; -1: not a key for this. */
export function nextItem(key: string, at: number, count: number): number {
  if (count === 0) return -1;
  if (key === "ArrowDown") return (at + 1) % count;
  if (key === "ArrowUp") return (at - 1 + count) % count;
  if (key === "Home") return 0;
  if (key === "End") return count - 1;
  return -1;
}

const ITEMS = ".context-menu-item";
const itemsBeside = (el: Element) => [...(el.closest(".context-menu") ?? el.parentElement ?? el).querySelectorAll<HTMLElement>(ITEMS)];

// Somebody with a mouse keeps the focus where it is; only a menu that was opened with the keyboard takes it, and gives it back.
let cameFrom: HTMLElement | null = null;
function shown(el: HTMLElement | null): void {
  if (el) {
    const now = document.activeElement;
    if (!byKeyboard || itemsBeside(el)[0] !== el || (now && el.closest(".context-menu")?.contains(now))) return;
    cameFrom = now instanceof HTMLElement ? now : null;
    el.focus();
  } else if (cameFrom) {
    const back = cameFrom;
    cameFrom = null;
    setTimeout(() => { if (byKeyboard && (!document.activeElement || document.activeElement === document.body) && back.isConnected) back.focus(); }, 0);
  }
}

export const menuItem = {
  role: "menuitem",
  tabIndex: -1,
  ref: shown,
  onKeyDown: (e: KeyboardEvent<HTMLElement>) => {
    if (press(e)) return;
    const all = itemsBeside(e.currentTarget), to = nextItem(e.key, all.indexOf(e.currentTarget), all.length);
    if (to < 0) return;
    e.preventDefault();
    all[to].focus();
  },
} as const;

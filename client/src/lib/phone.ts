// Farder as an app on a phone (docs/modules/phone.md). What a phone cannot do is not offered: hosting a server, more windows, the tray,
// other services' chats, cameras and shared screens in a call. `data-phone` on <html> is for the styles.
import { PHONE, setPhoneAway } from "./system";
import { setPhoneView } from "./layout";

export { PHONE };

/** What "Back" does, from the top layer down: close what lies over the page, then go back a pane. False: nothing left, Farder steps aside. */
export type BackStep = "press-escape" | "close-dialog" | "thread" | "stay" | "settings-list" | "chat" | "list" | "close-picker" | "leave";
export function backStep(at: { menu: boolean; dialog: "closable" | "must-answer" | null; settingsPage: boolean; thread: boolean; view: string | undefined; picking?: boolean }): BackStep {
  if (at.menu) return "press-escape";
  if (at.settingsPage) return "settings-list";
  if (at.dialog) return at.dialog === "closable" ? "close-dialog" : "stay";
  if (at.view === "members") return "chat";
  if (at.thread && at.view === "chat") return "thread";
  return at.view === "chat" ? "list" : at.picking ? "close-picker" : "leave";
}

const seen = (e: HTMLElement) => e.getClientRects().length > 0;
let tried: HTMLElement | null = null;
/** A menu, picker or card: whatever lies over the page without being a dialog or a notice. They have no class in common, so by where they are. */
function topMenu(): HTMLElement | null {
  const all = [...document.querySelectorAll<HTMLElement>("body *")].filter((e) => {
    const c = getComputedStyle(e);
    return (c.position === "fixed" || c.position === "absolute") && Number(c.zIndex) >= 50 && c.pointerEvents !== "none" && seen(e) && !e.matches(".modal-overlay, .toast-container") && !e.closest(".toast-container");
  });
  const top = all[all.length - 1] ?? null, dialog = document.querySelector(".modal-overlay");
  // One that did not close the last time does not hold up Back for ever.
  return top === tried || (dialog && top && !dialog.contains(top) && !(top.compareDocumentPosition(dialog) & Node.DOCUMENT_POSITION_PRECEDING)) ? null : top;
}

function goBack(): boolean {
  const last = (s: string) => { const all = [...document.querySelectorAll<HTMLElement>(s)].filter(seen); return all[all.length - 1] ?? null; };
  const menu = topMenu(), thread = last(".thread-back-btn");
  const dialog = last(".modal-overlay"), cross = dialog?.querySelector<HTMLElement>(".modal-close"), page = dialog?.querySelector<HTMLElement>(".settings-layout[data-page]");
  const step = backStep({ menu: !!menu, dialog: !dialog ? null : cross ? "closable" : "must-answer", settingsPage: !!page, thread: !!thread, picking: !!last(".compact-list[data-picking]"), view: document.documentElement.dataset.phoneView });
  if (step === "leave") return false;
  tried = step === "press-escape" ? menu : null;
  if (step === "press-escape") {
    // Many have a clear sheet behind them that a tap closes; the others listen for Escape or for a press beside them.
    const q = menu!.parentElement, sheet = [menu!, ...(q ? Array.from(q.children) as HTMLElement[] : [])].find((x) => {
      const c = getComputedStyle(x), r = x.getBoundingClientRect(); return c.position === "fixed" && Number(c.zIndex) >= 50 && c.pointerEvents !== "none" && r.width >= innerWidth / 2 && r.left <= 0 && r.top <= 0 && c.inset === "0px";
    });
    if (sheet) sheet.click();
    else {
      (document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true }));
      if (menu!.isConnected) document.body.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    }
  }
  if (step === "close-dialog") cross!.click();
  if (step === "thread") thread!.click();
  if (step === "close-picker") last(".compact-list .server-name")!.click();
  if (step === "settings-list") delete page!.dataset.page;
  if (step === "chat" || step === "list") setPhoneView(step);
  return true;
}

type Native = { postMessage: (m: string) => void; onmessage?: (e: MessageEvent<string>) => void };
declare global { interface Window { farderPhone?: Native; __farderBack?: () => boolean; __farderAway?: (yes: boolean) => void; __farderLink?: (url: string) => void } }

/** The colour behind the clock and the bar at the bottom is Farder's own, in every skin. */
function paintBars(): void {
  const probe = document.querySelector(".server-header, .channel-header, .connect-dialog-titlebar") ?? document.body;
  const c = getComputedStyle(probe).backgroundColor, n = c.match(/[\d.]+/g)?.map(Number) ?? [];
  const pick = n.length >= 3 && (n[3] ?? 1) > 0.5 ? n : (getComputedStyle(document.documentElement).getPropertyValue("--xp-sidebar-dark").match(/^\s*#([0-9a-f]{6})/i)?.[1].match(/../g) ?? []).map((h) => parseInt(h, 16));
  if (pick.length >= 3) window.farderPhone?.postMessage(JSON.stringify({ bars: pick.slice(0, 3).map(Math.round) }));
}

export function initPhone(onLink: (url: string) => void): void {
  if (!PHONE) return;
  window.__farderBack = goBack;
  window.__farderAway = setPhoneAway;
  window.__farderLink = onLink;
  window.farderPhone?.postMessage(JSON.stringify({ ready: true }));
  paintBars(); setInterval(paintBars, 1500);
}

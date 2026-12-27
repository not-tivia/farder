import * as api from "./tauri-bridge";
import { LAYOUT_CSS, applyLayout, getLayout, setEverything, setLayout, type Layout } from "./layout";

/** Asks an open settings dialog to close: in messenger mode the window it is in goes away. */
export const CLOSE_SETTINGS = "farder:close-settings";

/** Switch layout: remember it, redraw, and resize the window to suit. */
export function changeLayout(l: Layout): void {
  const was = getLayout();
  setEverything(false);
  setLayout(l);
  api.setWindowLayout(l === "messenger" ? "panel" : l).catch((e) => console.warn("[layout] could not resize the window:", e));
  if ((was === "messenger") === (l === "messenger")) return;
  if (l === "messenger") window.dispatchEvent(new CustomEvent(CLOSE_SETTINGS));
  api.setMessenger(l === "messenger").catch((e) => console.warn("[layout] could not switch the windows:", e));
}

/** Called once at startup: injects the stylesheet and applies the saved choice. */
export function initLayout(): void {
  if (!document.getElementById("layout-css")) {
    const style = document.createElement("style");
    style.id = "layout-css";
    style.textContent = LAYOUT_CSS;
    document.head.appendChild(style);
  }
  const l = getLayout();
  applyLayout(l);
  // The window always starts at its default size, so a saved small layout has to
  // shrink it again (and lower the minimum size) on every launch.
  if (l !== "full") api.setWindowLayout(l === "messenger" ? "panel" : l).catch(() => {});
}

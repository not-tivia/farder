import { listen } from "@tauri-apps/api/event";
import { getActiveTheme } from "./tauri-bridge";

/** A small window (buddy list, chat, pop-up, edge strip) wears the skin of the main one, also when that changes while it is open. */
export function followTheme(): void {
  const wear = async () => {
    const { id, css } = await getActiveTheme();
    const style = document.getElementById("active-theme");
    if (style) style.textContent = css;
    document.documentElement.dataset.theme = id;
  };
  // Once more when listening began: it may have changed between the page's start and then.
  listen("theme:changed", () => void wear().catch((e) => console.error("[theme]", e))).then(wear).catch((e) => console.error("[theme]", e));
}

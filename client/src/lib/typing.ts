import { invoke } from "@tauri-apps/api/core";

/** Tells the voice keys when this window's cursor is in a text box: a letter typed there is not the talk key. */
export function watchTyping(): void {
  let was = false;
  const look = () => {
    const a = document.activeElement as HTMLElement | null;
    const on = document.hasFocus() && !!a && (a.isContentEditable || a.tagName === "TEXTAREA"
      || (a.tagName === "INPUT" && !/^(button|checkbox|color|file|image|radio|range|reset|submit)$/.test((a as HTMLInputElement).type)));
    if (on === was) return;
    was = on;
    void invoke("voice_typing", { on }).catch(() => {});
  };
  for (const e of ["focusin", "focusout", "focus", "blur"]) window.addEventListener(e, () => window.setTimeout(look, 0));
  // A window that closes while it had the cursor must not keep the keys from working.
  window.addEventListener("pagehide", () => { if (was) void invoke("voice_typing", { on: false }).catch(() => {}); });
  look();
}

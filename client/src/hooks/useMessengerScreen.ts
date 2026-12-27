import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import * as api from "../lib/tauri-bridge";
import { getLayout, setEverything } from "../lib/layout";
import { MESSENGER_SHOW_EVENT, parseScreen, type MessengerScreen } from "../lib/buddy";

/** Messenger mode: which of its screens the main window shows. The buddy list asks for one, Rust says "nothing" when the window
 *  was closed. Lives above everything that can be redrawn, so that a click in the list is never lost. */
export function useMessengerScreen(): [MessengerScreen, (s: MessengerScreen) => void] {
  const [screen, setScreen] = useState<MessengerScreen>("nothing");
  const go = useCallback((s: MessengerScreen) => {
    if (getLayout() !== "messenger") return;
    setScreen(s);
    setEverything(s === "everything");
    if (s === "nothing") { api.showMainWindow(false).catch(() => {}); return; }
    // The size first, so that it does not change before somebody's eyes.
    api.setWindowLayout(s === "everything" ? "full" : "panel").catch(() => {}).then(() => api.showMainWindow(true)).catch((e) => console.warn("[messenger] could not show the window:", e));
  }, []);
  useEffect(() => {
    const un = listen(MESSENGER_SHOW_EVENT, (e) => { const s = parseScreen(e.payload); if (s) go(s); });
    return () => { un.then((u) => u()); };
  }, [go]);
  return [screen, go];
}

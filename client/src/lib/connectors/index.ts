// The one hub of the main window, and which connectors are switched on.

import { listen } from "@tauri-apps/api/event";
import * as api from "../tauri-bridge";
import { createHub } from "./hub";
import { createSignalConnector } from "./signal";
import { createTestConnector } from "./testConnector";

export { isExternal } from "./hub";
export const connectorHub = createHub();

const TEST_KEY = "farder.connectors.test";

export function testConnectorEnabled(): boolean {
  try { return localStorage.getItem(TEST_KEY) === "1"; } catch { return false; }
}

export function setTestConnectorEnabled(on: boolean): void {
  try { localStorage.setItem(TEST_KEY, on ? "1" : "0"); } catch { /* lasts until the app closes */ }
  if (on) connectorHub.add(createTestConnector());
  else connectorHub.remove("test");
}

/** Signal's chats live in Rust (signal.rs); this shows them while it is switched on. Called once, by the main window. */
export function startSignal(): () => void {
  let on = false;
  const connector = createSignalConnector();
  const look = () => api.signalState().then((s) => {
    if (s.enabled === on) return;
    on = s.enabled;
    if (on) connectorHub.add(connector); else connectorHub.remove(connector.id);
  }).catch((e) => console.warn("[signal] could not read its state:", e));
  const un = [
    listen("signal:changed", () => void look()),
    // A click on a pop-up about a Signal message.
    listen<string | null>("signal:open", (e) => {
      const at = e.payload ? connectorHub.locate(connector.id, e.payload) : null;
      if (at) api.chatOpen(at.serverId, at.channelId, at.title).catch((err) => console.warn("[signal] could not open the chat:", err));
    }),
  ];
  void look();
  return () => { un.forEach((u) => void u.then((f) => f())); };
}

if (testConnectorEnabled()) connectorHub.add(createTestConnector());

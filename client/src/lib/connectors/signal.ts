// Signal's chats, as signal.rs keeps them. Nothing is kept here but a copy for drawing.

import { listen } from "@tauri-apps/api/event";
import * as api from "../tauri-bridge";
import type { Connector, ExternalChat } from "./types";

export function createSignalConnector(): Connector {
  let chats: ExternalChat[] = [];
  return {
    id: "signal",
    name: "Signal",
    chats: () => chats,
    send: (chatId, text) => api.signalSend(chatId, text),
    markRead: (chatId, messageId) => { api.signalRead(chatId, messageId).catch((e) => console.warn("[signal] could not mark as read:", e)); },
    start(onChange) {
      let over = false;
      const read = () => api.signalChats().then((c) => { if (!over) { chats = c; onChange(); } }).catch((e) => console.warn("[signal] could not read the chats:", e));
      const un = listen("signal:changed", () => void read());
      void read();
      return () => { over = true; chats = []; void un.then((u) => u()); };
    },
  };
}

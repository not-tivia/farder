// A pretend service with one chat that answers back. It exists to exercise the
// whole path (buddy list -> chat window -> send -> reply) without any account
// or network.

import type { Connector, ExternalChat } from "./types";

export function createTestConnector(replyDelayMs = 800): Connector {
  let nextId = 1;
  let changed: () => void = () => {};
  const timers = new Set<ReturnType<typeof setTimeout>>();
  const chat: ExternalChat = { id: "echo", title: "Echo Bot", messages: [] };

  function add(mine: boolean, text: string) {
    chat.messages.push({ id: nextId++, author: mine ? "You" : chat.title, mine, time: Math.floor(Date.now() / 1000), text });
    changed();
  }

  return {
    id: "test",
    name: "Test",
    chats: () => [chat],
    async send(chatId, text) {
      if (chatId !== chat.id) throw new Error("No such chat.");
      add(true, text);
      const t = setTimeout(() => { timers.delete(t); add(false, `You said: ${text}`); }, replyDelayMs);
      timers.add(t);
    },
    start(onChange) {
      changed = onChange;
      if (chat.messages.length === 0) add(false, "Hi! I'm a test chat. Send me something.");
      return () => {
        changed = () => {};
        timers.forEach(clearTimeout);
        timers.clear();
      };
    },
  };
}

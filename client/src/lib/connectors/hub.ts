// Holds the running connectors and presents their chats in the shapes the buddy
// list and chat windows already draw. An outside chat is addressed like a Farder
// one, by (server id, channel id): the server id is "ext:<connector>" and the
// channel id is a number handed out here.

import type { BuddyEntry, ChatState } from "../buddy";
import { CHAT_HISTORY, UNREAD_CAP } from "../buddy";
import { cleanReplyText, MAX_REPLY_CHARS } from "../quickReply";
import type { Connector, ExternalChat } from "./types";

const PREFIX = "ext:";

export const isExternal = (serverId: unknown): serverId is string =>
  typeof serverId === "string" && serverId.startsWith(PREFIX);

export function createHub() {
  const running = new Map<string, { connector: Connector; stop: () => void }>();
  const numbers = new Map<string, number>(); // "<server id>\n<chat id>" -> channel id
  const read = new Map<string, number>(); // same key -> last read message id
  const listeners = new Set<() => void>();
  const notify = () => listeners.forEach((l) => l());

  const key = (serverId: string, chatId: string) => `${serverId}\n${chatId}`;
  function channelId(serverId: string, chatId: string): number {
    const k = key(serverId, chatId);
    let n = numbers.get(k);
    if (n === undefined) { n = numbers.size + 1; numbers.set(k, n); }
    return n;
  }

  function find(serverId: string, channel: number): { connector: Connector; chat: ExternalChat } | null {
    const r = running.get(serverId);
    if (!r) return null;
    const chat = r.connector.chats().find((c) => channelId(serverId, c.id) === channel);
    return chat ? { connector: r.connector, chat } : null;
  }

  const seenOf = (serverId: string, chat: ExternalChat) => Math.max(read.get(key(serverId, chat.id)) ?? 0, chat.read ?? 0);

  return {
    add(connector: Connector): void {
      const serverId = PREFIX + connector.id;
      if (running.has(serverId)) return;
      const entry = { connector, stop: () => {} };
      running.set(serverId, entry);
      entry.stop = connector.start(notify);
      notify();
    },

    remove(connectorId: string): void {
      const serverId = PREFIX + connectorId;
      const r = running.get(serverId);
      if (!r) return;
      r.stop();
      running.delete(serverId);
      // A connector that is started again numbers its messages afresh: an old mark would hide the new ones.
      for (const k of [...read.keys()]) if (k.startsWith(`${serverId}\n`)) read.delete(k);
      notify();
    },

    onChange(listener: () => void): () => void {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },

    /** Buddy list rows, the one who wrote last on top. */
    buddyEntries(): BuddyEntry[] {
      const rows: (BuddyEntry & { last: number })[] = [];
      for (const [serverId, { connector }] of running) {
        for (const chat of connector.chats()) {
          const seen = seenOf(serverId, chat);
          rows.push({
            server_id: serverId,
            channel_id: channelId(serverId, chat.id),
            label: `${chat.title} (${connector.name})`,
            kind: "person",
            server_name: connector.name,
            unread: Math.min(chat.messages.filter((m) => !m.mine && m.id > seen).length, UNREAD_CAP),
            encrypted: false,
            ...(chat.quiet ? { hidden: true } : {}),
            last: chat.last ?? chat.messages[chat.messages.length - 1]?.time ?? 0,
          });
        }
      }
      rows.sort((a, b) => b.last - a.last);
      return rows.map(({ last: _l, ...e }) => e);
    },

    /** How to open this chat's window: its place in the list and its title. */
    locate(connectorId: string, chatId: string): { serverId: string; channelId: number; title: string } | null {
      const serverId = PREFIX + connectorId;
      const r = running.get(serverId), chat = r?.connector.chats().find((c) => c.id === chatId);
      return r && chat ? { serverId, channelId: channelId(serverId, chatId), title: `${chat.title} (${r.connector.name})` } : null;
    },

    chatState(serverId: string, channel: number): ChatState | null {
      const f = find(serverId, channel);
      if (!f) return null;
      const lines = f.chat.messages.slice(-CHAT_HISTORY).map((m) => ({ ...m }));
      return {
        server_id: serverId,
        channel_id: channel,
        title: `${f.chat.title} (${f.connector.name})`,
        kind: "person",
        can_send: true,
        reason: null,
        notice: `${f.connector.name} chat: not protected by Farder's end-to-end encryption.`,
        lines,
        last_id: lines.reduce((m, x) => Math.max(m, x.id), 0),
      };
    },

    markRead(serverId: string, channel: number, lastId: number): void {
      const f = find(serverId, channel);
      if (!f) return;
      const k = key(serverId, f.chat.id);
      if (lastId <= seenOf(serverId, f.chat)) return;
      read.set(k, lastId);
      f.connector.markRead?.(f.chat.id, lastId);
      notify();
    },

    /** Send a line typed in a chat window. The request is from another window: check it. */
    async send(serverId: string, channel: number, raw: unknown): Promise<void> {
      if (typeof raw !== "string") throw new Error("Bad request.");
      const text = cleanReplyText(raw);
      if (!text) throw new Error("Nothing to send.");
      if (Array.from(text).length > MAX_REPLY_CHARS) throw new Error(`Too long (at most ${MAX_REPLY_CHARS} characters).`);
      const f = find(serverId, channel);
      if (!f) throw new Error("That chat is not available any more.");
      await f.connector.send(f.chat.id, text);
    },
  };
}

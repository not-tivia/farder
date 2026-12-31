// Which messages are told about (a pop-up, the strip, a sound), without the window. Also what is muted and what is pinned:
// both are kept with the notification settings, for each person of this computer (docs/modules/notify-popup.md).

import type { NotificationPrefs } from "./tauri-bridge";

export const markKey = (serverId: string, channelId: number): string => `${serverId}/${channelId}`;

type Marks = Pick<NotificationPrefs, "mutedChannels" | "pinnedChannels">;
export const isMuted = (p: Marks | null, serverId: string, channelId: number): boolean => !!p?.mutedChannels?.includes(markKey(serverId, channelId));
export const isPinned = (p: Marks | null, serverId: string, channelId: number): boolean => !!p?.pinnedChannels?.includes(markKey(serverId, channelId));

export function withMark<P extends Marks>(p: P, what: "mute" | "pin", key: string, on: boolean): P {
  const field = what === "mute" ? "mutedChannels" : "pinnedChannels", rest = (p[field] ?? []).filter((k) => k !== key);
  return { ...p, [field]: on ? [...rest, key] : rest };
}

/** The pinned ones first, in the order they were pinned; the others as they were. */
export function splitPinned<T>(items: T[], keyOf: (x: T) => string, p: Marks | null): { pinned: T[]; rest: T[] } {
  const at = new Map((p?.pinnedChannels ?? []).map((k, i) => [k, i]));
  const pinned = items.filter((x) => at.has(keyOf(x))).sort((a, b) => at.get(keyOf(a))! - at.get(keyOf(b))!);
  return { pinned, rest: items.filter((x) => !at.has(keyOf(x))) };
}

export interface Arrived { serverId: string; channelId: number; author: string; content: string; isDm: boolean }

export function shouldNotify(m: Arrived, p: NotificationPrefs): boolean {
  if (p.mutedUsers.includes(m.author) || isMuted(p, m.serverId, m.channelId)) return false;
  const mode = p.servers[m.serverId]?.mode ?? "all";
  if (mode === "none") return false;
  // "Mentions only" is about a server's channels: a private message is always meant for you.
  if (m.isDm) return p.dmNotifications === "all" || (p.dmNotifications === "specific" && p.dmAllowedUsers.includes(m.author));
  if (mode === "all") return true;
  const lower = m.content.toLowerCase();
  return p.keywords.some((k) => lower.includes(k.toLowerCase())) || (p.mentionNotifications && m.content.includes("@"));
}

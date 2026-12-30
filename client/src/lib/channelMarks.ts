import { useSyncExternalStore } from "react";
import { emit } from "@tauri-apps/api/event";
import { listen } from "./events";
import * as api from "./tauri-bridge";
import type { NotificationPrefs } from "./tauri-bridge";
import { markKey, withMark } from "./notifyRules";

// The notification settings as every window of Farder knows them. Whoever changes them says so, and all read them again.

const CHANGED = "notification-prefs-changed";
let prefs: NotificationPrefs | null = null;
const told = new Set<() => void>();

const read = () => api.getNotificationPrefs().then((p) => { prefs = p; told.forEach((f) => f()); }).catch(() => {});
void read();
void listen(CHANGED, () => void read()).catch(() => {});

export const getPrefs = (): NotificationPrefs | null => prefs;
export function onPrefs(f: () => void): () => void { told.add(f); return () => { told.delete(f); }; }
export const usePrefs = (): NotificationPrefs | null => useSyncExternalStore(onPrefs, getPrefs);

/** One change after the other: two at once would both start from the same file, and the first would be lost. */
let turn: Promise<unknown> = Promise.resolve();
export function changePrefs(change: (p: NotificationPrefs) => NotificationPrefs): Promise<NotificationPrefs> {
  const mine = turn.then(() => changeNow(change));
  turn = mine.catch(() => {});
  return mine;
}

async function changeNow(change: (p: NotificationPrefs) => NotificationPrefs): Promise<NotificationPrefs> {
  // From the file, not from memory: another window may have changed something else.
  const next = change(await api.getNotificationPrefs());
  await api.saveNotificationPrefs(next);
  prefs = next; told.forEach((f) => f());
  await emit(CHANGED).catch(() => {});
  return next;
}

export const setMark = (what: "mute" | "pin", serverId: string, channelId: number, on: boolean) => changePrefs((p) => withMark(p, what, markKey(serverId, channelId), on));

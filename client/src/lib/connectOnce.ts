import * as api from "./tauri-bridge";
import type { ConnectResult } from "./types";

const underWay = new Map<string, Promise<ConnectResult>>();

/** Connects to a server that is already in the list. While an attempt is under way, everybody who asks gets that same
 *  one: a second connection next to the first would later report the first one's end as "connection lost". */
export function connectOnce(serverId: string): Promise<ConnectResult> {
  const now = underWay.get(serverId);
  if (now) return now;
  const attempt = api.connectServer(serverId).finally(() => underWay.delete(serverId));
  underWay.set(serverId, attempt);
  return attempt;
}

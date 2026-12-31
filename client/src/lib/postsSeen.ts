import { type Seen, withSeen } from "./forum";

// Which posts of a forum were read, on this computer only.
const key = (serverId: string, channelId: number) => `farder:posts:${serverId}:${channelId}`;

export function postsSeen(serverId: string, channelId: number): Seen {
  try {
    const kept = JSON.parse(localStorage.getItem(key(serverId, channelId)) ?? "null") as Seen | null;
    if (kept && typeof kept.since === "number" && kept.posts) return kept;
  } catch { /* unreadable: start again */ }
  // The first look: what is there already is not news.
  const fresh: Seen = { since: Math.floor(Date.now() / 1000), posts: {} };
  localStorage.setItem(key(serverId, channelId), JSON.stringify(fresh));
  return fresh;
}

export const seePost = (serverId: string, channelId: number, thread: number, at: number) =>
  localStorage.setItem(key(serverId, channelId), JSON.stringify(withSeen(postsSeen(serverId, channelId), thread, at)));

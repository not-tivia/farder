import { wordsOf } from "./replies";
import type { MessageInfo, PostInfo } from "./types";
import { hideSpoilers } from "./spoiler";

/** The first line of a post is its title (`forums.rs::title`), what follows is shown under it. Covered words stay covered in a list. */
export function postParts(m: Pick<MessageInfo, "content" | "attachments">): { title: string; rest: string } {
  const lines = hideSpoilers(wordsOf(m.content)).split("\n").map((l) => l.trim()).filter(Boolean);
  return { title: (lines[0] ?? m.attachments[0]?.name ?? "Post").slice(0, 100), rest: lines.slice(1).join(" ").slice(0, 200) };
}

/** What a new post sends: the title on a line of its own. */
export const postText = (title: string, text: string) => [title.replace(/\s+/g, " ").trim(), text].filter(Boolean).join("\n");

export const answersText = (n: number | null | undefined) => !n ? "no answers yet" : n === 1 ? "1 answer" : `${n} answers`;

/** Seconds in, words out. */
export function sinceText(at: number, now: number): string {
  const s = Math.max(0, now - at), of = (n: number, what: string) => `${n} ${what}${n === 1 ? "" : "s"} ago`;
  if (s < 60) return "just now";
  if (s < 3600) return of(Math.floor(s / 60), "minute");
  if (s < 86_400) return of(Math.floor(s / 3600), "hour");
  if (s < 86_400 * 60) return of(Math.floor(s / 86_400), "day");
  return new Date(at * 1000).toLocaleDateString();
}

/** When each post was read up to, and since when this forum is read at all. */
export interface Seen { since: number; posts: Record<number, number> }

export const isNewSince = (seen: Seen, p: Pick<PostInfo, "last_at" | "message">) => p.last_at > (seen.posts[p.message.thread_id ?? -1] ?? seen.since);

/** A long list forgets what was read longest ago: `since` moves up to it, so nothing old turns new again. */
export function withSeen(seen: Seen, thread: number, at: number, most = 300): Seen {
  const posts = { ...seen.posts, [thread]: Math.max(at, seen.posts[thread] ?? 0) };
  const all = Object.entries(posts).sort((a, b) => b[1] - a[1]);
  if (all.length <= most) return { since: seen.since, posts };
  return { since: Math.max(seen.since, all[most][1]), posts: Object.fromEntries(all.slice(0, most)) };
}

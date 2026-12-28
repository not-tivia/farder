import type { ServerCopy } from "./tauri-bridge";

const size = (bytes: number) => (bytes < 1_000_000 ? `${Math.max(1, Math.round(bytes / 1000))} KB` : `${(bytes / 1_000_000).toFixed(1)} MB`);

function ago(secs: number): string {
  if (secs < 90) return "just now";
  if (secs < 5400) return `${Math.round(secs / 60)} minutes ago`;
  if (secs < 129_600) return `${Math.round(secs / 3600)} hours ago`;
  return `${Math.round(secs / 86_400)} days ago`;
}

/** "2.4 MB, saved 10 minutes ago" for a list. `now` in seconds. */
export const describeSaved = (c: NonNullable<ServerCopy["copy"]>, now: number) => `${size(c.size)}, saved ${ago(now - c.taken_at)}`;

/** What the switch "Keep a copy of this server" says about the copy, in one line. `now` in seconds. */
export function describeCopy(v: ServerCopy, now: number): { text: string; problem: string | null } {
  const files = v.copy && v.copy.files > 0 ? ` and ${v.copy.files_here} of ${v.copy.files} files` : "";
  const saved = v.copy ? `Last copy: ${ago(now - v.copy.taken_at)} (messages ${size(v.copy.size)}${files}).` : "";
  if (v.progress !== null) return { text: `Saving a copy: ${Math.round(v.progress * 100)}%`, problem: null };
  if (!v.on) return { text: saved && `${saved} It is not refreshed any more.`, problem: null };
  if (!v.supported) return { text: `${saved} It is refreshed when the host is back.`.trim(), problem: null };
  if (!v.allowed) {
    const why = v.asked ? "Waiting for the owner to say yes." : "The owner does not allow you to keep a copy. Switch this off and on to ask again.";
    return { text: `${why} ${saved}`.trim(), problem: null };
  }
  return { text: saved || "The first copy is about to be saved.", problem: v.error && `The last try did not work: ${v.error}` };
}

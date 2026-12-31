import type { MessageInfo } from "./types";

/** The loaded messages, brought up to date with a newer page of the same channel: reactions, pins, edits, and without the ones that are gone.
 *  The page is the newest one of the channel: about older messages it says nothing, so they stay. `keep`: arrived while it was on its way.
 *  The same list back: nothing was different. */
export function refreshed(existing: MessageInfo[], page: MessageInfo[], keep: number[] = []): MessageInfo[] {
  const now = new Map(page.map((m) => [m.id, m])), from = page.length ? Math.min(...page.map((m) => m.id)) : 0;
  let different = false;
  const out: MessageInfo[] = [];
  for (const m of existing) {
    const p = now.get(m.id);
    if (!p) {
      if (m.id < from || keep.includes(m.id)) out.push(m); else different = true;
      continue;
    }
    const edited = (p.edited_at ?? null) !== (m.edited_at ?? null) || p.content !== m.content;
    if (!edited && p.pinned === m.pinned && p.thread_id === m.thread_id && p.thread_message_count === m.thread_message_count
      && JSON.stringify(p.reactions) === JSON.stringify(m.reactions)) { out.push(m); continue; }
    different = true;
    out.push({ ...m, content: p.content, edited_at: p.edited_at, sealed: p.sealed, garble: p.garble, pinned: p.pinned, thread_id: p.thread_id, thread_message_count: p.thread_message_count, reactions: p.reactions });
  }
  return different ? out : existing;
}

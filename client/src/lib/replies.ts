// A reply to several messages (docs/modules/forwarding.md). The first one is what every reply has, `reply_to`. The others are lines at the start of
// the text, `U+21AA Bob (#12)`: ordinary text, so it works in locked chats too, and an older app shows them as words.
import type { MessageInfo } from "./types";

export const MOST_ALSO = 5;
const LINE = /^\u21aa [^\n]{1,64} \(#(\d{1,15})\)(?:\n|$)/;

export function withReplies(also: readonly { id: number; name: string }[], text: string): string {
  const name = (s: string) => Array.from(s).filter((c) => !/[\p{Cc}\p{Cf}@|]/u.test(c)).join("").trim().slice(0, 60) || "somebody";
  return also.slice(0, MOST_ALSO).map((a) => `\u21aa ${name(a.name)} (#${a.id})\n`).join("") + text;
}

/** `also`: the other messages it answers. `head`: the lines that say so, as they were. */
export function splitReplies(content: string): { also: number[]; head: string; text: string } {
  const also: number[] = [];
  let text = content;
  for (let m = LINE.exec(text); m && also.length < MOST_ALSO; m = LINE.exec(text)) { also.push(Number(m[1])); text = text.slice(m[0].length); }
  return { also, head: content.slice(0, content.length - text.length), text };
}

/** What a message says, without those lines. */
export const wordsOf = (content: string) => splitReplies(content).text;

/** The messages a new reply answers: another one is added at the end, one that is there already is taken out. */
export function togglePicked(all: readonly MessageInfo[], m: MessageInfo): MessageInfo[] {
  if (all.some((x) => x.id === m.id)) return all.filter((x) => x.id !== m.id);
  return all.length > MOST_ALSO ? [...all] : [...all, m];
}

// Spoilers (docs/modules/spoilers.md): words between two pairs of bars, ||like this||, are covered until a click. The mark ||picture|| covers the
// message's pictures and files. All of it is ordinary text, so it works in locked channels and private chats, and older apps show the bars.

export const FILES_MARK = "||picture||";
const SPOILER = /\|\|([\s\S]+?)\|\|/g;

export interface Part { text: string; covered: boolean }

export function spoilerParts(text: string): Part[] {
  const out: Part[] = [];
  let at = 0;
  for (const m of text.matchAll(SPOILER)) {
    if (!m[1].trim()) continue;
    if (m.index > at) out.push({ text: text.slice(at, m.index), covered: false });
    out.push({ text: m[1], covered: true });
    at = m.index + m[0].length;
  }
  if (at < text.length) out.push({ text: text.slice(at), covered: false });
  return out;
}

/** For places where nothing can be clicked open: pop-ups, replies, the search, link previews. What a covered picture shows is covered too. */
export const hideSpoilers = (text: string): string => spoilerParts(coversFiles(text) ? pictureWords(withoutFilesMark(text)).text : text).map((p) => (p.covered ? "(spoiler)" : p.text)).join("");

/** Only as the last line: the same thing in the middle of a text is the word "picture", covered. */
export const coversFiles = (text: string): boolean => text === FILES_MARK || text.endsWith(`\n${FILES_MARK}`);
/** The words for the reader. Bars around nothing go too: there was the link of a picture that came along as a file. */
export const withoutFilesMark = (text: string): string =>
  (coversFiles(text) ? text.slice(0, -FILES_MARK.length).replace(/(^|\s)\|\|\s*\|\|(?=\s|$)/g, "$1").trim() : text);

/** Before sending: the mark for the files goes at the end. A link to a picture inside a spoiler becomes a picture of the message, which is then covered too. */
export function markFiles(text: string, spoiler: boolean, pictureLink: RegExp): string {
  const linked = spoilerParts(text).some((p) => p.covered && p.text.search(pictureLink) >= 0);
  return (spoiler || linked) && !coversFiles(text) ? (text ? `${text}\n${FILES_MARK}` : FILES_MARK) : text;
}

// What a picture shows, in words, for whoever cannot see it: the last line (before the mark for the files), ordinary text too. Whoever has an app
// that does not know it reads the line.
const SHOWS = /(?:^|\n)\(picture shows: ([^\n]+)\)$/;
export const MOST_PICTURE_WORDS = 300;

export function withPictureWords(text: string, shows: string): string {
  const line = shows.replace(/\s+/g, " ").replace(/\|\|/g, "").trim().slice(0, MOST_PICTURE_WORDS);
  return line ? `${text ? `${text}\n` : ""}(picture shows: ${line})` : text;
}

/** The line taken apart from the rest. Give it the words without the mark for the files. */
export function pictureWords(text: string): { shows: string | null; text: string } {
  const m = SHOWS.exec(text);
  return m ? { shows: m[1], text: text.slice(0, m.index) } : { shows: null, text };
}

/** What is selected becomes a spoiler; one that already is, stops being one. */
export function toggleSpoiler(text: string, from: number, to: number): string {
  const inside = text.slice(from, to), before = text.slice(0, from), after = text.slice(to);
  if (before.endsWith("||") && after.startsWith("||")) return before.slice(0, -2) + inside + after.slice(2);
  if (inside.length > 4 && inside.startsWith("||") && inside.endsWith("||")) return before + inside.slice(2, -2) + after;
  return `${before}||${inside}||${after}`;
}

// How a message looks (docs/modules/text-format.md): **bold**, *slanted*, __underlined__, ~~struck~~, `code`, ```blocks```, # headings, > quotes, - lists,
// ||covered|| and links. What is sent is what was typed, so it works in locked chats, and an older app shows the signs.
import { hideSpoilers, spoilerParts } from "./spoiler";

export type Node =
  | { kind: "text" | "code" | "link"; text: string }
  | { kind: "block"; text: string; lang: string }
  | { kind: "bold" | "slanted" | "under" | "struck" | "covered" | "quote" | "item"; inside: Node[] }
  | { kind: "head"; level: number; inside: Node[] };

// What is taken out first, whichever comes first, because nothing inside is a sign: code, covered words (which are looked at by themselves), addresses, and
// a sign with \ before it.
const WHOLE = /```([\s\S]*?[^\s`][\s\S]*?)```|(\|\|[\s\S]+?\|\|)|`([^`\n]+)`|((?:https?|farder):\/\/[^\s<>"'`|\0]+)|\\([*~`|>#])/gi;
const PAIRS: [Extract<Node, { inside: Node[] }>["kind"], RegExp][] = [
  ["bold", /\*\*(?=\S)([^\0]*?\S|[\s\S]*?\S)\*\*(?!\*)/],
  ["under", /(?<!\w)__(?=\S)([\s\S]*?\S)__(?![\w_])/],
  ["struck", /~~(?=\S)([\s\S]*?\S)~~(?!~)/],
  ["slanted", /(?<![\w*])\*(?![\s*])([^\n]*?[^\s*])\*(?![\w*])|(?<![\w\\])_(?![\s_])([^\n]*?[^\s_])_(?!\w)/],
];
/** Longer texts are shown as they are typed: nobody writes them by hand, and somebody could make one that takes long to look through. */
const LONGEST = 8000, DEEPEST = 6;

/** An address without what ends the sentence around it. */
function addressIn(s: string): string {
  let url = s;
  for (;;) {
    const cut = url.replace(/[.,;:!?*_~]+$/, "");
    const next = cut.endsWith(")") && cut.split(")").length > cut.split("(").length ? cut.slice(0, -1) : cut;
    if (next === url) return url;
    url = next;
  }
}

export function format(text: string, deep = 0): Node[] {
  if (!text) return [];
  if (text.length > LONGEST || deep > DEEPEST) return spoilerParts(text).map((p) => (p.covered ? { kind: "covered", inside: [{ kind: "text", text: p.text }] } : { kind: "text", text: p.text }));
  const wholes: Node[] = [];
  const keep = (n: Node) => `\0${wholes.push(n) - 1}\0`;
  const rest = text.replace(/\0/g, "").replace(WHOLE, (all, block?: string, covered?: string, code?: string, url?: string, sign?: string) => {
    if (block !== undefined) {
      const m = /^([\w+#.-]{1,20})\n([\s\S]*\S[\s\S]*)$/.exec(block);
      return keep({ kind: "block", lang: m ? m[1] : "", text: (m ? m[2] : block).replace(/^\n|\s+$/g, "") });
    }
    if (covered !== undefined) return covered.slice(2, -2).trim() ? keep({ kind: "covered", inside: format(covered.slice(2, -2), deep + 1) }) : keep({ kind: "text", text: covered });
    if (code !== undefined) return keep({ kind: "code", text: code });
    if (sign !== undefined) return keep({ kind: "text", text: sign });
    const at = addressIn(url!);
    // farder:// addresses become cards and buttons elsewhere, from the text.
    return keep(/^http/i.test(at) ? { kind: "link", text: at } : { kind: "text", text: at }) + all.slice(at.length);
  });

  function leaf(s: string): Node[] {
    return s.split(/(\0\d+\0)/).filter(Boolean).map((x): Node => (x[0] === "\0" ? wholes[Number(x.slice(1, -1))] : { kind: "text", text: x }));
  }
  function inline(s: string, d: number): Node[] {
    if (d > DEEPEST) return leaf(s);
    let first: { at: number; all: string; inside: string; kind: Node["kind"] } | null = null;
    for (const [kind, re] of PAIRS) {
      const m = re.exec(s);
      if (m && (!first || m.index < first.at)) first = { at: m.index, all: m[0], inside: m[1] ?? m[2], kind };
    }
    if (!first) return leaf(s);
    return [...leaf(s.slice(0, first.at)), { kind: first.kind, inside: inline(first.inside, d + 1) } as Node, ...inline(s.slice(first.at + first.all.length), d)];
  }

  const out: Node[] = [];
  let plain: string[] = [], quote: string[] = [];
  const flush = () => {
    if (plain.length) out.push(...inline(plain.join("\n"), 0));
    if (quote.length) out.push({ kind: "quote", inside: inline(quote.join("\n"), 0) });
    plain = []; quote = [];
  };
  for (const line of rest.split("\n")) {
    const q = /^> ?(.*)$/.exec(line), h = /^(#{1,3}) +(\S.*)$/.exec(line), li = /^ {0,6}[-*] +(\S.*)$/.exec(line);
    if (q && line !== ">") { if (plain.length) flush(); quote.push(q[1]); continue; }
    if (quote.length || h || li) flush();
    if (h) out.push({ kind: "head", level: h[1].length, inside: inline(h[2], 0) });
    else if (li) out.push({ kind: "item", inside: inline(li[1], 0) });
    else plain.push(line);
  }
  flush();
  // A block stands on lines of its own, so the line break beside it would be one too many.
  const block = (n?: Node) => !!n && ["block", "quote", "head", "item"].includes(n.kind);
  return out.flatMap((n, i): Node[] => {
    if (n.kind !== "text") return [n];
    let t = n.text;
    if (block(out[i - 1]) && out[i - 1].kind === "block") t = t.replace(/^\n/, "");
    if (out[i + 1]?.kind === "block") t = t.replace(/\n$/, "");
    return t ? [{ kind: "text", text: t }] : [];
  });
}

const flat = (nodes: Node[]): string => nodes.map((n) => {
  const s = "inside" in n ? flat(n.inside) : n.text;
  return n.kind === "head" || n.kind === "item" || n.kind === "quote" || n.kind === "block" ? `${s}\n` : s;
}).join("");
/** Only the words, for places that show one plain line: pop-ups, replies, the search, a thread's name, a screen reader. Covered ones stay covered. */
export const plainWords = (text: string): string => flat(format(hideSpoilers(text))).trim();

/** Puts a sign around what is selected, or takes it away again. `at`: what is selected then. */
export function toggleAround(text: string, from: number, to: number, sign: string): { text: string; at: [number, number] } {
  // Spaces at the ends stay outside: with them inside it is no sign.
  while (from < to && /\s/.test(text[from])) from++;
  while (to > from && /\s/.test(text[to - 1])) to--;
  const n = sign.length, inside = text.slice(from, to), before = text.slice(0, from), after = text.slice(to);
  // One star next to another belongs to bold.
  const alone = (s: string, end: boolean) => n > 1 || (end ? !s.startsWith(sign + sign) || s.startsWith(sign.repeat(3)) : !s.endsWith(sign + sign) || s.endsWith(sign.repeat(3)));
  if (before.endsWith(sign) && after.startsWith(sign) && alone(before, false) && alone(after, true)) return { text: before.slice(0, -n) + inside + after.slice(n), at: [from - n, to - n] };
  if (inside.length > 2 * n && inside.startsWith(sign) && inside.endsWith(sign) && alone(inside, true) && alone(inside, false)) return { text: before + inside.slice(n, -n) + after, at: [from, to - 2 * n] };
  return { text: before + sign + inside + sign + after, at: [from + n, to + n] };
}

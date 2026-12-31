// Made from client/src/lib/format.ts by scripts/build_guest_format.sh. Do not edit.

// src/lib/spoiler.ts
var FILES_MARK = "||picture||";
var SPOILER = /\|\|([\s\S]+?)\|\|/g;
function spoilerParts(text) {
  const out = [];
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
var hideSpoilers = (text) => spoilerParts(coversFiles(text) ? pictureWords(withoutFilesMark(text)).text : text).map((p) => p.covered ? "(spoiler)" : p.text).join("");
var coversFiles = (text) => text === FILES_MARK || text.endsWith(`
${FILES_MARK}`);
var withoutFilesMark = (text) => coversFiles(text) ? text.slice(0, -FILES_MARK.length).replace(/(^|\s)\|\|\s*\|\|(?=\s|$)/g, "$1").trim() : text;
var SHOWS = /(?:^|\n)\(picture shows: ([^\n]+)\)$/;
function pictureWords(text) {
  const m = SHOWS.exec(text);
  return m ? { shows: m[1], text: text.slice(0, m.index) } : { shows: null, text };
}

// src/lib/format.ts
var WHOLE = /```([\s\S]*?[^\s`][\s\S]*?)```|(\|\|[\s\S]+?\|\|)|`([^`\n]+)`|((?:https?|farder):\/\/[^\s<>"'`|\0]+)|\\([*~`|>#])/gi;
var PAIRS = [
  ["bold", /\*\*(?=\S)([^\0]*?\S|[\s\S]*?\S)\*\*(?!\*)/],
  ["under", /(?<!\w)__(?=\S)([\s\S]*?\S)__(?![\w_])/],
  ["struck", /~~(?=\S)([\s\S]*?\S)~~(?!~)/],
  ["slanted", /(?<![\w*])\*(?![\s*])([^\n]*?[^\s*])\*(?![\w*])|(?<![\w\\])_(?![\s_])([^\n]*?[^\s_])_(?!\w)/]
];
var LONGEST = 8e3;
var DEEPEST = 6;
function addressIn(s) {
  let url = s;
  for (; ; ) {
    const cut = url.replace(/[.,;:!?*_~]+$/, "");
    const next = cut.endsWith(")") && cut.split(")").length > cut.split("(").length ? cut.slice(0, -1) : cut;
    if (next === url) return url;
    url = next;
  }
}
function format(text, deep = 0) {
  if (!text) return [];
  if (text.length > LONGEST || deep > DEEPEST) return spoilerParts(text).map((p) => p.covered ? { kind: "covered", inside: [{ kind: "text", text: p.text }] } : { kind: "text", text: p.text });
  const wholes = [];
  const keep = (n) => `\0${wholes.push(n) - 1}\0`;
  const rest = text.replace(/\0/g, "").replace(WHOLE, (all, block2, covered, code, url, sign) => {
    if (block2 !== void 0) {
      const m = /^([\w+#.-]{1,20})\n([\s\S]*\S[\s\S]*)$/.exec(block2);
      return keep({ kind: "block", lang: m ? m[1] : "", text: (m ? m[2] : block2).replace(/^\n|\s+$/g, "") });
    }
    if (covered !== void 0) return covered.slice(2, -2).trim() ? keep({ kind: "covered", inside: format(covered.slice(2, -2), deep + 1) }) : keep({ kind: "text", text: covered });
    if (code !== void 0) return keep({ kind: "code", text: code });
    if (sign !== void 0) return keep({ kind: "text", text: sign });
    const at = addressIn(url);
    return keep(/^http/i.test(at) ? { kind: "link", text: at } : { kind: "text", text: at }) + all.slice(at.length);
  });
  function leaf(s) {
    return s.split(/(\0\d+\0)/).filter(Boolean).map((x) => x[0] === "\0" ? wholes[Number(x.slice(1, -1))] : { kind: "text", text: x });
  }
  function inline(s, d) {
    if (d > DEEPEST) return leaf(s);
    let first = null;
    for (const [kind, re] of PAIRS) {
      const m = re.exec(s);
      if (m && (!first || m.index < first.at)) first = { at: m.index, all: m[0], inside: m[1] ?? m[2], kind };
    }
    if (!first) return leaf(s);
    return [...leaf(s.slice(0, first.at)), { kind: first.kind, inside: inline(first.inside, d + 1) }, ...inline(s.slice(first.at + first.all.length), d)];
  }
  const out = [];
  let plain = [], quote = [];
  const flush = () => {
    if (plain.length) out.push(...inline(plain.join("\n"), 0));
    if (quote.length) out.push({ kind: "quote", inside: inline(quote.join("\n"), 0) });
    plain = [];
    quote = [];
  };
  for (const line of rest.split("\n")) {
    const q = /^> ?(.*)$/.exec(line), h = /^(#{1,3}) +(\S.*)$/.exec(line), li = /^ {0,6}[-*] +(\S.*)$/.exec(line);
    if (q && line !== ">") {
      if (plain.length) flush();
      quote.push(q[1]);
      continue;
    }
    if (quote.length || h || li) flush();
    if (h) out.push({ kind: "head", level: h[1].length, inside: inline(h[2], 0) });
    else if (li) out.push({ kind: "item", inside: inline(li[1], 0) });
    else plain.push(line);
  }
  flush();
  const block = (n) => !!n && ["block", "quote", "head", "item"].includes(n.kind);
  return out.flatMap((n, i) => {
    if (n.kind !== "text") return [n];
    let t = n.text;
    if (block(out[i - 1]) && out[i - 1].kind === "block") t = t.replace(/^\n/, "");
    if (out[i + 1]?.kind === "block") t = t.replace(/\n$/, "");
    return t ? [{ kind: "text", text: t }] : [];
  });
}
var flat = (nodes) => nodes.map((n) => {
  const s = "inside" in n ? flat(n.inside) : n.text;
  return n.kind === "head" || n.kind === "item" || n.kind === "quote" || n.kind === "block" ? `${s}
` : s;
}).join("");
var plainWords = (text) => flat(format(hideSpoilers(text))).trim();
function toggleAround(text, from, to, sign) {
  while (from < to && /\s/.test(text[from])) from++;
  while (to > from && /\s/.test(text[to - 1])) to--;
  const n = sign.length, inside = text.slice(from, to), before = text.slice(0, from), after = text.slice(to);
  const alone = (s, end) => n > 1 || (end ? !s.startsWith(sign + sign) || s.startsWith(sign.repeat(3)) : !s.endsWith(sign + sign) || s.endsWith(sign.repeat(3)));
  if (before.endsWith(sign) && after.startsWith(sign) && alone(before, false) && alone(after, true)) return { text: before.slice(0, -n) + inside + after.slice(n), at: [from - n, to - n] };
  if (inside.length > 2 * n && inside.startsWith(sign) && inside.endsWith(sign) && alone(inside, true) && alone(inside, false)) return { text: before + inside.slice(n, -n) + after, at: [from, to - 2 * n] };
  return { text: before + sign + inside + sign + after, at: [from + n, to + n] };
}
export {
  format,
  plainWords,
  toggleAround
};

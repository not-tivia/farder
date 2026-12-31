// How the text of a message looks. format.js is the app's own code (client/src/lib/format.ts, made by scripts/build_guest_format.sh).
// Only elements and text are made here, never HTML from a message.
// An older browser (iPhones before iOS 16.4) does not know a part of its patterns and refuses the whole file: there the text is shown as it was typed.
let format = (text) => [{ kind: "text", text }];
try { ({ format } = await import("./format.js")); } catch (e) { console.warn("no text formatting in this browser", e); }

const TAG = { bold: "strong", slanted: "i", under: "u", struck: "s", quote: "blockquote", item: "div", head: "div", code: "code", block: "pre" };

function draw(n) {
  if (n.kind === "text") return document.createTextNode(n.text);
  if (n.kind === "link") {
    const a = document.createElement("a");
    a.href = n.text; a.textContent = n.text; a.target = "_blank"; a.rel = "noopener noreferrer";
    a.title = a.href; // as the browser reads it: letters of another alphabet show
    return a;
  }
  if (n.kind === "covered") {
    const b = document.createElement("button"), open = () => { const s = document.createElement("span"); s.className = "uncovered"; s.append(...n.inside.map(draw)); b.replaceWith(s); };
    b.type = "button"; b.className = "covered"; b.textContent = "Spoiler"; b.title = "Click to show it"; b.addEventListener("click", open);
    return b;
  }
  const el = document.createElement(TAG[n.kind]);
  el.className = n.kind === "head" ? `head level${n.level}` : n.kind;
  if (n.kind === "head") { el.setAttribute("role", "heading"); el.setAttribute("aria-level", String(n.level + 2)); }
  if (n.inside) el.append(...n.inside.map(draw)); else el.textContent = n.text;
  return el;
}

/** Puts the text of a message into `el`. */
export function show(el, text) { el.classList.add("text"); el.replaceChildren(...format(text).map(draw)); }

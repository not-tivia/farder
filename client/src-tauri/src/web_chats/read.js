// The shared half of every service's "look at the page" but Discord's; the service's own read.js follows and says where things are.
// It only looks: nothing is clicked, scrolled, sent, changed or left behind, and no message is read.
// Answer: the conversations on the page, [[id, name, unread, place in the list or 0, picture or ""], ...], or null while there is none.
// F = {face: selector of the picture (any img otherwise), rows(find), id(row), name(row), unread(row, name) -> number or true, muted(row), list(row) the box that scrolls,
//      elsewhere() true: the site says that it is in use in another browser, and the answer is "elsewhere"}
((F) => {
  // Also inside a part of the page that is walled off (an open shadow root).
  const find = (sel, from) => {
    const hit = [...(from || document).querySelectorAll(sel)];
    if (hit.length || from) return hit;
    for (const e of document.querySelectorAll("*")) if (e.shadowRoot) { const deep = [...e.shadowRoot.querySelectorAll(sel)]; if (deep.length) return deep; }
    return hit;
  };
  // The text of a name; an emoji in it may be a picture.
  const say = (e) => {
    if (!e) return "";
    let s = "";
    const walk = document.createTreeWalker(e, 5);
    for (let n = walk.nextNode(); n; n = walk.nextNode()) s += n.nodeType === 3 ? n.data : n.tagName === "IMG" ? n.alt || "" : "";
    return s.replace(/\s+/g, " ").trim();
  };
  // Their picture: its address, or, if only the page can open it (blob:), a small copy. Not for more than the first 40.
  const face = (row, i) => {
    const e = [...(F.face ? row.querySelectorAll(F.face) : row.querySelectorAll("img"))].find((x) => x.getBoundingClientRect().width >= 20 && x.naturalWidth);
    if (!e) return "";
    if (!/^blob:/.test(e.src)) return e.src.length <= 2000 ? e.src : "";
    if (i >= 40) return "";
    try { const c = document.createElement("canvas"); c.width = c.height = 64; c.getContext("2d").drawImage(e, 0, 0, 64, 64); return c.toDataURL("image/webp", 0.8); } catch { return ""; }
  };
  const bold = (e) => !!e && (parseInt(getComputedStyle(e).fontWeight, 10) || 400) >= 600;
  if (F.elsewhere && F.elsewhere()) return "elsewhere";
  const seen = new Set(), all = [];
  for (const row of F.rows(find)) {
    const id = F.id(row), name = id && F.name(row, say);
    if (!name || !name.trim() || seen.has(id)) continue;
    seen.add(id);
    all.push({ row, id, name, told: F.muted && F.muted(row) ? 0 : F.unread ? F.unread(row) : 0, bold: !!F.bold && !(F.muted && F.muted(row)) && bold(F.bold(row)), top: row.getBoundingClientRect().top });
  }
  if (!all.length) return null;
  // Bold may mean unread, but not when every name is bold.
  const means = all.some((l) => !l.bold);
  const box = F.list(all[0].row), atTop = !box || box.scrollTop < 20;
  all.sort((a, b) => a.top - b.top);
  return all.slice(0, 200).map((l, i) => [l.id, l.name.slice(0, 200), l.told === true ? 1 : l.told || (means && l.bold ? 1 : 0), atTop ? i + 1 : 0, face(l.row, i)]);
})

// Run in Discord's own window every few seconds, only while the person switched "look at the page" on (web_chats/mod.rs).
// It only looks: nothing is clicked, sent, changed or left behind. Answer: the conversations on the page,
// [[id, name, unread, place in the message list or 0, picture or ""], ...], or null while the page is not ready.
(() => {
  const num = (s) => { const m = /\d+/.exec(s || ""); return m ? Math.min(+m[0], 999) : 0; };
  const face = (r) => { const e = r.querySelector("img[src]"); return e && e.src.length <= 2000 ? e.src : ""; };
  const nav = document.querySelectorAll('[data-list-item-id^="guildsnav___"]');
  if (!nav.length) return null;
  const all = new Map();
  // The list of conversations: "unread, ann (direct message), Online".
  for (const a of document.querySelectorAll('a[href^="/channels/@me/"]')) {
    const id = a.getAttribute("href").split("/")[3];
    if (!/^\d{1,20}$/.test(id || "")) continue;
    let label = a.getAttribute("aria-label") || "", unread = 0;
    const flag = /^(unread|\d+ (?:unread|mention)s?[^,]*),\s*/i.exec(label);
    if (flag) { unread = num(flag[1]) || 1; label = label.slice(flag[0].length); }
    const end = Math.max(label.lastIndexOf(" (direct message)"), label.lastIndexOf(" (group message)"));
    const own = a.querySelector('[class*="nameAndDecorators"] [class*="name_"]');
    all.set(id, [id, end > 0 ? label.slice(0, end) : (own ? own.textContent : ""), unread,
      num((a.closest("[aria-posinset]") || a).getAttribute("aria-posinset")), face(a)]);
  }
  // Unread conversations also stand above the servers. A server or folder has a place in a set, a conversation has not.
  for (const e of nav) {
    const id = e.getAttribute("data-list-item-id").slice(12);
    if (!/^\d{15,20}$/.test(id) || e.hasAttribute("aria-setsize") || e.closest("[data-dnd-name]")) continue;
    const said = ((e.querySelector('[class*="hiddenVisually"]') || {}).textContent || e.getAttribute("aria-label") || "").trim();
    const m = /^(\d+)[^,]*,\s*(.+)$/.exec(said);
    const known = all.get(id);
    all.set(id, [id, known && known[1] ? known[1] : m ? m[2] : said.replace(/^unread,\s*/i, ""), Math.max(known ? known[2] : 0, m ? num(m[1]) : 1), known ? known[3] : 0, (known && known[4]) || face(e)]);
  }
  return [...all.values()].slice(0, 200).map(([i, n, u, p, f]) => [i, String(n).slice(0, 200), u, p, f]);
})()

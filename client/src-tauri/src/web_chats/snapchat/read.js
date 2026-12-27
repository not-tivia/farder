// www.snapchat.com/web. A row points to its name and its status by id ("title-<id>", "status-<id>"), as other people's tools listed it in
// December 2026. The status is Snapchat's own word ("New Chat", "Opened"), never a message.
({
  rows: (find) => find('[aria-labelledby^="title-"]'),
  id: (r) => (/^title-([0-9a-f]{8}-[0-9a-f-]{27})(\s|$)/.exec(r.getAttribute("aria-labelledby")) || [])[1] || "",
  name: (r, say) => say(document.getElementById(r.getAttribute("aria-labelledby").split(" ")[0])),
  unread: (r) => {
    const s = document.getElementById(r.getAttribute("aria-labelledby").split(" ")[0].replace("title-", "status-"));
    const m = /^(?:(\d+)\s+)?(?:new|neue?r?|nouveaux?|nouvelle|nuev[oa]s?|nuov[oi]|nieuwe?)\b/i.exec(((s && s.textContent) || "").trim());
    return m ? parseInt(m[1], 10) || 1 : 0;
  },
  list: (r) => { let e = r.parentElement; while (e && e !== document.body && e.scrollHeight <= e.clientHeight + 4) e = e.parentElement; return e === document.body ? null : e; },
})

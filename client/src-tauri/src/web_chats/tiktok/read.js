// www.tiktok.com/messages. Names as other people measured them on the signed-in page between 2026-11-11 and 2026-12-25, not by us;
// how it marks an unread chat was written down nowhere, so several signs are looked for.
// A chat's id holds both accounts, `0:1:<one>:<other>`. Whose is whose: the page says who is signed in, or it is the one that all chats share.
(((own) => ({
  rows: (find) => { const all = find('[data-e2e="dm-new-conversation-item"], [data-e2e="chat-list-item"]'); own.look(all); return all; },
  id: (r) => own.other(r),
  name: (r, say) => say(r.querySelector('[data-e2e="dm-new-conversation-nickname"], [class*="InfoNickname"]')),
  unread: (r) => {
    const e = r.querySelector('[data-e2e*="unread" i], [class*="Unread"], [aria-label*="unread" i]');
    return e ? parseInt(e.textContent, 10) || 1 : 0;
  },
  bold: (r) => { const e = r.querySelector('[data-e2e="dm-new-conversation-nickname"], [class*="InfoNickname"]'); return e && (e.querySelector("span") || e); },
  list: (r) => { for (let e = r.parentElement; e; e = e.parentElement) if (e.scrollHeight > e.clientHeight + 4 && /auto|scroll/.test(getComputedStyle(e).overflowY)) return e; return null; },
}))((() => {
  let me = "";
  // Since December 2026 a row no longer carries its id, and only the page's own memory (React's state) says which chat a part belongs to. It is looked at, never changed.
  const chat = (el, levels) => {
    try {
      const k = el && Object.keys(el).find((x) => x.startsWith("__reactFiber$"));
      for (let f = k && el[k], i = 0; f && i < levels; f = f.return, i++)
        for (let h = f.memoizedState, n = 0; h && typeof h === "object" && "next" in h && n < 100; h = h.next, n++)
          for (const v of [h.memoizedState, h.memoizedState && h.memoizedState.current]) if (v && typeof v === "object" && "isGroupChat" in v && "id" in v) return String(v.id);
    } catch {}
    return "";
  };
  const two = (r) => { const m = /0:1:(\d{5,20}):(\d{5,20})$/.exec(r.getAttribute("data-conv-id") || r.id || (r.querySelector('[id^="more-action-icon-"]') || {}).id || chat(r, 8)); return m ? [m[1], m[2]] : null; };
  return {
    look: (rows) => {
      me = "";
      try { me = String(JSON.parse(document.getElementById("__UNIVERSAL_DATA_FOR_REHYDRATION__").textContent).__DEFAULT_SCOPE__["webapp.app-context"].user.uid || ""); } catch {}
      const all = rows.map(two).filter(Boolean);
      if (!all.some((p) => p.includes(me))) me = all.length > 1 ? all[0].find((x) => all.every((p) => p.includes(x))) || "" : "";
    },
    other: (r) => { const p = me && two(r); return p && p.includes(me) ? p.find((x) => x !== me) || "" : ""; },
  };
})()))

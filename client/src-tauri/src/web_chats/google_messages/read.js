// messages.google.com/web. Names as other people's tools listed them from the signed-in page in December 2026, not measured by us.
({
  rows: (find) => find("mws-conversation-list-item"),
  id: (r) => { const a = r.querySelector('a[href*="/conversations/"]'), m = a && /\/conversations\/(?!n)([\w-]{1,80})(?:[?#]|$)/.exec(a.getAttribute("href")); return m ? m[1] : ""; },
  name: (r, say) => say(r.querySelector("[data-e2e-conversation-name], .name, h2, h3")),
  unread: (r) => { const e = r.matches("[data-e2e-is-unread]") ? r : r.querySelector("[data-e2e-is-unread]"); return e ? e.getAttribute("data-e2e-is-unread") === "true" : !!r.querySelector(".text-content.unread"); },
  list: (r) => { for (let e = r.parentElement; e; e = e.parentElement) if (e.scrollHeight > e.clientHeight + 4 && /auto|scroll/.test(getComputedStyle(e).overflowY)) return e; return null; },
  // The words on its button are a guess, and only in English.
  elsewhere: () => [...document.querySelectorAll("button")].some((b) => /^\s*use (it )?here\s*$/i.test(b.textContent) && b.getBoundingClientRect().width > 0),
})

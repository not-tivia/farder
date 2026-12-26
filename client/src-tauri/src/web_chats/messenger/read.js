// facebook.com/messages. Its class names mean nothing and change, so only roles, addresses and the first line of a row (the name) are used.
({
  rows: (find) => find('[role="navigation"] a[href*="/t/"], [role="grid"] a[href*="/t/"]').filter((a) => !a.closest('[role="main"]')),
  id: (a) => { const m = /^\/messages\/(e2ee\/)?t\/(\d{1,19})\/?$/.exec(new URL(a.href, location.href).pathname); return m ? (m[1] ? "e" : "") + m[2] : ""; },
  name: (a, say) => say(a.querySelector('span[dir="auto"]')),
  bold: (a) => { let e = a.querySelector('span[dir="auto"]'); while (e && e.firstElementChild) e = e.firstElementChild; return e; },
  unread: (a) => {
    const row = a.closest('[role="row"], [role="listitem"]') || a;
    return !!row.querySelector('[aria-label="Mark as read" i]') || [...a.querySelectorAll("*")].some((e) => !e.firstElementChild && /^unread message/i.test(e.textContent));
  },
  list: (a) => { let e = a.parentElement; while (e && e !== document.body && e.scrollHeight <= e.clientHeight + 4) e = e.parentElement; return e === document.body ? null : e; },
})

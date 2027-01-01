(((T) => ({
  log: '[data-e2e="dm-new-chatbox"] :has(> [data-e2e="dm-new-message-list"])',
  box: '[data-e2e="dm-new-chatbox"] [contenteditable="true"], [data-e2e="dm-new-input-editor"] [contenteditable="true"], [data-e2e="message-input-area"] [contenteditable="true"], [class*="DraftEditor-root"] [contenteditable="true"]',
  row: '[data-e2e="dm-new-chat-item"]',
  // One's own messages run from right to left.
  own: (r) => { const e = r.querySelector('[class*="MessageHorizontalContainer"]'); return e ? getComputedStyle(e).flexDirection === "row-reverse" : undefined; },
  here: (A) => T.who(A),
  same: (u, A) => u.pathname === location.pathname && (u.searchParams.get("u") || "") === T.who(A),
}))((() => {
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
  return {
  // Who is open. The address stays the same whatever is opened, so it is the chat that the box to write in belongs to; if the page does not say,
  // the chosen row in the list; only without one the address.
  // The row is marked up to 1.4 s before the chat changes (seen 2026-12-25), so the name above the chat has to be the right one too.
  who: (A) => {
    const row = document.querySelector('[data-e2e="dm-new-conversation-item"][aria-selected="true"], [data-e2e="chat-list-item"][aria-selected="true"]');
    const flat = (s) => (s || "").replace(/\s+/g, " ").trim().slice(0, 60).trim();
    const head = document.querySelector('[data-e2e="dm-new-chat-nickname"]');
    const right = !A.name || (head && flat(head.textContent) === flat(A.name));
    const u = new URL(location.href).searchParams.get("u") || "";
    const box = chat(document.querySelector('[class*="DraftEditor-root"] [contenteditable="true"], [data-e2e="dm-new-chatbox"] [contenteditable="true"], [contenteditable="true"][role="textbox"]'), 60);
    if (box || row) {
      const m = /0:1:(\d{5,20}):(\d{5,20})$/.exec(box || row.getAttribute("data-conv-id") || row.id || (row.querySelector('[id^="more-action-icon-"]') || {}).id || chat(row, 8));
      if (!m) return "?";
      const want = A.id || u;
      return right && (m[1] === want || m[2] === want) ? want : "?";
    }
    if (!head) return "";
    return u && right ? u : "?";
  },
  };
})()))(ARGS)

(((T) => ({
  log: '[data-e2e="dm-new-chatbox"] :has(> [data-e2e="dm-new-message-list"])',
  box: '[data-e2e="dm-new-chatbox"] [contenteditable="true"], [data-e2e="dm-new-input-editor"] [contenteditable="true"]',
  row: '[data-e2e="dm-new-chat-item"]',
  // One's own messages run from right to left.
  own: (r) => { const e = r.querySelector('[class*="MessageHorizontalContainer"]'); return e ? getComputedStyle(e).flexDirection === "row-reverse" : undefined; },
  here: (A) => T.who(A),
  same: (u, A) => u.pathname === location.pathname && (u.searchParams.get("u") || "") === T.who(A),
}))({
  // Who is open. The address stays the same whatever is opened, so it is the chosen row in the list; only without one the address.
  // The row is marked up to 1.4 s before the chat changes (seen 2026-12-25), so the name above the chat has to be the right one too.
  who: (A) => {
    const row = document.querySelector('[data-e2e="dm-new-conversation-item"][aria-selected="true"], [data-e2e="chat-list-item"][aria-selected="true"]');
    const flat = (s) => (s || "").replace(/\s+/g, " ").trim().slice(0, 60).trim();
    const head = document.querySelector('[data-e2e="dm-new-chat-nickname"]');
    const right = !A.name || (head && flat(head.textContent) === flat(A.name));
    const u = new URL(location.href).searchParams.get("u") || "";
    if (row) {
      const m = /0:1:(\d{5,20}):(\d{5,20})$/.exec(row.getAttribute("data-conv-id") || row.id || (row.querySelector('[id^="more-action-icon-"]') || {}).id || "");
      if (!m) return "?";
      const want = A.id || u;
      return right && (m[1] === want || m[2] === want) ? want : "?";
    }
    if (!head) return "";
    return u && right ? u : "?";
  },
}))(ARGS)

// x.com/i/chat, which stands in a walled-off part of the page. Its data-testid names as other people's tools listed them in December 2026;
// how it marks an unread conversation was not written down anywhere, so several signs are looked for.
({
  rows: (find) => find('[data-testid^="dm-conversation-item-"]'),
  id: (r) => { const id = r.dataset.testid.slice(21); return /^g?\d[\d:-]{0,59}$/.test(id) ? id : ""; },
  name: (r, say) => {
    const own = r.querySelector('[data-testid="dm-conversation-username"]');
    if (own) return say(own);
    // Otherwise the first line of words in the row.
    const e = [...r.querySelectorAll("*")].find((x) => !x.firstElementChild && x.textContent.trim() && !x.closest("svg, style, button"));
    return say(e);
  },
  unread: (r) => {
    const e = r.matches('[data-unread="true"]') ? r : r.querySelector('[data-unread="true"], [data-testid*="unread" i], [aria-label*="unread" i]');
    return e ? parseInt(e.textContent, 10) || 1 : /\bunread\b/i.test(r.getAttribute("aria-label") || "");
  },
  bold: (r) => r.querySelector('[data-testid="dm-conversation-username"]') || [...r.querySelectorAll("*")].find((x) => !x.firstElementChild && x.textContent.trim() && !x.closest("svg, style, button")),
  list: (r) => r.closest('[data-testid="dm-conversation-scroller"]'),
})

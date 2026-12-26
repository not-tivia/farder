({
  log: '[data-testid="dm-message-scroller"]',
  box: '[data-testid="dm-composer-textarea"]',
  row: '[data-dm-message-row], [data-testid^="message-"][class*="justify-"]',
  own: (r) => (r.classList.contains("justify-end") ? true : r.classList.contains("justify-start") ? false : undefined),
  here: () => { const m = /^\/i\/chat\/(g?\d[\d:-]*)/.exec(decodeURIComponent(location.pathname)); return m ? m[1] : ""; },
})(ARGS)

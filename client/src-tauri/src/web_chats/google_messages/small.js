({
  log: "mws-conversation-container mws-messages-list, mws-messages-list",
  box: 'mws-conversation-container [contenteditable="true"], mws-message-compose textarea, mws-conversation-container textarea',
  row: "mws-message-wrapper",
  bubble: ".text-msg-content, .text-msg:not(.text-msg-content .text-msg)",
  // Three notes on the real page, three ways to say it; none of them: by its side.
  own: (r) => {
    const a = r.getAttribute("is-outgoing") || (r.querySelector("[is-outgoing]") || r).getAttribute("is-outgoing") || r.getAttribute("data-e2e-message-outgoing");
    return a ? a === "true" : r.classList.contains("outgoing") ? true : r.classList.contains("incoming") ? false : undefined;
  },
  // With another phone the same number can be somebody else's chat. So the name has to be the right one too, or it is not this person's.
  here: (A) => {
    const m = /^\/web\/(?:u\/\d+\/)?conversations\/(?!n)([\w-]+)/.exec(location.pathname);
    if (!m) return "";
    if (!A.on || !A.name || m[1] !== A.id) return m[1];
    const flat = (s) => s.replace(/\s+/g, " ").trim().slice(0, 60).trim();
    const row = [...document.querySelectorAll("mws-conversation-list-item")].find((r) => { const a = r.querySelector('a[href*="/conversations/"]'); return a && a.getAttribute("href").split(/[?#]/)[0].endsWith("/" + m[1]); });
    const e = row ? row.querySelector("[data-e2e-conversation-name], .name, h2, h3") : document.querySelector("mws-conversation-header h2, mws-conversation-header [data-e2e-conversation-header-name], mws-conversation-header .title");
    if (!e || !flat(e.textContent)) return "";
    const there = flat(e.textContent), want = flat(A.name);
    return there === want || (!row && there.includes(want)) ? m[1] : "?";
  },
  css: (l) => `
[data-farder-pane] mws-message-wrapper { margin-left: 4px !important; margin-right: 4px !important; }
[data-farder-pane] .msg-row { max-width: 100% !important; }`,
})(ARGS)

({
  log: "#column-center .chat.active .bubbles, #column-center .bubbles",
  box: "#column-center .chat.active .input-message-input:not(.input-field-input-fake), #column-center .input-message-input:not(.input-field-input-fake)",
  row: ".bubble",
  bubble: ".bubble-content",
  own: (r) => r.classList.contains("is-out"),
  // Its address may show a user name instead of the number.
  here: () => {
    const e = document.querySelector("#column-center .chat.active .topbar [data-peer-id], #column-center .topbar [data-peer-id]") || document.querySelector("#folders-container .chatlist-chat.active[data-peer-id]");
    return e ? e.dataset.peerId : "";
  },
  go: (u) => { if (u.hash) location.hash = u.hash; else { history.replaceState(null, "", u.pathname); location.reload(); } },
  css: (l) => `
[data-farder-pane] { --surface-color: ${l.paper}; --background-color: ${l.paper}; --primary-text-color: ${l.ink}; --message-background-color: ${l.frame}; --message-out-background-color: color-mix(in srgb, ${l.name} 26%, ${l.paper}); --message-out-primary-color: ${l.ink}; }
[data-farder-pane] ~ .chat-background, .chat-background, [data-farder-pane] :is(.chat-background, .bubble-tail) { display: none !important; }
[data-farder-pane] .bubbles-inner { max-width: 100% !important; }
[data-farder-pane] .bubble .peer-title, [data-farder-pane] .bubble .peer-title * { color: ${l.name} !important; }`,
})(ARGS)

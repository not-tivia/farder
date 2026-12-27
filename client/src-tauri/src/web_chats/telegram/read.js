// Telegram's web version K (web.telegram.org/k). Names from its published source, December 2026.
({
  rows: (find) => find("#folders-container .chatlist-chat[data-peer-id]:not([data-thread-id])"),
  id: (r) => (/^-?\d{1,20}$/.test(r.dataset.peerId) ? r.dataset.peerId : ""),
  name: (r, say) => say(r.querySelector(".peer-title")),
  face: "img.avatar-photo",
  muted: (r) => r.classList.contains("is-muted"),
  unread: (r) => { const b = r.querySelector(".dialog-subtitle-badge-unread"); return b ? parseInt(b.textContent, 10) || 1 : 0; },
  list: (r) => r.closest(".folders-scrollable"),
})

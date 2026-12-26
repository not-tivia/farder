// One step through Discord's message list (web_chats.rs, `sweep`), so that people further down can be found too: Discord
// draws only the part that is scrolled to. Only while its window is out of sight, and only with the same switch as web_read.js.
((down) => {
  let s = document.querySelector('a[href^="/channels/@me/"]');
  while (s && !(s.scrollHeight > s.clientHeight + 4 && /auto|scroll/.test(getComputedStyle(s).overflowY))) s = s.parentElement;
  if (!s) return "none";
  const end = s.scrollTop + s.clientHeight >= s.scrollHeight - 2;
  if (down && end) return "end";
  s.scrollTop = down ? s.scrollTop + s.clientHeight * 0.7 : 0;
  s.dispatchEvent(new Event("scroll"));
  return "more";
})(DOWN)

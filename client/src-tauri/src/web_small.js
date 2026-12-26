// Shows only the open conversation of Discord's page, as a small chat window (web_chats.rs, `small`): the server list, the
// message list and the bars are put out of sight, not removed, and nothing is clicked. ARGS = {on, to, look}.
// Answer: "ok", "wait" (the conversation is not there yet) or "off". Everything that depends on how Discord builds its page
// for this window is in this one file.
((a) => {
  const root = document.documentElement, id = "farder-small";
  let css = document.getElementById(id);
  if (!a.on) { root.removeAttribute("data-farder-small"); if (css) css.remove(); }
  else {
    if (!css) { css = document.createElement("style"); css.id = id; document.head.append(css); }
    const p = 'html[data-farder-small] ', c = (n) => `:is([class^="${n}_"],[class*=" ${n}_"])`;
    const l = a.look;
    const text = `
${p}${c("content")} > ${c("sidebar")} { position: fixed !important; left: -3000px !important; top: 0 !important; width: 375px !important; height: 700px !important; }
${p}${c("base")} > ${c("bar")}, ${p}${c("chat")} > ${c("subtitleContainer")}, ${p}${c("channelBottomBarArea")} ~ ${c("announcer")} { display: none !important; }
${p}${c("chat")} :is(aside, ${c("membersWrap")}, ${c("profilePanel")}, ${c("chatGradient")}) { display: none !important; }
${p}${c("base")} { display: block !important; }
${p}${c("base")} > ${c("content")} { display: block !important; position: absolute !important; inset: 0 !important; }
${p}${c("content")} > ${c("page")} { position: absolute !important; inset: 0 !important; }
${p}${c("page")}, ${p}${c("chat")}, ${p}${c("chatContent")} { background: ${l.paper} !important; border: 0 !important; border-radius: 0 !important; min-width: 0 !important; }
${p}${c("bg")}, ${p}${c("app")} { background: ${l.paper} !important; }
${p}[data-list-id="chat-messages"] li ${c("message")} { padding: 1px 8px !important; margin: 0 !important; min-height: 0 !important; background: none !important; }
${p}[data-list-id="chat-messages"] li:hover ${c("message")} { background: ${l.hover} !important; }
${p}[data-list-id="chat-messages"] ${c("contents")} > ${c("avatar")}, ${p}[data-list-id="chat-messages"] ${c("header")} ${c("timestamp")} { display: none !important; }
${p}[data-list-id="chat-messages"] ${c("contents")} { padding: 0 !important; margin: 0 !important; }
${p}[data-list-id="chat-messages"] ${c("header")} { display: inline !important; margin: 0 !important; }
${p}[data-list-id="chat-messages"] ${c("header")} ${c("username")} { color: ${l.name} !important; font: bold 13px ${l.font} !important; }
${p}[data-list-id="chat-messages"] ${c("username")} { color: ${l.name} !important; }
${p}[data-list-id="chat-messages"] ${c("header")} ${c("username")}::after { content: ": "; }
${p}[data-list-id="chat-messages"] ${c("header")} + [id^="message-content-"] { display: inline !important; }
${p}[data-list-id="chat-messages"] [id^="message-content-"] { color: ${l.ink} !important; font: 13px/1.35 ${l.font} !important; padding: 0 !important; }
${p}[data-list-id="chat-messages"] [id^="message-accessories-"] { padding: 0 !important; max-width: 100% !important; }
${p}[data-list-id="chat-messages"] [id^="message-accessories-"] img, ${p}[data-list-id="chat-messages"] [id^="message-accessories-"] video { max-width: 100% !important; }
${p}${c("messagesWrapper")} ${c("scroller")} { background: ${l.paper} !important; }
${p}main > form { margin: 0 !important; padding: 6px !important; background: ${l.frame} !important; border-top: 1px solid ${l.line} !important; }
${p}main > form ${c("channelTextArea")} { margin: 0 !important; background: ${l.paper} !important; border: 1px solid ${l.line} !important; border-radius: 2px !important; }
${p}main > form ${c("scrollableContainer")} { background: ${l.paper} !important; border-radius: 2px !important; }
${p}main > form [role="textbox"] { color: ${l.ink} !important; font: 13px ${l.font} !important; }
`;
    if (css.textContent !== text) css.textContent = text;
    root.setAttribute("data-farder-small", "");
  }
  // Nobody signed in: stay where the page is.
  if (a.to && !document.querySelector('[data-list-item-id^="guildsnav"]')) return "wait";
  if (a.to && location.pathname !== a.to) { history.pushState({}, "", a.to); dispatchEvent(new PopStateEvent("popstate", { state: {} })); return "wait"; }
  if (!a.on) return "off";
  // The proof that it worked: the messages and the box to write in fill the window.
  const log = document.querySelector('main [data-list-id="chat-messages"]'), box = document.querySelector('main form [role="textbox"]');
  if (!log || !box) return "wait";
  const main = log.closest("main").getBoundingClientRect();
  return main.left < 8 && main.width > innerWidth - 24 && box.getBoundingClientRect().width > 80 ? "ok" : "wait";
})(ARGS)

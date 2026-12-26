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
${p}:is(${c("page")}, ${c("chat")}, ${c("chatContent")}, ${c("bg")}, ${c("app")}, ${c("messagesWrapper")}, ${c("messagesWrapper")} ${c("scroller")}) { background: ${l.paper} !important; border: 0 !important; border-radius: 0 !important; min-width: 0 !important; }
/* One line per message: "name: words", without faces, frames around them, times and the indent Discord makes for them. */
${p}[data-list-id="chat-messages"] ${c("message")} { padding: 1px 10px !important; margin: 0 !important; min-height: 0 !important; background: none !important; }
${p}[data-list-id="chat-messages"] ${c("groupStart")} { margin-top: 5px !important; }
${p}[data-list-id="chat-messages"] li:hover ${c("message")} { background: ${l.hover} !important; }
${p}[data-list-id="chat-messages"] :is(${c("contents")} > :is(img, ${c("avatar")}, ${c("avatarDecoration")}, ${c("timestamp")}), ${c("header")} ${c("timestamp")}, ${c("repliedMessage")} img) { display: none !important; }
${p}[data-list-id="chat-messages"] :is(${c("contents")}, [id^="message-content-"]) { padding: 0 !important; margin: 0 !important; text-indent: 0 !important; }
${p}[data-list-id="chat-messages"] ${c("header")} { display: inline !important; margin: 0 !important; padding: 0 !important; }
${p}[data-list-id="chat-messages"] ${c("username")}, ${p}[data-list-id="chat-messages"] ${c("username")} * { color: ${l.name} !important; -webkit-text-fill-color: ${l.name} !important; background: none !important; font: bold 13px/1.4 ${l.font} !important; }
${p}[data-list-id="chat-messages"] ${c("header")} [id^="message-username-"]::after { content: ":"; color: ${l.name}; font: bold 13px/1.4 ${l.font}; }
${p}[data-list-id="chat-messages"] ${c("header")} + [id^="message-content-"] { display: inline !important; }
${p}[data-list-id="chat-messages"] [id^="message-content-"] { color: ${l.ink} !important; font: 13px/1.4 ${l.font} !important; overflow-wrap: anywhere; }
${p}[data-list-id="chat-messages"] [id^="message-content-"] img.emoji { width: 18px !important; height: 18px !important; }
${p}[data-list-id="chat-messages"] ${c("repliedMessage")} { margin: 0 0 1px 14px !important; padding: 0 !important; opacity: .8; }
${p}[data-list-id="chat-messages"] ${c("repliedMessage")}, ${p}[data-list-id="chat-messages"] ${c("repliedMessage")} * { font-size: 11px !important; color: ${l.ink} !important; }
${p}[data-list-id="chat-messages"] ${c("repliedMessage")}::before { inset-inline-start: -11px !important; width: 8px !important; }
${p}[data-list-id="chat-messages"] [id^="message-accessories-"] { padding: 2px 0 !important; margin: 0 !important; max-width: 100% !important; min-width: 0 !important; }
${p}[data-list-id="chat-messages"] [id^="message-accessories-"] :is(img, video, article) { max-width: 100% !important; }
${p}[data-list-id="chat-messages"] ${c("visualMediaItemContainer")} { max-width: min(260px, 100%) !important; }
${p}[data-list-id="chat-messages"] ${c("divider")} { margin: 10px !important; border-color: ${l.line} !important; }
${p}[data-list-id="chat-messages"] ${c("divider")} ${c("content")} { background: ${l.paper} !important; color: ${l.ink} !important; font: 11px ${l.font} !important; opacity: 1 !important; }
/* The grey shapes while older messages load. */
${p}[data-list-id="chat-messages"] > ${c("wrapper")}, ${p}[data-list-id="chat-messages"] > ${c("wrapper")} > ${c("wrapper")} { background: ${l.paper} !important; max-width: 100% !important; overflow: hidden !important; }
${p}[data-list-id="chat-messages"] > ${c("wrapper")} :is(${c("blob")}, ${c("avatar")}, ${c("attachment")}) { background: ${l.line} !important; opacity: .35; }
/* The box to write in: as low as one line, without the present and app buttons. */
${p}main > form { margin: 0 !important; padding: 6px !important; background: ${l.frame} !important; border-top: 1px solid ${l.line} !important; }
${p}main > form :is(${c("channelTextArea")}, ${c("scrollableContainer")}, ${c("inner")}) { margin: 0 !important; background: ${l.box} !important; border-radius: 3px !important; min-height: 0 !important; height: auto !important; }
${p}main > form ${c("channelTextArea")} { border: 1px solid ${l.line} !important; }
${p}main > form ${c("inner")} { padding-inline: 4px !important; }
${p}main > form :is(.app-launcher-entrypoint, ${c("buttons")} > ${c("container")}) { display: none !important; }
${p}main > form :is(${c("attachWrapper")}, ${c("attachButton")}, ${c("buttons")}, ${c("buttons")} button) { height: 32px !important; min-height: 0 !important; padding-block: 0 !important; margin-block: 0 !important; align-items: center !important; }
${p}main > form ${c("textArea")} { min-height: 32px !important; height: auto !important; padding: 0 !important; margin: 0 !important; }
${p}main > form [role="textbox"], ${p}main > form ${c("placeholder")} { padding: 7px 0 !important; font: 13px/18px ${l.font} !important; min-height: 0 !important; }
${p}main > form [role="textbox"] { color: ${l.ink} !important; caret-color: ${l.ink} !important; }
${p}main > form ${c("placeholder")} { color: ${l.ink} !important; opacity: .55; }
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

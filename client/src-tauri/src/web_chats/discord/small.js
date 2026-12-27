// Shows only the open conversation of Discord's page, as a small chat window (web_chats/mod.rs, `small`): the server list, the
// message list and the bars are put out of sight, not removed, and nothing is clicked. ARGS = {on, to, look}.
// Answer: "ok", "wait" (the conversation is not there yet) or "off". Everything that depends on how Discord builds its page
// for this window is in this one file.
((a) => {
  const root = document.documentElement, id = "farder-small";
  let css = document.getElementById(id);
  // Which messages are one's own: Discord does not mark them. A message carries its writer's picture, whose address has the
  // account's number, and so does the corner with one's own account; without a picture of one's own the names are compared.
  // The later messages of a group point to the first one's name.
  const text = (e) => (e ? e.textContent.trim() : ""), number = (e) => (/\/avatars\/(\d+)\//.exec((e && e.src) || "") || [])[1];
  const mark = () => {
    const log = document.querySelector('[data-list-id="chat-messages"]'), me = document.querySelector('section[class*="panels_"]');
    if (!log || !me) return;
    const id = number(me.querySelector('img[class*="avatar_"]')), name = text(me.querySelector('[class*="nameTag_"] [class*="title_"]')), own = new Map();
    for (const li of log.children) {
      const m = li.querySelector('[role="article"]'), key = m && (/message-username-\d+/.exec(m.getAttribute("aria-labelledby") || "") || [])[0];
      if (!key) continue;
      const h = m.querySelector('h3 [id^="message-username-"]');
      if (h) own.set(key, id ? number(m.querySelector('[class*="contents_"] > img[class*="avatar_"]')) === id : !!name && text(h.querySelector('[class*="username_"]')) === name);
      li.toggleAttribute("data-farder-own", !!own.get(key));
    }
  };
  if (!a.on) { root.removeAttribute("data-farder-small"); if (css) { if (css.watch) css.watch.disconnect(); css.remove(); } }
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
/* Bubbles: the other person on the left, one's own messages (data-farder-own, see "mark") on the right in another tint. No times. */
${p}[data-list-id="chat-messages"] ${c("message")} { padding: 1px 34px 1px 40px !important; margin: 0 !important; min-height: 0 !important; background: none !important; }
${p}[data-list-id="chat-messages"] [data-farder-own] ${c("message")} { padding: 1px 40px 1px 34px !important; }
${p}[data-list-id="chat-messages"] ${c("groupStart")} { margin-top: 8px !important; }
${p}[data-list-id="chat-messages"] ${c("contents")} > ${c("avatar")} { width: 26px !important; height: 26px !important; margin: 0 !important; top: 1px !important; left: 8px !important; right: auto !important; }
${p}[data-list-id="chat-messages"] [data-farder-own] ${c("contents")} > ${c("avatar")} { left: auto !important; right: 8px !important; }
${p}[data-list-id="chat-messages"] :is(${c("contents")} > :is(${c("avatarDecoration")}, ${c("timestamp")}), ${c("header")} ${c("timestamp")}, ${c("repliedMessage")} img) { display: none !important; }
${p}[data-list-id="chat-messages"] [id^="message-content-"] { padding: 0 !important; margin: 0 !important; text-indent: 0 !important; }
${p}[data-list-id="chat-messages"] ${c("contents")} { width: fit-content !important; max-width: 100% !important; box-sizing: border-box; margin: 0 !important; padding: 4px 9px !important; border-radius: 10px; background: ${l.frame}; }
${p}[data-list-id="chat-messages"] [data-farder-own] ${c("contents")} { margin-left: auto !important; background: color-mix(in srgb, ${l.name} 26%, ${l.paper}); }
/* Only a picture: no empty bubble above it. */
${p}[data-list-id="chat-messages"] ${c("contents")}:not(:has(h3)):has(> [id^="message-content-"]:empty) { display: none !important; }
${p}[data-list-id="chat-messages"] ${c("header")} { display: inline !important; margin: 0 !important; padding: 0 !important; }
${p}[data-list-id="chat-messages"] ${c("username")}, ${p}[data-list-id="chat-messages"] ${c("username")} * { color: ${l.name} !important; -webkit-text-fill-color: ${l.name} !important; background: none !important; font: bold 13px/1.4 ${l.font} !important; }
${p}[data-list-id="chat-messages"] ${c("header")} [id^="message-username-"]::after { content: ":"; color: ${l.name}; font: bold 13px/1.4 ${l.font}; }
${p}[data-list-id="chat-messages"] ${c("header")} + [id^="message-content-"] { display: inline !important; }
${p}[data-list-id="chat-messages"] [id^="message-content-"] { color: ${l.ink} !important; font: 13px/1.4 ${l.font} !important; overflow-wrap: anywhere; }
${p}[data-list-id="chat-messages"] [id^="message-content-"] img.emoji { width: 18px !important; height: 18px !important; }
${p}[data-list-id="chat-messages"] ${c("repliedMessage")} { margin: 0 0 1px 9px !important; padding: 0 !important; opacity: .8; }
${p}[data-list-id="chat-messages"] ${c("repliedMessage")}, ${p}[data-list-id="chat-messages"] ${c("repliedMessage")} * { font-size: 11px !important; color: ${l.ink} !important; }
${p}[data-list-id="chat-messages"] ${c("repliedMessage")}::before { display: none !important; }
${p}[data-list-id="chat-messages"] ${c("message")}:has(${c("repliedMessage")}) ${c("contents")} > ${c("avatar")} { top: 20px !important; }
${p}[data-list-id="chat-messages"] [id^="message-accessories-"] { padding: 2px 0 !important; margin: 0 !important; max-width: 100% !important; min-width: 0 !important; }
${p}[data-list-id="chat-messages"] [id^="message-accessories-"] :is(img, video, article) { max-width: 100% !important; }
${p}[data-list-id="chat-messages"] ${c("visualMediaItemContainer")} { max-width: min(260px, 100%) !important; }
${p}[data-list-id="chat-messages"] [id^="message-accessories-"] { justify-items: start !important; }
${p}[data-list-id="chat-messages"] [data-farder-own] [id^="message-accessories-"] { justify-items: end !important; }
${p}[data-list-id="chat-messages"] [data-farder-own] [id^="message-accessories-"] > * { margin-left: auto !important; }
${p}[data-list-id="chat-messages"] [data-farder-own] ${c("repliedMessage")} { width: fit-content; margin-left: auto !important; }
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
    mark();
    // Runs before the browser draws, so a new message does not jump from one side to the other.
    if (!css.watch) { css.watch = new MutationObserver(mark); css.watch.observe(document.body, { subtree: true, childList: true }); }
  }
  // Nobody signed in: stay where the page is.
  if (a.to && !document.querySelector('[data-list-item-id^="guildsnav"]')) return "wait";
  if (a.to && location.pathname !== a.to) { document.documentElement.inert = !!a.on; history.pushState({}, "", a.to); dispatchEvent(new PopStateEvent("popstate", { state: {} })); return "wait"; }
  if (!a.on) { document.documentElement.inert = false; return "off"; }
  // The proof that it worked: the messages and the box to write in fill the window.
  const log = document.querySelector('main [data-list-id="chat-messages"]'), box = document.querySelector('main form [role="textbox"]');
  if (!log || !box) return "wait";
  const main = log.closest("main").getBoundingClientRect();
  const fits = main.left < 8 && main.width > innerWidth - 24 && box.getBoundingClientRect().width > 80;
  if (fits) document.documentElement.inert = false; // locked above: nobody writes into the chat before
  return fits ? "ok" : "wait";
})(ARGS)

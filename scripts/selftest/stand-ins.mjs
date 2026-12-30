// Stand-in pages for the chat services other than Discord: built from what is known of the real ones (December 2026: Telegram from its
// published source, the others from other people's notes), with the traits that got in the way. Never measured against the real sites.
// Each page: three people, `window.wrote(n)` makes person n unread, `window.changed = 1` before a load is a page nobody knows (?changed).
import http from "node:http";

const U = (n) => `1b4e28ba-2fa1-11d2-883f-0016d3cca42${n}`;
export const PORTS = { discord: 18391, messenger: 18392, telegram: 18393, twitter: 18394, snapchat: 18395 };
export const IDS = { messenger: ["701", "e702", "703"], telegram: ["501", "502", "-1009"], twitter: ["11-21", "11-22", "g1833"], snapchat: [U(1), U(2), U(3)] };
export const NAMES = ["ann smith", "ben & co", "carl group"];
export const PATHS = {
  messenger: (id) => (id ? (id[0] === "e" ? `/messages/e2ee/t/${id.slice(1)}/` : `/messages/t/${id}/`) : "/messages/new/"),
  telegram: (id) => (id ? `/k/#${id}` : "/k/"), twitter: (id) => (id ? `/i/chat/${id}` : "/i/chat"), snapchat: (id) => (id ? `/web/${id}` : "/web/"),
};
const esc = (s) => s.replace(/&/g, "&amp;");
const talk = [["them", "hello there"], ["them", "a longer line that has to wrap somewhere in a window as narrow as this one is"], ["me", "hi"], ["me", "again"]];

const HTML = {
  messenger: (id) => `<title>${id ? esc(NAMES[IDS.messenger.findIndex((p) => p.replace("e", "") === id)] ?? "Ann Smith") + " | Messenger" : "Messenger | Facebook"}</title><style>body{margin:0;font:15px Arial;background:#fff;color:#050505}.app{display:flex;height:100vh;padding-top:56px;box-sizing:border-box}.nav{width:360px;overflow:auto}.main{flex:1;display:flex;min-width:0}.col{flex:1;display:flex;flex-direction:column;min-width:0}.info{width:300px}.top{position:fixed;top:0;height:56px;width:100%;background:#fff;z-index:3}.r{font-weight:400}.u{font-weight:700}.log{flex:1;overflow:auto}.m{display:flex;padding:2px 14px}.m.me{justify-content:flex-end}.b{background:#f0f0f0;border-radius:18px;padding:8px 12px;max-width:60%}.me .b{background:#0084ff;color:#fff}</style>
    <div class="top" role="banner">facebook</div><div class="app"><div class="nav" role="navigation"><div role="grid">${IDS.messenger.map((p, i) => `<div role="row"><div role="gridcell"><a role="link" href="${PATHS.messenger(p)}"><span dir="auto"><span class="r" data-n="${i}">${esc(NAMES[i])}</span></span><div class="pre" data-p="${i}"><span dir="auto">secret words ${i}</span></div></a></div></div>`).join("")}</div></div>
    <div class="main" role="main">${id ? `<div class="col"><div class="head"><h2>Ann Smith</h2><div role="button">call</div></div><div class="log" role="grid">${talk.map(([w, t]) => `<div role="row"><div class="m ${w}"><div class="b" dir="auto">${t}</div></div></div>`).join("")}</div><div class="foot" style="padding:12px"><div style="background:#eee;border-radius:20px;padding:8px"><div role="textbox" contenteditable="true">write</div></div></div></div><div class="info">Chat info</div>` : "Select a chat"}</div></div><div id="portal"></div>
    <script>window.wrote = (i) => { document.querySelector('[data-n="' + i + '"]').className = "u"; document.querySelector('[data-p="' + i + '"]').insertAdjacentHTML("afterbegin", "<div>Unread message:</div>"); };</script>`,

  telegram: () => `<title>Telegram Web</title><style>body{margin:0;font:15px Arial;background:#e6ebee;color:#000}#main{display:flex;height:100vh;transform:translateX(0);overflow:hidden}#column-left{width:360px;background:#fff}.folders-scrollable{height:400px;overflow:auto;position:relative}.chatlist-chat{position:absolute;display:block;height:60px;width:100%;color:inherit}#column-center{flex:1;position:relative;overflow:hidden;contain:layout}.chat{position:absolute;inset:0;display:flex;flex-direction:column;transform:translate3d(0,0,0)}.topbar{height:56px;background:#fff}.chat-background{position:absolute;inset:0;background:#8fbc8f}.bubbles{flex:1;overflow:auto;position:relative}.bubbles-inner{max-width:728px;margin:0 auto;padding:0 8px}.bubble{display:flex;margin:2px 0}.bubble.is-out{justify-content:flex-end}.bubble-content{background:#fff;padding:6px 8px;border-radius:12px;max-width:80%}.is-out .bubble-content{background:#eeffde}.chat-input{padding:8px;position:relative}.w{background:#fff;padding:10px;border-radius:12px}</style>
    <div id="main"><div id="column-left" role="navigation"><div id="folders-container"><div class="folders-scrollable"><ul class="chatlist"></ul></div></div></div><div id="column-center" role="main"></div></div>
    <script>{ const ids = ${JSON.stringify(IDS.telegram)}, names = ${JSON.stringify(NAMES)};
      // Drawn in another order than shown, as its list does.
      for (const i of [2, 0, 1]) document.querySelector(".chatlist").insertAdjacentHTML("beforeend", '<a class="row chatlist-chat' + (i === 2 ? " is-muted" : "") + '" href="#' + ids[i] + '" data-peer-id="' + ids[i] + '" style="top:' + i * 60 + 'px"><span class="peer-title"></span><div class="dialog-subtitle">secret words' + (i === 2 ? '<div class="dialog-subtitle-badge badge dialog-subtitle-badge-unread">40</div>' : "") + "</div></a>");
      ids.forEach((id, i) => { document.querySelector('[data-peer-id="' + id + '"] .peer-title').textContent = names[i]; });
      const open = () => { const id = location.hash.slice(1), i = ids.indexOf(id); if (i < 0) return;
        for (const e of document.querySelectorAll(".chatlist-chat")) e.classList.toggle("active", e.dataset.peerId === id);
        document.querySelector("#column-center").innerHTML = '<div class="chats-container"><div class="chat active"><div class="chat-background"></div><div class="topbar"><div class="chat-info"><div class="avatar" data-peer-id="' + id + '"></div>' + names[i].replace("&", "&amp;") + '</div></div><div class="bubbles"><div class="bubbles-inner">' + ${JSON.stringify(talk)}.map(([w, t]) => '<div class="bubble' + (w === "me" ? " is-out" : "") + '" data-mid="1"><div class="bubble-content-wrapper"><div class="bubble-content">' + t + "</div></div></div>").join("") + '</div></div><div class="chat-input"><div class="w"><div class="input-message-input" contenteditable="true">write</div></div></div></div></div>';
        if (i === 0) history.replaceState(null, "", "#@annie"); };
      addEventListener("popstate", open); open();
      window.wrote = (i) => document.querySelector('[data-peer-id="' + ids[i] + '"] .dialog-subtitle').insertAdjacentHTML("beforeend", '<div class="dialog-subtitle-badge badge dialog-subtitle-badge-unread">2</div>'); }</script>`,

  twitter: (id) => `<title>Chat / X</title><style>body{margin:0}</style><header>X</header><main data-testid="xchatEmbedRoute" style="position:fixed;inset:0 0 0 68px"></main>
    <script>{ const w = document.querySelector("main").attachShadow({ mode: "open" }), id = ${JSON.stringify(id || "")};
      w.innerHTML = '<style>.app{position:absolute;inset:0;display:flex;font:15px Arial;color:#0f1419;background:#fff}.in{width:380px}.s{flex:1;overflow:auto;position:relative;height:300px}.i{position:absolute;height:72px;width:100%}.c{flex:1;display:flex;flex-direction:column;min-width:0}.justify-end{justify-content:flex-end}.row{display:flex;padding:4px 16px}.b{background:#eff3f4;border-radius:18px;padding:8px 12px;max-width:55%}.justify-end .b{background:#1d9bf0;color:#fff}</style><div class="app"><div class="in" data-testid="dm-inbox-panel"><div data-testid="dm-inbox-title">Chat</div><div class="s" data-testid="dm-conversation-scroller"></div></div><div class="c" data-testid="dm-conversation-panel">' + (id ? '<div data-testid="dm-conversation-header"><b>Ann</b></div><div class="s" style="height:auto" role="log" data-testid="dm-message-scroller">' + ${JSON.stringify(talk)}.map(([w, t], n) => '<div class="row ' + (w === "me" ? "justify-end" : "justify-start") + '" data-dm-message-row="' + n + '" data-testid="message-' + n + '"><div class="b" role="article"><span>' + t + "</span></div></div>").join("") + '</div><div data-testid="dm-composer-container" style="padding:12px"><textarea data-testid="dm-composer-textarea" style="width:90%">write</textarea></div>' : "") + '</div></div><div class="portal"></div>';
      ${JSON.stringify(IDS.twitter)}.forEach((p, i) => { const e = document.createElement("div"); e.className = "i"; e.style.top = i * 72 + "px"; e.dataset.testid = "dm-conversation-item-" + p;
        e.innerHTML = '<a href="/i/chat/' + p + '"><div><svg><title>x</title></svg><div style="font-weight:700"></div><div>secret words</div></div></a>'; e.querySelector("div div").textContent = ${JSON.stringify(NAMES)}[i]; w.querySelector(".s").append(e); });
      window.wrote = (i) => w.querySelectorAll(".i")[i].insertAdjacentHTML("beforeend", '<span aria-label="1 unread message"></span>'); }</script>`,

  snapchat: (id) => `<title>Snapchat for Web</title><style>body{margin:0;font:14px Arial;color:#222}.app{display:grid;grid-template-columns:320px 1fr;height:100vh}.list{overflow:auto}ul{list-style:none;margin:0;padding:0}main{display:flex;flex-direction:column;min-width:0}main>ul{flex:1;overflow:auto}</style>
    <div class="app"><div class="list" role="list">${IDS.snapchat.map((p, i) => `<div role="listitem"><div role="button" aria-labelledby="title-${p} status-${p}"><span id="title-${p}">${esc(NAMES[i])}</span><div id="status-${p}">Opened</div></div></div>`).join("")}</div>
    <main>${id ? `<div class="bar">Ann Smith <button>call</button></div><ul id="cv-${id}">${[["Ann Smith", 0, 2], ["Me", 2, 4]].map(([n, a, b]) => `<li><header><div><span>${n}</span></div></header><div><ul>${talk.slice(a, b).map(([, t]) => `<li><div><span dir="auto">${t}</span></div></li>`).join("")}</ul></div></li>`).join("")}</ul><div style="display:flex;padding:8px"><button>cam</button><div style="flex:1"><div role="textbox" contenteditable="true">write</div></div></div>` : "camera"}</main></div>
    <script>window.wrote = (i) => { document.querySelectorAll('[id^="status-"]')[i].textContent = "New Chat"; };</script>`,
};
const WHO = { messenger: /\/t\/(\d+)/, twitter: /^\/i\/chat\/(g?[\d:-]+)/, snapchat: /^\/web\/([0-9a-f-]{36})/ };

export function html(service, url) {
  if (url.includes("changed")) return "<title>new</title><h1>something new</h1>";
  return HTML[service]((WHO[service]?.exec(url) || [])[1]);
}
/** Starts one; answers a function that stops it. `state.changed` makes it a page nobody knows. */
export async function standIn(service, state = {}) {
  const s = http.createServer((q, r) => { r.writeHead(200, { "Content-Type": "text/html; charset=utf-8" }); r.end(html(service, state.changed ? "changed" : q.url)); });
  await new Promise((ok, no) => { s.once("error", no); s.listen(PORTS[service], "127.0.0.1", ok); });
  return () => { s.closeAllConnections?.(); s.close(); };
}

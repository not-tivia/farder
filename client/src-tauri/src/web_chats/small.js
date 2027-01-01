// The shared half of every service's small chat but Discord's; the service's own small.js follows and says where things are.
// It keeps the smallest part of the page that holds both the messages and the box to write in, fills the window with it and paints it
// in the colours of Farder's skin. Everything else is put out of sight, not removed. Nothing is clicked, written or sent.
// F = {log, box: selectors; here(A) the id of the open conversation, "" if unknown; go(url) only if the site can change conversation
//      without loading again; row, bubble: selectors; own(row) true/false, or undefined: by its side; css(look) more style}
// A = {on, to: address or null, id: of `to`, name: what the service calls them, go: true once for each wish, look}. Answer: "ok", "wait", "away" (somebody else's chat) or "off".
((F) => (A) => {
  const K = "farderSmall", mem = (window[K] = window[K] || {});
  const deep = (sel) => {
    const hit = document.querySelector(sel);
    if (hit) return hit;
    if (mem.wall && mem.wall.host.isConnected) return mem.wall.querySelector(sel);
    for (const e of document.querySelectorAll("*")) if (e.shadowRoot) { const d = e.shadowRoot.querySelector(sel); if (d) { mem.wall = e.shadowRoot; return d; } }
    return null;
  };
  const up = (e) => e.parentElement || (e.getRootNode().host || null);
  const each = (sel, f) => { for (const r of [document, mem.wall]) if (r) r.querySelectorAll(sel).forEach(f); };
  const MARKS = ["data-farder-off", "data-farder-way", "data-farder-pane", "data-farder-paper", "data-farder-bubble", "data-farder-row", "data-farder-foot"];

  // Until the next person's chat is there, nobody can write into the one before.
  const lock = (yes) => { if (document.documentElement.inert !== yes) document.documentElement.inert = yes; };

  if (!A.on) {
    lock(false);
    if (mem.watch) { mem.watch.disconnect(); mem.watch = null; }
    if (mem.sheet) for (const r of [document, mem.wall]) if (r) r.adoptedStyleSheets = [...r.adoptedStyleSheets].filter((s) => s !== mem.sheet);
    for (const m of MARKS) each(`[${m}]`, (e) => e.removeAttribute(m));
  }
  if (A.to && A.go) {
    const u = new URL(A.to, location.href);
    if (!(F.same ? F.same(u, A) : u.pathname + u.hash === location.pathname + location.hash) && !(A.id && F.here(A) === A.id)) {
      lock(!!A.on);
      if (F.go) F.go(u); else location.assign(u.href);
      return "wait";
    }
  }
  if (!A.on) return "off";
  const here = F.here(A);
  if (A.id && here !== A.id) return here && !A.to ? "away" : "wait";

  const dress = () => {
    const log = deep(F.log), box = deep(F.box);
    if (!log || !box || log.contains(box)) return null;
    let pane = log;
    while (pane && !pane.contains(box)) pane = pane.parentElement;
    if (!pane || pane === document.body || pane === document.documentElement) return null;
    const l = A.look;
    if (!mem.sheet) mem.sheet = new CSSStyleSheet();
    const text = `
[data-farder-off] { position: fixed !important; left: -4000px !important; right: auto !important; top: 0 !important; width: 380px !important; height: 700px !important; }
[data-farder-pane] [data-farder-off] { display: none !important; }
[data-farder-way] { transform: none !important; filter: none !important; backdrop-filter: none !important; perspective: none !important; contain: none !important; will-change: auto !important; container-type: normal !important; clip-path: none !important; opacity: 1 !important; visibility: visible !important; }
[data-farder-pane] { position: fixed !important; inset: 0 !important; width: auto !important; height: auto !important; min-width: 0 !important; max-width: none !important; min-height: 0 !important; max-height: none !important; margin: 0 !important; padding: 0 !important; border: 0 !important; border-radius: 0 !important; transform: none !important; z-index: 1 !important; }
[data-farder-pane], [data-farder-paper] { background: ${l.paper} !important; box-shadow: none !important; min-width: 0 !important; max-width: none !important; }
[data-farder-paper]::before, [data-farder-paper]::after { background: none !important; box-shadow: none !important; }
[data-farder-row], [data-farder-row] *:not(svg, svg *) { color: ${l.ink} !important; font-family: ${l.font} !important; font-size: 13px !important; line-height: 1.4 !important; }
[data-farder-row] :is(img, video) { max-width: min(260px, 100%) !important; }
[data-farder-bubble] { background: ${l.frame} !important; border-color: ${l.line} !important; }
[data-farder-bubble="own"] { background: color-mix(in srgb, ${l.name} 26%, ${l.paper}) !important; }
[data-farder-foot] { font-size: 13px !important; padding: 6px !important; box-sizing: border-box; border-radius: 3px; background: ${l.box} !important; color: ${l.ink} !important; caret-color: ${l.ink} !important; font-family: ${l.font} !important; }
[data-farder-foot] * { color: ${l.ink} !important; }
${F.css ? F.css(l) : ""}`;
    if (mem.text !== text) { mem.text = text; mem.sheet.replaceSync(text); }
    for (const r of new Set([document, log.getRootNode()])) if (!r.adoptedStyleSheets.includes(mem.sheet)) r.adoptedStyleSheets = [...r.adoptedStyleSheets, mem.sheet];
    const set = (e, m, v = "") => { if (e.getAttribute(m) !== v) e.setAttribute(m, v); };
    if (mem.pane !== pane) { each("[data-farder-pane]", (e) => e.removeAttribute("data-farder-pane")); mem.pane = pane; }
    set(pane, "data-farder-pane");
    // What stands beside the way from the pane to the page itself. Empty ones stay: menus and pictures open in them.
    for (let e = pane; e && e !== document.body; e = up(e)) {
      e.removeAttribute("data-farder-off");
      if (e !== pane) set(e, "data-farder-way");
      const around = e.parentNode;
      for (const o of (around && around.children) || []) {
        if (o === e || o.hasAttribute("data-farder-off") || /^(STYLE|SCRIPT|LINK|TEMPLATE)$/.test(o.tagName) || o.matches('[role="dialog"], [role="menu"], [role="alertdialog"], dialog') || o.querySelector('[role="dialog"], [role="menu"]')) continue;
        const b = o.getBoundingClientRect();
        if (b.width > 1 && b.height > 1) set(o, "data-farder-off");
      }
    }
    // Inside the pane: what stands above the messages (names, call buttons) goes too.
    const top = log.getBoundingClientRect().top;
    for (let e = log; e !== pane; e = e.parentElement) {
      set(e, "data-farder-paper");
      for (const o of e.parentElement.children) {
        if (o === e || o.contains(box) || o.hasAttribute("data-farder-off")) continue;
        const b = o.getBoundingClientRect();
        if (b.height > 1 && b.bottom <= top + 2) set(o, "data-farder-off");
      }
    }
    for (let e = box; e !== pane; e = e.parentElement) set(e, e === box ? "data-farder-foot" : "data-farder-paper");
    const L = log.getBoundingClientRect(), middle = L.left + L.width / 2;
    for (const row of log.querySelectorAll(F.row)) {
      set(row, "data-farder-row");
      for (const b of F.bubble ? row.querySelectorAll(F.bubble) : row.querySelectorAll("div, span")) {
        if (b.hasAttribute("data-farder-bubble")) { if (F.bubble) set(b, "data-farder-bubble", F.own && F.own(row) ? "own" : "their"); continue; }
        const r = b.getBoundingClientRect();
        if (!F.bubble) {
          // No name for it: a coloured shape with words in it that is not as wide as the window.
          if (r.width < 12 || r.height < 14 || r.width > L.width * 0.93 || !b.textContent.trim() || b.closest('button, [role="button"], a')) continue;
          const s = getComputedStyle(b), clear = /^rgba\(.*, 0\)$|^transparent$/;
          if (clear.test(s.backgroundColor) && s.backgroundImage === "none") continue;
        }
        const own = F.own ? F.own(row) : undefined;
        set(b, "data-farder-bubble", (own === undefined ? r.left + r.width / 2 > middle : own) ? "own" : "their");
      }
    }
    return { log, box, pane };
  };

  const parts = dress();
  if (!parts) return "wait";
  mem.dress = dress;
  if (!mem.watch) {
    let soon = 0;
    mem.watch = new MutationObserver(() => { if (!soon) soon = requestAnimationFrame(() => { soon = 0; mem.dress(); }); });
    mem.watch.observe(parts.log.getRootNode() === document ? document.body : parts.log.getRootNode(), { subtree: true, childList: true });
  }
  // The proof that it worked: the messages and the box to write in fill the window.
  const p = parts.pane.getBoundingClientRect(), l = parts.log.getBoundingClientRect(), b = parts.box.getBoundingClientRect();
  const fits = p.left < 2 && p.top < 2 && p.width > innerWidth - 24 && p.height > innerHeight - 24 && l.width > innerWidth * 0.7 && l.height > innerHeight * 0.3
    && b.width > 80 && b.bottom <= innerHeight + 2 && b.top > l.top;
  if (fits) lock(false);
  return fits ? "ok" : "wait";
})

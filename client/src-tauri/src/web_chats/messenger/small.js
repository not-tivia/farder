({
  log: '[role="main"] [role="grid"], [role="main"] [role="log"]',
  box: '[role="main"] [role="textbox"][contenteditable="true"]',
  row: '[role="row"], [role="article"]',
  here: () => { const m = /^\/messages\/(e2ee\/)?t\/(\d+)/.exec(location.pathname); return m ? (m[1] ? "e" : "") + m[2] : ""; },
})(ARGS)

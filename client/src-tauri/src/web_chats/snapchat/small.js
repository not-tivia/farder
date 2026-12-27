({
  log: 'ul[id^="cv-"]',
  box: '[role="textbox"][contenteditable="true"]',
  row: "li:not(li li)",
  // Everybody is on the left there: the name above a group says whose it is, and one's own is "Me".
  bubble: ":scope > *",
  own: (r) => /^\s*(me|ich|moi|yo|io|ik|eu)\b/i.test((r.querySelector("header") || { textContent: "" }).textContent),
  here: () => (/^\/web\/([0-9a-f]{8}-[0-9a-f-]{27})/.exec(location.pathname) || [])[1] || "",
  css: (l) => `
[data-farder-row] { width: fit-content !important; max-width: 86% !important; margin: 4px auto 4px 8px !important; }
[data-farder-row]:has(> [data-farder-bubble="own"]) { margin: 4px 8px 4px auto !important; }
[data-farder-bubble] { padding: 3px 9px !important; }
[data-farder-row] > header[data-farder-bubble] { background: none !important; padding: 0 9px !important; }
[data-farder-row] > header, [data-farder-row] > header * { color: ${l.name} !important; }`,
})(ARGS)

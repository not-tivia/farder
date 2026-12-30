# How the text of a message looks

> **File(s):** `client/src/lib/format.ts`, `client/src/components/Formatted.tsx`, `client/src/components/RenderedMessageContent.tsx`, `client/src/components/MessageInput.tsx`
> **Last reviewed:** 2026-12-30

| Typed | Shown |
|---|---|
| `**bold**`, `*italic*` or `_italic_`, `__underlined__`, `~~crossed out~~` | so |
| `` `code` ``, and a block between two lines of three backticks (the word after the first three names the language) | as code; nothing inside is a sign |
| `# big`, `## smaller`, `### small` at the start of a line | a heading |
| `- ` or `* ` at the start of a line | a list |
| `> ` at the start of a line | a quote |
| `https://...` | a link that opens in the browser |
| `\*` | the sign itself |

- **What is sent is what was typed.** Nothing changes on the server or in locked chats. Older apps show the signs. The page for guests in a browser looks the same as
  the app: `website/guest/look.js`, with `format.js` made from `format.ts` by `scripts/build_guest_format.sh`.
- `format()` takes code, covered words, addresses and `\` signs out first, then looks at lines, then at pairs of signs. Signs inside a word are none
  (`snake_case`, `2*3*4`). Covered words stay covered whatever is around or in them (`spoilers.md`).
- **`[words](address)` is not a link**, on purpose: words that say one address and lead to another are how people are tricked. The tooltip shows the address as the
  browser reads it, so letters of another alphabet show.
- Texts over 8,000 letters are shown as typed, and signs in signs count six deep, so that nobody can make a message that is slow to show.
- Where only words fit, `plainWords()` leaves the signs out: pop-ups, replies, the search, titles in a forum, a thread's name, a screen reader. Copy Text and Edit keep them.
- Choosing words in the box shows buttons; Ctrl+B, Ctrl+I and Ctrl+U do the same (`toggleAround`: again takes the sign away).
- A message keeps its line breaks (`white-space: pre-wrap`).

Tested by `client/tests/format.test.mjs` and the self-test `spoiler`.

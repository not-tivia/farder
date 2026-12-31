# Forwarding

> **File(s):** `client/src/lib/forward.ts`, `client/src/components/ForwardDialog.tsx`, `forward_file` in `client/src-tauri/src/commands.rs`
> **Last reviewed:** 2026-12-27

"Forward" in a message's menu (or the arrow on a line in a chat window) passes it on to up to five people, groups and channels at once,
on any connected server, with an optional line of one's own after it.

- **An ordinary message with a mark.** The text begins with a line `U+21AA Forwarded` (`withMark`, `unmark`), which the app shows as a small
  label. So it works in every kind of conversation and an older app shows the mark as words. It does not name the writer: the
  mark is only text, so nobody could check a name in it.
- **What goes along** (`forwardOf`) is what the reader sees: words drawn garbled stay garbled, a forwarded message is not marked twice.
  Not possible: deleted messages, messages that cannot be read here, polls and other widgets.
- **Files** are fetched and uploaded again for the other conversation (`forward_file`), because every server keeps its own and access goes by
  conversation. Files from or for an encrypted channel are opened and locked in memory.
- **The way it is sent** (`deliver`) is the one the message box uses: locked for a person or group, sealed for an encrypted channel, over
  the log for a channel. A conversation that is gone gets nothing.
- **Private words into an open channel:** the dialog says who will be able to read them.
- **The same file from several people:** the server keeps one copy and remembers everybody who handed over the bytes
  (`file_uploaders`, `attachments::is_uploader`), so each of them can attach it. On a server from before
  2026-12-27 only the first one can: a picture forwarded there arrives without it.
- **The dialog** lives in the main window; other windows ask for it with the event `forward:show`.

## Replying to several messages (`client/src/lib/replies.ts`)

While a reply is being written, the menu of other messages has "Reply to this too", up to five more. The first one is the ordinary `reply_to`. The others are lines at the start of the text, `U+21AA Bob (#12)` (the number
of the message on this server), for the same reasons as the forwarding mark: they work in locked chats without the server learning more, and an older app shows them as words. The app shows them like the first one, and looks up who and
what for itself: the name in the line is only for older apps. Editing keeps them; copying, forwarding, translating, lists and pop-ups leave them out (`wordsOf`).

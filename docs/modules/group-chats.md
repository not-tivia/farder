# Group chats

> **File(s):** `crates/farder-server/src/groups.rs`, `crates/farder-crypto/src/group_message.rs`, `client/src/lib/privateChat.ts`,
> `client/src/components/GroupDialog.tsx`, `client/src/components/GroupHost.tsx`
> **Last reviewed:** 2026-12-27

A private conversation of up to 25 people, next to the direct messages. It has no server, channels or roles around it, but it is
kept on a server that all its people are on, like a direct message.

- **On the server:** a channel of type `Dm` with its people in `dm_participants` and a row in `group_chats` (name, who made it).
  So everything that guards a direct message guards a group too: no role and no owner of the server can ask for its messages.
- **Leaving several at once:** the leave window of a group has "Leave others too", a list of the other groups to tick (`GroupDialog.tsx`).
  Each is left with a request of its own; at the first that fails it stops and says why, and the ones left by then stay left.
- **Who may do what:** anybody in it adds people and changes the name; only its maker takes others out; everybody may leave. When the
  maker leaves, whoever has been in it the longest takes over; when the last one leaves, it is deleted. A kick or ban from the
  server also ends the membership. Not possible: bots, temporary members, somebody who blocked you or whom you blocked.
- **The text is locked for each member separately:** a line has its own key, wrapped once for every member there is at that moment. So somebody who is
  added later cannot read what was written before, and somebody taken out cannot read what comes after. The wrapped part names the
  group and the text, so neither the server nor another member can change a line or move it to another group.
  The server sees how many it is locked for, and which: a line (new or changed) that is not locked for exactly the people who are in the group
  now is refused (`groups::not_for_all`), and the app locks it again for them (`sendLocked`). Else a line sent in the second after somebody
  was added could never be read by them.
  The wrapped keys take 200 letters for each member (5 KB for 25), which the server allows on top of its limit of 8000
  (`groups::longest`), so a line has the same room in a big group as in a small one: about 3900 letters.
- **Files, pictures, voice messages, stickers and GIFs** are locked too, here and in direct messages (`lib/lockedFiles.ts`): each with
  its own key before it is uploaded, as `attachment.bin`. The key, the name and the kind travel at the end of the locked text, so the
  file is as private as the words. Opening one checks its name and contents like in an encrypted channel (`download_sealed_file`); a
  file of a kind that is not allowed there cannot be sent. A linked picture is fetched by the sender's computer, not by the server.
  Older apps show a line that says they need a newer Farder. What was sent before this stays as it was.
- **What the server still sees:** who is in the group, its name, who writes when, how long a line is and how big a file, and reactions.
- **In the app** a conversation is a `Peer` (`privateChat.ts`): the other person's key, or the group's channel and people. All reading and
  sending of private text goes through `sendLocked`, `readText` and `readPage`, also when a line is changed and for older pages.
- **Where:** "+" beside "Direct messages", "Make a group" under Add someone in messenger mode, the button with the number of people
  in the conversation. The dialog is in the main window, which other windows ask with the event `group:show`.
- **Versions:** protocol version 4 (`MIN_VERSION_FOR_GROUPS`). An older app is told nothing about groups; with an older server the app
  says that the server is too old. Until protocol 11 a group had at most ten: an older server keeps to that, and an older app cannot
  read what is written in a bigger one.
- **Calls:** see `calls.md`.

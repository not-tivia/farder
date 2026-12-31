# Buddy list and chat windows

**What it does:** MSN-Messenger style. An opt-in **buddy list** window lists your
people (direct messages, from every connected server, latest writer first) and the
text channels of each server, with an unread number beside each. **Clicking**
an entry opens a small **chat window** for that conversation: the 60 newest messages
and a one-line box to reply. One window per conversation; opening it again brings
the existing one forward. Several can be open with the main window closed.

**Files:** `client/src-tauri/src/buddy.rs` (windows, settings, labels, 4 commands),
`client/src/lib/buddy.ts` (pure: `buildBuddyState`, `buildChatState`, `lineText`,
request parsers), `client/src/hooks/useSmallWindows.ts` (main window: feeds them),
`client/src/components/BuddyList.tsx` and `ChatWindow.tsx` (the two pages, loaded as
`index.html?buddy=1` / `?chat=1&s=<server>&c=<channel>`),
`components/settings/BuddySettings.tsx`, `.buddy-unread` / `.mini-chat*` in every theme.
The list itself reuses the sidebar classes (`channel-sidebar`, `channel-item`...).

**Outside chats:** rows and windows can also come from a connector (`ext:<id>`
server ids) instead of a Farder server. See `connectors.md`. **Discord** and the people
saved from it are rows with a `web` mark: a click opens its website (`web-chats.md`).

## How the pieces talk (events)

| Event | From -> to | Payload |
|---|---|---|
| `buddy:ready` | list -> main | `{}` (list loaded, send state) |
| `buddy:state` | main -> `buddy` only | `{entries: [{server_id, channel_id, label, kind, server_name, unread, encrypted}]}` |
| `chat:ready` | chat -> main | `{label, server_id, channel_id}` |
| `chat:who` | main -> all | none: the main window's page has begun (again), so every open chat window sends `chat:ready` once more |
| `chat:state` | main -> that chat window only | `ChatState` or `null` (conversation gone) |
| `chat:read` | chat -> main | `{label, server_id, channel_id, last_id}` |
| `notify:reply` / `notify:reply-result` | chat <-> main | the same send path as the pop-up |

## Rules it follows

- **After the PIN, not before** ("open at start", and messenger mode): `messenger_ready` opens it. At the PIN screen of another
  account it looked like the list of the account before had stayed open.
- **It wears the skin of the main window at once** (`theme:changed`, `lib/followTheme.ts`), like the chat windows, pop-ups and edge strip.
- **The small windows never decide anything.** Every request (`chat:ready`,
  `chat:read`, a reply) comes from another window, so the main window checks the
  label shape, the ids, and that the server and channel exist before acting.
- **Sending is the pop-up's path** (`quickReply.ts` `planReply`): a DM is encrypted
  before it leaves, a channel goes the mesh or legacy way, and an **encrypted channel
  is refused** (the chat window is read-only there: `can_send: false`).
- **Garbling is respected.** `lineText` draws other people's garbled messages
  garbled (same `displayGarble` and seed as `Message.tsx`); your own are as written.
- **Encrypted messages** show their decrypted text from `sealedDecrypts`, or a note
  if not yet decrypted / undecryptable. Nothing is ever decrypted here.
- **Text only in memory, no network.** Attachments appear as `[file: name]`.
- **Unread** counts other people's messages newer than the channel's read mark. Only
  the channel open in the main window, on the server on screen, counts as being read
  (`buildBuddyState(..., activeServerId)`); another server's last-opened channel does
  not. Leaving a channel or a server marks what arrived while it was on screen as read
  (`markChannelSeen`, used by the `SELECT_CHANNEL` / `SET_ACTIVE_SERVER` reducers).
- **Idle cost:** `useSmallWindows` only builds text for windows that are open.
- Normal OS title bars and normal focus (unlike the pop-up and the strip, these are
  ordinary windows you type in).

- A right-click pins or mutes a conversation (`notify-popup.md`). Messenger mode has a group "Pinned" on top; who is muted is not under "New messages".

## Untested on a real display

Window sizing, the look, double-click and focus are checked by unit tests of the pure
parts only; see `docs/testing/2026-11-07-features-checklist.md` Part 11. Checked in the two
apps: the selftest `buddy` and `dm` scenarios (the server on screen), and
`ubuntu-suite.sh chatother` (a second server that is NOT on screen: unread count, opening,
sending, live lines, and read lines not coming back as unread).

**Search:** the box at the top finds people and channels by name (`findEntries` in `lib/buddy.ts`), also Discord people the list does not show.

Without any server the settings (and so the buddy list and its chat services) open from the welcome window: **Your settings and chat services**.

## Messenger mode: the list is the whole app

Settings > Window layout > **Messenger** (or "Use Farder as a messenger, without servers" in the welcome window). For somebody who
wants MSN back and not a Discord: servers and channels are out of sight, the main window only appears for the PIN and when asked for.

- **On top you:** picture (a click: online, away or busy), name, and the words under your name (`set_profile_status`), changed by clicking them.
- **Groups** (`buddyGroups`): New messages, Online, each chat service, People (their server does not say whether they are online),
  Offline. A click folds one; kept in `farder.buddy.closed`. The `#` button adds the servers' channels (`farder.buddy.servers`).
- **Everybody you share a server with is a buddy**, also without a conversation: such a row has `fresh: true` and `channel_id: 0`, and
  a click asks the main window (`buddy:start`) to open the direct message first; `buddy:error` says when that failed. In servers of
  more than `SMALL_CIRCLE` people the ones you never wrote with are found by the search only. `useSmallWindows` asks every connected
  server for its members, because the app otherwise only keeps the open one up to date.
- **Tabs** (`tabGroups`): Online (who wrote, who is there for sure), All, Pending (people waiting to be let in on your servers, `getPendingMembers`),
  Blocked (they are in no other tab). A search looks through everybody. The choice is kept in `farder.buddy.tab`.
- **A click on a person** shows Message, Call and Block under them; two clicks, or Enter, open the chat, and so does one click on somebody who just wrote.
  `buddy:do` (checked by `parseBuddyDo`) lets in, turns away, blocks and unblocks. Calls: `calls.md`.
- **Buttons:** Add someone, servers and channels, Show everything (the full window until it is closed: calls, encrypted channels),
  settings. They send `messenger:show` with a `MessengerScreen`; `useMessengerScreen` sizes and shows the main window, `Messenger.tsx`
  draws the screen. "Make a link" makes a friends' server on this computer if you have none, called your circle there.
- **Nothing in the hidden main window counts as being read**, so its open channel gets unread numbers too.
- **The choice is kept twice**, by the page (`farder.layout`) and by the app (`BuddySettings.messenger`); at the start the app's one counts (`startMessenger`).
- **Closing the list** does what closing the main window does in the other modes: Farder stays in the tray, or quits
  (`handle_list_close`). The tray icon, the shortcut and notifications open the list (`buddy::open_app`); an invite link still opens
  the main window, which asks about it.

**Group chats** have a section of their own in the list (`group-chats.md`).

Farder people still meet on a server: two of them without a common one cannot write to each other.

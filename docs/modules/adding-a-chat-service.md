# Adding another chat service (Messenger, Snapchat, ...)

What we learned building Discord in Farder (December 2026), so that the next service does not go through it again.
How it works: `web-chats.md`. Shared: `client/src-tauri/src/web_chats/mod.rs`. **A service is one file next to it** (`discord.rs`) that fills in `Service`, with up to three scripts for its page.

## Adding one

1. `web_chats/<name>.rs` with a `static SERVICE: Service`, and its line in `SERVICES` (`mod.rs`). `key`, `label` (`web-...`) and `settings_key` never change afterwards.
2. `<name>/read.js`, `sweep.js`, `small.js`: they answer what Discord's do. The shared code checks and uses the answers.
3. Its words in `WORDS` (`components/settings/WebChatSettings.tsx`). Its section in the settings, its rows, search and pop-ups come by themselves.
4. A stand-in page (`FARDER_TEST_WEB_<KEY>` in `scripts/selftest/start-pair.ps1`) and a scenario in `driver.mjs`.

## The list (decided 2026-12-26)

Discord (done), Messenger (next), Snapchat, Telegram, Signal, Twitter/X direct messages. The way in, to be checked before each one is started:

| Service | Way in | Known so far |
|---|---|---|
| Messenger | website, `facebook.com/messages` | started: signing in, window, rows, pop-ups (`messenger.rs`). `messenger.com` closed in April 2026; needs a Facebook account. Facebook's terms (3.2.3) forbid reading its pages with software, also when signed in; the account may be suspended or disabled for good (4.2) and no new one made (3.1) |
| Snapchat | website | an experiment, with a spare account |
| Telegram | website, or its own library for other apps | to check: the library would need no page reading |
| Signal | **no website** | cannot use `web_chats`; to check: being a linked device, as its desktop app is |
| Twitter/X | website | to check: how encrypted messages behave there |

## What people want (decided with Discord; the starting point for every service)

| Decision | Why |
|---|---|
| Every person is an own row in the buddy list, by name | one row "Discord" says nothing about who wrote |
| People come by themselves; nobody adds them by hand | |
| Listed: the 5 newest (0 to 20 to choose), whoever has something new, whoever is ticked Always | read conversations are clutter |
| The service's own order, newest first | any other order looks wrong at once |
| A search finds everybody, without opening the service | |
| Farder's own pop-ups with the person's name; no Windows notifications | |
| It must also work while the service is on Do Not Disturb | many people always are |
| A person opens as a small chat window; "Show full ..." goes to the whole site and back | |
| One copy of the site, kept out of sight, that changes shape and person | a copy per person costs too much memory |
| Whatever breaks the service's rules has its own switch, off by default, with a plain warning | the account is the user's |
| Farder never types, sends, clicks or signs in for the person, and never takes their token | bans, and trust |

## The look of the small chat

- Colours and font from Farder's skin (`look_of`), also the window's own bar. **Never pure white** ("like a flashbang"); try a dark skin and a light one.
- The other person left, oneself right, in another tint. Profile pictures small; pictures people send stay.
- The name once per group of messages. No times, no gift or app buttons, a box to write in of one line.
- An unexpected page shows the whole site, never a broken small window.

## Shared, and per service

| Shared: use it again | Per service: find out and write |
|---|---|
| the hidden window, cookies per Farder account, allowed addresses, the wall (`web-chats.md`, "The wall") | home address, which addresses belong to it, the address of a conversation |
| the list, removing, renaming, Always, recent, search, settings | how the title gives a name and an unread number |
| pop-ups, **new**, telling a message once, never twice | whose message a notification is; what it raises on Do Not Disturb (`read.js`) |
| the small window, its menu, going back to the whole site | where the list is and how it scrolls (`sweep.js`) |
| skin colours, bubbles, sides | which parts to hide, and how to tell one's own messages (`small.js`) |

## Order of work

1. Read the service's rules. Tell the user in plain words what they forbid and what may happen to the account.
2. Can its page be opened in WebView2, and does signing in work and last after a restart?
3. Measure the real page first: address, title, list, a notification, a conversation. Then write the stand-in page for the self-test with **the same traps**.
4. Rows and pop-ups, then order, recent and search, then the small window. Show each to the user on the real service before the next.
5. A look is looked at before it is handed over: `scripts/web-chat-look/` (`hook.py`, then `masked-copy.js`, then `render.cjs`), in the user's skin, with a picture, a reply and several messages in a row.

## Traps we fell into

| Trap | What to do |
|---|---|
| Notifications came only while a window was open | one window always there, hidden |
| The service's own notification switch was off, or Do Not Disturb: nothing at all | look at the page (with the user's yes); say which switch is off |
| The address changes before the title: a person got somebody else's name | wait until both stay the same for 1.5 s |
| The list holds only what is scrolled to | walk through it once, out of sight |
| Two windows raise the same notification | only the hidden one counts |
| Someone who was removed came back | remember removed ids and names |
| Page layouts are grids: hiding a column made the chat 0 wide | place the part that stays by hand; measure at the small size, not at the big one |
| Frames around pictures and shifted text covered the words | the stand-in page has both now |
| Class names have a changing end (`avatar_2i8Bfm`) | match only the start, and prefer roles, ids and `data-` names |
| The test copy had another skin than the user | copy the user's skin first |
| Left at a person's chat, the site may take new messages for read | closing goes to a neutral page |
| Switching accounts or quitting while the browser still ran | wait for its processes (`wait_for_browser_of`), end with `end_now` |

## Checks

`web-chat` in `scripts/selftest/driver.mjs` is the list to copy: rows, order, recent, search, removed people, pop-ups once, Do Not Disturb, the small window, sides,
a changed page, switched off, and the page's tries to reach Farder, all refused. Still open for Discord too: calls.

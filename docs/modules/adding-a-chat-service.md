# Adding another chat service

What we learned building Discord in Farder (December 2026), so that the next service does not go through it again.
How it works: `web-chats.md`. Shared: `client/src-tauri/src/web_chats/mod.rs`. **A service is one file next to it** (`discord.rs`) that fills in `Service`, with up to three scripts for its page.

## Adding one

1. `web_chats/<name>.rs` with a `static SERVICE: Service`, and its line in `SERVICES` (`mod.rs`). `key`, `label` (`web-...`) and `settings_key` never change afterwards.
2. `<name>/read.js` and `<name>/small.js`: a few lines each that say **where things are**; `web_chats/read.js` and `web_chats/small.js` do the work (Discord, the first one, has whole scripts of its own).
   `address_tells`: false if the address does not always name the open conversation. `reloads`: true unless the site can go to a conversation without loading anew; **never change the address behind a site's back**: the page may still show, and send to, the person before.
3. Its words in `WORDS` (`components/settings/WebChatSettings.tsx`). Its section in the settings, its rows, search and pop-ups come by themselves.
4. A stand-in page in `scripts/selftest/stand-ins.mjs`, `FARDER_TEST_WEB_<KEY>` in `start-pair.ps1`, and its line in the loop of `web-chat` (`driver.mjs`).
   First try the scripts without any app: `node --test scripts/web-chat-look/pages.test.mjs` (seconds).

## The list (decided 2026-12-26)

| Service | How | Where its page's names come from | Seen on the real service |
|---|---|---|---|
| Discord | website | measured | yes, by the user |
| Messenger | `facebook.com/messages`; `messenger.com` closed in April 2026 | roles and addresses; Caprine's and Ferdium's notes, 2026-12 | only the sign-in page |
| Telegram | `web.telegram.org/k` | its published source (tweb), 2026-12 | only the sign-in page |
| Twitter/X | `x.com/i/chat`, inside an open shadow root | notes of other people's tools, 2026-12; the unread mark is a guess | only the sign-in page |
| Snapchat | `www.snapchat.com/web` | notes of other people's tools, 2026-12 | only the sign-in page |
| Google Messages | `messages.google.com/web`, square code only | notes from a signed-in page of 2026-12-27 and other tools; the words "Use here" are a guess | nothing yet, never paired |
| TikTok | `www.tiktok.com/messages` | notes from signed-in pages, 2026-11-11 to 12-25; the unread mark is a guess | nothing yet |
| Signal | **no website**: a linked device, `signal.md` | signal-cli's documented interface | the helper starts and gives a real code; nobody linked yet |

What their rules say (2026-12): Facebook 3.2.3 forbids reading its pages with software also when signed in, and may disable the account for good (4.2). Snapchat (section 8)
forbids scripts, changing its services and other apps without written consent. Telegram forbids scraping. X's terms could not be opened by us. TikTok's U.S. terms (15 July 2026) forbid extracting any content with automated software, and it may suspend or ban at any time. Google's general terms (read 2026-12-31) forbid automated access against a page's robots.txt, and this host has none; they may suspend an account for breaking its rules. Signal's do not
mention other programs, but it may refuse them at any time. The settings say it per service (`rules` in `WORDS`).

**No scrolling on Messenger** (the user's decision for their main account), so `sweep_js` is empty; the newer services follow that.
Without the walk only the people drawn at the top of the list are known.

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
| pictures of people in the list (`web_picture`) | the hosts its pictures come from (`Service.pictures`); which `img` is the person (`F.face`) |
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
| Signed out, or another layout: the wrong part is called the chat | "ok" only once the messages and the box were measured to fill the window; otherwise the whole site |
| A site's rules for styles (CSP) stop an added `<style>` | a constructed style sheet (`adoptedStyleSheets`), which also reaches into a shadow root |
| **A new name above the chat before, while the next one loads: words could go to the wrong person** | the title says "Opening ..." and the page takes no input (`inert`) until the script measured the right chat |
| Rows stand in the page in another order than on screen | sort by where they are drawn |
| Muted groups raise a pop-up for everything | a muted conversation counts as nothing new |
| The service's own dark or light look does not follow the skin | the shared `small.js` paints background, words and bubbles itself |
| Class names have a changing end (`avatar_2i8Bfm`) | match only the start, and prefer roles, ids and `data-` names |
| The test copy had another skin than the user | copy the user's skin first |
| Left at a person's chat, the site may take new messages for read | closing goes to a neutral page |
| Switching accounts or quitting while the browser still ran | wait for its processes (`wait_for_browser_of`), end with `end_now` |

## Checks

`web-chat` in `scripts/selftest/driver.mjs` is the list to copy: rows, order, recent, search, removed people, pop-ups once, Do Not Disturb, the small window, sides,
a changed page, switched off, and the page's tries to reach Farder, all refused. Still open for Discord too: calls.

# Chat services' websites in Farder windows

**Discord, Messenger, Telegram, Twitter, Snapchat, Google Messages** (the text messages of an Android phone) **and TikTok**, each with its own switch, section, cookies and rows; all off by default. Signal has no website: `signal.md`.
This page describes Discord, the first one. The others work the same, except:

- They never scroll the list, so only the people the site has drawn are known (`sweep_js` is empty).
- Telegram, Twitter and Snapchat give no names in their titles: people come from looking at the page (`read`), or from who writes.
- The small chat of Messenger, Twitter and Snapchat loads the page for each person (Telegram's changes in place), and gives up after about 20 s instead of 10.
- Their scripts are the shared `read.js` and `small.js` with a few lines per service, **never tried on the real signed-in sites** (2026-12-26).

**TikTok** (`www.tiktok.com/messages`): its address stays the same whatever chat is open, so it is never asked who that is. A chat's id holds both accounts. Since December 2026 it is only
in the page's own memory (React's state), which is looked at and never changed; before, rows carried it. The other one is the person, and `messages?u=<account>` opens their chat (the address of the button "Message" on a profile, **not tried on the December 2026 inbox**). Groups have no
such address and get no row. The small chat opens only if the chosen row **and** the name above the chat are that person's, because the row changes first.

**Google Messages** (`messages.google.com/web`) differs in three things:

- **It works in one place at a time** (Google's rule; `Service.one_page`). Everybody opens in its one window, never in a second. If another browser takes over, the page
  says so; the look at the page then answers `"elsewhere"` and a pop-up tells how to get it back. Without that look (`read`) nobody notices.
- **Signing in is the square code only.** Google refuses its account sign-in inside other apps, so `accounts.google.com` is not among the hosts and opens in the normal
  browser, where it does not help. Google announced in March 2026 that the code goes away "soon"; then this service stops working here.
- **A conversation's number can belong to somebody else after pairing another phone** (`ids_move`). A changed name replaces one the user gave, and the small chat opens only
  if the page shows this number with this name; otherwise the whole site is shown.

What each service's rules say, and how to add another one: `adding-a-chat-service.md`.

**What it does:** Settings -> Buddy list -> "Show Discord in the buddy list" adds a **Discord** row. A click opens Discord's own
website in a Farder window; the person signs in there. Anybody whose chat is opened there gets
a row of their own (up to 1000), which opens their conversation in a window of its own (so opening somebody never ends a call in another window).
Names can be changed and people removed in the settings, or with **Remove ... from buddy list** in the window's menu; somebody removed
stays out until **Add ... to buddy list** there. When somebody writes, Farder's own pop-up shows it (a click opens that
person's window) and their row says **new** until their conversation is looked at.

**Files:** `client/src-tauri/src/web_chats/mod.rs` (shared by all chat services: windows, menu, list, commands), `web_chats/discord.rs` with `discord/read.js`, `sweep.js`, `small.js` (all that is particular to Discord and its page), `web_chats/read.js` and `small.js` (shared by the others), `components/settings/WebChatSettings.tsx`,
`webEntries` in `client/src/lib/buddy.ts`, `useSmallWindows.ts` (puts the rows in the list).

## Why this way

Discord's Social SDK terms forbid using it in a product that could compete with Discord, and automating a user account or
reading the page with software is against its terms too. So unless the person switches on one of the two things below, Farder shows the unchanged website and does nothing in it. Discord does not
officially support showing its site inside another app; the settings say so.

## Who is in the list

By default a person is in the buddy list while they have something new or are among the 5 newest conversations (`recent`, 0 to 50; `hidden` in `webEntries`). "Show everybody" and, per person, "Always" change
that. The search at the top of the buddy list (`findEntries`; Farder's people and channels too) finds everybody; accents and fancy letters do not matter, Enter opens the first.
Friends without a conversation on Discord are not known to Farder.

## How messages are noticed

- While the switch is on, Discord's own window `web-discord` stays open: made hidden 4 s after start, and closing it only hides it (with
  WebView2's low memory target). So the person shows as online on Discord while Farder runs. Switched off, all Discord windows end.
- WebView2 hands every notification a page raises to its host (`hear`). Farder marks it handled and shows its own card, following
  Settings -> Notifications (`popupStyle`, `popupContent`). Only `web-discord` counts: each open window gets the same notification.
  At most 6 cards in 10 s; no reply box; the notification's picture and links are not fetched; the text is not saved.
- The permission to notify is given beforehand, to Discord's address only.
- Whose message it is: the one saved person whose Discord name (`their_name`, kept apart from the name the user gave) is exactly the
  notification's title. Two saved people of the same name, a group or a server: a card, but no **new**.
- Somebody without a row who writes directly gets one at once, marked **new** (`waiting`, not saved; not for servers or for people who were
  removed). Only the name is known then. A click on the row or the card opens Discord's window and tells the page its notification was
  clicked, so Discord itself goes to the conversation, which gives the row its address and saves it.
- Discord's own switch must be on: User Settings -> Notifications -> Enable Desktop Notifications. Farder cannot see or set it. If the total
  goes up and no notification comes within 3 s, a card says so, once each time Farder runs.
- Whoever writes moves to the front of the Discord rows.
- **new** goes away when the conversation is opened or looked at in Farder, or 5 s after Discord's own total drops to 0 (read elsewhere).

## Their pictures

With the second switch on (below), the look at the page also gives each person's picture: its address, or, when only the page can open it
(`blob:`), a copy of 64 pixels. `may_show` lets only `https` addresses of the service's own picture hosts through (`Service.pictures`) and
small `data:` pictures. The window that draws a row asks `web_picture`, which fetches it without cookies and without following redirects, at
most 600 KB, kept in memory only. The page gets no say in what is fetched beyond that. No picture: the letter in the person's colour.

## Looking at the page (`read`, off by default)

Discord raises no notifications on Do Not Disturb. With the second switch on, `read.js` looks at Discord's own window every 3 s: the
conversations in the message list and the unread ones above the servers (id, name, unread number). So who wrote gets a pop-up ("New
message", without the words) and **new**, people of the message list (the part Discord has drawn, the newest) get rows, and **new** goes away once read anywhere.
The rows follow the order of Discord's list (newest first; only when
its top is drawn, otherwise whoever wrote moves to the front). A notification that does come is told once, with its words. The first look tells nobody anything.

Once per start, while the window is out of sight, `sweep.js` scrolls that list to its end and back, so that people further down are known too.

**This is against Discord's rules** (software reading its pages); the user's account could be suspended. The settings say so, and it must
stay off by default. The scripts only look, and scroll once: they click, send and change nothing, read no messages, tokens or storage, and the answer is
checked (`read_answer`). It depends on Discord's page (`data-list-item-id`, `href`, `aria-label`): if the names stop coming, look there first.

## Small chat window (`small`, off by default)

With this switch on, a person opens as an AIM-like window: only their conversation, in the colours of Farder's theme (`look_of`: plain colours and
fonts only), titled with their name. It is Discord's own window, the one that is always there, so it costs no second copy of the site;
one chat at a time, and going to another person does not load the page again. **Show full Discord** / **Small chat** in its menu goes back and forth. `small.js` puts the
server list, the message list and the bars out of sight with a style sheet (they stay in the page: `read.js` needs them) and changes the address the way the page's own links do.
The other person's messages stand on the left, one's own on the right in another tint
(`mark`: the account's number in the address of the pictures; it stays in the page). No times; the window's own bar is dark with a dark skin. To see a change on the real layout, render a copy of
Discord's page with its words replaced, not only the stand-in page. Farder types and sends nothing: that is Discord's own box. Closed, the window goes to the friends page, so that Discord does not take that person's next message for read.
The whole site comes up when the page is not built as expected (within 10 s) or goes to something else by itself.

**This is against Discord's rules** too (changing its client); the settings say so, and it must stay off by default.

## Why not the whole friend list

Discord gives it to no other app without its approval, and taking it from the page or with the user's login is against its terms. So
a row comes from what Farder may see: the address and title of a conversation the person opened, 1.5 s after both stop changing
(the address changes before the title, and a wrong name must not be saved).

## The wall

- The windows are labelled `web-discord` / `web-discord-<id>`: no capability names them, and Tauri refuses all commands, Farder's own
  too, to a page that is not Farder's. **Never add `web-*` to `capabilities/default.json` or give a capability a `remote` address.**
- Farder runs no script in the page, except the look and the small chat above when their switches are on. It reads the address (is this a direct conversation, and its number) and the window title (the
  name, the unread number), and is handed the notifications the page raises (title and text), nothing else. It saves the number and the name, per Farder account, in the settings.
- Only `https://discord.com` and its subdomains open inside. Other addresses, and links meant for a new window, go to the normal browser.
- Own cookie folder: `<Farder's data folder of the account>/web-discord`. Another Farder account has another login.
- The browser asks before the page may use the microphone or camera.

## Limits

- The unread number is Discord's total. Per person only **new** is known, not how many.
- Whether Discord raises a notification is its decision: its own settings (Notifications -> Desktop Notifications), muted chats, Do Not Disturb.
- Pop-ups and **new** need WebView2 1.0.2849 or newer on Windows. On Linux they come from WebKit's own notifications (tested with a page of our own only).
- Not on phones.

## Tested

`cargo test --lib web_chats` (addresses, titles, the saved list) and the self-test's `web-chat` scenario, with a stand-in page on
the PC (`FARDER_TEST_WEB_DISCORD`, debug builds under the self-test only): the rows, the menu, one window per person, renaming, removing, a real page notification (with the window hidden, from two windows at once, from somebody without a row), the small chat,
the other services with stand-in pages of their own (`stand-ins.mjs`), and nine tries of the page to reach Farder, all refused. The self-test's apps keep all web data in one folder, so the separate cookie folder
is not covered by it.

# Skinned notification window (`notify_popup.rs` + `NotifyPopup.tsx`)

**What it is:** a small always-on-top, transparent, never-focused window at the
top-centre of the primary monitor that shows message notifications using the
ACTIVE THEME's CSS. It shows whether Farder is focused, minimised, or behind
another program.

**Why it exists instead of the OS toast:** a Windows toast is copied into the OS
notification history, which would put the plaintext of an end-to-end encrypted
message into a store Farder does not control. This window draws the text locally,
keeps it in memory only, and makes no network request.

## Flow

1. `useServerEvents` decides a message deserves a pop-up (`notifyIfWanted`):
   prefs allow it, it is not our own message, and either it is in a server other
   than the one on screen OR the app window is not focused (`appIsInBackground`).
2. `showNotification(title, body)` -> `show_notification` -> `notify_popup::push`
   emits the app event `notify:push` `{title, body}` to the `notify` window.
3. `NotifyPopup` (page `index.html?notify=1`, branch in `main.tsx`) keeps the cards
   (`lib/popupStack.ts`, see "Not in the way"), each auto-dismissed after 6 s (paused while
   hovered), and calls `notify_layout(count, measuredHeight)` so Rust sizes,
   positions and shows (or hides) the window.
   A card may carry `media_url`: a muted, looping preview of a direct video/image
   link, fetched through the relay-proxied path. The client sets it ONLY for a
   sender on the person's Autoplay list with pop-up previews on (`lib/autoplay.ts`).
4. Clicking a card calls `notify_activate`, which focuses the `main` window. A card with `web` (a message on Discord's website, `web-chats.md`)
   calls `open_web_chat` instead.

## Replying from the pop-up

A card with a `reply` target shows a **Reply** button. Clicking it makes the window
focusable for as long as the box is open (`notify_focus`), lets you type one line,
and on Enter emits `notify:reply` `{id, serverId, channelId, text}`. The pop-up
**sends nothing itself**: the main window (`useServerEvents`) re-checks the request
against real state (`lib/quickReply.ts#planReply`: server connected, channel exists,
not an encrypted channel, 1..2000 printable characters, rate-limited) and sends it
down the same path as the message box (`executeReply`: a DM is encrypted first and
never falls back to plaintext; mesh servers use `submitEvent`; others `sendMessage`).
Your own "Speak as" garbler setting applies. It answers `notify:reply-result`
`{id, ok, error?}`, shown as "Sent" or the error; no answer in 10 s is an error.
While a reply box is open its card does not time out. Esc, clicking elsewhere, or
sending closes it and returns the window to never taking focus.

Replying is offered only with the themed pop-up, only when the pop-up shows who it
is from (not in "nothing" mode), and unless turned off (`popupReply`). Encrypted
channels never raise pop-ups, and a reply to one is refused anyway.

## Where they appear (`popup_place.rs`)

Settings > Notifications: **Drag it into place** shows a sample card in the pop-up window (`notify_place_start`, event `notify:place`); it can
be dragged to any screen, and "Put them here" keeps the place (`notify_place`). Or one of six spots from a list (`set_popup_place`). Kept
as `popup_place` in `settings.json`, in shares of the monitor, so it survives another resolution; when that monitor is gone, on the main
one. In the lower half the pile is held at its bottom edge and grows upwards. It never leaves the screen (`Place::corner`, tested).

## Not in the way (`lib/popupStack.ts`)

- **One card per conversation**, with a count and the newest words. The conversation is title + reply target + service, so a reply can
  never go to somebody else with the same name; with contents hidden all is one card.
- **At most `popupMost` cards** (1 to 4, default 2; 3 with a picture). The oldest makes room, but not one being read or answered.
- **Read under the mouse** it stays, but only when the mouse moves over it: one that was lying there when the card appeared does not keep it.
- **Somebody who keeps writing** (four messages or more, and still going when the time is up) is on the screen for 12 seconds at most. Then their pop-ups rest until they were silent for 20 seconds,
  or two minutes have passed. Closing a card by hand does the same. Unread marks still count.
- **In a game** (`popupInGame`, default `"small"`): when the window in front covers the monitor of the pop-ups and has no title bar
  (full-screen, borderless, or full-screen video), one line with only who it is from, and clicks go through it. `"nothing"`: no pop-up;
  `"normal"`: as usual. Only the outline of the window in front is read (`GetWindowRect`); nothing is put into the game. Above a game in EXCLUSIVE full-screen Windows shows no other window at all.

## Which messages are told about (`lib/notifyRules.ts`), and how they sound

`shouldNotify` decides, without the window (`client/tests/notifyrules.test.mjs`): not from a muted person, not in a muted channel or private
chat (also not for a mention), not on a server set to "None". A private message then follows "Direct Messages" (all, chosen people, none);
a channel follows its server ("Mentions only": a mention or one of your words).

- **Muted and pinned** (`mutedChannels`, `pinnedChannels` in `notifications.json`, each `"<server>/<channel>"`): set with a right-click in the channel
  list, the small window's list or the buddy list (`ChannelMenu.tsx`). Only for you: the server is not told. Muted: a dimmed row, no bright mark, no
  count on the server's icon; calls do not ring. Pinned: on top, in the order they were pinned, and not again below.
- `lib/channelMarks.ts` holds the settings for every window: `usePrefs()`, `setMark(...)`, `changePrefs(change)`. Change them only through it: it reads the
  file first, then tells the other windows (`notification-prefs-changed`).
- **Sounds** (`lib/notifySound.ts`): `soundPrivate`, `soundChannel` (`"none"` by default, a built-in one, or `"board:<id>"` from the soundboard),
  `soundVolume`. Played when a pop-up would come, also with pop-ups off, at most once in 1.5 seconds, never while Busy. With Farder in front they
  also play, without a pop-up, for a chat of this server that is not the one on screen (`notifyHere`). Not for the messages of other chat services.

## Contracts to keep in step

- `CARD_H`, `GAP`, `CARD_W` in `notify_popup.rs` must match the `.notify-popup-*`
  CSS in EVERY theme file (a plain card is `min-height: CARD_H`). The window's
  height comes from the page's own measurement, clamped to `MAX_HEIGHT`.
- The window is created hidden at startup (`setup` in `main.rs`) so its page has
  loaded before the first message. `push` also builds it on demand (with a wait)
  as a fallback.
- The `notify` label must stay in `capabilities/default.json`'s `windows` list.

## Settings (Settings -> Notifications -> Pop-ups)

While you are **Busy** nothing is raised, whatever is set here (`presence.md`).

- `popupStyle` in `notifications.json`: `"skinned"` (default), `"system"` (the OS
  toast) or `"off"` (nothing is raised and the pop-up window is not kept: it is
  built only for `"skinned"`, at startup and when the setting is saved).
- `popupMost`, `popupInGame`: see "Not in the way".
- `popupContent`: `"full"` (sender, channel, words), `"sender"` (only who) or
  `"hidden"` (just "New message"). Decided in `lib/notificationText.ts`
  (`buildNotificationText`) BEFORE the text reaches either style, so no path can
  say more than the person chose. Media previews exist only with `"full"`.

## Verification status

Layout geometry is unit tested (`cargo test notify_popup`). The window itself
(transparency, no focus steal, click-through when empty, theme in the pop-up)
is UNVERIFIED until run on Windows.

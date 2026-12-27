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
3. `NotifyPopup` (page `index.html?notify=1`, branch in `main.tsx`) keeps up to 4
   cards (3 if one has media), each auto-dismissed after 6 s (paused while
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
- `popupContent`: `"full"` (sender, channel, words), `"sender"` (only who) or
  `"hidden"` (just "New message"). Decided in `lib/notificationText.ts`
  (`buildNotificationText`) BEFORE the text reaches either style, so no path can
  say more than the person chose. Media previews exist only with `"full"`.

## Verification status

Layout geometry is unit tested (`cargo test notify_popup`). The window itself
(transparency, no focus steal, click-through when empty, theme in the pop-up)
is UNVERIFIED until run on Windows.

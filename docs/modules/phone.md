# Farder on a phone (Android)

> **File(s):** `client/src-tauri/gen/android/` (the Android project; `MainActivity.kt` and `Awake.kt` are ours), `client/src/lib/phone.ts`, `client/src/lib/phoneFiles.ts`, `client/src/lib/phoneNotes.ts`, `client/src/lib/phoneCall.ts`, `client/src/components/PhoneVoice.tsx`, `client/src/components/StayConnected.tsx`, `client/src/lib/system.ts` (`PHONE`, `DEVICE`, `HOLD`), `client/src-tauri/src/phone_files.rs`, `scripts/release/build-android.sh`, `scripts/selftest/phone-*.mjs`
> **Layer:** the desktop app's own code, built for Android
> **Last reviewed:** 2026-12-31

## Purpose

The same app and the same account as on a computer, for joining servers, writing and calls. It is the small window layout (`small-window.md`) at
full size: one list, one chat, one step back. It does not host servers. iOS is not built.

**Tried only on an emulator** (Android 16, x86_64). No real phone, no older Android, and the ARM build was never started.

## What works, what is left out

| | |
|---|---|
| **Works** (seen on the emulator) | a new account, or the same one as on the computer by its 24 words; joining by a pasted link and by a tapped `farder://` link; channels, threads, forums, private messages, search, members and profiles; voice channels and private calls (sound only); sending a file from the phone's file chooser, saving one to its Downloads; all nine skins; settings; leaving a server |
| **Hidden**, because a phone cannot do it | hosting a server, taking one over from a copy, more windows, tray, start with the system, updates by itself, the buddy list, other services' chats, sharing the game or song, away by itself, pop-up settings, switching between accounts |
| **Hidden**, not built yet | voice messages, camera and screen sharing in calls (also seeing those of others), the soundboard, the camera for a photo to send |
| **Messages while another app is in front** | with "Stay connected" (Settings, Notifications; off by default) a notification for each chat, which can be answered right there. Without it Android puts Farder to sleep, and they are there when it is opened |
| **Messages while Farder is closed** (swiped away, or the phone was restarted) | do not arrive until it is opened and the PIN is typed. Anything else needs Google's push service, which is a decision for its owner to make |
| **`https://farder.xyz/join/...`** | opens the browser, whose button "Open in Farder" opens the app (`website/js/invite.js`; the page that is online says so only once it is updated). Straight into Farder needs a file with the app's signature on that site |

**Other apps' notifications on the computer:** `phone-notes.md`.

**On a computer and a phone at once:** both get everything, if the server is new enough (`MIN_VERSION_FOR_DEVICES`,
`server-connection.md`). On an older server only the device that connected last does, and its app is not told.

## How it works

- `PHONE` (`lib/system.ts`) is true in the Android and iOS app, by the web view's name of itself. A thing a phone cannot do is not offered:
  `!PHONE && ...`. Sentences use `DEVICE` ("phone" / "computer") and `HOLD` ("press and hold" / "right-click"). Commands that exist only on
  a computer have a stub in Rust (`portability.md`).
- **Going back:** `MainActivity` asks the page (`window.__farderBack`) and only leaves the app when it says no. `backStep` decides, from the top
  layer down: a menu, a page of the settings, a dialog, members, a thread, the chat, the list of servers. One that must be answered stays.
- **`window.farderPhone`** is a message channel to `MainActivity`, only for Farder's own page: `{ ready }`, `{ bars: [r, g, b] }` (the colour
  behind the clock) and `{ save: { id, path, type } }`, which is answered with `{ id, where }` or `{ id, error }`, as is
  `{ open: { id, url } }`: a web address goes to the browser (`openWeb()`; the desktop's way of opening a link does nothing on Android). No other kind of address does.
- **Links:** `farder://` opens Farder, which hands it to the page (`window.__farderLink`) once that says `ready`. It asks before joining.
- **Choosing a file:** `pickOnPhone()` uses the phone's chooser and passes the file on in pieces (`keep_picked_file`) into a folder only
  Farder can read; the rest of Farder works with that path. Only the last one is kept, and it goes at the next start.
- **Saving a file:** `downloads.rs` puts it into a temporary folder, `toDownloads()` has `MainActivity` move it to the phone's Downloads.
- **Staying connected:** `{ stay: { id, on } }` starts `Awake`, a foreground service that does nothing but keep Farder running; the page stays
  connected as it is. The phone first asks whether notifications are allowed, and shows a quiet one of its own as long as it runs. Android
  would still stop the timers of a page nobody sees, and then nothing connects again after a lost network, so `MainActivity.onStop` tells the
  page that it is seen. `document.hidden` is therefore no answer: ask `phoneAway()`. The choice is kept on this phone only (`localStorage`)
  and starts again once the PIN is right. `Awake` holds a wake lock: without it the processor sleeps while the phone lies there, and the
  server takes Farder for gone. That costs battery (**never measured, and an emulator never sleeps like a phone: a real phone, screen off, is not tried**).
- **Notifications:** the page decides, by the same settings as on a computer (`notifyIfWanted`: muted, only mentions, "do not disturb", how much a
  notification may say), and `api.showNotification` sends `{ note: { title, text, chat, reply, quiet } }` instead of opening a pop-up. There is one
  for each chat, the newest; opening Farder takes them away. An answer goes to `window.__farderReply`, which uses the way of the
  pop-up on a computer (`quickReply.ts`), so a private message is locked before it is sent. The notification then
  says "Sent" and goes by itself (`ms`), or says why not. On a locked phone the answer needs the phone's own unlocking (Android 12 and newer).
- **Calls:** the sound engine is the computer's own (`voice/`, cpal over Oboe). cpal has to be told which app it is in, or its first
  question about the microphone ends the sound thread: `phone_files::sound_ready`. `api.voiceJoin` first asks `MainActivity`
  (`{ call: { id, on } }`, `lib/phoneCall.ts`), which asks for the microphone the first time and starts `InCall`: a foreground service of the kind
  "microphone" with a wake lock and the phone's own notification of a call, with "Hang up" on it. Without it Android silences the microphone in the background. It ends with the
  call, however that ends; swiping Farder away ends the whole process, so no microphone runs without a window. A phone lets nobody start it from the
  background, so it stays while a lost connection is waited for (`holdPhoneCall`). Refused: one does not join, and is told where to allow it.
  `PhoneVoiceBar` and `CallBar` are on top of every view. It uses the **loudspeaker** (or what is plugged in): not the earpiece, and an ordinary phone call does not mute it.
- **Another network:** a connection that waited for a lost network tries again ever later (seen: 90 s after 15 s without). So `MainActivity` tells the
  page when there is a network again (`window.__farderNetwork`, `useReconnect`), which asks each server and connects anew where none answers within 4 s.
- **Asleep, without that:** Android freezes Farder in the background, also while the file chooser is open. When it is looked at again it reconnects at once
  (`useReconnect`), and an upload waits for that.
- **Keys and messages** are in the app's own folder. Copies of it to Google or to a new phone are switched off (`allowBackup`,
  `no_copies.xml`): moving is what the 24 words are for.

## Building

`scripts/release/build-android.sh x86_64|aarch64 [folder]` makes a **debug** `.apk` in a container. It needs Google's SDK licences, accepted by
whoever builds (`LICENSES=`). Debug builds can be looked into (`chrome://inspect`) and may use plain http; release builds should not (set in the build file, never built or checked). There is
no signed release yet. Nothing is put online.

## Testing

`scripts/selftest/phone-app.mjs` walks through the app on an emulator with real taps, against a Linux app on an invisible screen
(`phone-other.mjs`). `phone-calls.mjs`, started the same way, is about calls: it counts the pieces of sound, because an emulator has no real microphone. `LONG=1` waits 8 minutes in the background before the network goes away.
It wants a fresh room each time (start `phone-other.mjs` again). It **wipes Farder** on the device it is pointed at: never a phone somebody uses.

**Calls were never heard:** how they sound, echo from the loudspeaker, Bluetooth, battery and an ordinary phone call coming in need a real phone.

## Gotchas

- `confirm()` and `prompt()` show the phone's own box and work, but nothing in the page goes on until it is answered. For new ones use `ConfirmDialog`.
- New menus need no code for Back when they close on Escape, on a press beside them, or by a clear sheet behind them. Look at it once.
- New screens: 360 wide is a common phone.
- `gen/android` came from `tauri android init` and is ours since: do not generate it again.

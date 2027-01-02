# Solved bugs, by symptom

Look here BEFORE forming a theory, then search the fix commits: `git log -i --grep=<word>`. Newest first. Every bug fix adds an
entry in the same commit: symptom as a user would say it, cause (or "cause not proven"), fix with file or commit. If a bug came
back, update its entry and say why the first fix did not hold. This file is public: technical facts only, no personal details, and
no security weakness that is not fixed yet. Started 2026-12-26 from the changelog and fix commits; `git show <hash>` has the full story.

## Server Settings, Channels: the "Move..." menu is cut off at the bottom (2027-01-01)

Cause: the general rule for menus in settings (`finish.css`, `:is(.settings-content, .modal-body) :is(select, ...)`) weighs more than `.settings-content .organizer-move`, so its larger padding and letters stood in a box of 24 pixels. An `:is()` weighs as much as the heaviest thing in it. Fix: `select.organizer-move`.

## Self-test: everything after "Erase now" times out, or a click after a reload does (2027-01-01)

Cause: two things in the test, not in Farder. Erasing can be the sixth deletion in 10 minutes, which the server refuses (`brake.rs`); the window stays open with the reason and covers the rest. And after a reload the test waited 4 seconds for the PIN, which takes longer on a busy PC. Fix: it waits as long as the message says and tries again; `unlockIfAsked` waits for the PIN or the servers, whichever comes first. The reason in `ConfirmDialog` is now an alert, so screen readers say it too.

## TikTok: no people in the buddy list although it is signed in (2026-12-31)

Found by reading, before anybody saw it. Cause: the ids were read from attributes the page had in November 2026; the page of December has them only in React's state, and the practice page was made after the old one. Fix: `tiktok/read.js` and `small.js` look there too; the practice page is the new one, `?november` the old. Test: `pages.test.mjs`.

## A shared screen looks blurry (2026-12-31)

Cause: four things. "720p" was a box of 1280x720, so a very wide screen became 1280x360; it began at 720p every time; the processor's way of shrinking dropped thin strokes; and the picture was shown 680 pixels wide with no way to make it bigger. Fix: the quality is the shorter side (`lib/shareQuality.ts`, `fit_dims`), 1080p at first and then what was chosen last, four points for each pixel (`display::downscale`), the bitrate follows the real size (`VideoEncoder::bits_for`), and the picture fills the window (or the whole screen, popped out) with a double click. Tests: `shareQuality`, `thin_lines_do_not_disappear_when_a_picture_shrinks`, selftest `voice`.

## Android: "audio thread dropped the reply" as soon as the microphone is wanted (2026-12-31)

Cause: cpal asks the phone through `ndk-context`, which nobody had filled in (Tauri does not); it panics, and the sound thread is gone. Fix: `phone_files::sound_ready` at the start.

## Android: after a short time without a network it takes more than a minute until messages and calls go on (2026-12-31)

Cause: the connection is not lost, it waits: each new try comes later than the one before. Nothing told Farder that the network was back. Fix: `MainActivity.networks` tells the page, and `useReconnect` connects anew to a server that does not answer within 4 s. Test: `phone-calls.mjs`.

## While the search is open, the window cannot be closed, minimised or made bigger (2026-12-31)

Cause: the search panel began at the very top, over the title bar. Fix: it begins under it (`MessageSearchOverlay.tsx`). Test: selftest `find`.

## A message on a server that is not the open one shows nowhere as unread: not in the buddy list, not in the channel list (2026-12-31)

Cause: `useServerEvents.ts` kept such a message only when its conversation was loaded already, and unread is counted from the messages that are here. Fix: it is always kept, as on the open server.

## Small light corners at the top of a window (2026-12-30)

Cause: some skins round the frame (`#root`) and the title bar, but the window is square, so the light page behind it shows in the corners. Fix: `finish.css` keeps both square in every skin.

## Somebody is busy or away (or plays something), and the list of members does not show it (2026-12-30)

Cause: the list of members was asked for, and the change came while the answer was on its way; the older answer then replaced the newer list, for example after a reconnect. Fix: `getMembers` (`lib/tauri-bridge.ts`) asks again when one of `MEMBER_EVENTS` (`lib/freshInfo.ts`) came in the meantime.

## The shared window was closed, and a black picture goes on being shared (2026-12-30)

Cause: Windows tells a program that films a window when that window was closed, but not every time, and Farder only listened. Fix: `end_with_window` (`voice/mod.rs`) also looks once a second whether the window still exists (`DisplayBackend::is_gone`) and ends the sharing.

## An open chat window gets nothing new any more after the main window's page began again (2026-12-30)

Cause: the main window feeds the chat windows and only knows those that asked it; a window asks once, when it opens. Fix: the main window's page says that it is there (`chat:who`, `useSmallWindows.ts`) and every open chat window asks again. The server is usually not there yet at that moment, so `publish` loads the conversation once it is.

## Back in the call after a lost connection, but muted (2026-12-30)

Cause: the app asked how the microphone was after the call had already ended with its connection, got "not known", and stays muted then, to be safe. Fix: `lib/rejoin.ts` remembers it from every news of the call (`noteOwnVoice`, `voiceWas`).

## Somebody is in the call but missing in my list of who is there (2026-12-30)

Cause: the list is asked for when joining, and the answer replaced it; who came in while the answer was on its way was wiped out again. Fix: `lib/voiceState.ts` `loadVoiceState` asks again then, like the channel list does (`lib/freshInfo.ts`).

## On the phone nothing is told while another app is in front (2026-12-30)
Cause: Android's web view goes on saying `document.hasFocus()` when the app is in the background, so Farder thought it was being looked at. Fix: `appIsInBackground` (`useServerEvents.ts`) asks `phoneAway()` (`lib/system.ts`), which `MainActivity` keeps right.

## On the phone Farder stays connected, but not after the network was gone for a moment (2026-12-30)
Cause: Android stops the timers of a web page nobody sees after a while. What the server sends still came, but nothing tried to connect again. Fix: `MainActivity.onStop` tells the page it is still seen, only with "Stay connected" on.

## A vote or a move in a card is gone again a moment later (2026-12-30)
Cause: the answer to one's own press and the event about somebody else's next press came in the other way round, and the older one was shown last. Fix: `CardInfo.rev` goes up with every change (`cards::updated`), and `ServerContext` leaves out a lower one.

## The line about speaking garbled squeezes the message box to half its width (2026-12-30)
Cause: `.message-input-area` puts what is in it side by side. Fix: `finish.css` puts it one below the other.

## A command written out in full needs Enter twice (2026-12-30)
Cause: the list of suggestions took the first Enter to fill in what was there already. Fix: `MessageInput.tsx` sends a command that is complete and needs nothing after it.

## Of two quick changes of a profile card the others see only the first (2026-12-30)
Cause: both had the same time in seconds, and a change is sent only when it is newer than what the server has. Fix: `set_about_fields` (`commands.rs`) gives each change a later time than the one before.

## On the phone a tapped link does nothing (2026-12-30)
Cause: the shell plugin's `open` starts a program, which Android forbids ("Permission denied"). Fix: `openWeb` (`lib/phoneFiles.ts`) hands web addresses to `MainActivity`. Never call the plugin's `open` directly for a link.

## A message with several lines is shown as one long line (2026-12-30)
Cause: nothing told the page to keep the line breaks (`white-space`), which is what a browser leaves out by itself. Fix: `finish.css`, `span.message-content` and `.mini-chat-text`.

## A deleted message is back after the server was started again (2026-12-30)
Cause: a signed message stays in the log, and the start puts every logged message without a row back. The app deletes with a signed deletion, which is remembered; the plain request (older apps, scripts) only took the row away. Fix: `deleted_unsigned` in the database, read by `event_ingest.rs` `reconcile_messages`. Test: `a_signed_message_deleted_with_the_plain_request_...`.

## A giveaway says "Enter" though I entered, an event forgot my answer, after a restart (2026-12-30)
Cause: the list of what is going on in the channel often came before the card and carries no answer of one's own; the card then thought it knew everything and did not ask. Fix: `GiveawayWidget.tsx` and `EventWidget.tsx` always ask once. A count that arrives while asking stays (`merged`), as for polls. Test: selftest `giveaways`.

## The count of a poll, giveaway or event linked from another channel stands still (2026-12-30)
Cause: the refresh every 20 seconds compared with what was known when the card was made, so every newer answer looked older than what is there. Fix: it compares with what is known when it asks (`known`).

## The whole server stands still after a message was refused (2026-12-30)
Cause: `SubmitEvent` holds `log_state` while it refuses a message, and what it called there asked `owner_now()`, which waits for the same lock. Fix: `refused_by` (`handlers.rs`) is handed the owner. In that arm never call anything that locks `log_state`, and test with a signed event: the plain `SendMessage` holds no lock and showed nothing. Test: `signed_messages_that_keep_being_stopped_...`.

## What somebody wrote shows "vk_..." instead of their name after they left (2026-12-30)

Cause: names were only looked up among the people who are in the server now. Fix: the app remembers the names it has seen (`lib/knownNames.ts`, `useKnownNames`), also after a restart. Who joins later never saw the name and still gets the key.

## The log says "Cannot read properties of undefined (reading 'handlerId')" (2026-12-30)

Cause: part of a window that closes right after it opened ends its event listener before the page has written it down; Tauri's own code throws, and the listener stays and goes on running. Fix: `lib/events.ts` `listen`, which tries again until it has ended and passes nothing on meanwhile. Import `listen` from there, not from Tauri.

## After opening an invite link to a server one is already in, no new messages come (2026-12-30)

Cause: the app connects anew, and the server forgets what the old connection wanted to hear; the page never saw a connection lost and did not say it again. Fix: every `connectServer` fires `CONNECTED_EVENT`, on which `useSubscriptions` sends its list again; and a link to a server one is in only opens it, whichever invite code it has (`serverKey`): a relayed server's address contains the code, so a second invite put the same server in the list twice.

## An invite link in a chat is plain text: no card, no Join button (2026-12-30)

Cause: the messages looked for the web address used before farder.xyz. Fix: `lib/invite.ts` finds them with the same host it makes them for (`invitesIn`).

## Scrolling up loads no older messages, after looking at another server (2026-12-30)

Cause: "there is nothing older" was forgotten only when the number of the channel changed, and #general has the same number on every server. A chosen reply stayed the same way. Fix: `ChatPanel.tsx` looks at the server too.

## A reaction, an edit or a deletion never shows after the app was loaded again or reconnected (2026-12-30)

Cause: between reading a channel's history and the server knowing that we want its news, changes are pushed to nobody; `catchUp` asked again but took over only new messages. Fix: `lib/refreshed.ts` brings the messages already there up to date too, and `lib/history.ts` asks once more when a change came while an answer was on its way (`noteTouched`).

## An answer does not move its forum post to the top (2026-12-30)

Cause: times are whole seconds; with a newer post in the same second the newer post won. Fix: the later message wins then (`forums.rs`, `latest`).

## People cannot get back into a server that is reached directly after the host's page was loaded again (2026-12-29)

Cause: the app starts its servers again with the page, and it never gives out a port twice (`GIVEN` in `server_manager.rs`), so the server came back on the next port. The others know the old address. Closing and opening Farder was fine. Fix: `restart_local_servers` ends its own server first (`stop_server_in`), which gives the port back.

## An administrator is refused things that are about the whole server; a role cannot be given most powers (2026-12-29)
Cause: the "administrator may do everything" step was only in the rules of a single channel (`resolve`), not in `resolve_base_perms`; and the app had switches for two powers of a role only, though the server knew fifteen. Changing a role also did not look at what the person changing it may do. Fix: `permissions::with_parts` in both, `require_own_powers`, `settings/RolePowers.tsx`. Test: `a_part_of_a_power_is_enough…` in `handlers.rs`, selftest `wishes`.

## A deleted channel's messages and files stay on the server for ever (2026-12-29)
Cause: deleting only hid the channel, though the question before it said that everything goes; and what a role allows was worked out for a channel that was not there as if it were an ordinary one. Fix: `trash.rs` erases it after 30 days (until then it can come back), `resolve_member_perms` gives nobody anything in a deleted channel. Test: `trash.rs` tests, selftest `wishes`.

## The colour and the effect of my own profile card cannot be clicked (2026-12-29)
Cause: the row with the profile picture lies over the lower part of the strip where they were, and the list of effects opened inside that strip, which cuts off what does not fit. Fix: `UserProfilePopup.tsx`, buttons at the top, the list in the card.

## Nobody else sees what I wrote under "About me", or my colour; a new effect shows up only later (2026-12-29)
Cause: both were saved on this computer and never sent; the effect was in the signed profile, but choosing one did not send it. Fix: `crates/farder-crypto/src/about.rs`, `profile_sync.rs` `sync_about`; `set_profile_effect` sends. Test: selftest `wishes`.

## A poll shows fewer votes than it has until the next one comes in (2026-12-29)
Cause: the answer to "how does this poll stand" replaced a count that had arrived in the meantime; asking two things in a row made it frequent. Fix: `lib/poll.ts` `merged`, what changed while asking stays. Test: selftest `polls`.

## A new slash command does not show up for people who are in the server already (2026-12-29)
Cause: the app read the list once, when the server was opened, and nothing tells it about a change. Fix: `MessageInput.tsx` reads it again with every "/" that starts a message.

## In a call through an online relay one piece of sound in ten is missing, though ping and speed are fine (2026-12-30)
Cause: the internet between the house and the relay loses packets for SOME connections only, always the same ones while it lasts: six of twelve
sent side by side lost 2.5% each, the others none; at worst 146 of 500 in ten seconds. No Farder app was involved, and what reaches the relay leaves it.
A piece crosses that stretch four times when the server is in the same house. One `ping` cannot see it: count several connections at once.
Fix: a lost piece is played from the copy in the next packet. Opus had been asked for copies, but without `set_packet_loss_perc` it makes none, and
nothing ever read them. Test: `a_lost_piece_is_played_from_the_copy_in_the_next_one`.
Not a loss: gaps of 0.6 s every 7 s in a recording of the selftest are the pause in its test sentence.

## On Windows a shared window sometimes shows nothing, or one voice piece in six is lost, though the connection is fine (2026-12-29)
Cause: Windows keeps only 64 KB (about 55 packets) for a program that has not read yet, and drops the rest; a whole picture, sent twice, is more. Measured: 55 of 60, of 100 and of 400 packets came. Fix: `farder_tls::calling` and `listening` ask for 2 MB. Test: `the_system_keeps_a_whole_picture_until_we_read_it`.
Voices: 116 to 128 of 150 pieces were heard before, 144 to 149 with the same fix, three runs each. Why so little sound filled 64 KB is not proven. The connection alone lost none (`every_piece_of_a_voice_arrives_in_order`), and the server's limit on a voice is not it: it counts bytes, though its name says bits. The selftest now fails below nine of ten.

## Reactions count double, or everything arrives twice, after the page loaded anew (2026-12-29)
Cause: `connect_server` put the new connection in the list and left the old one open; its reader kept it alive. Older servers sent nothing there, newer ones serve every connection. Fix: `ServerConnection::end` (`state.rs`).

## Farder open on two computers: one of them stands still (2026-12-29)
Cause: the server kept one connection per person, the newest. Fix: `lines.rs`, one line per device.

## Somebody whose app crashed stays listed in a voice channel (2026-12-29)
Cause: the end of a connection closed the sound, not the place in the channel. Fix: `out_of_every_call` (`handlers.rs`).

## Your name turns into "vk_..." after leaving a server and joining it again within a minute (2026-12-29)
Cause: open requests of the old connection failed up to a minute later and were taken for an old server; no profile was sent any more. Fix: end the connection at once, and `we_ended` (`profile_sync.rs`).

## "Confirm PIN" does not take the digits after "Choose PIN" (2026-12-29)
Cause: `autoFocus` counts only when a field first appears, not when it changes later. Fix: `PinField` (`IdentityGate.tsx`).

## On Linux the app closes as soon as a call starts (2026-12-29)
Two causes. The small window with who is talking was told to let clicks through before it had ever been shown, and the window library ends the program then: `show_through` shows it first. On Ubuntu 22.04 also asking for the list of screens outside the main thread: `screens()` in `test_window.rs`.

## With no microphone the call seems fine, but nobody hears you and nothing says so (2026-12-29)
Cause: a pretend sound system for tests was used when the real one failed. Fix: it is only used in tests, the app says what is wrong.

## Two servers hosted from one app turn into one (2026-12-29)
Cause: both read the same key file. Fix: every hosted server keeps its key in its own folder.

## A pinned or muted chat is forgotten when another one is changed right after it (2026-12-29)
Cause: both changes started from the same file. Fix: `changePrefs` (`channelMarks.ts`) does one after the other.

## Somebody who joins a call late does not get what is being shared (2026-12-29, 95db7d40)
Cause: announced tracks waited for "the" key of that person, and the key of the voice used up the notices of the picture and its sound. Now each waits for its own key.


## A downloaded file replaces one that was there, or would land somewhere else (2026-12-29, 5b8db99a)
Cause: the name came from the other side and was used as it was. Fix: `downloads.rs`, a plain file name only, "name (2)" when it is taken. Every new way to save a file goes through it.

## Somebody in a call goes silent until one of you joins again (2026-12-28, 940f995a; clicks: da559c8c)
Cause: one piece of sound that overtook three others made the listener run ahead of the speaker; all that followed was dropped as too late.

## Starting an unowned server again shows two "general" channels or two everyone roles (2026-12-27, 8eb6bb2d)
Cause: the first set-up ran at every start until there was an owner.

## Your last status change does not reach the others (2026-12-27, e63ae49b)
Cause: the server drops the third change within a second, and nobody says it again. Fix: the app sends them more than a second apart.

## The noise gate lets a steady hiss through (2026-12-27, a412938f)
Cause: noise removal alone takes about one loud hiss in four for a voice. Fix: a voice also has to rise above the quietest moment of the last ten seconds.

## A channel or a message made while a list is loading never shows up (2026-12-25 f859ee52, 2026-12-27 7e6751b3)
Cause: the answer of the slow request replaced what had arrived in the meantime. Fix: `lib/freshInfo.ts` loads again when something changed on the way. Test: selftest `livegap`.

## An optional update is not offered (2026-12-25, 4f52ab4f)
Cause: there are two lists (forced and optional), and one that could not be read ended the search before the other. Fix: `updater.rs`.

## A kicked person who comes back has the wrong name and cannot write (2026-11-28, e22fced1)
Cause: the app trusted its own note "joined" and did not join the signed history again. Fix: ask `GetMembershipStatus`.

## The one who joins a call second hears nobody (2026-11-29, 7ca57bd5)
Cause: every voice event ran in a task of its own, so "track on" could overtake its key; and the key was never offered to people who came later. Lists of who is in a call looked right all along: test the sound, not the list.

## Delete is refused for your own message in #general (2026-11-27, 0fc84beb)
Cause: the signed history did not know the channels of a template, which have no `ChannelCreated`.

## A server that is not on screen shows no unread mark (2026-11-27, fae5d012)
Cause: the last opened channel of EVERY server counted as being read. Only the one of the active server is.

## An older app stops working when a field is added to a message (2026-11-27, 274c14b3)
Cause: structs went over the wire by position. Now by name; the rules are in `docs/modules/protocol.md`, Compatibility.

## The reaction picker is cut off, one emoji per row (2026-11-27, 152dad33)
Cause: drawn inside the scrolling message list. Fix: a portal, placed with `useClickAnchoredPosition`.

## A dialog stays open but cannot be seen (2026-11-26, 07b3913f)
Cause: it was drawn inside a sidebar that got hidden. Fix: dialogs go in a portal on `document.body`.

## No encrypted message opens any more after a member was added (2026-11-26, a0735f97)
Cause: both apps refreshed their keys at once; the one the server refused had already switched to its new key. Fix: switch only after the server's yes.

## Buddy or chat updates are never sent, in the dev app (2026-11-08, a621ac9f)
Cause: a cancelled timer stayed marked as pending after React's dev remount, so no new one was started.

## A reopened encrypted message is locked, but its translation still shows the text (2026-09-19, fab8780f)
Cause: translations live in a module-level Map outside the message and were never removed.

## A delete the server refused looks like it worked (2026-09-19, 74c2ff2a)
Cause: the call was wrapped in an empty `catch {}`. Fix: confirm first, and show the failure. Never swallow errors on destructive actions.

## A deploy script run with `curl | bash` stops halfway with no error (2026-09-19, 30cd226e)
Cause: the script is bash's stdin and `docker compose exec -T` swallowed the rest of it.

## Deploy script tries to run `-E` when already root (2026-09-19, 4e31a18f)
Cause: `$SUDO` is empty for root, so `$SUDO -E` became a bare `-E`. Fix: `$SUDO_E`.

## A random client test fails now and then (2026-09-18, c02ab02a)
Cause: `FARDER_DATA` is one env var for the whole process and tests rewrite it in parallel. Fix: every test that sets it takes the shared lock.

## A picked attachment follows you into the next channel (2026-09-18, eca16add)
Cause: `MessageInput` is not keyed by channel, so its state survives the switch. Fix: clear it when the channel changes.

## Your own encrypted messages show "couldn't decrypt" (2026-08-28 to 08-29; took several fixes)
- 133ee11e: MLS never lets a sender decrypt its own message; the client tried and cached the failure.
- e9c430ed: the server's broadcast arrived before the send returned, so the failure was cached first.
- 2fbb47d4: the real blocker. Hooks run before the PIN is entered, `get_public_key` answers null SUCCESSFULLY, and that null was cached for the session. Never cache a null identity.

## New encrypted messages can't be decrypted after a restart (2026-08-28, ec16e5f7)
Cause: an ordinary rate-limit refusal marked the channel `poisoned`, which blocks every send and decrypt for good.

## Deleted messages come back after a server restart (2026-08-28, 8b88a128)
Cause: on a mesh server the row is derived from the event log; delete removed the row but wrote no tombstone.

## An approved member sees no channels until restart (2026-08-28, 3763b716)
Cause: `server:membership_changed` refreshed the member list but never the channels.

## Nowhere to type in a new encrypted channel (2026-08-28, afff5e7a)
Cause: the "no history" panel replaced the whole view, including the message box. Fix: a banner above the composer.

## Fetching pages loops forever on an empty page (2026-08-26, a2afff87)
Cause: the loop broke out before moving the cursor. Rule: a page must always advance its cursor.

## Role changes don't show until reload; reordering roles does nothing (2026-06-29, b3c14c20, 8f1b13e9)
Cause: `PermissionsChanged` was not forwarded to the UI; role positions were not normalised.

## The app opens on the wrong server (2026-06-28, 701a65db)
Cause: `connect_server` saved "last server" on every connection, including the start-up reconnects.

## A kicked or banned member still sees the server (2026-06-28, 85c2c8bb)
Fix: disconnect, leave voice and remove the server as soon as the event arrives.

## An open menu or profile card ends below the edge after the window was made smaller (2026-12-30)
Cause: `useClickAnchoredPosition` read the size of the window only when its component rendered. Fix: it renders again on `resize`.

## A menu or profile card opens off-screen (2026-06-27 to 28, 6720f7a2, b8a40a3a)
Cause: the webview multiplies `position: fixed` coordinates by the display scale (125 %). Fix: always use `client/src/lib/useClickAnchoredPosition.ts`.

## Everyone is called "Anonymous" (2026-06-27, 0dc697c5)
Cause: `set_member_profile` updated the avatar but never `display_name`.

## The server owner has no admin buttons (2026-05-06)
Cause: `ServerInfo` did not carry the owner's public key, so the client could not recognise the owner.

## "Connection lost" right after launch (2026-05-03)
Cause: React StrictMode opened two connections with one identity and the first one's cleanup removed the second. Fix: a module-level init guard in the client AND a same-owner check before removing on the server.

## Creating something shows it twice (2026-05-03)
Cause: the server's event also reaches the creator. Fix: de-duplicate by ID in the reducer.

## A pulled frontend fix does not show up
Cause: WebView2 keeps a cache across restarts. Fix: Ctrl+Shift+R in the window before looking for a bug.

## The desktop client breaks after a shared type changed, though the workspace builds
Cause: `client/src-tauri` is not in the root workspace. Fix: build both, and run `npx tsc --noEmit`.

## A button exists but does nothing, or new UI looks unstyled
Cause: an `invoke` name with no registered command, or a class missing from a theme. Check: `scripts/seam_audit.py`, `scripts/reachability_audit.py`, and grep the class in `client/src/themes/*/theme.css`.

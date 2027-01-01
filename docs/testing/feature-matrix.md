# Feature matrix - what is actually verified

One row per feature. Status is only ever one of:

- **VERIFIED** - run on the real path and the result observed (evidence column says how).
- **UNVERIFIED** - built, compiles, unit tests may pass, but nobody has seen it work.
- **BROKEN** - seen failing.

"Real path" means the two-client self-test (`scripts/selftest/`): two separate
Windows copies of the app, each with its own throwaway identity, talking to each
other, driven through their real windows. Unit tests do not count.

Goal this serves: a chat app friends can use locally, later offered as a free
alternative to the big clients, and kept portable to Android and Apple
(see `docs/modules/portability.md`).

Last updated: 2026-11-26.

## Test tiers

| Tier | What it is | Last result |
|---|---|---|
| T1 Rust workspace | `cargo test --workspace --no-fail-fast` | 1010 pass, 0 fail (2026-11-15); the `farder-mls` store tests used to fail in parallel (shared at-rest key) and now hold a lock, fixed 2026-11-14 |
| T2 Client crate | `cd client/src-tauri && cargo test -- --test-threads=1` | 250 pass, 0 fail (2026-11-15) |
| T3 Frontend | `client/scripts/run-unit-tests.sh` + `npx tsc --noEmit` | 91 pass, tsc clean |
| T4 Audits | `scripts/seam_audit.py`, `reachability_audit.py`, `doc_audit.py` | all three pass (2026-11-15) |
| T5 Real path | two Windows instances, driven over WebView2 DevTools: `scripts/selftest/run-selftest.ps1` | 2026-11-15: 17 scenarios, 70/70 checks PASS in one run on the latest code (core 9, dm 7, buddy 5, edit 3, direct 4, unread 4, popup 3, attach 2, garble 2, admin-garble 5, powers 4, voice 3, strip 2, themes 6, relaunch 6, direct-relaunch 3, tray 2); includes the app-as-library change; relay and direct servers |
| T5b Real path without a screen | the same driver, two real Linux copies on invisible screens: `scripts/selftest/invisible-pair.sh`. The pages run in a Chromium beside the app, with every command and event passed on to it; the app's own web view and its command channel are not exercised, nor what `invisible-pair.mjs` lists. It does not take the place of T5 | 2026-12-29: core, helpers, dm (without the buddy list window), marks, spoiler, find, forum, threads, groups, edit, direct, unread, forward, attach, report, livegap, everyday, safety, powers, themes, garble, phone: all checks pass |

## Core chat (what friends will use)

| Feature | Status | Evidence / note |
|---|---|---|
| Create identity, PIN gate | VERIFIED | selftest core + relaunch (unlock with PIN) |
| Create a server | VERIFIED | selftest core (relay-hosted default) |
| Create an invite link | VERIFIED (relay and direct) | selftest core; the first-run Translation dialog covers the app until skipped, which may be what chris hit on 2026-11-09. |
| Join from an invite (second identity) | VERIFIED (relay) | selftest core, incl. the "Join it?" confirmation |
| Send / receive text, both directions | VERIFIED | selftest core |
| Direct messages (encrypted) | VERIFIED | selftest dm: open from member list, send, recipient gets the conversation and reads it, reply from a small chat window. Found and fixed 3 bugs on the way (server announced every DM to the whole server; recipient never saw the DM; DM history opened from the list showed ciphertext) |
| Encrypted channels (two online apps, text) | VERIFIED | `ubuntu-suite.sh e2ee`, 7/7 three runs in a row (2026-11-26, a0735f97): owner makes it in Server Settings, both apps show the lock, each reads the other's messages, both end on one epoch, further messages still open both ways, and no file the server wrote holds the words (a normal-channel line IS found, so the search can see). Found and fixed: a refused key refresh forked the device off alone, and adding a member wiped the owner's refresh history (so both apps refreshed at once); pre-Welcome message cached as "couldn't decrypt" forever; pre-join message looked like tampering; friend missed the first message. NOT checked: attachments, 3+ members, reconnect mid-refresh |
| Quit and relaunch: still joined | VERIFIED (relay and direct) | selftest relaunch + direct-relaunch: B still in the direct server with no re-invite, chat works again. This was chris's reported bug (fixed 8ab9a69, now confirmed on the real path) |
| Message edit / delete (own message; other person sees both) | VERIFIED | selftest edit. 2026-11-27: Delete had broken on log servers since #19/#20 (refused in #general: "cites a channel unknown to the log"); fixed in the fold, selftest edit 3/3 again. Also fixed: edits/deletes on a server not on screen were ignored and the local readable copy of a deleted message was kept |
| Reactions (hover, +, pick; the other person adds the same one) | VERIFIED | selftest everyday (2026-11-28): B sees count 1, A sees 2 |
| Pin a message (right-click > Pin Message; both see it marked) | VERIFIED | selftest everyday (2026-11-28). Found and fixed: the right-click menu was a hand-made copy without Pin and Report (only an attachment's menu had them); and the pin/edited markers were only in the header, so a follow-up line in a group showed neither (the server had pinned it). Both pinned by the failing run |
| @mention (the person mentioned sees it marked as about them) | VERIFIED | selftest everyday |
| Search messages (magnifier) finds a line | VERIFIED | selftest everyday |
| Owner makes, renames and deletes a channel; the other app follows each | VERIFIED | selftest everyday: Server Settings > New Channel, right-click > Edit Channel > Save Changes, right-click > Delete Channel + confirm |
| Temporary sessions (Curse Voice style): start, a stranger joins by link, chat, +10 min, Keep, end, refused after | VERIFIED | `ubuntu-suite.sh session` 11/11 (2026-11-28). Found and fixed on the way: the server refused `ResolveInvite` to session members (#52/#53); the app loaded the server before the signed-history join finished and, with no server-wide broadcast for a temporary member, stayed on "Not a member"; one refused DM request stopped the rest of the server load; voice channels had no chat. Automatic endings: server tests with short clocks only |
| Server unreachable: actions say so plainly | VERIFIED | `ubuntu-suite.sh offline` (2026-11-28): with the server stopped, Create Invite Link, Start session and the guest-link section say "Not connected to this server right now ... Farder keeps trying to reconnect" (was "failed to write request frame", and "guest links are not available on this server"; reported by chris while clicking a left-open TEST window whose server the suite had stopped). The Linux-server suites now close their test windows at the end |
| Report a message (right-click > Report Message) | VERIFIED | selftest report (2026-12-25): with and without a copy, the owner is told on screen, reads it in Server Settings > Reports and closes it; `ubuntu-suite.sh e2ee`: a report in an encrypted channel hands over no text unless asked. Found and fixed: moderators were never told about a new report |
| Threads: create, both see the link and the number of replies, order, reopen, a line sent meanwhile | VERIFIED | selftest threads (2026-12-25). Found and fixed: a new thread had no link until the channel was reloaded; reopened threads were newest first; a thread under a private channel was readable by everyone, and its name was sent to everyone |
| Copying a server's setup: saved, looked at, added, nothing there changed | VERIFIED IN PART (real app and server, stand-in browser) | `invisible-pair.sh "core forum"` (2026-12-29) and server tests; the Windows run is still to come. NOT seen: the window that asks where to save the file |
| Pinning and muting one conversation, sounds for messages | VERIFIED IN PART (real app and server, stand-in browser) | `invisible-pair.sh "core dm marks"` (2026-12-29): 3/3; the Windows run is still to come. Found and fixed: two quick changes could undo each other |
| Spoilers on words and pictures; pictures and profile pictures big | VERIFIED IN PART (real app and server, stand-in browser) | `invisible-pair.sh "core spoiler"` (2026-12-29): 3/3; the Windows run is still to come |
| Search by person, day and file; copying a role | VERIFIED IN PART (real app and server, stand-in browser) | `invisible-pair.sh "core find"` (2026-12-29): 2/2; the Windows run is still to come |
| Rules: when this happens, do that; what they may never do; settings in nine skins and at 900x560 | VERIFIED IN PART (real app and server, stand-in browser) | `invisible-pair.sh "core rules"`: 7 passed (2026-12-29). Against a server of version 16 the settings say that it is older. The Windows run is still to come |
| Greeting, roles on joining, role menus, questions before joining, suggestions, tickets, repeating messages and events, alerts for videos and streams, kept messages, leaving a server | VERIFIED IN PART (real app and server, stand-in browser) | `invisible-pair.sh "core helpers"` (2026-12-29): 13/13, with a stand-in for YouTube and Twitch; the Windows run is still to come. The real YouTube feed was read by a unit test. NOT seen: the real Twitch |
| Forum channels: posts with titles, answers, order, unread, closing, deleting, search, switching to and fro | VERIFIED IN PART (real app and server, stand-in browser) | `invisible-pair.sh "core forum threads"` (2026-12-29): 9/9 and 4/4, nine skins looked at; the Windows run is still to come |
| Kick, ban, unban from the member list; the member's app shows what happened | VERIFIED | `ubuntu-suite.sh only moderation` (2026-11-28), 5/5. Found and fixed: (1) a kicked member who came back with a new invite was not re-joined to the signed history (the app trusted its own "joined" note), so he showed as `vk_...` and could not post; (2) a refused join (banned, bad link, server off) showed NOTHING on screen, only the console; now a plain toast ("You are banned from this server..."); (3) kick/ban/timeout errors were set inside the menu as it closed, so never seen; now toasts; (4) the Ban dialog used fixed colours, now themed. Not a bug (corrected 2026-11-28): the Garble row arriving ~30 ms after the menu opens moved Kick, but only the test robot could click in that frame; the test now waits for the menu to settle |
| Second server, and a direct (non-relayed) server | VERIFIED | selftest direct: create, invite (points at 127.0.0.1), B joins, chat both ways |
| Attachments (picture: stage by drop, send, recipient loads it) | VERIFIED | selftest attach (drop event emulated; the native file-picker dialog itself is not drivable) |
| Voice channels: create, both join, rosters agree, leave; each HEARS the other | VERIFIED | selftest voice (2026-11-29): rosters AND sound: each side decrypts and decodes the other's audio (frames_heard about 280 in 6 s, mock microphone). Found and fixed: the person who joined second heard nobody (voice events handled out of order and dropped; the audio key never re-offered to a late joiner). Same check in a temporary session with a temporary member (`ubuntu-suite.sh session`). Real speakers and microphone by ear: still Part 6 |
| Translated channel names, categories, topics and events (languages already downloaded) | VERIFIED (partly) | selftest names (Windows, 2026-12-27): a Chinese channel name reads in English in the list and on top, off brings the original back; `names.test.mjs`; the real engine in Chrome with whole Chinese and Spanish servers. Event cards: not in an automatic test |
| Accounts that a program runs | VERIFIED | `crates/farder-program/tests` (Linux, 2026-12-29): the real program and server; a member decrypts and decodes the sound it plays; nothing of an encrypted channel reaches it. Selftest program (Windows): two real apps |
| Sharing only a sound, without a picture | VERIFIED (voice channel, private call) | selftest voice and messenger (Windows, 2026-12-29), two real apps and a program that plays a tone: B hears it, also after leaving and coming back; the sound of another program does not carry it; no picture is made; the picture can go while the sound stays; it ends with the program |
| Sharing a window or screen, with the sound of the game and without the call | VERIFIED (partly) | `scripts/selftest/game-sound` (Windows, 2026-12-27): the real capture with tones on 10 outputs, the call and Farder's pages are not in it, the game is at full loudness; selftest voice: the chosen window's picture reaches B. Compressing on the graphics card (2026-12-27): `scripts/selftest/gpu-video` on an NVIDIA RTX 3070: colours, sizes up to 4096 wide, keyframes, the way back to the processor, and the streams play in Edge; 8% of one core instead of 73-97%. Selftest voice shows the picture at B once per encoder. Not tried: an AMD or Intel card. Not tried: a real game with friends watching, a Store app |
| Microphone clean-up (noise, echo, even volume), noise gate, clean-up of others | VERIFIED (partly) | Rust tests with made speech, echo through the real mixer and send task; selftest voice: hiss is not sent, words are. Real voices, microphones and speakers in a room: not tried |
| Who is talking, on top of games | VERIFIED (partly) | selftest voice, set to "during every call": the window names the one who talks, lets clicks through, goes where the sample was put, and is gone when switched off or after the call; looked at in nine skins. On top of a real game: UNVERIFIED |
| Who may talk and who may share, per role (Server Settings > Roles), also during a call | VERIFIED | server and voice unit tests; selftest voice (Windows, 2026-12-27): taken away and given back during a call; browser calls still work (`guest-voice.sh`) |
| Sharing a window in a private call, also from the buddy list and a chat window | VERIFIED | selftest messenger (Windows, 2026-12-27): B shares, A watches in a window of its own, stops and watches again; closing the shared window ends it for both |
| Installer: opens `farder://` links, own icon and maker, licences in Settings > About | VERIFIED | `update-test.ps1` 2026-12-27, 18 of 18 with real installers: links open Farder when it is closed and when it runs, uninstalling leaves nothing behind but the person's own data |
| Camera in a voice channel and in a private call, next to a shared screen, for somebody who comes later | VERIFIED (partly) | selftest voice + messenger with a pretend camera (Windows, 2026-12-27); no real camera tried |
| Calls in a group chat: ring, decline, join later, over when one is left | VERIFIED (partly) | selftest groups (Windows, 2026-12-27) with two people; three and more, kick and ban only in the server test |
| Files and pictures in private messages and groups are locked | VERIFIED | selftest forward (Windows, 2026-12-27): B sees it, the server has neither its name nor its contents; app unit tests |
| Soundboard: a sound for everybody in the call, own sounds from a file | VERIFIED (partly) | selftest voice (Windows, 2026-12-27) with made sound; Rust tests with the real send path; not listened to by a person |
| Forwarding a message with its pictures, to a person, group or channel, also on another server | VERIFIED | selftest forward (Windows, 2026-12-27); app and server unit tests |
| Group chats: make, write, change a line, rename, take out, add again, leave | VERIFIED | selftest groups (Windows, 2026-12-27); server, crypto and app unit tests |
| Push-to-talk (hold), mute key, keys chosen in Settings > Voice | VERIFIED (partly) | selftest voice + messenger (2026-12-27), with pretended keys: sound only while held, letters ignored while typing in Farder, mute once per press. A real key, a real game and a program run as administrator: UNVERIFIED |
| Online / Away / Busy | VERIFIED | selftest popup (2026-12-27): the other side sees it, Busy gives no pop-ups. Away by itself after idling: UNVERIFIED |
| Pop-ups: placed by dragging, one card per conversation, resting mouse, quiet for spam | VERIFIED (partly) | selftest popup (2026-12-27); the window is moved without the mouse. A real drag and the small line in a game: UNVERIFIED |

## Windows added on `features-skins-notify-garble`

| Feature | Status | Evidence / note |
|---|---|---|
| Themes (6) apply, text readable, nothing overflows | VERIFIED | selftest themes (screenshots in the results folder). Found and fixed: avatar letters nearly invisible in Candy and Hello Kitty. NOT judged by a machine: whether they look good, and gradient sidebars (contrast not measurable) |
| Close to tray (app survives closing its window, receives messages, pop-up shows) | VERIFIED | selftest tray (the pop-up part with focus simulated). Tray icon/menu clicks, start in tray, start with Windows: UNVERIFIED (Parts 1-2) |
| Pop-up window fits its content (short, long, reply box open; no outline frame) | VERIFIED | selftest popup-size. Found and fixed: the page inherited the main window's frame (border + shadow) and squashed the card, cutting off its bottom |
| Notification pop-up (message from another server: shows it, Reply from the pop-up reaches the sender) | VERIFIED | selftest popup. Background pop-up (focus simulated by overriding the one "has focus" answer) also VERIFIED. NOT automatable: pop-up position/centring, keyboard focus after use: checklist Part 3, chris to eyeball. keyboard stops working in the main window after pop-up testing, pop-up not centred first try, Reply button possibly clipped |
| Autoplay | VERIFIED | `ubuntu-suite.sh only autoplay` (2026-11-27), 11/11, with a real tweet video through the public relay: off by default (poster + Play); right-click > Autoplay their media turns it on and lists the person; their video starts muted in the message (not floating), pauses when scrolled away and resumes; pressing it hands control back (unmuted); not for someone off the list, not for YouTube, not with Data Saver (Settings says why), not with reduce-motion; on again afterwards. Found and fixed: the chat did not follow content that grew after a message arrived (a card loading in ended half below the edge, so autoplay never reached its half-visible rule); after four autoplays the player cap blocked every further video, even Play. NOTE: in the chat only allowlisted providers get a card and only tweets play inline: a direct .mp4 link on any other site shows no card by design (the relay never fetches arbitrary hosts); direct links are previewed only in the pop-up. Pop-up (12th check): a direct video link from a trusted person shows a muted, looping preview in the pop-up; found and fixed: that preview could never appear (it looked the direct link up as a PAGE preview, which the relay answers Unavailable for every direct media link). NOT checked: the OS animation setting itself (emulated) |
| Garbler (own "speak as": B receives garbled words; off restores normal) | VERIFIED | selftest garble |
| Admin garble (moderation) and consent garble | VERIFIED | selftest admin-garble: author keeps own words, others see garbled; stop works; a consensual garble is refused without consent and works after. Delegated powers (grant/revoke "invite" and "garble", enforced on the other side): VERIFIED by selftest powers via the commands; the on-screen powers dialogs themselves not clicked |
| Sound | VERIFIED (chat players) | selftest sound (2026-11-27): the ceiling measured on what reaches the speakers, -24 dB and -6 dB, saved setting; found and fixed: players already on screen were not limited until a reload. Voice-call limiting: Rust tests only (`audio_limit`, `mixer`), not by ear |
| Reply (right-click > Reply) | VERIFIED | `ubuntu-suite.sh only reply` + `e2ee` (2026-11-27): the answer is linked on both screens and in the server's history, in a normal and an encrypted channel; it shows who and what it answers, and clicking it jumps to the original. Found and fixed: on every log server a reply was posted as a plain message (#19/#20: MessageInfo had no event_hash); encrypted replies likewise. The server learns which message answers which in an encrypted channel (designed, sub-4a), never the words |
| Message density | VERIFIED (partly) | `ubuntu-suite.sh ui` (2026-11-27), 14/14, measured in the app: each mode picked in Settings; one-line rows in Compact/IRC/Tiny (26/22/20px), IRC `[hh:mm] <name>` in monospace, Tiny `name:` with no clock, Compact small picture with the clock only on hover, repeated names folded only in Normal/Roomy, long lines wrap, no sideways scroll, contrast >= 13.9 in Velvet and Candy, the choice survives a reload. Found and fixed: the dense modes were ~50px per row and Compact scrolled sideways (hidden reaction bar took a line). Also checked: in Compact/IRC/Tiny a reaction shows inside the list, the right-click menu fits the window and Reply quotes the message. Found and fixed on the way: the reaction picker opened upward inside the scrolling list (near the top only the last few emoji were reachable) and was squeezed into one tall column; it now opens beside the + inside the window as an 8-wide grid. NOT checked by machine: voice messages, a real quit-and-relaunch (a reload was used) |
| Unread markers (dot on another server, highlight on a conversation) | VERIFIED | selftest unread |
| Edge strip (turn on, window appears, shows an incoming message) | VERIFIED | selftest strip. Found and fixed: turning it on hung the app on Windows (window built inside a synchronous command; now async). Also (2026-11-27): Reply from the strip reaches A; a dismissed preview leaves the conversation as a chip with its count; clicking the chip opens it in the main window and clears it (found and fixed: the chip stayed when Farder was already in front). NOT checked by machine: docking position, always-visible, keyboard focus (Part 9) |
| Small window layout | VERIFIED (partly) | `ubuntu-suite.sh ui` (2026-11-27), 9/9 in the app: chosen in Settings the window shrinks to 560x380 with only the list + chat; channels open from the list; a message elsewhere marks that row unread; the server name opens the server list and + Add server its dialog; the gear opens Settings; sending works; Windows' drag minimum is 380x280 and at that size the header and message box fit; Full window returns to 1200x800 with everything back; a reload starts small. Found and fixed: Settings stayed open invisibly after choosing Small window and came back later; the message box was a sliver and Send cut off at 560px. Also (11/11): a DM from Bob shows under DIRECT MESSAGES and opens there; the list stays readable (contrast 17.5 / 11.4) and inside the window in Velvet and Candy. NOT checked by machine: voice + Leave voice (needs a mic), combined with the edge strip, a real quit-and-relaunch. At the minimum size the owner's recovery-key banner takes most of the height (dismissable) |
| Buddy list shows people and channels | VERIFIED | chris 2026-11-09; selftest buddy 2026-11-14 (channels), selftest dm (DM rows under PEOPLE); `ubuntu-suite.sh chatother` 2026-11-27 (a second server's channels and their unread count). Found and fixed: a server not on screen kept its last-opened channel at 0 unread forever, and lines read while a channel was on screen came back as unread after switching server or channel |
| The game somebody plays, next to their name | VERIFIED (partly) | selftest dropped (Windows): B opens a stand-in game, A sees its name; renamed, hidden, switched off, closed. Rust tests: what counts as a game and its name. A real one, League of Legends, was recognised by chance. Other games and shops: not tried |
| Buddy list and account switching: opens after the PIN, never before; follows another skin at once | VERIFIED | selftest accounts and buddy (Windows, 2026-12-27); the same in the real app on an invisible Linux screen |
| Chat window opens, shows messages | VERIFIED (by chris, screenshot 2026-11-09) | for the server that opened; others fixed in 28fe65f, chris reports "they work visually" |
| Chat window: sending updates the window, live lines from others appear | VERIFIED | selftest buddy: typed line shows in the window and reaches B; B's line appears live. `ubuntu-suite.sh chatother` (7/7, 2026-11-27): the same for a server that is NOT the one on screen, and its line does not land in the channel on screen |
| Chat window: typing box visible | VERIFIED | selftest buddy (box inside the window) |
| Outside chats (connectors): the pretend service in the buddy list and a chat window; nothing reaches the Farder server | VERIFIED | selftest connectors 4/4 (2026-12-25), `connectors.test.mjs` 4/4. No real service yet |
| Discord in the buddy list: its website in a walled-off window, a row per person whose chat was opened | VERIFIED (stand-in page) | selftest web-chat 22/22 (2026-12-25): rows by themselves, removed stays removed, menu, one window per person, rename, remove, unread total, pop-up and "new" for a message while the window is closed, one card for two windows, microphone still asked; the page's nine tries to reach Farder all refused. The user signed in to the real Discord and saved people (2026-12-25). On the real Discord, on Do Not Disturb, a message gave a pop-up with the name and 19 people came by themselves (2026-12-26). Not tried: calls |
| Messenger, Telegram, Twitter and Snapchat in the buddy list: rows, order, new, pop-ups, small chat | VERIFIED (stand-in pages) | the real app on an invisible Linux screen (`invisible-linux.mjs`, 2026-12-26): 16/16 with stand-in pages; the scripts in Chrome (`pages.test.mjs`) 4/4; the real sign-in pages load in Edge. Windows self-test 2026-12-26: 4 checks per service pass. Never signed in to the real ones |
| TikTok in the buddy list: rows, new, small chat only with the right name above it | VERIFIED on a stand-in page | Windows self-test `web-chat` (2026-12-31), the real app on an invisible Linux screen, and the scripts in Chrome. Still open: the real site (the unread mark is a guess; `messages?u=` not tried) |
| Google Messages (texts of an Android phone) in the buddy list; one window only; pushed out by another browser | VERIFIED on a stand-in page | the real app on an invisible Linux screen (`invisible-linux.mjs`, 2026-12-31): rows, order, new, small chat, unknown page; the scripts in Chrome (`pages.test.mjs`) 6/6. Windows self-test `web-chat` (2026-12-31): also one window only and the "open somewhere else" pop-up. Still open: the real site |
| Other apps' notifications on an Android phone, shown on the computer | VERIFIED on an emulator (Android 16) | `phone-notes.mjs` 11/11 (2026-12-31): emulator and real Linux app with one account through the public relay: off at first, only chosen apps, what it says, screen off, Farder closed. Bytes on the way: Rust tests. Still open: a real phone, the phone's "restricted settings", Windows, one-time codes |
| Answering a phone's notification from the computer | VERIFIED on an emulator (Android 16) | `phone-notes.mjs` 22/22 (2027-01-01), by hand in the pop-up too, with `practice-messenger/` as the app: goes to the right one of two people, refused when the notification is gone, about somebody else, or answers are off; screen off. Still open: a real phone and real messengers, Windows, a locked phone with a PIN |
| Signal in the buddy list: linked to the phone, own chat windows, pop-ups | VERIFIED (stand-in program) | the same run (also switched on by hand by somebody without any server): linking, people, a message, an answer, a refusal, unlinking. On Windows the real helper program downloads, starts and gives a real code (2026-12-26). Windows self-test 2026-12-26: 2 checks pass. Never linked to a phone |
| Chat window: DMs | VERIFIED | selftest dm |
| Live messages / unread for channels not on screen | VERIFIED | selftest buddy (was broken: app only subscribed to the viewed channel; fixed by useSubscriptions). Unread BADGE: the buddy list's count is asserted by `ubuntu-suite.sh chatother`; the main sidebar's by selftest unread |
| Display name shows right after joining | VERIFIED | selftest dm (was "Anonymous" until reconnect; fixed) |

## Recovery owner (cold key that can take the server back)

| Item | Status | Evidence |
|---|---|---|
| Log rules: name a key, claim, cancel, finish; owner key cannot cancel; recovery key cannot be banned | VERIFIED | 8 unit tests in `recovery_owner_tests`, 4 deliberate breaks caught |
| Server: waiting period on the server's clock, owner read per request, audit trail | VERIFIED | handler test (break caught) + real run |
| App: make key (24 words once), see countdown, start/finish takeover, ownership moves, old owner refused while still connected | VERIFIED | selftest recovery, 7 checks (Windows clients, Ubuntu server, 30 s wait) |
| Banner for every member + nudge for owners without a key; valid-but-wrong phrase refused | VERIFIED | selftest recovery, 9 checks |
| Host-side owner reset (`--reset-owner`): old messages kept, new owner has powers, old owner refused incl. after rejoin and restart | VERIFIED | selftest `ubuntu-suite.sh reset`, 11 checks; 3 unit tests |
| Rotate the recovery key in the app; old words stop working | VERIFIED | selftest recovery, 10 checks |
| Bulk-damage brake: 5 destructive changes per account per 10 min, then "slow down" + audit entry | VERIFIED | 3 unit tests (break caught); `ubuntu-suite.sh brake`, 3 checks on the real stack |
| Takeover pop-up for every member (in-app toast, once per takeover) | VERIFIED | selftest recovery, 10 checks |
| "Reset by its host, rejoin" message for members left out by a host reset | VERIFIED | selftest `ubuntu-suite.sh reset` + unit test |
| Cancellable waiting period for destructive acts; OS-level notification for a takeover; a dedicated reset screen | NOT BUILT | see docs/recovery-owner-design.md |

## Hosting on Ubuntu

| Item | Status | Evidence |
|---|---|---|
| Server runs headless on Ubuntu, prints a setup token | VERIFIED | ran on Ubuntu 24.04 (2026-11-15); 1010 tests pass there |
| Windows client claims a Linux-hosted server and chats | VERIFIED | selftest ubuntu (4 checks), direct connection |
| Backup (automatic, rotated), restore, wipe-and-restore on a Linux server with two clients reconnecting | VERIFIED | 7 unit tests (3 deliberate breaks caught) + real run (selftest ubuntu + ubuntu-restored; server DB read directly) |
| Chat box recovers after the server restarts (request fails at once, 60s limit) | VERIFIED | found by the restore run (box froze disabled); fixed; ubuntu-restored passes |
| systemd: starts, setup token in the journal, auto-restarts after kill -9, stops cleanly (as a USER service, the unit's own settings) | VERIFIED | run 2026-11-15 on Ubuntu 24.04 (WSL) |
| Always-on server container (`deploy/server`): starts, registers at the relay, back after the relay restarts and after `kill -9`, keeps backups | VERIFIED | 2026-12-25, on a home server (Beelink) with two Windows apps through the relay: claim, invite, join, chat 4/4; after `kill -9` history, membership, chat and ownership 4/4. Long uptime unproven |
| systemd system install with `User=farder`, over the internet, long uptime | UNVERIFIED | needs sudo / a real host; never installed |

See `docs/hosting-on-ubuntu.md`.

## Updates and account recovery (2026-12-25)

| Item | Status | Evidence |
|---|---|---|
| Updates: automatic / ask me / off, pushed and optional releases, signed | VERIFIED | `scripts/selftest/update-test.ps1` 2026-12-25: real installers, tampered/foreign-key/older/version-less ones refused, a hosted server updated too. Nothing is published yet, so never from the real address |
| Several accounts on one computer: switch, add, log out from the menu on your own name | VERIFIED | selftest `accounts` (2026-12-25): own key, PIN and servers each; A hosts a server that comes back, and holds the one-Farder lock of a real install. Removing an account is not built |
| Account recovery with an authenticator app and six words | VERIFIED | selftest `account-setup`, `account-restore` (2026-12-25): B's data deleted, back in with a code and the words. The codes were computed by the test, the QR code read by a decoder; no real phone app yet |

## Linux

| Item | Status | Evidence |
|---|---|---|
| Two real apps under X11, in WebKit: chat, a call both ways, sharing a window (also covered), a screen, one program's sound, push-to-talk behind another program, game and music status, idle time, names over a full-screen window, a sound system that dies and comes back | VERIFIED (container) | installed from the `.deb`, and the AppImage, 2026-12-30: 15/15 each |
| Nine themes at two sizes, moving and resizing by mouse, chat window, pop-up with a reply, tray, second start, new account; a chat service's page (one of ours) | VERIFIED (container) | the same: 7/7 and 2/2, pictures looked at |
| Wayland (sway): starts, sharing through the desktop's own window, ends with the shared screen | VERIFIED (container) | installed from the `.rpm` in Fedora 43, 2026-12-30: 4/4, also without a video decoder |
| `.deb` in clean Ubuntu 22.04 and 24.04, `.rpm` in Fedora 43: installs, opens, `farder://`, second start | VERIFIED (container) | `linux-app.sh package`, 2026-12-30 |
| `.deb` in Debian 13, AppImage in Fedora 43 | VERIFIED (container) with an earlier build | the same, 2026-12-29 |
| A real computer with Linux, GNOME, KDE, NVIDIA, real sound devices | UNVERIFIED | |

## Portability (Android / Apple)

| Item | Status | Evidence |
|---|---|---|
| Shared Rust crates + the app crate type-check for Android (NDK) | VERIFIED | `scripts\portability_check_android.ps1 -Client`, 2026-11-14 |
| Android APK builds | VERIFIED | `scripts\android_apk.ps1` produced app-arm64-debug.apk (2026-11-15) |
| Android app installs and runs | UNVERIFIED | never installed anywhere; needs an emulator or phone the owner agrees to use (see portability.md) |
| iOS | UNVERIFIED | pure crates type-check; the rest needs a Mac and the Apple SDK |

See `docs/modules/portability.md`.

## Browser guest links (docs/web-guest-join-design.md)

| Feature | Status | Evidence |
|---|---|---|
| Server: guest invite type, owner switch (off by default), expiry, permission cap | VERIFIED (unit) | 2 tests, cap break caught |
| Gateway: WebSocket to the real server, guest joins with its own key, limited | VERIFIED | `cargo test -p farder-gateway`, 6 tests incl. real server; pin break caught |
| Refusal reasons reach a refused login (expired link etc.) | VERIFIED | same real-server test |
| Browser guest page: WebAssembly crypto, joins a server with a signed history with its OWN key, reads, writes, live messages, text-not-HTML, refresh keeps the guest, wrong code refused | VERIFIED | `bash scripts/selftest/guest-suite.sh`: real Edge, real server, via gateway, 9 checks |
| A guest cannot use the signed history for anything but join/post | VERIFIED (unit) | test + deliberate break caught |
| Caddy routes `/<name>/t` and `/ws/*` over real TLS | VERIFIED (locally) | `GUEST_CADDY=1 ubuntu-suite.sh guestlink` (2026-11-27): the real Caddyfile in Docker (`caddy:2-alpine`, Caddy's own certificate for localhost:8443); Edge opens the link the way a friend does (`https://localhost:8443/ubuntu/t#code`), the page talks wss through the `/ws/*` proxy, and all 10 guest checks pass. Found and fixed: the page used relative paths, so at `/<name>/t` its stylesheet and script were 404 (the old test went to `/guest/index.html` directly and could not see it). On the public site: next row |
| The browser page on farder.xyz: chat and calls with a server behind the public relay | VERIFIED (invisible Chrome) | `guest-live.sh` (2026-12-25): 10 chat + 16 call checks on the real site; the limit of 8 connections counts each visitor (9th dropped, another address gets in). Not tried: a real microphone or phone |
| Owner's in-app screen for guest links: switch, make a link (duration, web name), copy; link then works in a real browser; both apps see the guest and their messages | VERIFIED | `ubuntu-suite.sh guestlink`: 2 + 9 + 2 checks (Windows apps, Ubuntu server, gateway, real Edge) |
| Right-click in the channel list: new channel (also straight into a category), new category, invite, settings | VERIFIED | Windows self-test `everyday` (2026-12-31): a category, a voice channel straight into it, and a plain member is offered neither |
| Guest page on a phone browser | VERIFIED (emulated) | `ubuntu-suite.sh guestlink` (2026-11-27): an emulated iPhone 13 (390x664, touch, mobile browser) joins with the guest link; nothing runs off the side; the box and Send fit (Send 66x42, easy to tap); text 15px; sending by tap works. Fixed: on a phone the channel list is now one row above the messages (it took about a third of the width; messages now get 372 of 390px). NOT a real phone (ADB waits for the owner) |
| Talk and listen in the browser on a session link | VERIFIED (invisible Chrome) | `guest-voice.sh` 18/18 direct and 18/18 through a real relay (`GUEST_RELAY=1`), delay about 0.15 s, also with the app's own Rust voice code. Not tried: a real microphone, phones, Firefox, Safari |
| A browser link without setup for servers on the default relay | VERIFIED | selftest `web-link` (the link appears in the dialog). The public page it opens is not deployed yet |

## Mesh steps 1-2: a verified copy on another machine (docs/mesh-hosting-status.md)

| Feature | Status | Evidence |
|---|---|---|
| `FetchLog` (owner/replica only, paged, with genesis) | VERIFIED (unit) | 2 tests |
| Owner allows replicas; verified database snapshots in pieces; replica cannot make replicas | VERIFIED (unit) | handler test + snapshot tests |
| `farder-replica` against the real server: refused until allowed, verified copy with data, bad copy rejected, revoke stops copies | VERIFIED | `cargo test -p farder-replica` |
| Attachments (files) copied, checked against their hash, redacted ones removed; the read-only copy serves them | VERIFIED | `cargo test -p farder-replica` (2026-11-26) + `ubuntu-suite.sh failover`: A posts a picture through the app, the replica fetches it (1 fetched), and with the host killed B fetches it over the backup route byte for byte and it loads on screen. NOT checked: large files, non-image files, a file redacted while the host is down |
| Owner allows a copy machine from the app (Server Settings > Backup copy, matched by its short key) | VERIFIED | `ubuntu-suite.sh failover` (2026-11-26) |
| `farder-replica --invite <the app's join link>` (address taken from the link) | VERIFIED | same suite: exit 3 before allowed, exit 0 + copy after; unit tests for the link forms |
| Read-only copy keeps the host's server name (name saved in the database) | VERIFIED | `cargo test -p farder-replica` (proven to fail without the fix) + suite |
| Host killed (`kill -9`): the app moves to the backup address, shows the banner, reads history FROM the copy, sending refused with the plain reason | VERIFIED | same suite: on the copy after 36 s; route + history checked through the connection, not the screen; nothing written to either database |
| Host back: the app leaves the copy by itself and sends to the host | VERIFIED | same suite: banner gone after 11 s, A sees B's message |
| Promotion (a copy becomes the host) | VERIFIED | `ubuntu-suite.sh promote` (2026-11-27): host killed, both apps on the copy; the owner clicks Backup copy > Make it the host; B's banner goes and B writes (13 s); the old host restarted: the apps stay on the new host; the new host stopped: B reads on the old host with a 'moved' banner and its send is refused. Databases: the new host has the post-promotion messages, the old host none, and nothing B tried reached the old host. Server side #24/#26 (owner-signed HostTerm), app side fencing (`get_moved_host`, `promote_copy`). The restarted old host asks the copy and goes read-only by itself (#38). The copy runs with `--backup-dir`: no backup before the promotion, one right after (#43). NOT built: the old host following the new host as a copy; merging its tail |
| One account on two computers and a phone at once: each gets what the others write; a call on one stays when another app starts or stops | VERIFIED | 2026-12-29, two Linux apps on invisible screens and the Android app in an emulator, one account against another person: every direction on all three; the call heard 238 of 240 pieces both ways throughout. That was before an app that connects again began to end its old connection; not repeated since. 2026-12-30, two Windows apps: when an app connects again during a call, the call ends for it cleanly (no microphone stays on, the others see it leave) and it can join again. NOT with a running Windows app as one of the devices, and not with real phones |
| An app that connects again (its page loads anew) gets everything once | VERIFIED | self-test `everyday` on invisible Linux screens: one thumbs up counts 1 after a reload. Before the fix it counted 2 |

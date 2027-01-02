# The phone's notifications on the computer

> **File(s):** phone: `gen/android/.../Hearing.kt`, `MainActivity.kt` (`hear`, `hearing`, `apps`), `client/src/lib/phoneApps.ts`, `client/src/components/PhoneApps.tsx`; both: `client/src-tauri/src/own_letters.rs`; server: `pass_to_own_devices` in `connection.rs`
> **Last reviewed:** 2026-12-31

What other apps on somebody's Android phone tell (a text message, a parcel) also pops up on their computer. Needs Farder on both with the **same
account**, and a server of protocol 29 (`MIN_VERSION_FOR_OWN_LETTERS`) that both are connected to. **Off on both until switched on, and no app is chosen
at first.** Answering from the computer is a third switch on the phone, off as well.

## How it goes

1. `Hearing` is an Android notification listener. Its person allows that in the phone's own settings; an app put on by hand (not from a store) may first
   need "Allow restricted settings" on its page there.
2. It keeps quiet unless the app is chosen, and about: Farder itself, what is always there (players, downloads, calls), summaries of a group, what the
   phone shows silently, what must not be on a locked screen at all, and the same words again. Newer phones take one-time codes out before Farder sees them.
3. The page (`phoneApps.ts`, at most 30 a minute) calls `send_phone_note`, which seals it with a key made from the account's own secret.
4. `OwnLetter` goes to one server after the other until one says that another device of the account got it (`OwnLetterPassed`). Servers after that one are not asked.
5. The server hands it to the other connections of the same account and forgets it: no file, no log. It learns that this account sent itself
   something, when, and about how long; not from which app, nor what.
6. The computer (`on_letter`) drops what it cannot open, has seen before, or is over 10 minutes old, and shows the rest in Farder's own pop-up, by the
   same choices as every pop-up (what it may say, busy, in a game, none at all). Never in the system's notifications: those keep a history.

## Answering

1. Allowed on the phone, and the app's notification has a Reply: the letter also carries a name for that notification (random, new each time Farder
   starts). The computer's pop-up then has Farder's own Reply, unless its pop-ups take no answers or do not say who it is.
2. The answer goes back as a sealed `Answer` (`answer_phone_note`, at most 1000 characters), never to a Farder server as a message.
3. `Hearing.answer` looks at the notification **as it is at that moment**: gone, answers or that app switched off, about somebody else by now (`placeOf`), or needing an
   unlocked phone, and it is refused. Otherwise it fills in the app's own Reply, as the phone does. Farder never opens or reads the app.
4. `Answered` says what became of it. "Sent" in the pop-up means that the app there took it, not that it arrived. No word within 8 seconds, sending included (the pop-up gives up after 10), is said so, and nothing is tried twice.

Whoever sits at the unlocked computer can answer as the phone's owner, in the chosen apps, to what has just come in; they cannot start a conversation.

## Good to know

- **Farder has to run on the phone**, unlocked once, with "Stay connected" (`phone.md`). Closed, nothing is passed on, also not later.
- The choice of apps stays on the phone, and the page never gets to see a notification of an app that was not chosen.
- What the computer shows by itself (Discord, Google Messages, ...) would come twice; the settings say so.
- The two clocks may differ by up to 10 minutes.

Tests: `own_letters::tests`, the server's `a_letter_to_own_devices_goes_to_those_and_nobody_else`, and `scripts/selftest/phone-notes.mjs` (emulator and a real
Linux app with one account). The answers there go to `practice-messenger/`, a
small app that writes down whom they went to. **Never tried on a real phone, or with a real messenger.**

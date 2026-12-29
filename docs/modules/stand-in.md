# Standing in for the host

**Files:** `crates/farder-server/src/stand_in.rs`, `crates/farder-crypto/src/held.rs`; in the app `client/src-tauri/src/outbox.rs`,
`copies.rs` (`open_saved`, `hand_over`), `commands.rs` (`connect_server`), `client/src/lib/heldMessages.ts`, `SavedCopyBanner.tsx`,
`RefusedMessagesBanner.tsx`.

While the host is off, people go on writing on the copy a member keeps (`copies.md`). When the host is back it gets every message, once.
For that time two machines have taken messages for one server: the first step of the mesh.

## Why the two histories fit together

An ordinary message is an event its author's device signed, chained to that device's event before it (`farder-crypto.md`). A chain has one
writer, so chains taken in at different places cannot contradict each other. The host checks a late event like a fresh one: signature,
membership, leave to write (`handlers::may_write`, for the author), size. So a stand-in can withhold or delay words, but not make them up
or change them. (What it *shows* on the way is not checked by the apps; see `copies.md`.)

**Only messages in ordinary channels, without files.** Everything else is the host's own (roles, channels, reactions, edits, private messages)
or depends on the state of an encrypted group. It waits, and the app says so.

## The stand-in

`farder-server --read-only --db latest.db --keep-messages FILE [--also-here --relay ...]`, started by the app that keeps the copy.

- The copy never changes. The server runs on `stand-in.db`, made from it at each start (`prepare`).
- A message is in `FILE` (signed events, one after the other, `farder_crypto::held`) before anybody is told it was accepted. At the next
  start the ones the copy does not hold yet are taken in again.
- **The copy may be half an hour behind**, so it cannot ask for each device's next number. The first event of a device may leave a gap;
  after that there is none. The rest is checked as the copy knows it.
- Held messages have ids from `HELD_IDS` (2^52) up. The host gives them their real ids; the page drops the held rows at every reconnect,
  read marks come down with them (`withoutHeld`), and a page from another place replaces what is shown (`fromAnotherPlace`).
- Limits: 1000 waiting messages of one person, 20,000 together. A member can only hand in their own; somebody who may keep a copy also brings
  what others wrote (below).
- It cannot become the host (`PromoteToHost` is refused). Taking the server over starts from the copy (`run_server_here`), and the new host is handed the file like
  the old one would be.

## Meeting in one place

Every app tries the host, its own backup addresses, then the open copies in the host's order; a copy that is not open to others comes last
(`connect_server`). Every 20 seconds it asks the host, then the copies that come before the one it is at, and moves when one answers
(`spawn_host_probe`). On arriving somewhere else it brings its own messages along.

## Two copies telling each other

The computer everybody meets at can go off too. So an app that is at another member's copy and keeps one itself (`copies::share_held`, from
`outbox::after_connect`):

1. brings what its own file holds (`SubmitEvent`, also other people's: allowed for the owner and whoever may keep a copy);
2. asks every 10 seconds for what was taken there since the last time (`FetchHeld { from }` -> `HeldEvents { events, next }`; the same people only,
   because the file is from all ordinary channels) and puts it into its own file, each device's events in the order of their chain
   (`held::together`). At most 64 MB.

When that copy goes away, the app opens its own and everything said there is in it, also from people who are not online any more. Whether an event is
genuine is checked where it is used: `StandIn::check` when the copy opens, and the host at the end. `keep_too` never writes while the own copy's server runs.
Protocol version 8; an older copy is only read and written like before.

## Handing over

Everything the app signs goes through `bridge::send_request` -> `outbox::submit`:

- **At a copy:** the event goes into `servers/<history id>/outbox.held`, then to the copy. Refused: out again. No answer: it stays, because the
  copy may have it.
- **At the host:** first the whole outbox, in order, then the new event. Signing on without that would give two events the same number.
  An event the host has already is answered with yes (`event_ingest::is_stored`); a host before version 7 says that the chain is broken, and the
  app then goes on after the host's last one (`outbox::after`).
- **Too fast** (`server-safety.md`): the app waits up to 15 seconds and sends the same one again. A longer wait counts as a refusal.
- **The host refuses one** (somebody lost their leave to write meanwhile): it goes to `refused.json`, `held:refused` is sent and
  `RefusedMessagesBanner` shows the words until they are dismissed. What came after is signed again behind the host's end of the chain, with the
  same words and times (`sign_again`). A message being sent at that moment is signed again too (`commands::chain_recover_once`).

The keeper's app hands over its `FILE` as soon as it reaches the host (`copies::hand_over`), so the words of people who are not online arrive too. The
authors' apps wait 8 seconds, so that the messages normally arrive in the order they were said.

## Not yet

A private message, a file or a reaction while the host is off; what was said in the last seconds before a copy goes off, when its author is gone too, is
only there until that computer or the author is back; several hosts at the same time while everything is up.

## Tests

`handlers::tests::a_stand_in_takes_messages_and_the_host_ends_up_with_each_of_them_once`; `held.rs`, `outbox.rs`, `heldmessages.test.mjs`; with two real
apps: `bash scripts/selftest/ubuntu-suite.sh door` (two people, a refused message), `shared` (the host and then the open copy go off), `keepcopy` (alone, with a restart) and `takeover`.

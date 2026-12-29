# Safety: pace and word filter

> **File(s):** `crates/farder-server/src/pace.rs`, `crates/farder-server/src/word_filter.rs`, `client/src/components/WordFilterTab.tsx`, `client/src/lib/slowMode.ts`
> **Layer:** Server crate, frontend components

## Purpose

What the server does by itself to keep a conversation usable: it stops floods, keeps a channel to its slow mode, and does not take
words, links or invitations that the people running it do not want. It decides about messages only; people are dealt with by hand
(timeout, kick, ban, reports).

## Pace (`pace.rs`)

| Limit | How much | Who is not held to it |
|---|---|---|
| Floods | 10 messages in 10 seconds, over all channels together | the owner |
| Slow mode | one message per `slow_mode_secs` of the channel (at most 6 hours), threads counted with their channel | the owner, and whoever has MANAGE_MESSAGES or MANAGE_CHANNEL there |

`may(conn, state, who, is_owner, channel, written)` gives a `Leave` or the reason; `state.pace.wrote(leave)` counts it once the message
is in. A refused message costs nothing. Counted in memory by the server's own clock; a restart forgets it. It needs no look into a
message, so encrypted channels and private chats are held to it as well.

**What was written while the host was off** arrives all at once. A signed message whose own time is more than a minute old may go by the
times it was written at instead, as long as those keep to the same limits. Such times are the author's word, so only 200 an hour may;
after that the clock counts. The refusals start with `TOO_MANY` or `SLOW_MODE` (`farder-protocol`), and `wait_before_writing` reads the
seconds: the outbox of the app waits up to 15 seconds and sends the same message again, and only a longer wait is a refusal.

Set in the channel's settings, General (`updateChannel(.., { slowModeSecs })`); the audit log says who changed it (`slow_mode_changed`).

## Word filter (`word_filter.rs`)

One filter for the server (`server_settings.word_filter`): `words`, `links`, `invites`. Requests `GetWordFilter` and `SetWordFilter`, both
need MANAGE_SERVER, protocol version 9.

- **Words** are compared whole and in any case, after taking out characters nobody sees. `word*` also stops what starts with it. Several
  words in one line have to follow each other. For languages without spaces the text only has to contain it. At most 500, 100 letters each.
- **Links**: `http://`, `https://` and `www.`. A picture from the GIF search is a file, not a link, and is not stopped.
- **Invites**: Farder and Discord. Links inside this server (`farder://widget/`, `farder://channel/`) are never stopped.

`not_allowed(conn, who, is_owner, channel, text)` is asked for new and changed messages, plain or signed, also by a copy that stands in for
the host and again when that hands them over; for what a command posts, a thread's name and a changed event. Not for reminders (only their
author reads them) or webhooks (made by who manages the channel). The owner and people with MANAGE_MESSAGES are not asked.

**What it cannot do:** encrypted channels, direct messages and group chats are private from the server, so it sees nothing there, and the
settings page says so. Names are not checked. The refusal never says which word it was. Somebody who may keep a full copy of the server has
the list, like everything else in it.

## Tests

`pace::tests`, `word_filter::tests`, `handlers::tests::a_message_has_to_keep_to_the_pace_and_the_word_filter_on_every_way_in` and
`a_stand_in_takes_messages_and_the_host_ends_up_with_each_of_them_once`; with two real apps: self-test scenario `safety`.

# Safety: pace, word filter, hiding and undoing

> **File(s):** `crates/farder-server/src/pace.rs`, `crates/farder-server/src/word_filter.rs`, `crates/farder-server/src/crowd.rs`, `crates/farder-server/src/newcomers.rs`, `crates/farder-server/src/trash.rs`, `crates/farder-server/src/messages.rs` (`set_hidden`), `client/src/components/{WordFilterTab,HiddenMessages,ReportsTab}.tsx`, `client/src/lib/{slowMode,deleteMessage}.ts`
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
times it was written at instead, as long as those keep to the same limits and come after the last message this person wrote by the clock:
nobody gets to write more than they could have in the time that passed. At most 200 an hour; after that the clock counts. It counts for who
wrote the message, whoever sends it in; only the owner and people who may keep a copy hand over the messages of others without a limit.
The refusals start with `TOO_MANY` or `SLOW_MODE` (`farder-protocol`), and `wait_before_writing` reads the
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

## Too many people at once (`crowd.rs`)

A crowd of accounts can come in with one invite. When `most` new people have come within `minutes`, the server lets nobody new in for `close_minutes`, writes a private message to the owner and to people with
MANAGE_SERVER (at most 20), and puts `too_many_joined` into the audit log. Off until somebody sets it (Server Settings, Helpers, `Crowd.tsx`); the door can also be shut and opened by hand.

- **Where:** in the handshake (`connection.rs`), before an account that is no member yet uses its invite: `shut`, then `came_in`, under one lock, so exactly `most` get in. The invite stays good for later. A setup token always works.
- **What counts:** `members.joined_at`, also of people who were banned in the meantime, not of bots. People who come with the link of a temporary session, or as a guest, count and wait like others. After the door is opened, or the time is over, only who comes from then on counts.
- **What it does not do:** it removes nobody. It does not tell accounts of one person from real people.
- Kept in the helpers setting (`Helpers.crowd`); `HelperChange::Crowd` and `Door`, MANAGE_SERVER, protocol 20.

## A check before somebody new can write (`newcomers.rs`)

Whoever joins can read at once, and write only after agreeing to the rules (a text) or answering a question. No person has to let them in. It is off until somebody sets it (Server
Settings, Helpers, `CheckSettings.tsx`); the app shows it above the place where one writes (`NewcomerCheck.tsx`).

- **Where:** `handlers::may_write`, which messages (signed ones too), commands and private messages on this server ask. `newcomers::has_words` lists the requests that put words in front of others
  without it (suggestions, threads, groups, plans, edits), and fetching a picture from an address asks by itself. A new request of that kind has to go on the list.
- **Who:** everybody whose `members.joined_at` is not before the moment it was switched on (`since`), until they have a row in `checks_passed`. Not the owner, guests from a link and people who are
  here for one session: somebody let those in for a while. Programs are asked too (`check` in [programs.md](programs.md)), because every account can say it is one.
- **Answers:** capital letters, punctuation and spaces do not matter. Five tries in ten minutes. What is right is told only to people with MANAGE_SERVER.
- **What it does not do:** somebody new can still react, join calls, press buttons that ask nothing (a ticket) and read. A person who wants to send spam can answer too. While the host is off nobody can pass it.
- `HelperChange::Check`, `GetCheck`, `PassCheck`; protocol 28. An older app gets the refusal in words.

## A timeout by itself (`misuse.rs`)

The word filter and the limit on floods (`pace.rs`) only refuse a message; the writer can try for ever. When `most` messages of one member were stopped within `minutes`, the server gives them an ordinary timeout of
`timeout_minutes`: everybody's app hears it (`MemberTimeoutChanged`), the reason says that it was the server, and `auto_timeout` is in the audit log. Off until somebody sets it (Server Settings, Helpers, `Misuse.tsx`).

- **What counts:** every message, change, thread name, event or command the word filter stopped, and a flood once per burst (tries less than 10 s apart are one). Not slow mode, not rules (`rules.md`), not what a copy hands over, nor a signed message
  that somebody else brings again.
- **Who never gets one:** the owner, and people with MANAGE_SERVER, MANAGE_MESSAGES or TIMEOUT_MEMBERS. Somebody in a temporary session is no member and cannot have a timeout.
- **What it does not see:** what is written in encrypted channels and private chats (the filter does not either); floods count there too.
- Counted in memory, by the server's clock: a restart forgets it. Kept in the helpers setting (`Helpers.misuse`); `HelperChange::Misuse`, MANAGE_SERVER, protocol 21.

## Deleting a channel, and bringing it back (`trash.rs`)

`DeleteChannel` hides a channel from everybody: no number opens it, for the owner neither (`resolve_member_perms`), nor the threads in it. For 30 days (`KEPT_SECS`) it is in the table `deleted_channels`, and whoever could
see and manage it can bring it back (Server Settings, Channels, `DeletedChannels.tsx`): with its messages, files, threads, roles and settings, without a category if that is gone. Those who may see it get `ChannelCreated`
(`ChannelCreatedV2` for an encrypted one), so older apps show it too.

After that, or with "Erase now", `sweep` erases it a few hundred messages at a time: messages, files nobody else uses, threads, reactions, polls, giveaways, events, repeated messages, alerts and webhooks. Never on a copy.
The row stays, without a name, so that a restart does not make the messages again from the signed history. The signed history itself is not rewritten, as with every deleted message.

- Channels deleted by an older server have no row: they get one, and their 30 days start then.
- Not kept: threads, and the channels of temporary sessions.
- `EraseChannel` counts for the [brake](brake.md), like `DeleteChannel`.

## Hiding a message, and undoing a delete

`SetMessageHidden { message_id, hidden }` marks the message (`messages.hidden_by`, `hidden_at`) and sends the others `MessageDeleted`; showing it
again sends `MessageRestored`. While it is hidden every way to read a message leaves it out (history, search, its files, counts), and nobody can
edit, pin, answer or react to it, because `messages::get_message` does not find it. `get_even_hidden` does: only for hiding, restoring, deleting.

| Who hid it | Who can bring it back | Who sees that it exists |
|---|---|---|
| a moderator (MANAGE_MESSAGES there) | a moderator | moderators, in server settings, Reports (`ListHiddenMessages`) |
| its author: a delete that can be undone | the author | nobody |

**Undo** (`deleteWithUndo`): the app hides the message, shows "Undo" for 8 seconds, then deletes it for real. What is waiting is noted in
`localStorage` (`farder:deleting`); an app that was closed in between finishes it later (`finishDeletes`). Until then it is out of sight, but still
on the server.

Not in encrypted channels (somebody's app forgets the words when they are taken away, and could not show them again) and not for polls,
giveaways and events: there a delete is final at once. A thread under a hidden message stays, with its name. Somebody who read the message before
has read it, and a changed app can have kept it. A hidden message is in the server's files and in full copies of it until it is deleted.

## The answer to a report

When a report is decided for the first time, `reports::answer` writes who reported it a private message from the server ("Farder", like a
reminder): the channel, and what came of it. Not who decided. The message itself is not repeated.

## Tests

`pace::tests`, `word_filter::tests`, `handlers::tests::a_hidden_message_is_nowhere_until_it_is_shown_again`, `whoever_reported_something_gets_an_answer`,
`a_message_has_to_keep_to_the_pace_and_the_word_filter_on_every_way_in` and
`a_stand_in_takes_messages_and_the_host_ends_up_with_each_of_them_once`; with two real apps: self-test scenario `safety`.

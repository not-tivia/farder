# Accounts that a program runs (crates/farder-program)

> **File(s):** `crates/farder-program/src/{lib,main,sound}.rs`, `ServerRequest::SayProgram` in `farder-server`
> **Layer:** a program of its own
> **Last reviewed:** 2026-12-30

## Purpose

Lets somebody write a bot for a Farder server in any language. `farder-program` does the login, the encryption and the sound;
the bot starts it, reads one JSON line for each thing that happens, and writes one JSON line for each thing to do. Farder brings
no bot of its own here, only the way in.

It is a crate outside the workspace, because Opus is built with cmake: `cd crates/farder-program && cargo build --release`.

## Start

`farder-program --invite LINK [--dir FOLDER] [--name NAME] [--status TEXT]`

An ordinary invite link lets it in, the first time only. The folder holds its key: one folder is one account. Whoever has
the folder is that account, so keep it private. When the connection is lost it comes back by itself. Exit code 2: the server refuses it, or
is too old (protocol version 10 is needed, 26 for buttons, 28 for the check).

## What it writes (`event`)

| Line | When |
|---|---|
| `{"event":"ready","me":KEY,"name":..,"server":NAME,"channels":[{"id":1,"name":"general","kind":"text"}]}` | Logged in, also after coming back. `kind`: `text`, `voice` or `thread` |
| `{"event":"message","channel":1,"message":7,"from":{"key":..,"name":..,"program":false},"text":..,"reply_to":null}` | Somebody else wrote. Its own messages are not told back. `"files":["cat.png"]` when files came along (their names only) |
| `{"event":"edited","channel":1,"message":7,"text":..}`, `{"event":"deleted","channel":1,"message":7}` | A message was changed or taken away, also one of its own |
| `{"event":"reacted","channel":1,"message":7,"emoji":..,"who":{..}}`, `unreacted` | Somebody else's reaction |
| `{"event":"pressed","channel":1,"card":3,"message":7,"button":2,"label":"No","who":{..},"answer":".."}` | Somebody pressed one of its buttons (numbered from 1). Nobody else is told. While the program is off, pressing says so |
| `{"event":"joined","who":{..}}`, `left` | Somebody is new on the server, or no longer on it. Not: they started or closed their app. It waits up to 10 seconds for a new person's name. Not told: who came while it was off |
| `{"event":"joined_call","channel":5,"who":{..}}`, `left_call` | Somebody joined or left a voice channel |
| `{"event":"played"}` | The sound came to its end by itself |
| `{"event":"stopped","why":..}` | Sharing sound was forbidden meanwhile |
| `{"event":"out_of_call","channel":5}` | It was taken out of the call |
| `{"event":"channels","channels":[..]}` | The channels it can see changed |
| `{"event":"offline","why":..}` | No connection; it keeps trying |
| `{"event":"answer","id":..,"ok":true}` or `{.., "ok":false,"why":..}` | One for every line it was given, with the `id` of that line |

## What it reads (`do`)

| Line | |
|---|---|
| `{"do":"say","channel":1,"text":"..","reply_to":7}` | The answer has the number of the new `message`. `reply_to` may be left out |
| `{"do":"say","channel":1,"text":"..","file":"cat.png"}` | With a file; then `text` may be left out |
| `{"do":"buttons","channel":1,"text":"Tea?","buttons":["Yes",{"label":"No","colour":"#336699","ask":"Why not?"}]}` | A message with up to 10 buttons below it, in an ordinary channel. The answer has its `card` and `message`. `ask` is a question whoever presses has to answer first. With `"card":3` that one gets this text and these buttons instead; `[]` leaves none |
| `{"do":"edit","message":7,"text":".."}` | One of its own |
| `{"do":"delete","message":7}` | One of its own; others need the permission to manage messages |
| `{"do":"react","message":7,"emoji":".."}`, `unreact` | |
| `{"do":"read","channel":1,"count":50,"before":7}` | The answer has `messages`, as in the event. Up to 200; `before` may be left out |
| `{"do":"people"}` | The answer has `people` (with `roles` and `online`) and the server's `roles` (`id`, `name`) |
| `{"do":"give_role","who":KEY,"role":"Friend"}`, `take_role` | Needs the permission to manage roles, and a role above that one |
| `{"do":"timeout","who":KEY,"minutes":10,"why":".."}` | Up to 28 days; 0 ends it. Needs the permission for time-outs |
| `{"do":"check"}` | Whether the server wants something before the program can write (`needed`, `text`, `question`); with `"answer":".."` it answers. The person who runs the program decides what to agree to |
| `{"do":"join","channel":"Lounge"}`, `{"do":"leave"}` | A voice channel |
| `{"do":"play","file":"bell.wav"}` | WAV: 16 bit, 24 bit or float, any rate. Another `play` takes its place |
| `{"do":"play","raw":"/path"}` | 48 kHz, one channel, 16 bit little-endian, from a file or a named pipe, so another program can feed it |
| `{"do":"stop"}`, `{"do":"channels"}`, `{"do":"quit"}` | Closing its input is `quit` too |

A channel is given by its number or its name; any line may have an `id`, which comes back in the answer.
A person is given by their `key`, never by their name: anybody can take any name. Throwing somebody out is not offered: that has to be signed by a person.
Example: `crates/farder-program/examples/greeter.py`.

## Rules

- **Always marked.** It says `SayProgram` at every login, before it takes its name. The server keeps that (`members.program`), it cannot be
  taken back, and the app shows BOT next to the name in the member list, in a call and at every message (the page in a browser does not show it yet). The owner of a server cannot be a program.
- **No powers of its own.** It is a member like any other. It can do what its roles allow, and the audit log says that it did it: roles, slow mode, the limit on fast writing, the word filter, kick and ban all apply.
  Playing sound needs the same permission as sharing a screen.
- **It is not told what the server cannot read.** Encrypted channels are not in its list, nothing of them is passed on, and it cannot write there. Private messages are not passed on either.
- **It does not listen in calls.** It opens none of the sound of the others.
- Its sound goes out as shared sound (`TrackKind::ScreenAudio`), encrypted for each person in the call, with a new key for every sound. So people
  see SOUND at its name and can turn it down for themselves (`voice-video-transport.md`).
- A person who writes a bot is responsible for what it plays and for the terms of the services it uses.

## Tests

`cargo build -p farder-server`, then `cd crates/farder-program && cargo test` (`FARDER_SERVER` names another server file). The real program
against the real server: a member opens what it plays, also after coming later; `stop`, a forbidden share, and coming back without the invite.

With the real apps, on Windows: `driver.mjs program` (part of the self-test).

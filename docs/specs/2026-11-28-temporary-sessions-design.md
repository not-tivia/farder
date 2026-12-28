# Temporary sessions ("party" invites, Curse Voice style)

Status: DESIGN (2026-11-28). Owner decisions: chris, 2026-11-28 (quoted at the end).

## What it is

A member with the invite power starts a **session**: Farder makes a voice channel for it and a link. Friends who open
the link join as **temporary members**: they see only that channel (voice and its text chat), and when the session ends
they are signed out and refused from then on. It is for "come play this game with us tonight" without making the
friend a permanent member of the server.

## How a session ends (the creator picks one)

| Mode | Ends when |
|---|---|
| `empty` | nobody has been in the voice channel for 2 minutes, counted only AFTER someone has been in it |
| `manual` | the creator (or the owner) presses **End session** |
| `timed` | its end time passes. Anyone in the session can press **+10 min** (end time = max(now, end) + 10 min, capped at 24 h from now) |

In every mode the creator and the owner can end it at once. A server restart does not end a session by itself: `empty`
starts counting again from the restart (grace period), `timed` keeps its stored end time.

## Sharing

Chosen by the creator when making it:
- **Friends can bring friends** (on): the one link works for anyone (no use limit); temporary members see it in the
  session and can copy it.
- **Off**: the link works for at most N people (the creator picks N, default 5). Temporary members do not see it.
Temporary members never create invites themselves (in the signed history a guest may only join and post).

## The rules (what must hold)

1. **Ending is a server gate.** The server cannot sign a `MemberRemoved` for the owner, so a temporary member stays in
   the signed history's member list. The server refuses them instead, exactly like an expired guest link: at sign-in
   (`auth::authenticate_existing_member`) and on every request (`handle_request`), with the plain reason
   "this session has ended". Open connections of that member get `SessionEnded` and are closed by the server, not
   left to the app. They drop from the voice roster (`leave_all_voice` + `MediaLeft`) and their media streams stop.
2. **Default deny.** A temporary member may use an ALLOWLIST of requests (session info, history/send/edit/delete-own/
   react in the session channel, join/leave the session voice, extend, own profile) and only for the session's
   channel. Every other request is refused. The classification is an exhaustive `match` over `ServerRequest`, so a new
   variant cannot compile without being classified. The stream handlers in `connection.rs` (uploads, downloads, media)
   check the same gate. Member list: only the people in the session.
3. **Permissions inside the session channel:** view, read, send, connect, speak, share (not the guest mask: guests cannot use
   voice). Never: invites, moderation, roles, other channels, DMs, search outside the channel, threads elsewhere.
4. **The sweeper runs only on the writable host** (start-up writable branch and `promotion::promoted_hook`, like #43),
   never on a read-only copy.
5. **Not encrypted, not erased.** The session channel is a normal channel: the server can read it, and ending the session
   deletes the channel from the app but not from the signed history. The create screen and the session's banner say so.
6. **Budget:** making and ending a session do not use the bulk-damage brake's budget; a creator may have at most 3 open
   sessions; a session lives at most 7 days whatever the mode.
7. **Afterwards:** a person whose session ended who later gets a NORMAL invite becomes an ordinary member (the session
   mark is cleared on that join). The creator or owner can **Keep** a temporary member at any time (clears the mark).

## Server model

- Table `sessions(id, name, creator_pk, channel_id, end_mode, ends_at NULL, allow_sharing, max_uses, created_at,
  ended_at NULL, empty_since NULL)`.
- `members.session_id NULL`; `invites.session_id NULL`.
- Requests (appended, `#[serde(default)]` rules in `docs/modules/protocol.md`): `CreateSession { name, end_mode,
  duration_secs, allow_sharing, max_uses }` -> `SessionCreated { session, code }`; `ExtendSession { session_id }`;
  `EndSession { session_id }`; `ListSessions`; `KeepSessionMember { member }`.
- Events: `SessionUpdated { session }` (to session members and moderators), `SessionEnded { session_id }`.
- Sweeper every 15 s: `timed` past its end, `empty` with `empty_since` older than 2 min, any older than 7 days.
- The session channel is made server-side like `CreateChannel`. Check first (`ubuntu-suite.sh newchannel`) that a
  channel made outside the signed history carries posts and deletes on a log server across a restart.

## App

- Invite dialog: **Start a session** (name, how it ends, length for `timed`, friends can bring friends / N people).
- The session channel shows a banner: who made it, how it ends, time left, **+10 min** (timed), **End session**
  (creator/owner), "not encrypted; the server can read it".
- Temporary members: a clock badge in the member list with the time left; the creator's menu has **Keep**.
- When it ends: temporary members see "The session ended" (like the kicked notice) and the server leaves their list.

## Order of work

1. Server: model, gate and scoping, create/end/keep (headless tests: rule 1 by observation, rule 2 per request kind).
2. Server: the three end modes, extend, sweeper (headless tests with a short clock).
3. App: commands, dialog, banner, badge, notice; Windows selftest `session` (create, a friend joins, +10, end, refused).

## Owner's words (2026-11-28)

"let the person who's creating the chat decide if it ends when everyone leaves, or only when they end sessions, or if
they want it time based and allow people in the channel to add x amount of time more to keep the channel alive (simply
a +10 more minutes type button) that the original party invite owner can shut down when they want anyway. Temporary
people can invite their own friends if the creator allows it; i think yes because it would probably just be a url link"

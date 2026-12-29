# Helpers and cards

> **File(s):** `crates/farder-server/src/{helpers,cards}.rs`, `client/src/components/{HelpersTab,JoinQuestions,CardWidget,RoleMenuForm,RoleChecks,ServerChannelSelect}.tsx`
> **Layer:** Server crate, frontend components

## Purpose

What people add bots for elsewhere, done by the server itself: a switch in Server Settings, no program that has to run somewhere, and
nobody else who reads along. Protocol version 12 (`MIN_VERSION_FOR_HELPERS`).

## Settings (`helpers.rs`)

`Helpers` is kept as JSON in `server_settings.helpers`, one field per helper. `GetHelpers` reads all of it; `SetHelper { change }` changes ONE
(`HelperChange`), so an app that does not know a newer helper cannot erase it. Both need MANAGE_SERVER.

### Welcome

| Field | What happens |
|---|---|
| `channel`, `text` | posted there when somebody joins |
| `goodbye` | posted there when somebody leaves, is removed or is banned |
| `private_text` | a private message from the server to the new member |
| `roles` | given to everybody who joins |

`{name}`, `{server}` and `{count}` are filled in, once, so a person called `{server}` stays that. An empty text is not sent.

- **When somebody is new:** on a server with a signed history when that makes them a member (`MemberJoined` without approval, or
  `MemberApproved`), handled in `SubmitEvent`; on an older kind of server at the first login. Not for bots, programs (`programs.md`), guests from
  a link, people who are here for one session, or the owner.
- **Once:** `members.greeted` is 0 for somebody who has not come in, 1 when greeted, and the time they came while their **name** is still on
  its way: the app sends it only after joining. Then `named` (called by `UpdateProfile`) greets them, or after a minute the sweeper does, as
  "Somebody". Whoever was a member before this existed counts as greeted.
- A name the word filter refuses becomes "Somebody".
- A channel that is gone or encrypted, or a role that got power since, is passed over. A helper never stops what set it off.
- Private messages wait in the table `outbox` for the sweeper (`widgets.rs`, every 15 seconds): sent at most once.

### Questions before somebody is let in

`JoinQuestions { text, questions }`: at most five, asked of everybody who comes with an invite that needs approval.

- **While somebody waits** they may do three things besides what everybody may: `GetJoinQuestions`, `AnswerJoinQuestions` and `UpdateProfile`, so that
  whoever decides sees a name (`for_those_who_wait` in `handlers.rs`). Everything else stays shut. Nobody but people with KICK_MEMBERS is told about it.
  Only the name is kept of that profile; the app sends all of it once they are in (`MembershipChanged` in `bridge.rs`).
- Every question needs an answer of at most 500 letters. Each is kept with the question as it was at that moment (table `join_answers`).
- `GetJoinAnswers` needs KICK_MEMBERS, like letting people in. The answers are deleted when it is decided either way, or the person leaves.

## Cards (`cards.rs`)

A card is a message of the server with the widget `{"type":"card","id":n}`, a row in `cards` that says what it is about (`Body`), and its content
in words as the message's text, for apps that know no cards. All helpers use this one kind, so an app can show a card that was thought of later.

- `info` works out what everybody sees (`CardInfo`: title, text, status, buttons with a number of people), each time from what is true now.
- `mine` says which buttons are on for one person. It is only in the answer to them, never in the event `CardUpdated`.
- `press` does what a button is for. The rate limit is that of the other widgets; somebody in a timeout cannot press.
- A card is there for whoever may see its channel. One that is deleted, hidden or not for you gives the same answer.

### Roles people pick themselves

`PostRoleMenu { channel_id, menu, card_id }` posts a menu or changes one: MANAGE_ROLES, and leave to write in that channel. With `one_only`, taking
one gives the others of the menu back.

**Which roles can be given out without a person** (`free_role`): those with nothing beyond what everybody has on a new server
(`DEFAULT_EVERYONE`), on the whole server and in every channel and category. Whoever offers a role has to stand above it (`may_offer`). It is asked again
at every press and every join, so a role that gets power later stops being given out; people who already have it keep it.

## In the app

- `HelpersTab.tsx`: Server Settings, Helpers. `RoleChecks` lists only free roles; the server has the last word.
- `CardWidget.tsx`: shows any card. The gear on a role menu, for who manages roles, opens the same form again.
- `ServerContext.cards` has what the shown cards say, filled by `GetCard` on showing and by `server:card_updated`.

## Tested by

Unit tests in `helpers.rs`; `node scripts/selftest/driver.mjs helpers` with two real apps.

# Helpers and cards

> **File(s):** `crates/farder-server/src/{helpers,cards,tickets,plans,follows,message_log}.rs`, `client/src/components/{HelpersTab,JoinQuestions,CardWidget,CardForm,TicketBar,RoleChecks,ServerChannelSelect,RepeatingPosts,PlanList,Follows,MessageLog}.tsx`, `client/src/lib/repeat.ts`
> **Layer:** Server crate, frontend components

## Purpose

What people add bots for elsewhere, done by the server itself: a switch in Server Settings, no program that has to run somewhere, and
nobody else who reads along. Protocol version 12 (`MIN_VERSION_FOR_HELPERS`); what repeats and the message log need 13 (`MIN_VERSION_FOR_PLANS`), alerts 14 (`MIN_VERSION_FOR_FOLLOWS`).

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
  "Somebody". Whoever was a member before this existed counts as greeted. Rules about joining and leaving (`rules.md`) run together with it, so just as often.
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
- `rev` goes up with every change. Answers and events can overtake each other; an app shows nothing with a lower number than it has.
- `press` does what a button is for. The rate limit is that of the other widgets; somebody in a timeout cannot press.
- A card is there for whoever may see its channel. One that is deleted, hidden or not for you gives the same answer.

### Buttons of a program

`Body::Program` is a message of an outside program ([programs.md](programs.md)). It is that program's own message, not the server's, and pressing does nothing but tell
the program (`ButtonPressed`, to it alone). The numbers of its buttons change with every edit, so a press on a button that was just replaced is refused.

### Roles people pick themselves

`PostCard { channel_id, card: NewCard::Roles(menu), card_id }` posts a menu or changes one: MANAGE_ROLES, and leave to write in that channel. With `one_only`, taking
one gives the others of the menu back.

**Which roles can be given out without a person** (`free_role`): those with nothing beyond what everybody has on a new server
(`DEFAULT_EVERYONE`), on the whole server and in every channel and category. Whoever offers a role has to stand above it (`may_offer`). It is asked again
at every press and every join, so a role that gets power later stops being given out; people who already have it keep it.

### Suggestions

`NewCard::Suggestions(SuggestionBox { title, text, to })` (MANAGE_SERVER) is a card with one button. Pressing it with one answer (at most 1000 letters; the
word filter counts, ten a day for each person) posts another card, `Body::Idea`, in `to` or in the same channel. On that everybody has one vote, for or
against, which can move or be taken back (`card_votes`); who voted what is told to nobody. Its three other buttons, Planned, Done and Declined, are
for who has MANAGE_SERVER: `staff` in `CardButton` only tells the app what to show, `press` checks it. Once done or declined, voting is over.

### Tickets (`tickets.rs`)

`NewCard::Tickets(TicketDesk { title, text, roles })` (MANAGE_SERVER). Pressing its button makes a **group chat** (`group-chats.md`) of the person and everybody
who has one of `roles` at that moment, and answers with where to go (`go_to`). So what is said in it is locked: the server knows that there is a ticket and
who is in it, not what it is about, and for that reason asks no question first.

- It belongs to nobody in it: nobody can take somebody else out or give it another name. Anybody in it can add people, also somebody who got the role later.
- At most 24 who help, those who have been here longest first. Somebody who has blocked the person, or the other way round, is left out. With nobody left,
  no ticket.
- Each person has one open ticket at a desk (pressing again goes to it) and can open five a day.
- `SetTicket { channel_id, open }`, for everybody in it. A closed one can be read but not written in; a week later the sweeper deletes it with all that was said.
- The owner of the server is not in it without one of the roles, as with any private conversation.

## What repeats (`plans.rs`)

`MakePlan { channel_id, what, every, times }`, `ListPlans`, `StopPlan { id }`; all three answer with `Plans`. The app sends every moment of the next year
(`timesFor` in `repeat.ts`), not a rule. So nine o'clock stays nine o'clock when the clocks change, and the server never learns where anybody lives.
`every` is only there to say it in words.

| `PlanWhat` | Who | What happens each time |
|---|---|---|
| `Reminder` | everybody, 20 each | a private message; nobody else can see that it exists, not even the owner |
| `Post` | MANAGE_SERVER | a message of the server in the channel; one more than an hour late is left out |
| `Event` | who may write there, if the server has an event command, or MANAGE_SERVER; 20 each | when one starts, the card of the next is posted, with its own answers |

- The sweeper calls `run_due`. A plan moves on in the same transaction as what it does: at most once, and after the server was off only once for all it missed.
- It ends by itself after its last time, or when whoever made it is no member any more, may not write there (events), or the channel is gone or encrypted.
- `CancelEvent` is about that one event; the next still comes. Deleting its card ends all of them. The app asks which is meant (`EventWidget.tsx`).
- `EditEvent` changes only the one.

## New videos and live streams (`follows.rs`)

`ListFollows`, `AddFollow { follow }`, `RemoveFollow { id }`, `SetTwitchKey { client_id, secret }`; all need MANAGE_SERVER and answer with `Follows`.
At most 50 in a server. `{name}`, `{title}`, `{game}` and `{link}` are filled in. One task (`spawn`) asks; only a host that can write runs it.

| | YouTube | Twitch |
|---|---|---|
| Asked | the feed every channel has, `www.youtube.com/feeds/videos.xml?channel_id=`, each every 10 minutes | `api.twitch.tv/helix/streams`, all at once every minute |
| Needs | nothing | client ID and secret of an app that the owner registers at Twitch |
| Named by | channel ID. Not by @handle: finding the ID of one would need a key or reading web pages | login |
| News | published since it was added and not older than two days; the last three at most | started since it was added, and nobody was live there for an hour |

- What was told is remembered in the same transaction as the message: once, also after a restart.
- **They fail now and then, YouTube's feeds for hours.** Nothing is said in the channel; `trouble` shows it in the settings, and it is asked again.
- **The key** is never sent to an app, is not printed (`Secret`), and is taken out of a copy that somebody else keeps (`snapshot.rs`).
- A build with debug assertions asks `FARDER_TEST_SERVICES` instead, for the self-test.

## Edited and deleted messages (`message_log.rs`)

Off until somebody with MANAGE_SERVER sets a number of days (`HelperChange::MessageLog`, at most 30). `note` is asked before `EditMessage`, `DeleteMessage` and
a deletion in the signed history (`apply_tombstone`) are carried out, and keeps the words, never files.

- **Never:** private and group chats, tickets, encrypted channels, cards and polls, what the server deletes by itself, and what was written before it was on (`since`).
- **Who reads it:** `GetMessageLog` needs MANAGE_MESSAGES, and again for each channel, together with being able to read there. It is not sent to anybody as an event.
- **Everybody is told:** `GetKept` is for every member. The app says it when they delete a message, and in Settings, Privacy.
- **It goes away** after those days, at once when it is switched off, with the messages of a channel that clears itself (counted from when they were
  written), with a deleted channel, and with "delete my data".
- Switched off does not mean that no trace is left: in a signed history the event of a deleted message stays, with a deletion after it. So the app never says that
  nothing is kept, only whether moderators can look it up.

## In the app

- `HelpersTab.tsx`: Server Settings, Helpers. `RoleChecks` lists only free roles; the server has the last word.
- `CardForm.tsx` posts the three kinds of card. `TicketBar.tsx` stands above a ticket, in the main window and in a chat window: who can read it, and Close.
- `CardWidget.tsx`: shows any card, and asks what a button wants to know before it is pressed. The gear on a role menu, for who manages roles, opens the same form again.
- `ServerContext.cards` has what the shown cards say, filled by `GetCard` on showing and by `server:card_updated`.

## Tested by

Unit tests in `helpers.rs` and `handlers.rs` (`suggestions_are_voted_on_...`, `get_pending_members_...`); `node scripts/selftest/driver.mjs helpers` with two real apps.

## Dice and games

`HelperChange::Games { on }`, protocol 27, MANAGE_SERVER; on by default. What they are: [games.md](games.md).

## Counting together (`counting.rs`)

`HelperChange::Counting { channel, start_again }`, protocol 23, MANAGE_SERVER. One channel per server, never an encrypted one. In it people write 1, 2, 3 and so on.

- **Only whole numbers, and nobody twice in a row.** Anything else is refused before it is stored, for the owner and for programs too. Such a refusal does not count towards a timeout.
- **A wrong number**, with `start_again`: it is let through, the server says what was wrong and what the record is, and it starts with 1. Without: it is refused with the
  right one. Nobody can end the game at 0.
- **Late** (a signed message more than a minute old, so written while the host was off) a wrong number is refused and ends nothing. What a copy hands over is always kept,
  and counts only if it is the next one.
- A number cannot be edited. If the last one is deleted, the server says which comes next.
- The state is one setting (`counting`): channel, last number, who wrote it (so that they cannot go on), its message and the record. Another channel starts anew. When
  somebody's data is deleted, their key goes from it.
- `Helpers.counting` has the next number and the record for the settings (`Counting.tsx`).

Tested by `counting.rs`, `handlers.rs` (`a_wrong_number_starts_the_counting_again_...`, signed messages) and the self-test `counting`.

## When somebody's messages keep being stopped

`HelperChange::Misuse` (how many messages, within how long, how long the timeout is), protocol 21. What it does: [server-safety.md](server-safety.md).

## A check before somebody new can write

`HelperChange::Check` (rules, a question, its right answers), protocol 28. What it does: [server-safety.md](server-safety.md).

## When too many people join at once

`HelperChange::Crowd` (how many people, within how long, shut for how long) and `HelperChange::Door` (shut or open now), protocol 20. What it does: [server-safety.md](server-safety.md).

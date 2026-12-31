# Rules: when this happens, do that

> **File(s):** `crates/farder-server/src/rules.rs`, `client/src/components/Rules.tsx`, `client/src/lib/rules.ts`
> **Layer:** Server crate, frontend components
> **Last reviewed:** 2026-12-29

Server Settings, Helpers, for who has MANAGE_SERVER. Protocol version 17 (`MIN_VERSION_FOR_RULES`). At most 50 in a server, table `rules`.

`ListRules`, `SaveRule { id, rule }`, `SwitchRule { id, on }`, `RemoveRule { id }`; all answer with `Rules { rules: Vec<RuleInfo> }`. A `Rule` has a name, one
`when` and up to six `steps`, each a `RulePart` with a `kind` in words. A new kind needs no new request; an app that does not know one shows the rule but does
not open it in its form.

| `when.kind` | Set off by |
|---|---|
| `says` | one of `words` (matched like the word filter: whole words, `play*`) in `channels`, or in every channel; threads and posts count as their channel. Also a changed message, if the word is new in it |
| `joins`, `leaves` | together with the greeting and the goodbye (`helpers.md`), so once, and with the name |
| `gets_role`, `loses_role` | a person gave or took `role`, or somebody picked it from a menu |

| `steps[].kind` | Does |
|---|---|
| `say` | writes `text` in `channels[0]`, or where it was written; for a post in a forum that is the thread under it |
| `tell` | sends `text` to the person privately |
| `give_role`, `take_role` | `role`; only free ones (`cards::free_role`) |
| `stop_message` | the message is not stored; its writer is told which rule it was, not which word |
| `timeout` | the person cannot write for `minutes`; never makes a longer one shorter |

`{name}`, `{server}`, `{count}` and `{channel}` are filled in. After `leaves` only `say` is possible; the last two steps need `says`.

## What a rule may do

- **No more than whoever saved it last.** `trouble` asks that when it is saved, turned on, and every time before it runs: does that person still manage the server,
  read there, write there, delete messages there, give timeouts, stand above the role? If not, the whole rule sleeps and the settings say why. Turning a
  rule on makes you the one who answers for it.
- **Against somebody only from above.** A rule that stops messages or gives timeouts does nothing at all about the owner, its maker, and everybody whose highest
  role is not below its maker's.
- **Only what people do sets one off.** Not what the server, a rule, a bot or a program does. So two rules can never go round.
- **Private stays private.** Never in private chats, groups, tickets and encrypted channels. No text of a message gets into the audit log.
- **No way round.** What stops messages also stops their changes, polls, giveaways, events, suggestions and the names of threads (`handlers::stopped_by_rule`). Rules
  that only answer listen to messages alone.
- **It cannot be used to flood.** A rule talks at most 3 times a minute because of one person, and 30 times altogether; then it is quiet, and the audit log says
  so once (`rule_quiet`). Its other steps go on, or writing the word often would be the way past it. Who set off what is only in memory, for a minute.
- **Guests and people who are here for one session** get no roles and no private messages from rules, and joining or leaving sets off none.
- Rules are not part of a server's setup file (`server-setup.md`).

- **While the host is off,** a copy that stands in (`stand_in.rs`) stops what a rule stops and does nothing else; what it hands over later sets off nothing more.

Code: `heard` is asked before a message is stored (`SendMessage`, `EditMessage`, and `MessagePosted` in the signed history, which is how the app writes), `Heard::run` after; `happened` for the rest. Neither ever fails what set it off.

Tests: `cargo test -p farder-server --lib rules`, `client/tests/rules.test.mjs`, selftest `rules`.

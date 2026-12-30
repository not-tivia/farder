# Levels for writing

> **File(s):** `crates/farder-server/src/levels.rs`, `client/src/components/LevelsSettings.tsx`, `client/src/components/LevelsDialog.tsx`, `client/src/lib/levels.ts`
> **Layer:** server (counts), app (shows)
> **Last reviewed:** 2026-12-30

Off until somebody with MANAGE_SERVER switches it on in Server Settings, Helpers. Protocol 24.

## What counts

- A **minute in which somebody wrote** something is one point, however much they wrote. So writing a lot at once brings nothing.
- Level `n` needs `5 * n * (n + 1)` points: 10, 30, 60, 100, 150 and so on, up to level 200. `needed` in `levels.rs`; the same formula in `levels.ts`.
- Only messages that were **accepted and stored**, by the server's clock. Nothing that the word filter, a rule or the counting game refused, and not what is
  brought back from the history at a start (`reconcile_messages`) or handed over by a copy.
- Channels, encrypted ones too (the server knows who wrote and when, not what), threads and forums. A thread belongs to its channel.
  **Never** private chats, groups or tickets, and not the channels in `quiet`.
- People only: no bots, no programs, no guests from a link, nobody who is here for one session.

## What is kept

One row for each person in `levels`: the total, the last minute that counted (so that it counts once), and whether they do not want to be counted. Not when or
where. The row goes when they leave, are removed or banned, or have their data deleted. Switched off, the totals stay until **Start over**.

**Do not count me** (`HideMyLevel`): the total is erased at once, nothing is counted, and they are not in the list. That wish outlives **Start over**.

## What a level brings

- A message in one channel (`text` with `{name}`, `{level}`, `{server}`), if a channel is set. At most one a minute for each person.
- A role. Only free ones (`cards::may_offer`), asked again when it is given. It is given once, on reaching the level: taken away by hand, it stays away.
  Added later, or when levels are switched on, those who are there already get it at once. It is never taken away by the server.

## In the app

`LevelsButton` stands above the member list while levels are on; `LevelsDialog` shows the first hundred. The profile card shows the level and the place.

## Tested by

`levels.rs`, `handlers.rs` (`a_wrong_number_starts_the_counting_again_...`: signed messages, refused ones, a restart), `client/tests/levels.test.mjs`, and
`node scripts/selftest/driver.mjs levels` with two real apps.

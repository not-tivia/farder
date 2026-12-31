# Statistics of a server

> **File(s):** `crates/farder-server/src/statistics.rs`, `client/src/components/StatisticsTab.tsx`, `client/src/lib/statistics.ts`
> **Layer:** server (counts), app (draws)
> **Last reviewed:** 2026-12-30

Server Settings, Statistics, for MANAGE_SERVER. Protocol 25. The last 7, 30 or 90 days: messages, people who wrote and new members for each day, messages by the
hour of the day, the ten busiest channels, and how many messages there were in as many days before.

- **Nothing is stored for it.** `statistics::get` goes through the messages that are there each time somebody opens the page. Deleted messages and channels are
  therefore not in it, and a channel that forgets its messages after a while (`retention_secs`) counts only what is left.
- **It names nobody.** Only how many different people wrote. On a small server that can still tell who it was; whoever sees this page could read those channels
  anyway: a channel that the asker cannot see (`channel_visible`) is left out of every number, and so are private chats, groups and tickets.
- **People only:** no bots, programs, webhooks and the server's own messages. Somebody who left counts for what they wrote, but is not among new members.
- A thread or a forum post counts for the channel it is in.
- A day begins at midnight of the asker's PC (`ahead`, the distance from UTC now). In the half year with the other clock time, the edges are an hour off.
- It costs one pass over the messages of twice the chosen time while the server's database is held, so it runs only when the page is opened or the time is changed.

## In the app

One accent colour, one scale for each chart, and the same numbers as a table under **As a table** for a screen reader and for copying.

## Tested by

`statistics.rs`, `client/tests/statistics.test.mjs`, and the self-test `levels` (which opens the page after some messages).

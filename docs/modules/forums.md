# Forum channels

> **File(s):** `crates/farder-server/src/forums.rs`, `client/src/components/{ForumView,ThreadPanel}.tsx`, `client/src/lib/{forum,postsSeen}.ts`, `client/src/hooks/useForums.ts`
> **Layer:** Server crate, frontend components
> **Last reviewed:** 2026-12-29

## What it is

A text channel shown as a list of posts, each with a title and its answers together under it. Protocol version 15 (`MIN_VERSION_FOR_FORUMS`).

**In a forum every message is a post.** The first line is the title (`forums::title`), and the server makes the thread for the answers in the
same step as it stores the message (`messages::insert_row` calls `forums::stored`). So whatever can write in a channel can write a post, with
nothing extra: signed messages, webhooks, repeating messages, alerts, polls, programs, and apps that do not know forums.

- **The channel type stays `Text`.** An older app cannot read a channel list with a type it does not know; it sees a text channel with threads.
  Which channels are forums is in the table `forums`, asked with `ListForums` and told with `ForumChanged`.
- **Switching** (`SetForum`, Channel Settings, "Show as a forum") loses nothing in either direction. Messages from before get their thread when
  a page of the list first shows them (`forums::posts`).
- **Not for** voice, announcement or encrypted channels: a thread is always readable for the server.
- **Rights** are those of the channel, also inside the posts (`resolve_member_perms`). Slow mode counts posts and answers together.
- **Covered words** (`||like this||`) are "(spoiler)" in titles and in the list.

## The list

`ListPosts { channel_id, newest, skip, limit }`: pinned posts first (the ordinary "Pin Message"), then where somebody wrote last, or the newest.
`ForumView` asks again 250 ms after `PostChanged`, for as many as it shows. Bold: something new since this computer last showed that post
(`postsSeen.ts`, in the browser storage; what was there at the first look is not new).

## Closing

`SetPostClosed`: whoever wrote the post, or MANAGE_MESSAGES. Afterwards only MANAGE_MESSAGES can answer (`may_write`, so signed messages too).
Whoever wrote it cannot open what a moderator closed. Table `closed_posts`.

## Deleting

**A message that goes takes its thread along**, in every channel (`messages::delete_message`, `delete_messages_before`): nobody could reach
the answers any more, and they stayed on the disk. The thread's row in `channels` stays, marked deleted, so its number is never used again and
`reconcile_messages` does not bring signed answers back at the next start. With the log of deleted messages on (`helpers.md`), the answers are
listed there under the channel. The app is told with `ChannelDeleted` and closes the thread.

## Who hears of it

`broadcast_event` asks `forums::also` what else to tell:

- a new post is a `NewMessage` in the channel, with the usual unread mark and pop-up;
- `PostChanged` goes to everybody reading the forum, for the list only: no mark;
- `PostAnswered` goes to who wrote in that post or follows it, may still read the forum, and has not said no. The app marks the forum and shows a pop-up by the
  usual rules; replying from it answers in the post.

The small chat windows of the buddy list leave forums out: every line in them would be a new post.

## Labels, who may start posts, following

Protocol version 20 (`MIN_VERSION_FOR_POST_LABELS`); on an older server the app shows none of it.

- **Labels** (`post_labels`, `labels_of_posts`): up to 20 in a forum, up to 5 on a post, made in Channel Settings (`ForumSettings` in
  `PostLabels.tsx`, EDIT_CHANNELS). Whoever wrote the post and MANAGE_MESSAGES change them (`LabelPost`); a `staff` label only the latter.
  `ListPosts.label` lists only the posts with one. Removing a label takes it off the posts.
- **A new post gets its labels right after it is sent.** Sending does not say which post it became, so the app looks for its own newest one
  with that title (`ForumView.sent`). If that fails the post stays, and the app says that the labels are missing.
- **Only moderators start posts** (`staff_forums`): `may_write` refuses the others in the forum itself, not in the posts.
- **Following** (`post_follows`, `FollowPost`): yes or no for one post. Who never said hears of answers when they wrote there.
- Labels are not in the signed history and not in a setup (`server-setup.md`).

## Tests

`cargo test -p farder-server --lib forum`, `… --lib post`, `client/tests/forum.test.mjs`, selftest `forum`.

# Spoilers and big pictures

> **File(s):** `client/src/lib/spoiler.ts`, `client/src/components/Spoiler.tsx`, `client/src/components/BigPicture.tsx`
> **Last reviewed:** 2026-12-29

- **Words** between two pairs of bars, `||like this||`, are covered until the reader clicks them. Selecting words in the message box shows a
  "Spoiler" button that puts the bars there, or takes them away again (`toggleSpoiler`).
- **Pictures and files:** the "Spoiler" tick next to a chosen file adds the mark `||picture||` to the text (`markFiles`). It covers all files of
  that message, and they are not fetched before the click (`SpoilerFiles`). The writer sees their own files uncovered. The link of a picture
  inside a spoiler adds the mark as well, because the picture comes along as a file.
- **It is ordinary text**, so it works in locked channels, private chats and forwarded messages, and the server knows nothing of it. An older
  app and the browser page show the bars and the picture: a spoiler is a courtesy, not a protection.
- **Where nothing can be clicked open** the words become "(spoiler)" (`hideSpoilers`): pop-ups, replies, the search, a thread's name,
  translations. Links inside a spoiler get no preview card, which would show what is behind them.
- **`BigPicture`** shows one picture over the whole window; a click or Escape closes it. Opened from the picture in somebody's profile card,
  and with "See it big" in the menu of a picture in a message (in an encrypted channel: with a click on the picture).

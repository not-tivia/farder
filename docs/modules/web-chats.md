# Discord in a Farder window

**What it does:** Settings -> Buddy list -> "Show Discord in the buddy list" adds a **Discord** row. A click opens Discord's own
website in a Farder window; the person signs in there. In somebody's chat, **Add ... to buddy list** in that window's menu gives them
a row of their own, which opens their conversation in a window of its own (so opening somebody never ends a call in another window).
Names can be changed and people removed in the settings.

**Files:** `client/src-tauri/src/web_chats.rs` (windows, menu, list, 5 commands), `components/settings/WebChatSettings.tsx`,
`webEntries` in `client/src/lib/buddy.ts`, `useSmallWindows.ts` (puts the rows in the list).

## Why this way

Discord's Social SDK terms forbid using it in a product that could compete with Discord, and automating a user account or
reading the page with software is against its terms too. So Farder shows the unchanged website and does nothing in it. Discord does not
officially support showing its site inside another app; the settings say so.

## The wall

- The windows are labelled `web-discord` / `web-discord-<id>`: no capability names them, and Tauri refuses all commands, Farder's own
  too, to a page that is not Farder's. **Never add `web-*` to `capabilities/default.json` or give a capability a `remote` address.**
- Farder runs no script in the page. It reads the address (is this a direct conversation, and its number) and the window title (the
  name, the unread number), nothing else. It saves the number and the name, per Farder account, in the settings.
- Only `https://discord.com` and its subdomains open inside. Other addresses, and links meant for a new window, go to the normal browser.
- Own cookie folder: `<Farder's data folder of the account>/web-discord`. Another Farder account has another login.
- The browser asks before the page may use the microphone or camera.

## Limits

- The unread number is Discord's total, only while one of its windows is open. There is none per person.
- Not on phones.

## Tested

`cargo test --lib web_chats` (addresses, titles, the saved list) and the self-test's `web-chat` scenario, with a stand-in page on
the PC (`FARDER_TEST_WEB_CHAT`, debug builds under the self-test only): the rows, the menu, one window per person, renaming, removing,
and nine tries of the page to reach Farder, all refused. The self-test's apps keep all web data in one folder, so the separate cookie folder
is not covered by it.

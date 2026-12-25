# Module: accounts (`client/src-tauri/src/accounts.rs`)

**Purpose:** several accounts on one computer, one open at a time, switched from the menu on your own name.

## Where things are
| what | where |
|---|---|
| the first account | the data folder itself (`~/.farder`), so nothing moves for people with one account |
| every other account | `accounts/<16 hex>/` in it, with the same files (`identity.key`, `servers.json`, `history.db`, `settings.json`, ...) |
| which one to open | the file `active-account` (empty or missing = the first) |
| shared by all | `themes/`, `translation-models/` (`commands::shared_data_dir`) |

`commands::farder_data_dir()` is the OPEN account's folder. `accounts::begin()` fixes it once, first thing in `run`.

## Switching starts Farder again
The key, connections, encrypted channels and loaded messages are all over the process. Ending it is the only way to be
sure nothing of one account is left when the next opens. `switch_account` writes `active-account`, starts a second copy
(which waits until the first is gone: it reads its stdin, that closes with the first process) and exits. The new copy
asks for that account's PIN. **Log out** is the same with the open account's own id.

## Good to know
- Only the open account is connected: no messages or pop-ups arrive for the others, and **servers hosted by an account
  on this computer stop while another is open** (the menu says so first).
- A new account starts with this computer's choices (`COMPUTER_SETTINGS`), above all `update_mode`: somebody who turned
  update requests off must not get them back. After that each account keeps its own settings and look.
- An account that was begun and never got a PIN is not listed, and is used for the next "Add an account".
- Not there: removing an account, or a switch on phones.

## Tests
`cargo test --lib accounts` in `client/src-tauri`; selftest scenario `accounts` (two accounts in one app, for real).

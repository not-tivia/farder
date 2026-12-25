# Getting an account back with an authenticator app: design (2026-12-25)

Built: `farder-crypto::recovery` (locking), `crates/farder-server/src/account_backup.rs` (keeping, codes),
`client/src-tauri/src/account_backup.rs` (the app). Rules reviewed for security before building.

## Plain words
A Farder account is a secret key on the person's computer. There is no Farder company that can reset it. The strongest
spare key is the 24 words, shown when the account is made and again in Settings > Account recovery (behind the PIN).

An authenticator app shows six digits that change. Six digits cannot hold a key, so they cannot bring one back alone.
What they can do is prove to a SERVER that it is you, so the server hands over something it keeps for you:

1. Settings > Account recovery, with one of your servers open. Your app makes **six recovery words**, locks a copy of
   your key with them, and gives the locked copy to that server. You write the words down, scan a square code with your
   authenticator app, and type one code to prove it works. Only then is anything sent.
2. New computer: "Restore with my authenticator app". You give a link to that server (any invite link to it, even an
   old one), the recovery name your authenticator app shows, and the six digits.
3. The server checks the digits and hands over the locked copy. Your computer opens it with the six words.

## Who can do what
| someone who has | can |
|---|---|
| the server (its host, or a stolen copy of its data) | see that you have a backup, read the locked copy and the authenticator secret, and guess words against the copy off line: 2^66 combinations, each about a second and 256 MiB. Not feasible, which is why the words are made for you and you cannot choose your own |
| the relay in between | the same for a copy that passes through it: the app's connection ends at the relay |
| your authenticator app only | get the locked copy (you are told), not open it |
| your six words only | nothing |
| both, and a way to reach the server | your account. Same as having the 24 words |
| your unlocked app, without your PIN | nothing: showing words, setting up and turning off ask for the PIN |
| a connection signed in as you, without your key | see your recovery name and dates. Not replace or remove the backup: that needs the account key's signature, which names the server. The app remembers which server id is behind each address and refuses to sign when it changes, or when two servers in the list claim the same one |
| only the recovery name | 10 wrong codes, then an hour's wait: about 1 chance in 1,400 a day to get a copy they cannot open. They can keep YOUR restore waiting too |
| nothing | not learn whether a recovery name exists |

## The pieces
**Locked copy**, 77 bytes: version, salt, nonce, AES-256-GCM of the key. Argon2id 256 MiB / 4 passes / 1 lane, fixed by
the version byte and never read from the copy. The recovery name is bound in as additional data.

**Codes**: RFC 6238, SHA-1, 6 digits, 30 s (what every authenticator app supports), 20 random bytes made in the app.
The step before, now and after are accepted; a step at or before the last used one never again, the one typed at setup
included. The server's name in the `otpauth://` address is percent-encoded: its host chooses it.

**Recovery name**: 10 random characters without look-alikes, shown as `K7QF2-M9PXT`. Not linked to the public key.

**Server** (`account_backups` table): one row per member. Not in the signed history; taken out of the snapshots
that copies of the server fetch (rows deleted, file rebuilt). It IS in the host's own file backups, so an old backup
still holds a copy you turned off. Deleted when the member turns it off, is kicked, is banned, or leaves through the
signed history. Taking a server off your own list is only local and does not delete it; the page says so.

**Requests**: `SetAccountBackup`, `GetAccountBackup`, `RemoveAccountBackup` (only about the caller; refused for
temporary members and guests). A signed order is good for 5 minutes and must be newer
than the last, also after a removal. A recovery name
another member has is refused, never replaced.

**Before signing in**: `FetchAccountBackup { recovery_id, code }` -> `AccountBackup { blob }` or
`AccountBackupRefused`: one answer for every refusal, after the same work. A code that could not be marked as used
opens nothing. A read-only copy of a server always refuses (it cannot count wrong codes). Frames before the login are
limited to 16 KiB and 10 seconds.

**Being told**: handing out the copy sets `last_opened` (kept when the backup is replaced) and sends
`AccountBackupOpened` to a connected app. At every connect the app also compares name, date and `last_opened` with
what it remembers; anything it did not do itself is a banner until it is read.

**An account already on the computer** is kept in `old-account-<time>-<n>/` before a restore writes a new key. If it
is another account, its device key, message history and per-server state move there with it.

## Limits, said on the page
- If that server is gone, or you are removed from it, so is this way back. Keep the 24 words as well.
- A host can silently delete the copy or not report that it was opened; the app can only compare what it is told.
- A key somebody ELSE has cannot be taken back by this (nor by the 24 words). For a server's owner there is the
  recovery owner (`recovery-owner-design.md`).
- Restoring makes the same account, not its messages: old end-to-end encrypted messages stay on the old computer.

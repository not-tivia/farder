# Keeping a copy of a server in the app

**Files:** `client/src-tauri/src/copies.rs`, `server_manager.rs` (`check_copy`, `serve_copy`), `client/src/components/KeepCopySection.tsx`,
`CopyRequestBanner.tsx`, `lib/serverCopy.ts`; on the server `copy_check.rs`, `snapshot.rs`, `members.rs` (`replicas`, `copy_requests`).

Server Settings > Backup copy > **Keep a copy of this server on my computer**. When the host is off, or gone for good, the
person can still read everything on their own computer.

## Who decides

1. Switching it on sends `AskForCopy`. The owner sees a question in the chat (`CopyRequestBanner`, event `CopyAsked`) that
   says what the friend will be able to read. It waits there until it is answered, also when the owner was offline.
2. Nothing is copied before the yes (`SetReplica`): the server refuses `SnapshotBegin` to anybody else.
3. The owner can take the permission away again. **A copy once made cannot be taken back.** Leaving or being taken out of
   the server ends the permission too.

Every member sees in the same place who may keep a copy: the copies hold their messages too.

The owner never has to ask. A server that runs on this computer has nothing to copy.

## What a copy holds

The whole database and every attachment: all channels, also the ones this person cannot open, private messages between others that are not locked, invite codes, webhook
addresses. Encrypted channels and locked private messages are in it as the server has them: unreadable. Account backups are
left out (`snapshot.rs`). The keys of the server's own bots are in it, so the server refuses anybody who signs in with one.
The copy is a plain file: whoever can use this computer can read it. The switch says so.

## How it is fetched

Over the app's own connection to the server, so it works through a relay too. `start_keeping` runs one task per server while
connected: a copy at once if there is none, then one every 30 minutes, and again 5 minutes after a failure. Each is the whole database
again, so above 83 MB they come less often (`stays`: about 4 GB a day at most; 1 GB every six hours; at least one a day), to spare the disks.

1. `SnapshotBegin`, then `SnapshotChunk` pieces of 256 KB into `incoming.db.partial`; size and SHA-256 must be the announced ones.
2. The app has no database code, so the bundled server checks the file: `farder-server --check-copy FILE` (integrity, and the
   signed history must replay cleanly). The history's id must be this server's.
3. Only then `latest.db` becomes `previous.db` and the new file takes its place. Any failure leaves the older copy alone.
4. The attachments the copy lists, each checked against its SHA-256; files it no longer lists are deleted.

Folder: `<app data>/copies/<hash of the address>/` with `latest.db`, `previous.db`, `latest.json`, `files/` (as `farder-replica`).
A copy that became the host itself is never overwritten (`HostTerm::copy_may_follow`). A copy of a server that left the list stays,
and is listed (and deleted) in Settings > Privacy & Data.

## Reading it

`connect_server` tries the host, then the backup addresses, then this copy: `serve_copy` starts the bundled server with
`--read-only --keep-messages` on a loopback port: messages in ordinary channels can be written there too (`stand-in.md`). `get_connection_route` then says `this computer` and `SavedCopyBanner` tells the person. The app
keeps asking the host every 20 seconds and goes back by itself; the read-only server ends then, and with the app.

## Running the server from it

The host will not come back, and the server is on a relay: while reading their copy the owner sees **Run the server from this computer**
(`run_server_here`). The copy becomes a hosted server of this app with its own key, the owner signs the hosting term, and it answers
under the server's old address: nobody needs a new link (`crypto.md`, `address_claim.rs`). What was written after the copy was made is
not in it. When the old computer comes back, the relay shows its server the newer claim and it stops accepting anything; the app on
it takes the server out of its own hosted ones and leaves the folder alone.

## Letting the others use it

A second switch, off at first: **Let the others use it while the host is off** (`set_copy_open`). They read, and write in ordinary channels (`stand-in.md`).

1. The app tells the host the id its copy has at the relay (`OfferCopy`; the key in `reader/`, always the same one). The host keeps it
   (`copy_doors`), and tells every member: `CopyDoors`, and `CopyStatus.doors` at each connection. Each app saves the list
   (`Friends` in `servers.json`), because it is needed when the host is not there to ask.
2. The host is off: the holder's app opens its copy as always, now also at the relay (`--read-only --also-here --relay`). The relay stands in
   between, so nobody sees the holder's internet address. A copy of a server that is not on a relay uses Farder's own.
3. The apps try the doors in the host's order, at most five; a holder's own copy has its place in that order too. The banner says whose copy it is.
4. The host answers again: everybody goes back by themselves, and the copy closes.

**What the others' app does not take from a holder's word:** the owner and the history id must be the ones the host gave
(`Friends::same_server`), so a holder cannot name a new host; nothing is ever sent there but reading and ordinary messages, which the holder can read in their copy anyway (`ServerConnection::only_reads`);
the list of doors only comes from the host, and holds ids, not addresses. **What it cannot check:** that the messages shown are all of
them, or as they were written. The copy lets in who was a member when it was made.

## Tests

`bash scripts/selftest/ubuntu-suite.sh keepcopy [relay]` and `door` (two real apps); server rules in `handlers.rs`
(`a_member_asks_to_keep_a_copy_and_only_the_owners_yes_counts`); wording in `client/tests/servercopy.test.mjs`. `FARDER_COPY_EVERY=<seconds>`
changes the half hour.

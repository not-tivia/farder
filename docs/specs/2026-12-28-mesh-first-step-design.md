# The mesh, first step: friends keep a server going while its host is off

**Today:** the host is off -> whoever holds a copy (`copies.md`) can read their own. Nobody else can, and nobody can write.
**After this step:** the holder's app lets the other members in, and what they write in ordinary channels is kept and handed to the host
when it is back. Two machines have then both accepted messages for one server, and they end up with the same history. That is the mesh;
later steps make it the normal state instead of the exception.

## Why merging is possible

An ordinary channel message is an event signed by its author's device, chained to that device's previous event (`event_log.rs`). A chain
has one writer, so chains from different machines never conflict; only gaps are possible. The host checks a merged event exactly like a
fresh one: signature, membership, leave to write (`may_write`, for the author), size. A holder can therefore withhold or delay words,
never invent or change them.

Not events, so they wait for the host: private messages, reactions, edits, roles, channels, invites, attachments. Encrypted channels wait
too: their events depend on the group's state (`stale-epoch`).

## Parts

1. **The door.** The reader an app starts for its own copy (`copies::open_saved`) also registers at the relay, under the key it has
   anyway (`reader/server_key`). While connected to the host, the holder's app tells it that id (`OfferCopy { id }`); the host keeps
   `(holder, id)` and gives the list to members with `CopyStatus { doors }`, only for those who may still keep a copy. Apps save the list
   and try: host, own backup addresses, doors in the host's order, own copy. The same order for everybody, so that people meet in one place.
   A holder opens the door only when the host does not answer *them*. The reader checks members as the host would (roles, bans as of the copy).
2. **Standing in.** `farder-server --stand-in` = read-only copy that also accepts `SubmitEvent` with `MessagePosted` without attachments.
   It works on a file of its own (`stand-in.db`, made from `latest.db`), so the copy itself never changes. Accepted events go in a list
   there (`held_events`).
3. **Handing over.** When the host answers again:
   - every app first sends the host its own events that only a stand-in took (kept on disk from the moment they were accepted), in chain
     order, before anything new is signed: otherwise the host would see a gap, and the app would sign a second event with the same number;
   - the holder's app sends all held events too, so words of people who are not online arrive as well.
   Both may happen: an event the host already has is answered with "accepted", without a second row.
   What the host refuses (somebody was banned meanwhile) is told to its author and dropped.
4. **What people see.** Banner: "The host is off. You are on <name>'s copy: what you write in ordinary channels reaches the host when it is
   back." Everything that waits for the host is greyed out as it is today.

## What must never happen

- A chain signed twice at the same number (fork). The outbox is flushed before `submit_event` builds anything; `chain_recover_once` may
  not adopt a host's head while the outbox holds later events.
- Words lost because a newer copy replaced the file: `stand-in.db` is deleted only after the host answered for every held event.
- A holder letting in somebody the host has thrown out since: the copy's member list is up to half an hour old. Said in the switch's text.
- A stand-in that goes on after a takeover: `HostTerm` newer than the copy's -> it closes (as `copy_reload` / `notify` do now).

## Tests

Server: ingest by another member, twice, out of order, after a ban, of a refused author. Real apps: host killed; B enters through A's app,
both write; A's app closed, reopened; host back; both histories and the host's database equal, order kept, nothing twice, the next
message of each accepted; the same with B gone before the host is back.

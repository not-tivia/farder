# From one host to a mesh: where it stands (2026-12-28)

**The goal:** a server lives on one computer at first, with a relay hiding everybody's address. Over time the members' own computers carry it
together, so it stays alive when the owner turns their PC off.

| Step | What it means | State |
|---|---|---|
| One host and a relay | One computer hosts, the relay hides addresses | done |
| Two relays | The server and the apps go on over the second when the first is down | built (`ubuntu-suite.sh tworelays`); `relay.md` |
| Signed history | Messages, joins and bans are signed and chained, so a copy cannot be forged | done; `farder-crypto.md` |
| Copies | A member keeps a checked copy, with one switch in the app or with the tool `farder-replica` | done; `copies.md` |
| Reading while the host is off | The apps go to a copy by themselves, and back | done (`failover`, `keepcopy`) |
| Taking over | The owner's app, or another machine, becomes the host for good; links go on working | done (`promote`, `takeover`); `copies.md` |
| Direct calls | Two people who both allow it talk without the server in between | built (`directcall`); `direct-calls.md` |
| **Going on while the host is off** | Everybody meets at a member's open copy, writes there, and the host gets it all when it is back | **built** (`door`); `copies.md`, `stand-in.md` |
| **No host any more** | Several machines take messages at the same time while all are up, and tell each other | not started |

## What the last step still needs

1. **Open copies tell each other** what they took. Messages fit together already (per-device chains, `held.rs`); what is missing is the line
   between the copies and an order everybody shows alike (the signed `lamport` count, then the author).
2. **The rest of a server as signed events.** Roles, channels, permissions, reactions, edits and private messages are rows in the host's
   database today. Two machines that change them at the same time could not agree. Each needs a signed event and a rule for who wins.
3. **Encrypted channels** need one order for every change of the group's members, so one machine has to be asked for those, or the group has
   to settle them itself.
4. **Who may take part.** A machine that carries the server sees everything the host sees, except what is encrypted. The owner's permission per
   person stays the rule.

`farder-node` (an early experiment for a demo) is not part of this.

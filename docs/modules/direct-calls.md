# Direct calls

> **File(s):** `client/src-tauri/src/direct_call.rs`; `voice_bridge.rs` (sends over the line when there is one), `useCalls.ts`, `CallBar.tsx`, `PrivacyDataSettings.tsx`; server: `CallLetter` in `handlers.rs`; relay: `RelayWhereAmI` in `router.rs`
> **Last reviewed:** 2026-12-28

In a private call between **two** people (`calls.md`), sound and pictures can go straight from one computer to the other instead of
through the server. **Off by default**, because each then sees the other's internet address; used only when both switched it on
(Settings > Privacy & Data > Direct calls). The call bar then says "Direct".

## How it goes

1. The call starts as always, over the server. `voice_join` makes a `Line` for it (`AppState::direct_line`), which stays empty for now.
2. `useCalls` calls `start_direct_call` with the other person's key. Switched off, or a server below `MIN_VERSION_FOR_DIRECT_CALLS`: nothing.
3. Both send letters through the server (`CallLetter`), sealed with a key only the two can make (their identity keys and the channel):
   - `Hello`: "I am willing", with a random number. No address in it.
   - `Here`: only as an answer to a `Hello` or a `Here`; carries the other's number, the own addresses and the fingerprint of a certificate
     made for this call. One with another number (an old letter) is ignored.
4. The addresses: the one in the home network, and the one the relay sees (`RelayWhereAmI`), asked from the very socket the call will use.
5. Both call each other at the same time, so that each router lets the other in. Whoever answers must have the certificate from the
   letter, and both prove the key of the call over that connection (`prove`). Anything else is hung up on.
6. `QuinnServerSession::send_datagram` uses the line while there is one, the server otherwise. What arrives over it goes to the same
   `MediaInboundDispatcher`. The packets are the same sealed ones as over the server.

## When it does not work

- No line within a round (8 seconds), or a line silent for 3 seconds: the server carries the sound. It is tried again, five times.
- Some networks give every connection another address (some phone providers, some offices): then there is no direct line.
- Only IPv4 for now.
- Switching it off during a call ends the line at once; the call goes on.

## Rules

- **Never in groups or voice channels**: the server refuses `CallLetter` there, and unless both are in the call.
- **The server never sees an address in it**, only that letters are exchanged.
- Addresses inside a home network are called only when both are behind the same router (`worth_calling`): anywhere else they would be some
  other device in this home.
- Everything about the call itself (who, how long, muted, keys) still goes through the server.

Tests: `direct_call::tests` (two sides over real sockets), the server's `a_direct_message_is_a_call_between_its_two_people_only`,
`ubuntu-suite.sh directcall` (two real apps; counts the packets that still reach the server).

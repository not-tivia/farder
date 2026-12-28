# Module: server relay-mode (`crates/farder-server/src/relay.rs`)

**Purpose:** lets a Farder server run *relay-only* — instead of binding a public
listener, it dials a relay, registers under its id (its public key, which it proves to hold), and serves each
relay-bridged stream as a client session. This hides the server's IP (no direct
listener). Added in relay Phase 2. Direct mode (no `--relay`) is unchanged.

See the parent design `docs/superpowers/specs/2026-06-06-relay-ip-masking-design.md`
and `docs/modules/tauri-voice.md`/`server-connection.md` for the surrounding flow.

## How it's turned on

`farder-server --relay <addr> [--relay <another>] [--data-dir <dir>]` (`farder` as the address = the relays Farder comes with). When `--relay` is set,
`main.rs` calls `relay::serve_via_relay` instead of binding the direct endpoint.
`--data-dir` (default `./server-data`) holds the server's key (`server_key`) and its public half, the id (`server_id`): `farder_crypto::server_key`, see `crypto.md`.

## Public surface

- `serve_via_relays_until(state, relays, server_key, stop) -> Result<()>`: the same as the next one, at every relay in the list, until the future `stop` resolves;
  then it closes the relay line (`shutdown::goodbye`), which ends every client's stream at once. `main.rs` uses this one.
- `address.rs`: this server's claim to its address (`server_settings.address_claim`, so every copy has it). `renew` makes it, and
  says it again when the owner changed (at each registration, every 30 seconds while registered, and before every snapshot);
  `take_over` completes it at a promotion; `taken_over` gives the first host's address once this machine is the host, and
  `serve_taken_over` then registers under that one too, next to its own; `newer_host` makes a replaced host read-only when the relay
  shows it the claim of the one after it. A read-only copy with `--relay` is reachable under its own id.
- `serve_via_relay(state: Arc<ServerState>, relay_addr: SocketAddr, server_key: Arc<Keypair>) -> Result<()>`
  — dial the relay, send `Message::RelayRegister { server_id }`, answer the `RelayChallenge` with a `RelayProof` (`login::sign_registration`; a relay
  older than proofs says `RelayRegistered` at once, which is accepted), then loop
  `accept_bi()` on the relay connection, serving each bridged stream. Reconnects
  with capped backoff (500 ms → 30 s) if the relay connection drops.

## Per-stream dispatch (the token demux)

Every relay-bridged stream opens with a `farder_protocol::server::RelayStreamRole`
frame (4-byte big-endian length + rmp_serde, matching `connection.rs`):

- `Primary` → `run_relay_primary`: reads the 4-byte big-endian handle stamp
  written by the relay before the `RelayStreamRole` frame, then runs the existing
  `connection::authenticate` (challenge → verify → `ServerFrame::Authenticated
  { session_token }`), which registers the token in the session registry, then
  `connection::main_loop`, then `connection::cleanup_session` (removes the token).
  After auth, registers `VoiceSink::Relayed { relay, handle }` in
  `voice_connections` and `handle -> pk` in `relay_voice_handles`; both are
  removed on cleanup.
- `Session { token }` → `run_relay_aux`: `state.lookup_session(token)` →
  `(member_key, is_owner)` → `connection::handle_auxiliary_stream` (file
  upload/download). An unknown/expired token closes only that stream.

The relay multiplexes all clients onto the server's one connection with no
per-client grouping; the session-token registry IS the grouping mechanism.

## Session registry (`ServerState`, `crates/farder-server/src/state.rs`)

- `register_session(token: [u8; 32], public_key: PublicKey, is_owner: bool)` —
  insert on successful primary auth.
- `lookup_session(token: &[u8; 32]) -> Option<(PublicKey, bool)>` — authorize a
  relay file stream.
- `remove_session(token: &[u8; 32])` — remove when the primary session ends.

Populated in both modes (uniform); only relay file streams consult it (direct
aux streams stay connection-trusted).

## Refactor seam (`crates/farder-server/src/connection.rs`)

The per-client core is `pub(crate)`: `authenticate` (→ `AuthOutcome`),
`cleanup_session`, `main_loop`, `handle_auxiliary_stream`,
`process_inbound_voice_frame`. Direct `handle_connection` and
`relay::run_relay_primary` both compose them; the relay path runs the voice
datagram loop on the relay connection rather than individual Quinn connections.

## Voice over relay (Phase 5b)

Voice is now served server-side over the relay connection:

- `serve_relay_stream` reads the 4-byte big-endian handle stamp from the relay
  before the `RelayStreamRole` frame (authoritative binding of stream to client).
- `run_relay_primary` registers a `VoiceSink::Relayed { relay, handle }` in
  `voice_connections` and `handle -> pk` in `relay_voice_handles` after successful
  auth; both entries are removed on session cleanup.
- `connect_and_serve` runs one voice datagram loop on the relay connection. It
  demuxes incoming `[handle:u32 BE][frame]` datagrams by source handle (looked up
  in `relay_voice_handles` to find the sender's `PublicKey`), then calls
  `connection::process_inbound_voice_frame`, which fans out to each recipient
  tagged by their `VoiceSink` (`Direct` or `Relayed { relay, handle }`).
- `relay_client_endpoint` enables datagrams so the relay connection can carry
  voice packets.
- Stream-key offers ride the bridged control stream (primary session), so the
  E2EE key-exchange path is unchanged.

Note: the CLIENT half (datagram-enabled pinned relay endpoint, the relayed recv
loop, dropping the `voice_join` refusal, un-greying the voice UI) is deferred to
Phase 5b-client and is UNVERIFIED until a Windows + deployed-relay run.

## Trust / limits (this phase)

- `--relay` names no fingerprint, so the server accepts any relay certificate whose key the other end holds; the registration
  proof names that certificate, so it is of no use at another relay.
- Voice IS now served over the relay (server side; see above).
- `server_id` is public (it is in every invite link). `server_key` is secret: who has it is this server.
- Any key may register; only the holder of a key can register under its id.

## Tests

`crates/farder-server/tests/relay_mode.rs` — real-QUIC end-to-end through a
minimal in-test relay double: relayed login + request, file upload/download over
a `Session` stream, and bad-token rejection (primary session unaffected).
`a_login_given_to_one_server_cannot_be_used_at_another`: a member's answer to one server, passed on to another, is refused.

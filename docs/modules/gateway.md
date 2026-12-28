# Module: browser gateway (`crates/farder-gateway`)

> **File(s):** `crates/farder-gateway/src/lib.rs`, `src/main.rs`, `tests/gateway.rs`
> **Layer:** Server side (next to the relay). Step 2 of `docs/web-guest-join-design.md`.
> **Last reviewed:** 2026-12-25

## Purpose

Browsers cannot open raw QUIC or UDP, so they cannot talk to a Farder server. The gateway lets
them: it accepts a WebSocket and carries it to the server's QUIC main stream and back.

It is a **dumb frame pump** on purpose. One WebSocket binary message is one Farder frame (the
gateway adds and removes the server's 4-byte length prefix). It never decodes, signs or invents a
frame and holds no key, so it cannot speak for a guest: the guest's own key, made in the browser,
signs the login (a wrong signature is refused by the server, tested).

What it can see: normal-channel traffic in the clear, exactly as a relay does today. The guest page
must say so. It carries the main stream (chat, history, members) and, for a browser that asks for it,
voice datagrams (below). No uploads.

**What it can and cannot see of voice:** a datagram's 26-byte outer header (kind, session id, frame id,
fragment numbers: it routes on the same bytes a relay does) and its size. It never sees the Opus audio or
a stream key: the browser seals each frame with the guest's own key (`VoiceSender`) and stream keys travel
only wrapped for each peer. The gateway never opens, changes or logs a payload. Tested by capturing every
message that passes through it in a real call and finding neither the Opus bytes nor the key, with a chat
line (in the clear) found in the same capture as the control.

## Voice over the WebSocket (`farder-voice-1`)

A browser opts in by asking for the WebSocket subprotocol `farder-voice-1`; the gateway then answers with
it. From then on EVERY binary message in both directions starts with one byte: `0` = a Farder frame (as
before), `1` = one media datagram. Any other first byte, or an empty message, closes the connection.
Without the subprotocol nothing changes, byte for byte, and the connection never receives a datagram;
other subprotocols are ignored (none is echoed).

| | Browser to server | Server to browser |
|---|---|---|
| `1` + datagram | one QUIC datagram (`send_datagram`, best effort, a failure for one datagram is ignored) | each QUIC datagram becomes one `1` message |
| Checked | at most 1500 bytes, `OuterHeader::parse` succeeds, `TrackKind::Audio`; anything else is dropped (video too) | the same |
| Limit | `datagram_rate` per second (default 100, `--datagram-rate`) with `datagram_burst` (20): over it is dropped, the connection stays | a bounded queue of `down_queue` (50) datagrams, none kept longer than `down_queue_age` (1 s): when full the OLDEST is dropped |

**Voice never delays chat or piles up:** towards the browser Farder frames always go before datagrams,
and a browser that stops reading costs at most the 50 queued datagrams (plus the frames it is owed). The
gateway's QUIC endpoint has datagram buffers (1 MB each way) and a 15 s keep-alive, as the app's.

## Which server a login names

A login signature names the server (`farder_crypto::login::LoginTo`). For a relayed server the page takes the id from its own
link. The page cannot see a direct server's certificate, so for a `--route` the gateway sends ONE text message first,
`{"cert":"<sha256 hex>"}`; all other messages are binary. A guest's key belongs to one link, so a gateway that lied would gain nothing
beyond the guest it already carries.

## Servers behind a relay (`--relay`)

```
farder-gateway --relay <ip:port>,fp=<sha256 hex of the relay's certificate> ...
```

Optional, once; the fingerprint is required (the gateway never connects to a relay it did not pin). With it,
`/ws/<64 hex characters>` reaches the server registered at that relay under that id (the server's
`server_id`): QUIC to the relay with the pinned certificate, `RelayConnect`, then the primary stream marked
`RelayStreamRole::Primary`: what `connect_via_relay` does up to the login; the login itself is the browser's.
The same frame pump and datagrams follow (the relay tags and routes datagrams for the gateway's connection
as for any client). A name in `--route` wins over this; without `--relay` a 64-hex name that is not a route
is a 404. An id the relay does not know ends the WebSocket at once with close code 4404 and the reason
"the relay refused: destination not connected"; a relay or server that cannot be reached, or does not
answer within `connect_timeout` (10 s), ends it with a reason too (never a hang).

## Running it

```
farder-gateway --listen 127.0.0.1:8480 --route main=127.0.0.1:4435 [--route other=host:port,fp=<sha256 hex of its certificate>] [--relay <ip:port>,fp=<hex>] [--trust-proxy <network>]
```

A browser connects to `ws://<gateway>/ws/<route name>`. Put Caddy in front so browsers use
`wss://` (the gateway itself speaks plain WebSocket and should listen on localhost only). A route
with `fp=` pins the server's certificate (SHA-256 of the DER); a route without it does NOT check the
certificate and is for a server on the same machine or LAN only (the server makes a fresh certificate
each start).

As a container next to Caddy (`deploy/gateway/`, steps in `docs/deploy/website.md`) it listens on `0.0.0.0:8480` inside Docker with no
published port, and needs `--trust-proxy` with the range of the network it shares with Caddy.

## Guardrails (all tested)

| Guardrail | Behaviour |
|---|---|
| Route table | Only servers the host listed with `--route`; an unlisted name is refused (404) |
| Certificate pin | A server whose certificate is not the pinned one never gets a frame through |
| Per-address cap | `--max-per-ip` (default 8) simultaneous connections; behind a web server on the same machine the visitor is the last `X-Forwarded-For` entry (believed only from localhost, and from `--trust-proxy <address or range>` for a web server in its own container; a range of /0 is refused); a slot frees when one closes |
| Frame size | Browser frames over `max_frame` (1 MB) close the connection |
| Text messages | Not part of the protocol; close the connection |
| Connect time | Reaching the server or relay (handshake, relay hand-over, main stream) has 10 s (`connect_timeout`) |
| Datagram rate | `datagram_rate` per second per connection from the browser (default 100): the rest is dropped |
| Idle | No traffic in EITHER direction (frames, datagrams, pings from the browser) for 5 minutes closes it. It used to be one 5 minute sleep for the whole connection; it is now reset by traffic (tested with a 1.5 s idle) |

## Tested against the real server

`tests/gateway.rs` starts the real `farder-server` binary and speaks the real protocol over a
WebSocket: an owner claims with the setup token, turns guest links on, makes a guest link; a guest
with its own key joins with it, can read server info, is refused both kinds of invite, a used-up
link admits nobody, and a wrong signature is refused with its reason. It also drives a call: two guests of
one session (joining as the page does: device, invite from the history, `MemberJoined`) `JoinStream`,
`OfferStreamKey`, `EnableTrack`, and open each other's audio with `farder_web::voice::{SenderCore,
ReceiverCore}`; the same through the REAL `farder-relay` binary with the server started `--relay`; a wrong
relay fingerprint, an unknown server id, an old-style connection beside a speaking one, and (against a fake
server that can send datagrams) the tagging, the audio-only filter, the rate cap, drop-oldest with chat
first, the age limit, the bad first byte and the idle reset. Build the binaries first
(`cargo build -p farder-server -p farder-relay`).

Found by that test and fixed in the server: after refusing a login (bad signature, bad or expired
invite) the server dropped the connection at once and the reason could be lost; it now lets the
refusal arrive first (`flush_refusal` in `connection.rs`), so a guest sees "this guest link has
expired" instead of "connection lost".

## Not done

The page uses voice since step 4 (`web-guest.md`, "Calls in the browser"); a browser that is refused the subprotocol by an older gateway retries without it. A certificate pin for a
`--route` server on another machine is tested only with the fake server and on one machine.

## On the public site

Runs on farder.xyz since 2026-12-25 (`deploy/gateway`, `--relay` only, no routes): browsers reach any server registered at the
default relay whose link they hold. Checked there: `scripts/selftest/guest-live.sh`; the ninth connection from one address is dropped while
another address still gets in; an unknown id closes with 4404. Connections use `TCP_NODELAY` (voice is many tiny messages).

# Module: browser guest page (`crates/farder-web`, `website/guest/`)

> **Layer:** website + WebAssembly. Steps 3-5 of `docs/web-guest-join-design.md`.
> **Last reviewed:** 2026-12-25

## Purpose

A friend opens `https://<domain>/<server name>/t#<code>` and chats in the browser as a guest: no
install, no account. The page talks to the server through the gateway (`docs/modules/gateway.md`).

## `crates/farder-web` (WebAssembly)

The SAME Rust as the app and server (`farder-crypto`, `farder-protocol`), so the page cannot drift from
the wire format and the guest's key is made and kept in the browser. The page deals in JSON text and
bytes only. Build with `scripts/build_guest_web.sh` into `website/guest/pkg`, which IS committed (the page is served as-is):
rebuild and commit it with any change to `crates/farder-web`.

| Item | What it does |
|---|---|
| `GuestKey::new() / from_secret(bytes) / secret()` | A throwaway identity; the page keeps the secret in `localStorage` so a refresh keeps the same guest |
| `answer_challenge(frame, invite)` | Signs the server's Challenge with the guest's own key and returns the Authenticate frame |
| `begin_join(id, log_server_id, now)` / `finish_join(id, log_id, invite_event, now)` | The two signed events that make the guest a member of a server with a signed history (device authorization, then "I joined with this invite"). The device key is derived from the identity key with SHA-256 and a label |
| `profile_request(id, name)` | The signed display-name update |
| `link_id(code)` | A short one-way name for a link, used to file the guest key under |
| `encode_request(id, json)` / `decode_server_frame(bytes)` | Requests as JSON in, frames as JSON out |
| `VoiceSender::new(guest, session_id)` | One guest's outgoing audio for one call (`src/voice.rs`). `session_id` is the 16 bytes answered to `JoinStream` (other lengths are an error). Makes its own random stream key; a new call is a new sender. The key, `seq` and `frame_id` have no getter or setter (a settable `seq` or reused key could repeat a nonce) |
| `VoiceSender.wrap_for(peer_public_key)` | The stream key wrapped for one peer (32 bytes, the same form as `keyOf` in `guest.js`): the bytes for `OfferStreamKey` |
| `VoiceSender.seal(opus)` / `.skip()` | `seal` returns a `Datagrams` (`length`, `get(i)`): the datagrams to send, split at `DEFAULT_MAX_DGRAM_PAYLOAD`. `skip` is for a muted or silent frame and moves only `seq`. As in `voice/send.rs` `seq` moves on every call and `frame_id` only on a sent frame (it wraps, as in the app). Running out of `seq` is an error, never a wrap |
| `VoiceReceiver::new(guest, session_id, sender_public_key, wrapped_key)` | One peer's incoming audio. The last three come from the `StreamKeyOffer` event. A key wrapped for someone else is an error |
| `VoiceReceiver.open(datagram)` | `undefined` until a frame is complete, then an `OpenedFrame` with `seq` (a BigInt: a u64 does not fit a JS number) and `opus`. Throws for a datagram of another media session, not audio, tampered, or from a speaker other than the sender of the key; a throw affects only that datagram. A `seq` already opened, or more than 64 behind the newest, is refused (frames a little late still open) |

Voice here is the crypto and datagram framing only: no microphone or codec yet (step 4). The gateway carries the datagrams since step 3 (`gateway.md`, subprotocol `farder-voice-1`), and cannot read them. Errors never
carry key material and the types hold keys, so none derives `Debug`. Checked on the real WebAssembly by
`bash scripts/web_voice_vectors.sh` (fixed cross vectors in `crates/farder-web/tests/voice_vectors.json`, a round trip, the refusals, and that
no key or counter is exposed). Unlike the app, the receiver also checks that the sealed frame's speaker is the sender of the key.

## `website/guest/` (the page)

`index.html`, `guest.css`, `guest.js`. Link forms: `/<name>/t#<code>` (the code is after the `#`, so it
is never sent to the web server or logged) and, for testing, `?server=<name>&gateway=<ws url>#<code>`.
Shows what a guest can and cannot do, and that the gateway can see normal-channel messages. Plain text
channels only; messages are put on the page as text, never HTML. Mind the order: until the guest is a
member of the signed history the server shows no channels, so the page asks for server info again after
joining.

The key and the "joined" mark are kept per LINK (`link_id`), the name per server. The server refuses a guest for good once
their link or session is over, so a new link must be a new guest.

### A session link (temporary sessions, `sessions.md`)

The same page with a session's code instead of a guest code. After joining, the page finds itself in `GetMembers`; a
`session_id` there means it is in a session. It then negotiates protocol version 2 (only those connections are told that a
session changed or ended), reads the session from `ListSessions` and shows its one channel (a voice channel, text only here)
under a banner: name, how it ends with a countdown, "Not encrypted", and **+10 min** for a timed one. Session guests are not
told about new people, so the page asks for the member list again when someone unknown writes. On `SessionEnded`, or when a
later sign-in is refused, it says "The session ended".

**What lets a browser in:** the owner's guest-links switch does NOT apply to session links. The server cannot tell a
browser from the app (the gateway only pumps frames), and a session guest is held to the session's own, narrower rules. A
browser can only reach a server its host listed in the gateway (`--route`), and only with a code made by someone holding
the invite power.

## Safety on the server side

A guest is capped to view/read/send, cannot make invites, and through the signed history may only
submit the device authorization, the join and plain messages (`handlers.rs`, `SubmitEvent`, step 1a).
Their session ends with the link. See `docs/modules/server-permissions.md`.

## Verified

`bash scripts/selftest/guest-suite.sh`: a real Edge browser (Windows) against a real server through the
gateway, 17 checks (2026-12-25). Ordinary guest link: (join screen and privacy note, joining with the link, history, writing, text-not-HTML,
refresh keeps the guest, a second person on the same link with live messages, wrong code refused, no
script errors). Session link: only its own chat, two guests live with names, +10 min for both, refresh, the owner ends it, refused
afterwards, and an ordinary link still working in the same browser. The owner in that test is the Rust fixture `crates/farder-gateway/examples/guest_fixture.rs`.

## The owner's side (in the app)

The invite dialog has a "Guest link" section: the owner switches guest links on, picks how long the link
works (1 hour to 7 days) and the web name (what the host called the server on the gateway), and gets
`https://<site>/<web name>/t#<code>`. Commands: `get_guest_links`, `set_guest_links`, `create_guest_invite`
(`docs/modules/tauri-commands.md`). Verified end to end by `bash scripts/selftest/ubuntu-suite.sh guestlink`; with `GUEST_CADDY=1` the page is served by the real
`deploy/website/Caddyfile` in Docker over TLS and opened at `/<name>/t` (so the rewrite and the `/ws/*` proxy are on the path).
The page's own files are linked by absolute path (`/guest/guest.js`, `/guest/guest.css`): it is served at `/<name>/t`, where
relative links would point into `/<name>/`.

**Sessions:** after starting a session, the dialog shows a browser link next to the app link, and the session's banner can copy it
again. The person types the web name; it is remembered per server on that computer (`lib/invite.ts`). The app cannot know whether
the host really has the server on a gateway, so it says so next to the link. Verified by `ubuntu-suite.sh guestlink` (scenario
`session-web`: link made in the app, opened in Edge, chat both ways, ended).

## Not done

Running behind Caddy over real TLS; phones'
browsers (layout is responsive but untested); voice in the browser beyond the crypto above and the gateway's carrying of it (microphone, playback, codec); encrypted channels; an expired link shown nicely
while already connected.

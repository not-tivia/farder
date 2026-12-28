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
| `answer_challenge(frame, relayed, server, invite)` | Signs the server's Challenge for that server (the id in the link, or the certificate the gateway named: `gateway.md`) with the guest's own key and returns the Authenticate frame |
| `begin_join(id, log_server_id, now)` / `finish_join(id, log_id, invite_event, now)` | The two signed events that make the guest a member of a server with a signed history (device authorization, then "I joined with this invite"). The device key is derived from the identity key with SHA-256 and a label |
| `profile_request(id, name)` | The signed display-name update |
| `link_id(code)` | A short one-way name for a link, used to file the guest key under |
| `encode_request(id, json)` / `decode_server_frame(bytes)` | Requests as JSON in, frames as JSON out |
| `VoiceSender::new(guest, session_id)` | One guest's outgoing audio for one call (`src/voice.rs`). `session_id` is the 16 bytes answered to `JoinStream` (other lengths are an error). Makes its own random stream key; a new call is a new sender. The key, `seq` and `frame_id` have no getter or setter (a settable `seq` or reused key could repeat a nonce) |
| `VoiceSender.wrap_for(peer_public_key)` | The stream key wrapped for one peer (32 bytes, the same form as `keyOf` in `guest.js`): the bytes for `OfferStreamKey` |
| `VoiceSender.seal(opus)` / `.skip()` | `seal` returns a `Datagrams` (`length`, `get(i)`): the datagrams to send, split at `DEFAULT_MAX_DGRAM_PAYLOAD`. `skip` is for a muted or silent frame and moves only `seq`. As in `voice/send.rs` `seq` moves on every call and `frame_id` only on a sent frame (it wraps, as in the app). Running out of `seq` is an error, never a wrap |
| `VoiceReceiver::new(guest, session_id, sender_public_key, wrapped_key)` | One peer's incoming audio. The last three come from the `StreamKeyOffer` event. A key wrapped for someone else is an error |
| `VoiceReceiver.open(datagram)` | `undefined` until a frame is complete, then an `OpenedFrame` with `seq` (a BigInt: a u64 does not fit a JS number) and `opus`. Throws for a datagram of another media session, not audio, tampered, or from a speaker other than the sender of the key; a throw affects only that datagram. A `seq` already opened, or more than 64 behind the newest, is refused (frames a little late still open) |

Voice in the WebAssembly is the crypto and datagram framing only; the microphone, Opus and playback are in the page (step 4, below). The gateway carries the datagrams since step 3 (`gateway.md`, subprotocol `farder-voice-1`), and cannot read them. Errors never
carry key material and the types hold keys, so none derives `Debug`. Checked on the real WebAssembly by
`bash scripts/web_voice_vectors.sh` (fixed cross vectors in `crates/farder-web/tests/voice_vectors.json`, a round trip, the refusals, and that
no key or counter is exposed). Unlike the app, the receiver also checks that the sealed frame's speaker is the sender of the key.

## `website/guest/` (the page)

`index.html`, `guest.css`, `guest.js`, and for calls `voice.js`, `voice-core.js`, `voice-worklet.js`. Link forms: `/<name>/t#<code>` (the code is after the `#`, so it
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

### Calls in the browser (step 4 of browser voice)

A person who opened a SESSION link can join its call: talk and listen. Ordinary guest links have no call (they only see text channels).

**What the person sees:** in the session's channel a **Join call** button and one sentence: calls are end-to-end encrypted, the session's text
is not (the server can read it). Until the click nothing touches the microphone, creates audio or asks for permission (tested: `getUserMedia`
and `AudioContext` call counts are 0). In a call: **Mute** (a pressed button, `aria-pressed`), **Leave**, and who is in the call with "(talking)" in text, not
colour alone. A muted person still listens; somebody who refuses (or has no) microphone joins and listens, and the page says so. Leaving, the
session ending, being removed from the call or a lost connection stop the microphone at once (`track.stop()` is the first thing `stop()` does) and the
page says why. Buttons are real `<button>`s with a visible focus ring; the layout is the same single column on a phone-sized screen.

**Browsers:** needs WebCodecs `AudioEncoder`/`AudioDecoder` with Opus (`isConfigSupported` is asked, no codec library is added), `AudioWorklet` and a secure
context (https, or localhost). Otherwise the button is replaced by one sentence saying calls work in recent Chrome and Edge, and chat works as before.
Only Chromium (Chrome/Edge) was tested. Firefox and Safari were NOT tested.

**The gateway:** the page asks for the WebSocket subprotocol `farder-voice-1` (`voice-core.js` `tag`/`untag`: one byte, 0 frame, 1 datagram). A gateway that does not
know it answers without it and a browser refuses that connection before it opens; the page retries once WITHOUT asking, chat works as today and no call
button is shown (tested through a proxy that removes the header, which is what an old gateway sees).

**The call, in the app's order** (`Call.start` in `voice.js`; `voice/mod.rs` `join_with_config` is the model): `JoinChannelMedia`, `JoinStream`,
new `VoiceSender`, `GetMediaState`, `OfferStreamKey` to each other person, start the encoder, `EnableTrack`. When someone else's `StreamJoined` arrives the page
offers its key to them and sends `EnableTrack` again (as the app does: the server does not replay tracks to a late joiner). `StreamKeyOffer` makes a
`VoiceReceiver` for that person's session id; an offer with the same key again changes nothing, a new key replaces the receiver. A new call is a new `VoiceSender`.

**Sending:** `getUserMedia` (echo cancellation, noise suppression, auto gain, mono 48 kHz) -> `farder-capture` worklet cuts 20 ms frames (960 samples) -> the
`SendGate` (as `send.rs`: nothing when muted, nothing after ~300 ms below the speak threshold 0.008, those frames `skip()`) -> `AudioEncoder` (Opus, 48 kHz mono, voip, 24 kbit/s, 20 ms,
in-band FEC; DTX off because the page gates itself) -> `VoiceSender.seal` -> tagged datagrams. Frames are sealed in the order they were cut, so `seq` follows
the clock. If the socket has more than 8 KB waiting (`bufferedAmount`) or the encoder is more than 5 frames behind, the frame is dropped (`skip()`), never queued.

**Receiving:** `voice-core.js` `JitterBuffer` per person: orders by `seq`, plays after ~60 ms (3 frames), a missing frame is silence, a frame older than the slot already
played is dropped and never played late, and after a late frame the next slot waits 20 ms, so a line that gets
slower (or a sender whose clock is slow) is followed instead of going silent for good. If more than 200 ms is waiting (the sender's clock runs fast) it
skips ahead to 60 ms, so the delay cannot grow in a long call. The clock is the AUDIO clock: the `farder-playback` worklet says "tick" every 20 ms of sound played (a background
tab's timers are slowed down, the audio clock is not); on each tick every person's buffer yields one slot, which goes through that person's own `AudioDecoder` and into
the worklet, which mixes. Silence between frames costs nothing.

**Debug handle:** with `?voicetest=1` in the page address the page sets `window.__farderVoice` (an `AnalyserNode` on what is played, the microphone track and the buffers' counters) for the test. It is off otherwise.

**Headers (`deploy/website/Caddyfile`):** no change needed. The site sets no CSP and no `Permissions-Policy`, so nothing blocks the microphone, the worklet (same origin
module) or WebAssembly. If a CSP is added one day it needs `script-src 'self' 'wasm-unsafe-eval'`, `worker-src 'self'` (worklets) and no `Permissions-Policy: microphone=()`.
Deployed on farder.xyz since 2026-12-25 (`docs/deploy/website.md`).

**Verified** (2026-12-25, `bash scripts/selftest/guest-voice.sh`, headless Chromium 159 on Linux against the REAL `farder-server` and gateway; Windows: `BROWSER_CHANNEL=msedge`, `SHORT=1` skips the 60 s wait):
17 checks, each measuring what a page PLAYS (an `AnalyserNode` on its output, Hann-windowed Goertzel), not what it received. Four browsers each with its own
fake microphone tone (`--use-fake-device-for-media-stream --use-file-for-fake-audio-capture`): A plays B's 880 Hz and B plays A's 440 Hz and neither its own;
muting makes the other side silent and unmuting brings it back; a third person joining late hears both and both hear them; a listen-only person (no microphone) hears both;
Leave ends the track (`readyState === "ended"`) and the others go silent; joining again works (new key); a broken connection ends the track and says why; the session ending ends the call; an old gateway
(no subprotocol): chat works and no button; `/<64 hex>/t#<code>` works (through the stand-in for Caddy, the gateway route renamed: NOT through a relay).
**Delay:** page B mutes, then unmutes while stamping `Date.now()`; page A stamps the first time its output shows 880 Hz; the difference is the delay of the whole path (capture, encode, seal, gateway, server,
open, jitter buffer, decode, worklet). Three samples at about 5 s and three after 60 s in the call: 155/159/156 ms and 147/151/155 ms (medians 156 and 151), the test fails if the later median is more than 60 ms higher. The
`JitterBuffer` counters at the end showed target 3 (60 ms), depth 3, nothing late, nothing skipped.
**The app's own path:** `scripts/selftest/voice-peer` (a crate outside the workspace, because `audiopus` builds libopus with cmake) joins the session as a guest through the gateway with `SenderCore`/`ReceiverCore` and `audiopus` with the settings of
`opus_codec.rs`, sends 700 Hz, and prints the amplitude of 440 Hz it decoded next to the amplitude at 3100 Hz (where nobody plays): the page plays 700 Hz and the app's decoder hears the page, both ways in one run (440 Hz at 0.054 against 0.0000; the amplitude is low because the frames of one speaker are joined without the gaps of lost ones, so the test asks for "far above the control", not for a level). Node tests (`node --test scripts/selftest/voice-core.test.mjs`, no packages) pin the route (incl. 64 hex), the tag byte, framing into 20 ms,
the send gate, the jitter buffer (order, loss, duplicate, late, bounded delay with a fast sender) and the talking marker.
**Mutation checks** (a piece removed, the test that failed): late frames played -> "a late one is dropped and never played"; catch-up removed -> "a sender that is faster than our clock cannot make the delay grow"; mute not gating -> "SendGate: muted never sends"; tag check removed -> "tag/untag"; and in the browser run: microphone not released on stop -> 4 of 17 failed ("Leave releases the microphone", the lost-connection and session-ended checks, and the app-path check); no retry without the subprotocol -> "a gateway WITHOUT the voice subprotocol"; key not offered to a newcomer -> 7 of 17 failed, the first being "A PLAYS B's tone ... and B PLAYS A's" (whoever joins second hears nobody).

**Not tested:** real microphones and speakers (the fake device plays a file), phones and mobile browsers (only a phone-sized viewport in desktop Chromium), Firefox, Safari, acoustic echo (the fake device has none), long calls beyond about 70 s, poor networks (no loss or jitter was injected into the browser test; the jitter buffer's behaviour for those is covered by the Node tests only), being kicked from the call
by the server (the page ends the call on `StreamLeft` for its own session or `MediaLeft` for itself, but no test triggers it).

**On the public site** (`bash scripts/selftest/guest-live.sh`, 2026-12-25): a throwaway server on a home connection, registered at the public relay, opened at
`https://farder.xyz/<64 hex>/t#<code>` in headless Chrome: 10 chat checks and 16 call checks. Voice delay about 0.3 s
(medians 299 to 324 ms in two runs, no growth over the call); before the gateway set `TCP_NODELAY` it was 0.42 s with four times as many late frames.
The lost-connection and old-gateway checks need the local stand-in and are not run there.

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

**Web name:** a server on the default relay needs none: its name is its relay id (64 hex characters, `get_auto_web_name`), which the
gateway reaches with `--relay`. For any other server the host puts it on a gateway with `--route` and the person types the name.

**Sessions:** after starting a session, the dialog shows a browser link next to the app link, and the session's banner can copy it
again. Without an automatic name the person types the web name; it is remembered per server on that computer (`lib/invite.ts`). The app cannot know whether
the host really has the server on a gateway, so it says so next to the link. Verified by `ubuntu-suite.sh guestlink` (scenario
`session-web`: link made in the app, opened in Edge, chat both ways, ended).

## Not done

A real phone's browser and a real microphone; encrypted channels; an expired link shown nicely
while already connected.

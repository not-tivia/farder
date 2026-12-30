# Module: connections: certificates and pace (`crates/farder-tls`)

**Purpose:** the one place where Farder's programs check the certificate at the other end of a connection. The app, the server (calling a
relay or its copies), the relay (invite previews), the gateway and the replica all use it.

Farder's certificates are self-signed. A relay's is recognised by its fingerprint, which is in the relay link; a direct server's is new at each
start. Either way the other end must prove that it holds the certificate's key: the handshake signature is always checked.

| Item | What it does |
|---|---|
| `client_config(pin: Option<Vec<u8>>) -> Result<quinn::ClientConfig>` | Settings for calling out. With `pin`, only the certificate with that SHA-256 is accepted; without, any whose key the other end holds. It has `transport()`; set another one made from that where it needs more. |
| `peer_fingerprint(&Connection) -> Result<Fingerprint>` | The SHA-256 of the certificate the other end showed. `LoginTo::Direct` and relay registrations name it. |
| `fingerprint(cert_der) -> Fingerprint` | SHA-256 of a certificate. |
| `transport() -> quinn::TransportConfig` | What every connection starts from, at both ends: datagrams on, 1 MB of them may wait, and the pace of a call (below). |
| `calling(addr)`, `listening(config, addr)` | Like `Endpoint::client` and `Endpoint::server`, but the system keeps 2 MB for us until we read it. Windows keeps 64 KB otherwise, about 55 packets, and throws away the rest of a big picture. |
| `waiting(&Connection) -> usize` | How many bytes of datagrams have not left yet. |
| `PICTURES_WAIT` | With more than this (256 KB) waiting, pictures are left out so that voices are not late: `VideoSender::send` in the app, `VoiceSink::is_behind` in the server. |

**Never write another `ServerCertVerifier`** outside tests, and never start from `TransportConfig::default()`, and never open an endpoint for calls with `Endpoint::client` or `Endpoint::server`.

## The pace of a call (`line.rs`)

QUIC's own rule (Cubic) is made for downloads: every lost packet takes a third off the pace. A shared picture at 3 Mbit/s then no longer fits
through and waits, and every voice behind it. Measured with whole pictures of 94 KB, 36 ms there and back:

| Lost | Before: a whole picture was there after | Now |
|---|---|---|
| 0.5 % | 220 to 590 ms | 92 ms |
| 1 % | 455 to 740 ms | 93 ms |
| 2 % | 0.7 to 2.8 s, later not at all | 92 ms |

`Paced` is Cubic with a floor of 96 KB on their way. Only when nothing at all got through does the ordinary rule hold, for three seconds. Each end
sets this for what IT sends: with an older relay or server in between, their part goes on as before.

Measure it: `cargo test -p farder-tls -- --ignored --nocapture`.

Tests: `cargo test -p farder-tls`: the right certificate is accepted, another one is not, and the right one shown by somebody without its key is not.

# Module: certificates (`crates/farder-tls`)

**Purpose:** the one place where Farder's programs check the certificate at the other end of a connection. The app, the server (calling a
relay or its copies), the relay (invite previews), the gateway and the replica all use it.

Farder's certificates are self-signed. A relay's is recognised by its fingerprint, which is in the relay link; a direct server's is new at each
start. Either way the other end must prove that it holds the certificate's key: the handshake signature is always checked.

| Item | What it does |
|---|---|
| `client_config(pin: Option<Vec<u8>>) -> Result<quinn::ClientConfig>` | Settings for calling out. With `pin`, only the certificate with that SHA-256 is accepted; without, any whose key the other end holds. Set a transport on it as needed. |
| `peer_fingerprint(&Connection) -> Result<Fingerprint>` | The SHA-256 of the certificate the other end showed. `LoginTo::Direct` and relay registrations name it. |
| `fingerprint(cert_der) -> Fingerprint` | SHA-256 of a certificate. |

**Never write another `ServerCertVerifier`** outside tests.

Tests: `cargo test -p farder-tls`: the right certificate is accepted, another one is not, and the right one shown by somebody without its key is not.

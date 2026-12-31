use anyhow::{bail, Context, Result};
use farder_crypto::{identity::Keypair, login::LoginTo};
use farder_protocol::{
    codec,
    messages::Message,
    server::{ClientFrame, RelayStreamRole, ServerFrame},
};
use quinn::{Connection, Endpoint, RecvStream, SendStream};
use std::net::SocketAddr;

const MAX_FRAME_SIZE: usize = 16 * 1024 * 1024; // 16 MB

/// Connection info for a relayed server, parsed from the escape-hatch link
/// `farder://relay/<relay_addr>/<server_id_hex>/<cert_fp_hex>/<invite_token>`.
#[derive(Clone, Debug)]
pub struct RelayTarget {
    pub relay_addr: SocketAddr,
    pub server_id: Vec<u8>,
    pub cert_fp: Vec<u8>,
    pub invite_token: String,
}

impl RelayTarget {
    /// The same server at each relay that has it: the one in the link first.
    pub fn everywhere(&self) -> Vec<RelayTarget> {
        farder_protocol::default_relay::with_spares(self.relay_addr, &self.cert_fp).into_iter()
            .map(|(relay_addr, cert_fp)| RelayTarget { relay_addr, cert_fp, ..self.clone() }).collect()
    }

    pub fn relay_addrs(&self) -> Vec<SocketAddr> { self.everywhere().iter().map(|t| t.relay_addr).collect() }
}

/// Parse a relay link, or `None` if `s` is not a well-formed relay link (e.g. a
/// direct `farder://addr/code` link or anything else).
pub fn parse_relay_target(s: &str) -> Option<RelayTarget> {
    // Compact default-relay form: farder://relayd/<server_id_hex>/<token>
    // (token may be empty). Expanded from the compiled-in default relay; a
    // build with no default relay cannot resolve these (returns None).
    if let Some(rest) = s.strip_prefix("farder://relayd/") {
        let (relay_addr, cert_fp) = crate::default_relay::default_relay()?;
        let mut parts = rest.splitn(2, '/');
        let server_id = hex::decode(parts.next()?).ok()?;
        if server_id.is_empty() {
            return None;
        }
        let invite_token = parts.next().unwrap_or("").to_string();
        return Some(RelayTarget { relay_addr, server_id, cert_fp, invite_token });
    }

    let rest = s.strip_prefix("farder://relay/")?;
    let parts: Vec<&str> = rest.splitn(4, '/').collect();
    if parts.len() != 4 {
        return None;
    }
    let relay_addr: SocketAddr = parts[0].parse().ok()?;
    let server_id = hex::decode(parts[1]).ok()?;
    let cert_fp = hex::decode(parts[2]).ok()?;
    if server_id.is_empty() || cert_fp.is_empty() {
        return None;
    }
    Some(RelayTarget {
        relay_addr,
        server_id,
        cert_fp,
        invite_token: parts[3].to_string(),
    })
}

/// Build a relay deep link from a target and a (new) invite code:
/// `farder://relay/<relay_addr>/<server_id_hex>/<cert_fp_hex>/<code>`.
pub fn build_relay_link(target: &RelayTarget, code: &str) -> String {
    format!(
        "farder://relay/{}/{}/{}/{}",
        target.relay_addr,
        hex::encode(&target.server_id),
        hex::encode(&target.cert_fp),
        code
    )
}

/// Build the COMPACT deep link for a server on the compiled-in default relay:
/// `farder://relayd/<server_id_hex>/<token>`. Only valid when the server's
/// relay is the default (the parser re-expands from default_relay()).
pub fn build_compact_relay_link(server_id: &[u8], code: &str) -> String {
    format!("farder://relayd/{}/{}", hex::encode(server_id), code)
}

/// Read a length-prefixed frame (4-byte big-endian length header).
pub async fn read_frame(recv: &mut RecvStream) -> Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf)
        .await
        .context("failed to read frame length")?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_FRAME_SIZE {
        bail!("frame too large: {} bytes", len);
    }
    let mut buf = vec![0u8; len];
    recv.read_exact(&mut buf)
        .await
        .context("failed to read frame body")?;
    Ok(buf)
}

/// Write a length-prefixed frame (4-byte big-endian length header).
pub async fn write_frame(send: &mut SendStream, data: &[u8]) -> Result<()> {
    let len = (data.len() as u32).to_be_bytes();
    send.write_all(&len)
        .await
        .context("failed to write frame length")?;
    send.write_all(data)
        .await
        .context("failed to write frame body")?;
    Ok(())
}

/// Encode and send a `ClientFrame` over the stream.
pub async fn send_client_frame(send: &mut SendStream, frame: &ClientFrame) -> Result<()> {
    let encoded = codec::encode(frame).context("failed to encode ClientFrame")?;
    write_frame(send, &encoded).await
}

/// Read and decode a `ServerFrame` from the stream.
pub async fn recv_server_frame(recv: &mut RecvStream) -> Result<ServerFrame> {
    let buf = read_frame(recv).await?;
    let frame: ServerFrame = codec::decode(&buf).context("failed to decode ServerFrame")?;
    Ok(frame)
}

/// Connect to a Farder server, perform the challenge-response authentication,
/// and return the active connection, send/recv streams, and session token.
///
/// Auth flow:
///   1. Client connects via QUIC.
///   2. Server opens the main bi-stream; client accepts it.
///   3. Server sends `Challenge { nonce }`.
///   4. Client signs the nonce together with the certificate it sees (`LoginTo`) and sends `Authenticate { ... }`.
///   5. Server responds with `Authenticated { session_token }` or `AuthError`.
pub async fn connect_and_authenticate(
    endpoint: Endpoint,
    address: SocketAddr,
    keypair: &Keypair,
    invite_code: Option<String>,
    setup_token: Option<String>,
) -> Result<(Connection, SendStream, RecvStream, Vec<u8>)> {
    // Step 1: establish QUIC connection
    let conn = endpoint
        .connect(address, "farder-server")
        .context("failed to initiate QUIC connection")?
        .await
        .context("QUIC handshake failed")?;

    // Step 2: server opens the main bi-directional stream
    let (mut send, mut recv) = conn
        .accept_bi()
        .await
        .context("failed to accept bi-stream from server")?;

    // Steps 3-5: run the shared challenge-response handshake.
    let to = LoginTo::Direct(farder_tls::peer_fingerprint(&conn)?);
    let session_token =
        run_client_handshake(&mut send, &mut recv, to, keypair, invite_code, setup_token).await?;
    Ok((conn, send, recv, session_token))
}

/// Run the challenge-response auth handshake over an established stream pair.
/// Shared by the direct and relay connect paths. `to` is the server as WE reached it, never
/// what it says about itself: the signature is worth nothing at another server. Returns the session token.
pub async fn run_client_handshake(
    send: &mut SendStream,
    recv: &mut RecvStream,
    to: LoginTo,
    keypair: &Keypair,
    invite_code: Option<String>,
    setup_token: Option<String>,
) -> Result<Vec<u8>> {
    let nonce = match recv_server_frame(recv).await? {
        ServerFrame::Challenge { nonce } => nonce,
        other => bail!("expected Challenge, got {:?}", other),
    };
    let signed_challenge = to.sign(keypair, &nonce);
    let public_key = keypair.public_key();
    let auth_frame = ClientFrame::Authenticate {
        public_key,
        signed_challenge,
        invite_code,
        setup_token,
    };
    send_client_frame(send, &auth_frame)
        .await
        .context("failed to send Authenticate frame")?;
    match recv_server_frame(recv).await? {
        ServerFrame::Authenticated { session_token } => Ok(session_token),
        ServerFrame::AuthError { reason } => bail!("authentication failed: {}", reason),
        other => bail!("unexpected frame after auth: {:?}", other),
    }
}

/// No answer for this long: ask once more. A phone or computer that just woke up can lose everything the first attempt sends, and that one
/// would only give up after ten seconds.
const AGAIN: std::time::Duration = std::time::Duration::from_millis(2500);

/// Tries, and next to it once more when nothing came of it for `wait`. The first that works counts. An attempt that failed is an answer.
async fn twice<T, F: std::future::Future<Output = Result<T>>>(wait: std::time::Duration, attempt: impl Fn() -> F) -> Result<T> {
    let first = attempt();
    tokio::pin!(first);
    if let Ok(answer) = tokio::time::timeout(wait, &mut first).await { return answer; }
    let second = attempt();
    tokio::pin!(second);
    tokio::select! {
        r = &mut first => if r.is_ok() { r } else { second.await },
        r = &mut second => if r.is_ok() { r } else { first.await },
    }
}

/// Reach a relayed server through any relay that has it (no login yet). Keep the endpoint as long as the connection.
async fn open_via_any_relay(target: &RelayTarget) -> Result<(Endpoint, Connection, SendStream, RecvStream)> {
    let all = target.everywhere();
    let mut last = None;
    for (i, t) in all.iter().enumerate() {
        let attempt = twice(AGAIN, || async move {
            let endpoint = crate::tls::make_pinned_relay_endpoint(t.cert_fp.clone())?;
            let (conn, send, recv) = open_via_relay(endpoint.clone(), t).await?;
            Ok((endpoint, conn, send, recv))
        });
        let got = if i + 1 < all.len() {
            tokio::time::timeout(crate::default_relay::TRY_NEXT, attempt).await.unwrap_or_else(|_| Err(anyhow::anyhow!("the relay {} did not answer", t.relay_addr)))
        } else { attempt.await };
        match got {
            Ok(open) => return Ok(open),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("no relay to try")))
}

/// `connect_via_relay` through any relay that has the server.
pub async fn connect_via_any_relay(target: &RelayTarget, keypair: &Keypair, setup_token: Option<String>) -> Result<(Endpoint, Connection, SendStream, RecvStream, Vec<u8>)> {
    let (endpoint, conn, mut send, mut recv) = open_via_any_relay(target).await?;
    let token = log_in_via_relay(target, keypair, setup_token, &mut send, &mut recv).await?;
    Ok((endpoint, conn, send, recv, token))
}

/// Connect to a relayed server THROUGH its relay. The relay bridges the client's
/// streams to the server, so the server only ever sees the relay's address
/// (closes Gap #3). The caller must pass an endpoint that pins the relay's cert
/// (see `tls::make_pinned_relay_endpoint`).
///
/// Authentication uses `target.invite_token` (extracted from the relay link)
/// as the invite code — no separate invite code parameter is needed.
pub async fn connect_via_relay(
    endpoint: Endpoint,
    target: &RelayTarget,
    keypair: &Keypair,
    setup_token: Option<String>,
) -> Result<(Connection, SendStream, RecvStream, Vec<u8>)> {
    let (conn, mut send, mut recv) = open_via_relay(endpoint, target).await?;
    let session_token = log_in_via_relay(target, keypair, setup_token, &mut send, &mut recv).await?;
    Ok((conn, send, recv, session_token))
}

async fn log_in_via_relay(target: &RelayTarget, keypair: &Keypair, setup_token: Option<String>, send: &mut SendStream, recv: &mut RecvStream) -> Result<Vec<u8>> {
    let to = LoginTo::relayed(&target.server_id)?;
    // An empty token means "no invite" -- the owner auto-claims a fresh server.
    let invite = if target.invite_token.is_empty() {
        None
    } else {
        Some(target.invite_token.clone())
    };
    run_client_handshake(send, recv, to, keypair, invite, setup_token).await
}

/// One question to a server without logging in (the account is lost). `link` is any link to that server, expired
/// ones included: only the address in it is used.
pub async fn ask_before_login(link: &str, question: &ClientFrame) -> Result<ServerFrame> {
    let link = unwrap_web_invite(link).unwrap_or_else(|| link.trim().to_string());
    let (_endpoint, _conn, mut send, mut recv) = if let Some(target) = parse_relay_target(&link) {
        open_via_any_relay(&target).await?
    } else {
        let address = link.strip_prefix("farder://").unwrap_or(&link).split('/').next().unwrap_or("");
        let address: SocketAddr = address.parse().map_err(|_| anyhow::anyhow!("that is not a Farder link"))?;
        let endpoint = crate::tls::make_client_endpoint()?;
        let conn = endpoint.connect(address, "farder-server")?.await.context("no answer")?;
        let (send, recv) = conn.accept_bi().await.context("no answer")?;
        (endpoint, conn, send, recv)
    };
    match recv_server_frame(&mut recv).await? {
        ServerFrame::Challenge { .. } => {}
        _ => bail!("that is not a Farder server"),
    }
    send_client_frame(&mut send, question).await?;
    recv_server_frame(&mut recv).await
}

/// The relay's part of connecting: hand over to the server and open the primary stream. No login yet.
async fn open_via_relay(endpoint: Endpoint, target: &RelayTarget) -> Result<(Connection, SendStream, RecvStream)> {
    let conn = endpoint
        .connect(target.relay_addr, "farder-relay")
        .context("failed to initiate relay connection")?
        .await
        .context("relay QUIC handshake failed")?;

    // RelayConnect handshake on the first bi-stream.
    let (mut rc_send, mut rc_recv) = conn.open_bi().await.context("open relay control stream")?;
    let connect_msg = codec::encode(&Message::RelayConnect {
        destination_id: target.server_id.clone(),
    })?;
    write_frame(&mut rc_send, &connect_msg).await?;
    match codec::decode::<Message>(&read_frame(&mut rc_recv).await?)? {
        Message::RelayConnected => {}
        Message::RelayError { reason } => bail!("relay refused: {}", reason),
        other => bail!("unexpected relay reply: {:?}", other),
    }
    // Control stream is done; finish it gracefully (avoid a reset frame).
    let _ = rc_send.finish();

    // Open the primary stream, mark it Primary, then run the normal handshake.
    let (mut send, recv) = conn.open_bi().await.context("open primary stream")?;
    write_frame(&mut send, &codec::encode(&RelayStreamRole::Primary)?).await?;
    Ok((conn, send, recv))
}

/// Parse a DIRECT invite link into (server_addr, invite_code), mirroring the
/// frontend's parseInviteLink rules for the two direct forms that carry a code:
/// `farder://host:port/code` and bare `host:port/code`. Setup-token links and
/// code-less links return None (no preview possible).
pub fn parse_direct_invite(s: &str) -> Option<(String, String)> {
    let trimmed = s.trim();
    if trimmed.starts_with("farder://relay") {
        return None; // relay forms are parse_relay_target's job
    }
    let rest = trimmed.strip_prefix("farder://").unwrap_or(trimmed);
    let (addr, token) = rest.split_once('/')?;
    if token.is_empty() || token.starts_with("setup:") {
        return None;
    }
    // addr must be host:port with a NUMERIC port — this also rejects scheme
    // prefixes ("https:" from an unwrapped web URL) being mis-read as an
    // address, which previously sent garbage Direct targets to the relay.
    let (_, port) = addr.rsplit_once(':')?;
    if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((addr.to_string(), token.to_string()))
}

/// The host that serves web invite links: `https://<host>/join/<base64url>`.
///
/// One constant, because the host appeared in six places (this parser, the
/// builder in `commands.rs`, both website pages, the deploy doc and the
/// frontend's own parser) and a domain that lives in six places is a domain
/// nobody can change. Note the other five are NOT compiled against this one —
/// `client/src/lib/invite.ts` has its own copy by necessity, and the website is
/// plain HTML — so a move still means a search; it is one line per surface
/// instead of one line per mention.
///
/// **Links already handed out do not migrate.** An invite carrying the old host
/// stops resolving the moment DNS stops answering for it.
pub const WEB_INVITE_HOST: &str = "farder.xyz";

/// Build the web-wrapped invite link for an already-encoded deep link.
pub fn build_web_invite(encoded: &str) -> String {
    format!("https://{WEB_INVITE_HOST}/join/{encoded}")
}

/// Unwrap a `https://<WEB_INVITE_HOST>/join/<base64url>` web invite into the
/// inner deep link it carries — the form `create_invite` actually hands out and
/// the frontend's parseInviteLink decodes. Returns None when `s` is not a join
/// link (callers fall back to parsing `s` itself).
pub fn unwrap_web_invite(s: &str) -> Option<String> {
    use base64::Engine;
    let t = s.trim();
    // Scheme first, then host: the same three accepted forms as before
    // (https://, http://, bare) with one allocation instead of three.
    let without_scheme = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))
        .unwrap_or(t);
    let rest = without_scheme.strip_prefix(&format!("{WEB_INVITE_HOST}/join/"))?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(rest.as_bytes())
        .ok()?;
    String::from_utf8(decoded).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_relayd_link_expands_from_the_default_relay() {
        let (def_addr, def_fp) = crate::default_relay::default_relay().expect("default relay configured");
        let sid = vec![7u8; 32];
        let link = build_compact_relay_link(&sid, "tok123");
        assert_eq!(link, format!("farder://relayd/{}/tok123", hex::encode(&sid)));
        let parsed = parse_relay_target(&link).expect("relayd link must parse");
        assert_eq!(parsed.relay_addr, def_addr);
        assert_eq!(parsed.cert_fp, def_fp);
        assert_eq!(parsed.server_id, sid);
        assert_eq!(parsed.invite_token, "tok123");
    }

    #[test]
    fn relayd_link_with_empty_token_parses() {
        let link = build_compact_relay_link(&vec![7u8; 32], "");
        let parsed = parse_relay_target(&link).expect("empty-token relayd link must parse");
        assert!(parsed.invite_token.is_empty());
    }

    #[test]
    fn full_form_relay_links_still_parse() {
        let target = RelayTarget {
            relay_addr: "1.2.3.4:4433".parse().unwrap(),
            server_id: vec![1u8; 32],
            cert_fp: vec![2u8; 32],
            invite_token: "abc".into(),
        };
        let link = build_relay_link(&target, "abc");
        assert!(parse_relay_target(&link).is_some(), "backward compat: full form must keep parsing");
    }

    #[test]
    fn parses_a_valid_relay_link() {
        let t = parse_relay_target(
            "farder://relay/1.2.3.4:4433/aabb/ccdd/inv123",
        )
        .expect("valid");
        assert_eq!(t.relay_addr, "1.2.3.4:4433".parse().unwrap());
        assert_eq!(t.server_id, vec![0xaa, 0xbb]);
        assert_eq!(t.cert_fp, vec![0xcc, 0xdd]);
        assert_eq!(t.invite_token, "inv123");
    }

    #[test]
    fn rejects_non_relay_or_malformed() {
        assert!(parse_relay_target("farder://1.2.3.4:4435/inv").is_none()); // direct form
        assert!(parse_relay_target("farder://relay/1.2.3.4:4433/aabb").is_none()); // too few parts
        assert!(parse_relay_target("https://example.com").is_none());
        assert!(parse_relay_target("farder://relay/notanaddr/aa/bb/t").is_none()); // bad addr
    }

    #[test]
    fn relay_link_round_trips_an_empty_owner_token() {
        let addr: std::net::SocketAddr = "203.0.113.42:4433".parse().unwrap();
        let target = RelayTarget {
            relay_addr: addr,
            server_id: vec![1u8; 32],
            cert_fp: vec![2u8; 32],
            invite_token: String::new(),
        };
        let link = build_relay_link(&target, ""); // owner link: empty token
        let parsed = parse_relay_target(&link).expect("empty-token link must parse");
        assert_eq!(parsed.relay_addr, addr);
        assert_eq!(parsed.server_id, vec![1u8; 32]);
        assert_eq!(parsed.cert_fp, vec![2u8; 32]);
        assert!(parsed.invite_token.is_empty());
    }

    #[test]
    fn build_relay_link_roundtrips_with_new_code() {
        let target = RelayTarget {
            relay_addr: "1.2.3.4:4433".parse().unwrap(),
            server_id: vec![0xaa, 0xbb],
            cert_fp: vec![0xcc, 0xdd],
            invite_token: "old".into(),
        };
        let link = build_relay_link(&target, "NEWCODE");
        assert_eq!(link, "farder://relay/1.2.3.4:4433/aabb/ccdd/NEWCODE");
        let back = parse_relay_target(&link).expect("parses");
        assert_eq!(back.relay_addr, target.relay_addr);
        assert_eq!(back.server_id, target.server_id);
        assert_eq!(back.cert_fp, target.cert_fp);
        assert_eq!(back.invite_token, "NEWCODE");
    }

    #[test]
    fn web_invites_unwrap_to_their_inner_deep_link() {
        use base64::Engine;
        // Mirror create_invite's encoding of a compact relayd link.
        let inner = format!("farder://relayd/{}/AbCd1234", hex::encode([7u8; 32]));
        let wrapped = build_web_invite(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(inner.as_bytes()),
        );
        assert_eq!(unwrap_web_invite(&wrapped).as_deref(), Some(inner.as_str()));
        // Scheme-less form too.
        let bare = wrapped.strip_prefix("https://").unwrap();
        assert_eq!(unwrap_web_invite(bare).as_deref(), Some(inner.as_str()));
        // Non-join links and garbage payloads do not unwrap.
        assert!(unwrap_web_invite("farder://relayd/aabb/code").is_none());
        assert!(unwrap_web_invite(&build_web_invite("!!!notb64!!!")).is_none());
        // A link for a DIFFERENT host is not ours to unwrap, however well-formed.
        assert!(unwrap_web_invite("https://farder.gg/join/ZmFyZGVy").is_none());
    }

    #[test]
    fn direct_invite_links_parse_and_relay_or_tokenless_forms_do_not() {
        assert_eq!(
            parse_direct_invite("farder://203.0.113.7:4433/AbCd1234"),
            Some(("203.0.113.7:4433".to_string(), "AbCd1234".to_string()))
        );
        assert_eq!(
            parse_direct_invite("203.0.113.7:4433/AbCd1234"),
            Some(("203.0.113.7:4433".to_string(), "AbCd1234".to_string()))
        );
        assert!(parse_direct_invite("farder://203.0.113.7:4433/setup:aabb").is_none());
        assert!(parse_direct_invite("203.0.113.7:4433").is_none());
        assert!(parse_direct_invite("farder://relay/1.2.3.4:1/aa/bb/code").is_none());
        assert!(parse_direct_invite("farder://relayd/aabb/code").is_none());
        // Web URLs must never be mis-read as host:port (the port is not numeric).
        assert!(parse_direct_invite(&build_web_invite("ZmFyZGVy")).is_none());
        assert!(parse_direct_invite("https://example.com/whatever").is_none());
        assert!(parse_direct_invite("AbCd1234").is_none());
    }
}

// ===========================================================================
// Relay integration tests (Phase 3a, Task 6) — close audit Gap #3.
//
// These tests drive the REAL `connect_via_relay` through a relay test-double
// to a mock server, over real QUIC on localhost. `farder-client` is a binary
// crate and CANNOT depend on `farder-server`, so the relay and server here are
// test doubles; the CLIENT (`connect_via_relay`) is the real code under test.
//
// This INVERTS Phase 2's `crates/farder-server/tests/relay_mode.rs`, where the
// client was the double and the server was real. The relay double + 4-byte BE
// framing + `ensure_provider` patterns are lifted from that harness.
//
// The payoff assertion: the mock server's observed `remote_address()` equals
// the relay double's UPSTREAM socket address (the relay's outbound socket
// toward the mock server), NOT the real client's endpoint address — proving the
// server never sees the client's IP.
// ===========================================================================
#[cfg(test)]
mod relay_it {
    use super::*;
    use farder_protocol::server::UploadRequest;
    use quinn::{Connection, Endpoint};
    use std::collections::HashMap;
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::sync::RwLock;

    fn ensure_provider() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }

    // -- 4-byte big-endian framing (matches super::read_frame/write_frame) ----

    async fn write_framed(send: &mut SendStream, data: &[u8]) {
        send.write_all(&(data.len() as u32).to_be_bytes()).await.unwrap();
        send.write_all(data).await.unwrap();
    }

    async fn read_framed(recv: &mut RecvStream) -> Vec<u8> {
        let mut len = [0u8; 4];
        recv.read_exact(&mut len).await.unwrap();
        let n = u32::from_be_bytes(len) as usize;
        assert!(n <= 16 * 1024 * 1024, "frame too large: {n}");
        let mut buf = vec![0u8; n];
        recv.read_exact(&mut buf).await.unwrap();
        buf
    }

    // -- skip-verify QUIC client endpoint (used by the mock server to dial the
    //    relay; the real client uses the PINNED endpoint from `crate::tls`) ----

    #[derive(Debug)]
    struct SkipVerify;
    impl rustls::client::danger::ServerCertVerifier for SkipVerify {
        fn verify_server_cert(
            &self,
            _e: &rustls::pki_types::CertificateDer<'_>,
            _i: &[rustls::pki_types::CertificateDer<'_>],
            _n: &rustls::pki_types::ServerName<'_>,
            _o: &[u8],
            _t: rustls::pki_types::UnixTime,
        ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            _m: &[u8],
            _c: &rustls::pki_types::CertificateDer<'_>,
            _d: &rustls::DigitallySignedStruct,
        ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(
            &self,
            _m: &[u8],
            _c: &rustls::pki_types::CertificateDer<'_>,
            _d: &rustls::DigitallySignedStruct,
        ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            rustls::crypto::ring::default_provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    fn skip_verify_client_endpoint() -> Endpoint {
        let crypto = rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(SkipVerify))
            .with_no_client_auth();
        let client_config = quinn::ClientConfig::new(Arc::new(
            quinn::crypto::rustls::QuicClientConfig::try_from(crypto).unwrap(),
        ));
        let mut endpoint = Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        endpoint.set_default_client_config(client_config);
        endpoint
    }

    // -- relay double (lifted from relay_mode.rs, with the roles INVERTED:
    //    here the SERVER registers and the real CLIENT connects) --------------

    type ConnectionMap = Arc<RwLock<HashMap<Vec<u8>, Connection>>>;

    /// Build a self-signed QUIC *server* endpoint for the relay double, and
    /// return it alongside its cert DER (so the test can pin its fingerprint).
    fn relay_server_endpoint() -> (Endpoint, Vec<u8>) {
        let cert = rcgen::generate_simple_self_signed(vec!["farder-relay".to_string()]).unwrap();
        let cert_der_bytes = cert.cert.der().to_vec();
        let cert_der = rustls::pki_types::CertificateDer::from(cert_der_bytes.clone());
        let key_der =
            rustls::pki_types::PrivateKeyDer::try_from(cert.key_pair.serialize_der()).unwrap();
        let server_crypto = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert_der], key_der)
            .unwrap();
        let server_config = quinn::ServerConfig::with_crypto(Arc::new(
            quinn::crypto::rustls::QuicServerConfig::try_from(server_crypto).unwrap(),
        ));
        let endpoint =
            Endpoint::server(server_config, "127.0.0.1:0".parse().unwrap()).unwrap();
        (endpoint, cert_der_bytes)
    }

    /// Start the relay double on an ephemeral port. Returns its listen address
    /// and its real cert DER (for fingerprint pinning by the test).
    async fn start_relay() -> (SocketAddr, Vec<u8>) {
        ensure_provider();
        let (ep, cert_der) = relay_server_endpoint();
        let addr = ep.local_addr().unwrap();
        let conns: ConnectionMap = Arc::new(RwLock::new(HashMap::new()));
        tokio::spawn(async move {
            while let Some(incoming) = ep.accept().await {
                let conns = conns.clone();
                tokio::spawn(async move {
                    let conn = match incoming.await {
                        Ok(c) => c,
                        Err(_) => return,
                    };
                    let (send, mut recv) = match conn.accept_bi().await {
                        Ok(s) => s,
                        Err(_) => return,
                    };
                    let msg: Message = match codec::decode(&read_framed(&mut recv).await) {
                        Ok(m) => m,
                        Err(_) => return,
                    };
                    match msg {
                        Message::RelayRegister { server_id } => {
                            relay_register(server_id, conn, send, conns).await;
                        }
                        Message::RelayConnect { destination_id } => {
                            relay_connect(destination_id, conn, send, conns).await;
                        }
                        _ => {}
                    }
                });
            }
        });
        (addr, cert_der)
    }

    async fn relay_register(
        server_id: Vec<u8>,
        conn: Connection,
        mut send: SendStream,
        conns: ConnectionMap,
    ) {
        conns.write().await.insert(server_id.clone(), conn.clone());
        write_framed(&mut send, &codec::encode(&Message::RelayRegistered).unwrap()).await;
        conn.closed().await;
        let mut map = conns.write().await;
        if let Some(existing) = map.get(&server_id) {
            if existing.stable_id() == conn.stable_id() {
                map.remove(&server_id);
            }
        }
    }

    async fn relay_connect(
        destination_id: Vec<u8>,
        client_conn: Connection,
        mut send: SendStream,
        conns: ConnectionMap,
    ) {
        let dest = conns.read().await.get(&destination_id).cloned();
        match dest {
            Some(server_conn) => {
                write_framed(&mut send, &codec::encode(&Message::RelayConnected).unwrap()).await;
                // Bridge every client bi-stream to a fresh server bi-stream.
                loop {
                    let (mut c_send, mut c_recv) = match client_conn.accept_bi().await {
                        Ok(s) => s,
                        Err(_) => break,
                    };
                    let (mut s_send, mut s_recv) = match server_conn.open_bi().await {
                        Ok(s) => s,
                        Err(_) => break,
                    };
                    tokio::spawn(async move {
                        let _ = tokio::io::copy(&mut c_recv, &mut s_send).await;
                        let _ = s_send.finish();
                    });
                    tokio::spawn(async move {
                        let _ = tokio::io::copy(&mut s_recv, &mut c_send).await;
                        let _ = c_send.finish();
                    });
                }
            }
            None => {
                let err = Message::RelayError {
                    reason: "destination not connected".to_string(),
                };
                write_framed(&mut send, &codec::encode(&err).unwrap()).await;
                let _ = send.finish();
                client_conn.closed().await;
            }
        }
    }

    // -- mock server: dials the relay double (as a QUIC *client*), registers
    //    under `server_id`, then serves each bridged bi-stream by role --------

    /// What the mock server records for the test to assert on.
    #[derive(Default)]
    struct Observed {
        /// The `remote_address()` the server saw on a Primary handshake stream's
        /// connection. Per Gap #3 this MUST be the relay's upstream address.
        remote_addr: Option<SocketAddr>,
        /// Who logged in and what they signed (the challenge is always `[7; 32]`).
        login: Option<(farder_crypto::identity::PublicKey, Vec<u8>)>,
        /// Token + first frame received on a `Session` stream (file-framing test).
        session_token: Option<Vec<u8>>,
        session_first_frame: Option<Vec<u8>>,
        /// Token + body received on a `Webhook` stream (parity arm).
        webhook_token: Option<String>,
        webhook_body: Option<Vec<u8>>,
    }

    /// Start a mock server: it dials the relay, registers under `server_id`,
    /// and serves bridged streams. Returns:
    ///   - the relay's UPSTREAM address as observed by the mock server
    ///     (i.e. `connection.remote_address()` of the server<-relay link), and
    ///   - the shared `Observed` record the handshake handler fills in.
    async fn start_mock_server(
        relay_addr: SocketAddr,
        server_id: Vec<u8>,
    ) -> (SocketAddr, Arc<Mutex<Observed>>) {
        let ep = skip_verify_client_endpoint();
        let conn = ep.connect(relay_addr, "farder-relay").unwrap().await.unwrap();

        // The address the server sees for its link to the relay. Every bridged
        // stream rides this same connection, so every stream's
        // `remote_address()` is this upstream relay socket — never the client's.
        let relay_upstream = conn.remote_address();

        // Register: RelayRegister -> RelayRegistered on the control stream.
        let (mut send, mut recv) = conn.open_bi().await.unwrap();
        write_framed(
            &mut send,
            &codec::encode(&Message::RelayRegister {
                server_id: server_id.clone(),
            })
            .unwrap(),
        )
        .await;
        match codec::decode::<Message>(&read_framed(&mut recv).await).unwrap() {
            Message::RelayRegistered => {}
            other => panic!("expected RelayRegistered, got {other:?}"),
        }

        let observed = Arc::new(Mutex::new(Observed::default()));
        let observed_task = observed.clone();
        let conn_task = conn.clone();
        tokio::spawn(async move {
            // Keep the endpoint + control stream alive for the connection's life.
            let _keep_ep = ep;
            let _keep_send = send;
            let _keep_recv = recv;
            loop {
                let (s_send, s_recv) = match conn_task.accept_bi().await {
                    Ok(s) => s,
                    Err(_) => break,
                };
                let observed = observed_task.clone();
                let remote = conn_task.remote_address();
                tokio::spawn(async move {
                    serve_bridged_stream(s_send, s_recv, remote, observed).await;
                });
            }
        });

        (relay_upstream, observed)
    }

    /// Serve one bridged bi-stream: read its `RelayStreamRole`, then run the
    /// SERVER side of the handshake (Primary) or record the marker (Session).
    async fn serve_bridged_stream(
        mut send: SendStream,
        mut recv: RecvStream,
        remote: SocketAddr,
        observed: Arc<Mutex<Observed>>,
    ) {
        let role: RelayStreamRole = match codec::decode(&read_framed(&mut recv).await) {
            Ok(r) => r,
            Err(_) => return,
        };
        match role {
            RelayStreamRole::Primary => {
                // Record the address we observed for this client (must be relay's).
                observed.lock().unwrap().remote_addr = Some(remote);

                // Server -> Challenge { nonce }
                write_framed(
                    &mut send,
                    &codec::encode(&ServerFrame::Challenge {
                        nonce: [7u8; 32],
                    })
                    .unwrap(),
                )
                .await;
                // Client -> Authenticate (accepted without looking; the tests check the signature).
                let frame: ClientFrame =
                    match codec::decode(&read_framed(&mut recv).await) {
                        Ok(f) => f,
                        Err(_) => return,
                    };
                let ClientFrame::Authenticate { public_key, signed_challenge, .. } = frame else { panic!("expected Authenticate, got {frame:?}") };
                observed.lock().unwrap().login = Some((public_key, signed_challenge));
                // Server -> Authenticated { session_token }
                write_framed(
                    &mut send,
                    &codec::encode(&ServerFrame::Authenticated {
                        session_token: vec![9u8; 32],
                    })
                    .unwrap(),
                )
                .await;
            }
            RelayStreamRole::Session { token } => {
                // Record the token and the next frame for the file-framing test.
                let first = read_framed(&mut recv).await;
                let mut g = observed.lock().unwrap();
                g.session_token = Some(token);
                g.session_first_frame = Some(first);
            }
            RelayStreamRole::Webhook { token, body } => {
                // Record the webhook delivery. No test asserts these yet;
                // the arm exists so the test harness covers the full enum.
                let mut g = observed.lock().unwrap();
                g.webhook_token = Some(token);
                g.webhook_body = Some(body);
            }
        }
    }

    /// Build the real, PINNED client endpoint for the relay's cert and return a
    /// `RelayTarget` aimed at it. `cert_fp` in the target is left empty: the
    /// pinning happens in the endpoint, not in `connect_via_relay`.
    fn pinned_client(relay_cert_der: &[u8], relay_addr: SocketAddr, server_id: Vec<u8>) -> (Endpoint, RelayTarget) {
        let fp = farder_tls::fingerprint(relay_cert_der).to_vec();
        let endpoint = crate::tls::make_pinned_relay_endpoint(fp).unwrap();
        let target = RelayTarget {
            relay_addr,
            server_id,
            cert_fp: vec![],
            invite_token: "inv".into(),
        };
        (endpoint, target)
    }

    // -- Tests ---------------------------------------------------------------

    /// Gap #3: drive the REAL `connect_via_relay` through the relay double to
    /// the mock server, and assert the server only ever saw the relay's address.
    #[tokio::test]
    async fn client_connects_via_relay_and_server_sees_relay_addr() {
        ensure_provider();
        let server_id = vec![1u8; 32];

        let (relay_addr, relay_cert_der) = start_relay().await;
        let (relay_upstream_addr, observed) =
            start_mock_server(relay_addr, server_id.clone()).await;

        let (endpoint, target) = pinned_client(&relay_cert_der, relay_addr, server_id.clone());
        let kp = Keypair::generate();
        let (_conn, _send, _recv, token) =
            connect_via_relay(endpoint, &target, &kp, None)
                .await
                .expect("relay connect");

        assert_eq!(
            token,
            vec![9u8; 32],
            "got the session token from the (mock) server"
        );
        // The login names the server we asked the relay for, whatever the server itself says.
        let (who, signature) = observed.lock().unwrap().login.clone().unwrap();
        assert_eq!(who, kp.public_key());
        let id: [u8; 32] = server_id.clone().try_into().unwrap();
        assert!(LoginTo::Relayed(id).verify(&who, &[7; 32], &signature).is_ok());
        assert!(LoginTo::Relayed([8; 32]).verify(&who, &[7; 32], &signature).is_err());
        assert!(who.verify(&[7; 32], &signature).is_err(), "never the bare challenge");

        // Gap #3: the address the mock server observed is the RELAY's upstream
        // socket, NOT the real client's endpoint. The client never dials the
        // server directly — the mock server only accepts the relay's connection.
        let observed_addr = observed
            .lock()
            .unwrap()
            .remote_addr
            .expect("server observed an address");
        assert_eq!(
            observed_addr, relay_upstream_addr,
            "server must see the relay's address, never the client's"
        );
    }

    /// A direct server's login names the certificate on THIS connection.
    #[tokio::test]
    async fn a_direct_login_names_the_certificate_we_see() {
        ensure_provider();
        let (ep, cert_der) = relay_server_endpoint();
        let addr = ep.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let conn = ep.accept().await.unwrap().await.unwrap();
            let (mut send, mut recv) = conn.open_bi().await.unwrap();
            write_framed(&mut send, &codec::encode(&ServerFrame::Challenge { nonce: [7; 32] }).unwrap()).await;
            let frame: ClientFrame = codec::decode(&read_framed(&mut recv).await).unwrap();
            write_framed(&mut send, &codec::encode(&ServerFrame::Authenticated { session_token: vec![9; 32] }).unwrap()).await;
            conn.closed().await;
            frame
        });
        let kp = Keypair::generate();
        let r = connect_and_authenticate(crate::tls::make_client_endpoint().unwrap(), addr, &kp, None, None).await.unwrap();
        r.0.close(0u32.into(), b"");
        let ClientFrame::Authenticate { public_key, signed_challenge, .. } = server.await.unwrap() else { panic!("no login") };
        assert!(LoginTo::Direct(farder_tls::fingerprint(&cert_der)).verify(&public_key, &[7; 32], &signed_challenge).is_ok());
        assert!(public_key.verify(&[7; 32], &signed_challenge).is_err(), "never the bare challenge");
    }

    /// Cert pinning: a wrong pinned fingerprint must make the relay QUIC
    /// handshake fail, so `connect_via_relay` errors out.
    #[tokio::test]
    async fn wrong_fingerprint_is_rejected() {
        ensure_provider();
        let server_id = vec![2u8; 32];

        let (relay_addr, _relay_cert_der) = start_relay().await;
        let (_relay_upstream_addr, _observed) =
            start_mock_server(relay_addr, server_id.clone()).await;

        // Pin a fingerprint that does NOT match the relay's real cert.
        let endpoint = crate::tls::make_pinned_relay_endpoint(vec![0u8; 32]).unwrap();
        let target = RelayTarget {
            relay_addr,
            server_id,
            cert_fp: vec![],
            invite_token: "inv".into(),
        };
        let kp = Keypair::generate();
        let result = connect_via_relay(endpoint, &target, &kp, None).await;
        assert!(
            result.is_err(),
            "a wrong pinned fingerprint must reject the relay's cert (got Ok)"
        );
    }

    /// File framing: after a successful relay connect, open a fresh bridged
    /// bi-stream, tag it `Session { token }`, send an `UploadRequest`, and
    /// assert the mock server saw the Session marker with the right token
    /// followed by the readable request bytes.
    #[tokio::test]
    async fn relay_file_stream_sends_session_marker() {
        ensure_provider();
        let server_id = vec![3u8; 32];

        let (relay_addr, relay_cert_der) = start_relay().await;
        let (_relay_upstream_addr, observed) =
            start_mock_server(relay_addr, server_id.clone()).await;

        let (endpoint, target) = pinned_client(&relay_cert_der, relay_addr, server_id.clone());
        let kp = Keypair::generate();
        let (conn, _send, _recv, token) =
            connect_via_relay(endpoint, &target, &kp, None)
                .await
                .expect("relay connect");
        assert_eq!(token, vec![9u8; 32]);

        // Open a NEW bridged bi-stream, tag it as a Session, send an UploadRequest.
        let (mut f_send, _f_recv) = conn.open_bi().await.unwrap();
        write_framed(
            &mut f_send,
            &codec::encode(&RelayStreamRole::Session {
                token: token.clone(),
            })
            .unwrap(),
        )
        .await;
        let upload_req = UploadRequest {
            channel_id: 42,
            file_name: "fox.txt".to_string(),
            file_size: 11,
            hash: "deadbeef".to_string(),
            mime_type: "text/plain".to_string(),
            width: None,
            height: None,
            duration_secs: None,
        };
        let encoded_req = codec::encode(&upload_req).unwrap();
        write_framed(&mut f_send, &encoded_req).await;

        // Poll until the server records the Session stream (bridged async).
        let mut saw = None;
        for _ in 0..200 {
            if let Some(tok) = observed.lock().unwrap().session_token.clone() {
                saw = Some(tok);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let saw_token = saw.expect("server never received the Session marker");
        assert_eq!(
            saw_token, token,
            "server must see the Session stream tagged with our session token"
        );
        let first_frame = observed
            .lock()
            .unwrap()
            .session_first_frame
            .clone()
            .expect("server received a frame after the Session marker");
        assert_eq!(
            first_frame, encoded_req,
            "server must receive the UploadRequest bytes after the Session marker"
        );
        // Sanity: those bytes decode back to the request we sent.
        let decoded: UploadRequest = codec::decode(&first_frame).unwrap();
        assert_eq!(decoded.file_name, "fox.txt");
        assert_eq!(decoded.channel_id, 42);
    }
}

#[cfg(test)]
mod twice_tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
    use std::time::Duration;

    #[tokio::test(start_paused = true)]
    async fn silence_is_asked_again_and_an_answer_is_not() {
        // (how long each attempt takes, whether it works) -> what comes out, after how long, with how many attempts
        for (does, want, after, tries) in [
            ([(1, true), (1, true)], true, 1, 1), ([(1, false), (1, true)], false, 1, 1), ([(9000, true), (100, true)], true, 2600, 2),
            ([(3000, true), (9000, true)], true, 3000, 2), ([(3000, false), (2000, true)], true, 4500, 2), ([(9000, false), (100, false)], false, 9000, 2),
        ] {
            let n = AtomicU32::new(0);
            let start = tokio::time::Instant::now();
            let got = twice(AGAIN, || { let (ms, ok) = does[n.fetch_add(1, SeqCst) as usize]; async move { tokio::time::sleep(Duration::from_millis(ms)).await; if ok { Ok(()) } else { bail!("no") } } }).await;
            assert_eq!((got.is_ok(), n.load(SeqCst)), (want, tries), "{does:?}");
            assert!(start.elapsed().as_millis().abs_diff(after) <= 5, "{does:?}: {:?}", start.elapsed());
        }
    }
}

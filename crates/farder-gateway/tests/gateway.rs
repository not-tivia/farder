//! The gateway, against (1) a fake QUIC server that pins down the pump's own behaviour and
//! (2) the REAL farder-server binary, through the real handshake and requests, as a browser
//! would speak them.

use farder_crypto::event_log::{invite_code_hash, DeviceCert, Event, EventPayload};
use farder_crypto::{identity::Keypair, login::LoginTo};
use farder_gateway::{serve, GatewayConfig, RelayRoute, Route};
use farder_protocol::{
    codec,
    media_datagram::OuterHeader,
    server::{ClientFrame, ServerEvent, ServerFrame, ServerRequest, ServerResponse, SessionEndMode, TrackKind},
};
use futures_util::{SinkExt, StreamExt};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as Ws;

type WsStream = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn provider() { let _ = rustls::crypto::ring::default_provider().install_default(); }

async fn start_gateway(cfg: GatewayConfig) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a = l.local_addr().unwrap();
    tokio::spawn(async move { let _ = serve(l, cfg).await; });
    a
}

// ---------------------------------------------------------------- fake server

/// A QUIC server that opens its main stream, says "hello" as one frame, then echoes every frame
/// back upper-cased. Returns its address and the SHA-256 of its certificate.
async fn fake_server() -> (SocketAddr, Vec<u8>) {
    provider();
    let cert = rcgen::generate_simple_self_signed(vec!["farder-server".to_string()]).unwrap();
    let der = cert.cert.der().to_vec();
    let fp = Sha256::digest(&der).to_vec();
    let key = rustls::pki_types::PrivateKeyDer::try_from(cert.key_pair.serialize_der()).unwrap();
    let crypto = rustls::ServerConfig::builder().with_no_client_auth().with_single_cert(vec![rustls::pki_types::CertificateDer::from(der)], key).unwrap();
    let cfg = quinn::ServerConfig::with_crypto(Arc::new(quinn::crypto::rustls::QuicServerConfig::try_from(crypto).unwrap()));
    let ep = quinn::Endpoint::server(cfg, "127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = ep.local_addr().unwrap();
    tokio::spawn(async move {
        while let Some(inc) = ep.accept().await {
            tokio::spawn(async move {
                let Ok(conn) = inc.await else { return };
                let Ok((mut s, mut r)) = conn.open_bi().await else { return };
                let write = |b: Vec<u8>| async move { b };
                let hello = write(b"hello".to_vec()).await;
                s.write_all(&(hello.len() as u32).to_be_bytes()).await.unwrap();
                s.write_all(&hello).await.unwrap();
                loop {
                    let mut l = [0u8; 4];
                    if r.read_exact(&mut l).await.is_err() { return; }
                    let mut b = vec![0u8; u32::from_be_bytes(l) as usize];
                    if r.read_exact(&mut b).await.is_err() { return; }
                    let up = b.to_ascii_uppercase();
                    if s.write_all(&(up.len() as u32).to_be_bytes()).await.is_err() { return; }
                    if s.write_all(&up).await.is_err() { return; }
                }
            });
        }
    });
    (addr, fp)
}

async fn ws(gw: SocketAddr, name: &str) -> Result<WsStream, tokio_tungstenite::tungstenite::Error> {
    tokio_tungstenite::connect_async(format!("ws://{gw}/ws/{name}")).await.map(|(s, _)| s)
}

async fn next_bin(w: &mut WsStream) -> Option<Vec<u8>> {
    loop {
        match tokio::time::timeout(Duration::from_secs(10), w.next()).await {
            Ok(Some(Ok(Ws::Binary(b)))) => return Some(b),
            Ok(Some(Ok(Ws::Text(_)))) => {} // which server this is (see `login`)
            _ => return None,
        }
    }
}

/// The server a login must name, from the gateway's text message.
fn named(text: &str) -> LoginTo {
    let hex_fp = text.strip_prefix(r#"{"cert":""#).and_then(|t| t.strip_suffix(r#""}"#)).expect("the certificate");
    LoginTo::Direct(hex::decode(hex_fp).unwrap().try_into().unwrap())
}
async fn next_name(w: &mut WsStream) -> LoginTo {
    let Some(Ok(Ws::Text(t))) = w.next().await else { panic!("the gateway did not say which server this is") };
    named(&t)
}

fn cfg_with(name: &str, addr: SocketAddr, fp: Option<Vec<u8>>) -> GatewayConfig {
    let mut c = GatewayConfig::default();
    c.routes.insert(name.to_string(), Route { addr, cert_fp: fp });
    c
}

#[tokio::test]
async fn frames_pass_both_ways_one_message_per_frame() {
    let (srv, fp) = fake_server().await;
    let gw = start_gateway(cfg_with("t", srv, Some(fp))).await;
    let mut w = ws(gw, "t").await.unwrap();
    assert_eq!(next_bin(&mut w).await.unwrap(), b"hello");
    w.send(Ws::Binary(b"ping one".to_vec())).await.unwrap();
    w.send(Ws::Binary(b"ping two".to_vec())).await.unwrap();
    assert_eq!(next_bin(&mut w).await.unwrap(), b"PING ONE");
    assert_eq!(next_bin(&mut w).await.unwrap(), b"PING TWO");
}

#[tokio::test]
async fn an_unlisted_server_name_is_refused() {
    let (srv, fp) = fake_server().await;
    let gw = start_gateway(cfg_with("t", srv, Some(fp))).await;
    assert!(ws(gw, "somewhere-else").await.is_err(), "a browser must not reach a server the host did not list");
}

#[tokio::test]
async fn a_certificate_that_does_not_match_the_pin_is_refused() {
    let (srv, _real) = fake_server().await;
    let gw = start_gateway(cfg_with("t", srv, Some(vec![0u8; 32]))).await;
    let mut w = ws(gw, "t").await.unwrap();
    assert!(next_bin(&mut w).await.is_none(), "no frame may arrive from a server whose certificate is not the pinned one");
}

#[tokio::test]
async fn text_messages_and_oversized_frames_close_the_connection() {
    let (srv, fp) = fake_server().await;
    let mut c = cfg_with("t", srv, Some(fp));
    c.max_frame = 1000;
    let gw = start_gateway(c).await;
    let mut w = ws(gw, "t").await.unwrap();
    assert_eq!(next_bin(&mut w).await.unwrap(), b"hello");
    w.send(Ws::Text("hi".into())).await.unwrap();
    assert!(next_bin(&mut w).await.is_none());
    let mut w2 = ws(gw, "t").await.unwrap();
    assert_eq!(next_bin(&mut w2).await.unwrap(), b"hello");
    let _ = w2.send(Ws::Binary(vec![b'a'; 5000])).await;
    assert!(next_bin(&mut w2).await.is_none());
}

#[tokio::test]
async fn one_address_cannot_hold_more_than_its_share_of_connections() {
    let (srv, fp) = fake_server().await;
    let mut c = cfg_with("t", srv, Some(fp));
    c.max_per_ip = 2;
    let gw = start_gateway(c).await;
    let mut a = ws(gw, "t").await.unwrap();
    let mut b = ws(gw, "t").await.unwrap();
    assert!(next_bin(&mut a).await.is_some() && next_bin(&mut b).await.is_some());
    let mut third = ws(gw, "t").await.unwrap();
    assert!(next_bin(&mut third).await.is_none(), "the third connection from one address must be dropped");
    // Closing one frees its place.
    drop(a);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut fourth = ws(gw, "t").await.unwrap();
    assert_eq!(next_bin(&mut fourth).await.unwrap(), b"hello");
}

/// Behind a web server on this machine everybody comes from 127.0.0.1: the cap must count visitors, not the web server.
#[tokio::test]
async fn behind_a_local_web_server_the_cap_counts_each_visitor() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let (srv, fp) = fake_server().await;
    let mut c = cfg_with("t", srv, Some(fp));
    c.max_per_ip = 1;
    let gw = start_gateway(c).await;
    let from = |v: &'static str| async move {
        let mut r = format!("ws://{gw}/ws/t").into_client_request().unwrap();
        r.headers_mut().insert("x-forwarded-for", v.parse().unwrap());
        tokio_tungstenite::connect_async(r).await.unwrap().0
    };
    let (mut a, mut b) = (from("203.0.113.1").await, from("203.0.113.2").await);
    assert!(next_bin(&mut a).await.is_some() && next_bin(&mut b).await.is_some(), "two visitors, one place each");
    // The same visitor again, also when they put another address in front themselves.
    let mut again = from("198.51.100.9, 203.0.113.1").await;
    assert!(next_bin(&mut again).await.is_none());
}

// ------------------------------------------------------------- the real server

struct RealServer { child: std::process::Child, addr: SocketAddr, token: String, id_hex: String, _dir: tempfile::TempDir }
impl Drop for RealServer { fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); } }

async fn real_server() -> RealServer { real_server_with(None).await }

/// The real server; with `relay` it runs relay-only, registered at that relay (no public listener).
async fn real_server_with(relay: Option<SocketAddr>) -> RealServer {
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/farder-server");
    assert!(bin.exists(), "build the server first: cargo build -p farder-server ({})", bin.display());
    let port = { let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap(); s.local_addr().unwrap().port() };
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("server.log");
    let out = std::fs::File::create(&log).unwrap();
    let mut cmd = std::process::Command::new(&bin);
    cmd.args(["--bind", &format!("127.0.0.1:{port}"), "--name", "GW Test", "--db"]).arg(dir.path().join("s.db"))
        .arg("--storage-dir").arg(dir.path().join("files")).arg("--data-dir").arg(dir.path().join("sd"));
    if let Some(r) = relay { cmd.arg("--relay").arg(r.to_string()); }
    let child = cmd.stdout(out.try_clone().unwrap()).stderr(out).spawn().unwrap();
    let ready = if relay.is_some() { "registered with relay" } else { "Server listening" };
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let t = std::fs::read_to_string(&log).unwrap_or_default();
        if t.contains(ready) {
            let id_hex = std::fs::read(dir.path().join("sd/server_id")).map(hex::encode).unwrap_or_default();
            let clean: String = t.chars().filter(|c| !c.is_control() || *c == '\n').collect();
            let tok = clean.split("token instead: ").nth(1).map(|x| x.split_whitespace().next().unwrap().trim_matches(|c: char| !c.is_ascii_hexdigit()).to_string()).expect("setup token in the log");
            return RealServer { child, addr: format!("127.0.0.1:{port}").parse().unwrap(), token: tok, id_hex, _dir: dir };
        }
    }
    panic!("server did not start: {}", std::fs::read_to_string(&log).unwrap_or_default());
}

async fn send_frame(w: &mut WsStream, f: &ClientFrame) { w.send(Ws::Binary(codec::encode(f).unwrap())).await.unwrap(); }
async fn recv_frame(w: &mut WsStream) -> ServerFrame { codec::decode(&next_bin(w).await.expect("a frame")).unwrap() }

/// What a browser does: take the Challenge, sign it with ITS OWN key, authenticate.
async fn login(gw: SocketAddr, kp: &Keypair, invite: Option<String>, setup: Option<String>) -> Result<WsStream, String> {
    let mut w = ws(gw, "real").await.map_err(|e| e.to_string())?;
    let to = next_name(&mut w).await;
    let ServerFrame::Challenge { nonce } = recv_frame(&mut w).await else { return Err("no challenge".into()) };
    send_frame(&mut w, &ClientFrame::Authenticate { public_key: kp.public_key(), signed_challenge: to.sign(kp, &nonce), invite_code: invite, setup_token: setup }).await;
    match recv_frame(&mut w).await {
        ServerFrame::Authenticated { .. } => Ok(w),
        ServerFrame::AuthError { reason } => Err(reason),
        other => Err(format!("unexpected {other:?}")),
    }
}

async fn ask(w: &mut WsStream, id: u32, body: ServerRequest) -> ServerResponse {
    send_frame(w, &ClientFrame::Request { id, body }).await;
    loop {
        if let ServerFrame::Response { request_id, body } = recv_frame(w).await { if request_id == id { return body; } }
    }
}

#[tokio::test]
async fn a_browser_speaking_the_real_protocol_through_the_gateway_reaches_the_real_server() {
    let _ = tracing_subscriber::fmt().with_env_filter("farder_gateway=debug").with_test_writer().try_init();
    let srv = real_server().await;
    let gw = start_gateway(cfg_with("real", srv.addr, None)).await;
    let owner = Keypair::generate();
    let mut o = login(gw, &owner, None, Some(srv.token.clone())).await.expect("owner claims the server through the gateway");
    match ask(&mut o, 1, ServerRequest::GetServerInfo).await {
        ServerResponse::ServerInfo { name, .. } => assert_eq!(name, "GW Test"),
        other => panic!("{other:?}"),
    }
    // Guest links: off by default; the owner turns them on and makes one.
    assert!(matches!(ask(&mut o, 2, ServerRequest::CreateGuestInvite { max_uses: Some(1), expires_in_secs: Some(600) }).await, ServerResponse::Error { .. }));
    assert!(matches!(ask(&mut o, 3, ServerRequest::SetGuestLinks { enabled: true }).await, ServerResponse::GuestLinks { enabled: true }));
    let ServerResponse::InviteCreated { code } = ask(&mut o, 4, ServerRequest::CreateGuestInvite { max_uses: Some(1), expires_in_secs: Some(600) }).await else { panic!("no guest invite") };

    // A guest, with their own throwaway key, joins from a "browser".
    let guest = Keypair::generate();
    let mut g = login(gw, &guest, Some(code.clone()), None).await.expect("the guest joins with the guest link");
    match ask(&mut g, 1, ServerRequest::GetServerInfo).await {
        ServerResponse::ServerInfo { name, .. } => assert_eq!(name, "GW Test"),
        other => panic!("{other:?}"),
    }
    // The guest is limited: no invites of either kind.
    assert!(matches!(ask(&mut g, 2, ServerRequest::CreateInvite { max_uses: None, expires_in_secs: None, target_channel: None }).await, ServerResponse::Error { .. }));
    assert!(matches!(ask(&mut g, 3, ServerRequest::CreateGuestInvite { max_uses: None, expires_in_secs: None }).await, ServerResponse::Error { .. }));
    // The link was single use.
    let again = login(gw, &Keypair::generate(), Some(code), None).await;
    assert!(again.is_err(), "a used-up guest link must not admit a second person");
    // A guest who loses the link's keys cannot be impersonated: a wrong signature is refused.
    let mut w = ws(gw, "real").await.unwrap();
    let to = next_name(&mut w).await;
    let ServerFrame::Challenge { nonce } = recv_frame(&mut w).await else { panic!() };
    let imposter = Keypair::generate();
    send_frame(&mut w, &ClientFrame::Authenticate { public_key: guest.public_key(), signed_challenge: to.sign(&imposter, &nonce), invite_code: None, setup_token: None }).await;
    assert!(matches!(recv_frame(&mut w).await, ServerFrame::AuthError { .. }));
}

// =====================================================================================
// Browser voice, step 3: voice datagrams over the WebSocket, and servers behind the relay
// =====================================================================================

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const VOICE: &str = "farder-voice-1";

/// A media datagram as a browser or server would make one: audio or video, `pad` bytes behind the header.
fn dgram(kind: TrackKind, frame_id: u32, pad: usize) -> Vec<u8> {
    let mut v = Vec::new();
    OuterHeader { track_kind: kind, session_id: [7u8; 16], frame_id, frag_index: 0, frag_count: 1 }.write_to(&mut v);
    v.extend(std::iter::repeat(0xAB).take(pad));
    v
}
fn frame_id_of(d: &[u8]) -> u32 { OuterHeader::parse(d).unwrap().0.frame_id }

#[derive(Default)]
struct FakeState { got: Mutex<Vec<Vec<u8>>>, flooded: AtomicUsize }

/// A QUIC server for the datagram behaviour. Says "hello" (one frame), collects every datagram it
/// receives, and obeys text frames: `count`, `chat`, `mixed`, `flood <n> <size> <first id>`,
/// `tick <n> <ms>`.
async fn dg_server() -> (SocketAddr, Vec<u8>, Arc<FakeState>) {
    provider();
    let cert = rcgen::generate_simple_self_signed(vec!["farder-server".to_string()]).unwrap();
    let der = cert.cert.der().to_vec();
    let fp = Sha256::digest(&der).to_vec();
    let key = rustls::pki_types::PrivateKeyDer::try_from(cert.key_pair.serialize_der()).unwrap();
    let crypto = rustls::ServerConfig::builder().with_no_client_auth().with_single_cert(vec![rustls::pki_types::CertificateDer::from(der)], key).unwrap();
    let cfg = quinn::ServerConfig::with_crypto(Arc::new(quinn::crypto::rustls::QuicServerConfig::try_from(crypto).unwrap()));
    let ep = quinn::Endpoint::server(cfg, "127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = ep.local_addr().unwrap();
    let state = Arc::new(FakeState::default());
    let st = state.clone();
    tokio::spawn(async move {
        while let Some(inc) = ep.accept().await {
            let st = st.clone();
            tokio::spawn(async move {
                let Ok(conn) = inc.await else { return };
                let Ok((mut s, mut r)) = conn.open_bi().await else { return };
                async fn put(s: &mut quinn::SendStream, b: &[u8]) -> bool {
                    s.write_all(&(b.len() as u32).to_be_bytes()).await.is_ok() && s.write_all(b).await.is_ok()
                }
                if !put(&mut s, b"hello").await { return; }
                let c2 = conn.clone();
                let st2 = st.clone();
                tokio::spawn(async move { while let Ok(d) = c2.read_datagram().await { st2.got.lock().unwrap().push(d.to_vec()); } });
                loop {
                    let mut l = [0u8; 4];
                    if r.read_exact(&mut l).await.is_err() { return; }
                    let mut b = vec![0u8; u32::from_be_bytes(l) as usize];
                    if r.read_exact(&mut b).await.is_err() { return; }
                    let text = String::from_utf8_lossy(&b).to_string();
                    let w: Vec<&str> = text.split(' ').collect();
                    let n = |i: usize| w.get(i).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
                    match w[0] {
                        "count" => { let c = st.got.lock().unwrap().len(); if !put(&mut s, format!("count {c}").as_bytes()).await { return; } }
                        "chat" => { if !put(&mut s, b"CHAT LINE").await { return; } }
                        "mixed" => {
                            let _ = conn.send_datagram_wait(dgram(TrackKind::Video, 1, 50).into()).await;
                            let _ = conn.send_datagram_wait(vec![0x55; 40].into()).await;
                            let _ = conn.send_datagram_wait(dgram(TrackKind::Audio, 3, 50).into()).await;
                        }
                        "flood" => {
                            for i in 0..n(1) as u32 {
                                if conn.send_datagram_wait(dgram(TrackKind::Audio, n(3) as u32 + i, n(2) as usize).into()).await.is_err() { return; }
                                st.flooded.store(i as usize + 1, Ordering::SeqCst);
                            }
                            if !put(&mut s, b"FLOOD DONE").await { return; }
                        }
                        "tick" => { for _ in 0..n(1) { tokio::time::sleep(Duration::from_millis(n(2))).await; if !put(&mut s, b"tick").await { return; } } }
                        _ => {}
                    }
                }
            });
        }
    });
    (addr, fp, state)
}

/// Raw WebSocket upgrade: what the server answers for the given `Sec-WebSocket-Protocol` request header.
async fn handshake_answer(gw: SocketAddr, name: &str, protocols: Option<&str>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut t = tokio::net::TcpStream::connect(gw).await.unwrap();
    let proto = protocols.map(|p| format!("Sec-WebSocket-Protocol: {p}\r\n")).unwrap_or_default();
    t.write_all(format!("GET /ws/{name} HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n{proto}\r\n").as_bytes()).await.unwrap();
    let mut buf = vec![0u8; 2048];
    let n = tokio::time::timeout(Duration::from_secs(5), t.read(&mut buf)).await.unwrap().unwrap();
    String::from_utf8_lossy(&buf[..n]).to_lowercase()
}

type Tap = Arc<Mutex<Vec<u8>>>;

/// A browser: one WebSocket, optionally speaking `farder-voice-1`. Records every message it sends
/// or receives in `tap` (what passes through the gateway), and sorts what arrives.
struct Conn {
    ws: WsStream,
    voice: bool,
    tap: Tap,
    plain: VecDeque<ServerFrame>,
    events: VecDeque<ServerEvent>,
    responses: Vec<(u32, ServerResponse)>,
    dgrams: VecDeque<Vec<u8>>,
    closed: Option<String>,
    ended: bool,
    /// The server a login names: from the address when it is relayed, else what the gateway said.
    to: Option<LoginTo>,
}

impl Conn {
    async fn open(gw: SocketAddr, name: &str, voice: bool, tap: &Tap) -> Conn {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = format!("ws://{gw}/ws/{name}").into_client_request().unwrap();
        if voice { req.headers_mut().insert("Sec-WebSocket-Protocol", VOICE.parse().unwrap()); }
        let (ws, resp) = tokio_tungstenite::connect_async(req).await.unwrap();
        if voice { assert_eq!(resp.headers().get("sec-websocket-protocol").unwrap().to_str().unwrap(), VOICE); }
        Conn { ws, voice, tap: tap.clone(), plain: VecDeque::new(), events: VecDeque::new(), responses: vec![], dgrams: VecDeque::new(), closed: None, ended: false, to: hex::decode(name).ok().and_then(|id| LoginTo::relayed(&id).ok()) }
    }
    async fn send_raw(&mut self, msg: Vec<u8>) {
        self.tap.lock().unwrap().extend_from_slice(&msg);
        let _ = self.ws.send(Ws::Binary(msg)).await;
    }
    async fn send_bytes(&mut self, frame: &[u8]) {
        let mut m = Vec::new();
        if self.voice { m.push(0); }
        m.extend_from_slice(frame);
        self.send_raw(m).await;
    }
    async fn send(&mut self, f: &ClientFrame) { self.send_bytes(&codec::encode(f).unwrap()).await }
    async fn send_dgram(&mut self, d: &[u8]) { let mut m = vec![1u8]; m.extend_from_slice(d); self.send_raw(m).await }
    /// Read one message and sort it. False when nothing came in `wait` or the connection ended.
    async fn pump(&mut self, wait: Duration) -> bool {
        match tokio::time::timeout(wait, self.ws.next()).await {
            Ok(Some(Ok(Ws::Binary(b)))) => {
                self.tap.lock().unwrap().extend_from_slice(&b);
                if self.voice {
                    match b[0] {
                        0 => self.sort(&b[1..]),
                        1 => self.dgrams.push_back(b[1..].to_vec()),
                        other => panic!("the gateway sent a message starting with {other}"),
                    }
                } else { self.sort(&b) }
                true
            }
            Ok(Some(Ok(Ws::Close(c)))) => { self.closed = Some(c.map(|c| c.reason.to_string()).unwrap_or_default()); self.ended = true; false }
            Ok(Some(Ok(Ws::Text(t)))) => { self.to = Some(named(&t)); true }
            Ok(Some(Ok(_))) => true,
            Err(_) => false, // nothing came in time: not the same as the connection ending
            Ok(_) => { self.ended = true; false }
        }
    }
    fn sort(&mut self, b: &[u8]) {
        match codec::decode::<ServerFrame>(b) {
            Ok(ServerFrame::Event(e)) => self.events.push_back(e),
            Ok(ServerFrame::Response { request_id, body }) => self.responses.push((request_id, body)),
            Ok(other) => self.plain.push_back(other),
            Err(_) => {} // the fake servers' text frames
        }
    }
    async fn plain_frame(&mut self) -> ServerFrame {
        loop {
            if let Some(f) = self.plain.pop_front() { return f; }
            assert!(self.pump(Duration::from_secs(10)).await, "no frame arrived");
        }
    }
    async fn login(&mut self, kp: &Keypair, invite: Option<String>, setup: Option<String>) {
        let ServerFrame::Challenge { nonce } = self.plain_frame().await else { panic!("no challenge") };
        self.send(&ClientFrame::Authenticate { public_key: kp.public_key(), signed_challenge: self.to.expect("which server").sign(kp, &nonce), invite_code: invite, setup_token: setup }).await;
        match self.plain_frame().await {
            ServerFrame::Authenticated { .. } => {}
            other => panic!("login refused: {other:?}"),
        }
    }
    async fn ask(&mut self, id: u32, body: ServerRequest) -> ServerResponse {
        self.send(&ClientFrame::Request { id, body }).await;
        loop {
            if let Some(i) = self.responses.iter().position(|(r, _)| *r == id) { return self.responses.remove(i).1; }
            assert!(self.pump(Duration::from_secs(10)).await, "no answer to request {id}");
        }
    }
    /// The first event `f` accepts (events seen earlier count).
    async fn event<T>(&mut self, f: impl Fn(&ServerEvent) -> Option<T>) -> T {
        loop {
            if let Some(i) = self.events.iter().position(|e| f(e).is_some()) { return f(&self.events.remove(i).unwrap()).unwrap(); }
            assert!(self.pump(Duration::from_secs(10)).await, "the event did not arrive");
        }
    }
    async fn dgram(&mut self, wait: Duration) -> Option<Vec<u8>> {
        loop {
            if let Some(d) = self.dgrams.pop_front() { return Some(d); }
            if !self.pump(wait).await { return None; }
        }
    }
    /// Wait until the connection is closed by the other side; the time it took.
    async fn until_closed(&mut self, limit: Duration) -> Option<Duration> {
        let t = std::time::Instant::now();
        while t.elapsed() < limit {
            self.pump(limit - t.elapsed()).await;
            if self.ended { return Some(t.elapsed()); }
        }
        None
    }
}

fn new_tap() -> Tap { Arc::new(Mutex::new(Vec::new())) }
fn voice_cfg(srv: SocketAddr, fp: Vec<u8>) -> GatewayConfig { cfg_with("t", srv, Some(fp)) }

// ------------------------------------------------------------ the subprotocol

#[tokio::test]
async fn the_voice_subprotocol_is_answered_only_when_asked_for_and_unknown_ones_are_ignored() {
    let (srv, fp, _) = dg_server().await;
    let gw = start_gateway(voice_cfg(srv, fp)).await;
    assert!(handshake_answer(gw, "t", Some(VOICE)).await.contains("sec-websocket-protocol: farder-voice-1"));
    assert!(handshake_answer(gw, "t", Some("chat, farder-voice-1")).await.contains("sec-websocket-protocol: farder-voice-1"), "one of several asked");
    for asked in [None, Some("soap"), Some("farder-voice-2")] {
        let a = handshake_answer(gw, "t", asked).await;
        assert!(a.starts_with("http/1.1 101"), "{a}");
        assert!(!a.contains("sec-websocket-protocol"), "no subprotocol may be echoed for {asked:?}: {a}");
    }
}

#[tokio::test]
async fn an_old_style_connection_gets_untagged_frames_and_never_a_datagram() {
    let (srv, fp, _) = dg_server().await;
    let gw = start_gateway(voice_cfg(srv, fp)).await;
    let mut w = ws(gw, "t").await.unwrap();
    assert_eq!(next_bin(&mut w).await.unwrap(), b"hello", "no tag byte without the subprotocol");
    w.send(Ws::Binary(b"mixed".to_vec())).await.unwrap(); // the server sends audio, video and junk datagrams
    w.send(Ws::Binary(b"chat".to_vec())).await.unwrap();
    assert_eq!(next_bin(&mut w).await.unwrap(), b"CHAT LINE", "the next message is the chat frame, byte for byte: no datagram came before it");
    tokio::time::sleep(Duration::from_millis(300)).await;
    w.send(Ws::Binary(b"chat".to_vec())).await.unwrap();
    assert_eq!(next_bin(&mut w).await.unwrap(), b"CHAT LINE", "and none came after it either");
    // What an old-style page sends that looks like a tag is just a frame body.
    w.send(Ws::Binary(dgram(TrackKind::Audio, 1, 10))).await.unwrap();
    w.send(Ws::Binary(b"count".to_vec())).await.unwrap();
    assert_eq!(next_bin(&mut w).await.unwrap(), b"count 0", "an old-style connection cannot send a datagram");
}

#[tokio::test]
async fn on_a_voice_connection_every_message_is_tagged_and_datagrams_cross_both_ways_unchanged() {
    let (srv, fp, st) = dg_server().await;
    let gw = start_gateway(voice_cfg(srv, fp)).await;
    let tap = new_tap();
    let mut c = Conn::open(gw, "t", true, &tap).await;
    next_name(&mut c.ws).await;
    assert!(matches!(c.ws.next().await, Some(Ok(Ws::Binary(b))) if b == b"\0hello"), "frames carry a 0 in front");
    let sent: Vec<Vec<u8>> = (0..3).map(|i| dgram(TrackKind::Audio, i, 60 + i as usize)).collect();
    for d in &sent { c.send_dgram(d).await; }
    c.send_bytes(b"count").await;
    assert!(matches!(c.ws.next().await, Some(Ok(Ws::Binary(b))) if b == b"\0count 3"));
    assert_eq!(*st.got.lock().unwrap(), sent, "the server got exactly what the browser sent, one datagram each");
    c.send_bytes(b"flood 3 70 100").await;
    let mut got = vec![];
    while got.len() < 3 { got.push(c.dgram(Duration::from_secs(5)).await.expect("a datagram")); }
    assert_eq!(got, (0..3).map(|i| dgram(TrackKind::Audio, 100 + i, 70)).collect::<Vec<_>>());
}

#[tokio::test]
async fn an_unknown_first_byte_or_an_empty_message_closes_the_connection() {
    let (srv, fp, _) = dg_server().await;
    let gw = start_gateway(voice_cfg(srv, fp)).await;
    for bad in [vec![2u8, 1, 2, 3], vec![255u8], vec![]] {
        let mut c = Conn::open(gw, "t", true, &new_tap()).await;
        assert!(c.pump(Duration::from_secs(5)).await); // hello
        let _ = c.ws.send(Ws::Binary(bad.clone())).await;
        assert!(c.until_closed(Duration::from_secs(5)).await.is_some(), "{bad:?} must close the connection");
    }
    // A good one is not closed by the same checks.
    let mut ok = Conn::open(gw, "t", true, &new_tap()).await;
    ok.send_bytes(b"count").await;
    assert!(ok.pump(Duration::from_secs(5)).await);
}

#[tokio::test]
async fn video_and_non_media_datagrams_are_dropped_both_ways_and_the_connection_stays() {
    let (srv, fp, st) = dg_server().await;
    let gw = start_gateway(voice_cfg(srv, fp)).await;
    let mut c = Conn::open(gw, "t", true, &new_tap()).await;
    // Browser to server: video, junk, too short, too long, then a real audio datagram.
    c.send_dgram(&dgram(TrackKind::Video, 1, 50)).await;
    c.send_dgram(&[0x55; 40]).await;
    c.send_dgram(&[3, 1]).await;
    c.send_dgram(&dgram(TrackKind::Audio, 2, 5000)).await;
    c.send_dgram(&dgram(TrackKind::Audio, 9, 50)).await;
    c.send_bytes(b"count").await;
    c.send_bytes(b"mixed").await; // server to browser: video, junk, audio
    c.send_bytes(b"chat").await;
    let d = c.dgram(Duration::from_secs(5)).await.expect("the audio datagram");
    assert_eq!(frame_id_of(&d), 3, "only the audio datagram reaches the browser");
    assert!(c.dgram(Duration::from_millis(400)).await.is_none(), "nothing else (not video, not junk)");
    let got = st.got.lock().unwrap().clone();
    assert_eq!(got.len(), 1, "only the audio datagram reaches the server");
    assert_eq!(frame_id_of(&got[0]), 9);
}

#[tokio::test]
async fn datagrams_from_the_browser_over_the_rate_are_dropped_and_the_connection_stays() {
    let (srv, fp, st) = dg_server().await;
    let mut cfg = voice_cfg(srv, fp);
    cfg.datagram_rate = 10;
    cfg.datagram_burst = 5;
    let gw = start_gateway(cfg).await;
    let mut c = Conn::open(gw, "t", true, &new_tap()).await;
    for i in 0..200 { c.send_dgram(&dgram(TrackKind::Audio, i, 40)).await; }
    c.send_bytes(b"count").await;
    assert!(c.pump(Duration::from_secs(5)).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let n = st.got.lock().unwrap().len();
    assert!((5..=10).contains(&n), "a burst of 5 and 10 a second: the server got {n} of 200");
    // Still connected; after a pause there is room again.
    tokio::time::sleep(Duration::from_millis(600)).await;
    c.send_dgram(&dgram(TrackKind::Audio, 999, 40)).await;
    c.send_bytes(b"chat").await;
    assert!(c.pump(Duration::from_secs(5)).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(frame_id_of(st.got.lock().unwrap().last().unwrap()), 999);
}

// ------------------------------------------------- slow browser: bounded, chat first

/// A voice connection to the fake server, read by hand: `(tag, rest)` for each message.
async fn raw_voice(gw: SocketAddr) -> WsStream {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut req = format!("ws://{gw}/ws/t").into_client_request().unwrap();
    req.headers_mut().insert("Sec-WebSocket-Protocol", VOICE.parse().unwrap());
    tokio_tungstenite::connect_async(req).await.unwrap().0
}
async fn raw_next(w: &mut WsStream, wait: Duration) -> Option<(u8, Vec<u8>)> {
    match tokio::time::timeout(wait, w.next()).await {
        Ok(Some(Ok(Ws::Binary(b)))) => Some((b[0], b[1..].to_vec())),
        Ok(Some(Ok(Ws::Text(_)))) => Box::pin(raw_next(w, wait)).await, // which server this is
        _ => None,
    }
}

#[tokio::test]
async fn a_browser_that_stops_reading_costs_bounded_memory_gets_its_chat_line_first_and_the_newest_datagrams() {
    let (srv, fp, st) = dg_server().await;
    let mut cfg = voice_cfg(srv, fp);
    cfg.down_queue_age = Duration::from_secs(600); // this test is about the count; the age has its own test
    let gw = start_gateway(cfg).await;
    let mut w = raw_voice(gw).await;
    assert_eq!(raw_next(&mut w, Duration::from_secs(5)).await.unwrap().1, b"hello");
    const N: usize = 40_000;
    w.send(Ws::Binary(format!("\0flood {N} 1200 0").into_bytes())).await.unwrap();
    // The browser reads nothing until the server has sent everything: the socket buffers fill and the
    // gateway's writer blocks. The server's last message, "FLOOD DONE", is a Farder frame that reaches the
    // gateway behind thousands of datagrams.
    while st.flooded.load(Ordering::SeqCst) < N { tokio::time::sleep(Duration::from_millis(5)).await; }
    tokio::time::sleep(Duration::from_millis(4000)).await;
    let (mut before_chat, mut after_chat, mut chat_seen, mut last_id) = (0usize, 0usize, false, 0u32);
    while let Some((tag, body)) = raw_next(&mut w, Duration::from_secs(3)).await {
        match tag {
            0 => { assert_eq!(body, b"FLOOD DONE"); chat_seen = true; }
            1 => { if chat_seen { after_chat += 1 } else { before_chat += 1 }; last_id = frame_id_of(&body); }
            t => panic!("tag {t}"),
        }
    }
    assert!(chat_seen, "the chat line arrived");
    assert!((40..=52).contains(&after_chat), "chat goes before the queued datagrams: {after_chat} came after it (the queue holds 50)");
    assert!(before_chat + after_chat < N / 2, "the rest was dropped, not kept: {} of {N} arrived", before_chat + after_chat);
    assert!(last_id as usize >= N - 5, "the newest datagrams are the ones kept (last id {last_id} of {N})");
}

#[tokio::test]
async fn a_datagram_that_waited_longer_than_the_age_limit_is_dropped() {
    let (srv, fp, st) = dg_server().await;
    let mut cfg = voice_cfg(srv, fp);
    cfg.down_queue_age = Duration::from_millis(500);
    let gw = start_gateway(cfg).await;
    let mut w = raw_voice(gw).await;
    assert_eq!(raw_next(&mut w, Duration::from_secs(5)).await.unwrap().1, b"hello");
    // Fill the pipe so the writer blocks; then 10 marked datagrams wait in the queue; then they get old.
    const N: usize = 40_000;
    w.send(Ws::Binary(format!("\0flood {N} 1200 0").into_bytes())).await.unwrap();
    while st.flooded.load(Ordering::SeqCst) < N { tokio::time::sleep(Duration::from_millis(5)).await; }
    w.send(Ws::Binary(b"\0flood 10 100 5000000".to_vec())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let mut marked = 0;
    while let Some((tag, body)) = raw_next(&mut w, Duration::from_secs(3)).await {
        if tag == 1 && frame_id_of(&body) >= 5_000_000 { marked += 1; }
    }
    assert_eq!(marked, 0, "datagrams that waited 1.5 s against a 0.5 s limit must be dropped");
}

// ------------------------------------------------------------------------- idle

#[tokio::test]
async fn the_idle_timeout_is_reset_by_traffic_in_either_direction() {
    let (srv, fp, _) = dg_server().await;
    let mut cfg = voice_cfg(srv, fp);
    cfg.idle = Duration::from_millis(1500);
    let gw = start_gateway(cfg).await;
    // Silence closes it, after about the idle time.
    let mut quiet = Conn::open(gw, "t", true, &new_tap()).await;
    assert!(quiet.pump(Duration::from_secs(5)).await); // hello
    let took = quiet.until_closed(Duration::from_secs(6)).await.expect("a silent connection is closed");
    assert!(took >= Duration::from_millis(1200), "closed after {took:?}, which is not the idle time");
    // Datagrams from the browser only (the server says nothing back): 4 s, well past 1.5 s, still open.
    let mut up = Conn::open(gw, "t", true, &new_tap()).await;
    assert!(up.pump(Duration::from_secs(5)).await);
    for i in 0..10 { up.send_dgram(&dgram(TrackKind::Audio, i, 30)).await; tokio::time::sleep(Duration::from_millis(400)).await; }
    up.send_bytes(b"chat").await;
    assert!(up.pump(Duration::from_secs(2)).await, "still connected after 4 s of upstream traffic only");
    // Frames from the server only: 10 ticks 400 ms apart.
    let mut down = Conn::open(gw, "t", true, &new_tap()).await;
    assert!(down.pump(Duration::from_secs(5)).await);
    down.send_bytes(b"tick 10 400").await;
    let mut ticks = 0;
    while ticks < 10 { assert!(down.pump(Duration::from_secs(2)).await, "closed after {ticks} ticks"); ticks += 1; }
    // And then it goes quiet and is closed.
    assert!(down.until_closed(Duration::from_secs(6)).await.is_some());
}

// ------------------------------------- two guests in a call, through the gateway, real server

struct RealRelay { child: std::process::Child, addr: SocketAddr, fp: Vec<u8>, _dir: tempfile::TempDir }
impl Drop for RealRelay { fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); } }

/// The real `farder-relay` binary. `fp` is the SHA-256 of the certificate it made.
async fn real_relay() -> RealRelay {
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/farder-relay");
    assert!(bin.exists(), "build the relay first: cargo build -p farder-relay ({})", bin.display());
    let port = { let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap(); s.local_addr().unwrap().port() };
    let web = { let s = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); s.local_addr().unwrap().port() };
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("relay.log");
    let out = std::fs::File::create(&log).unwrap();
    let child = std::process::Command::new(&bin)
        .args(["--bind", &format!("127.0.0.1:{port}"), "--webhook-bind", &format!("127.0.0.1:{web}"), "--data-dir"]).arg(dir.path().join("rd"))
        .stdout(out.try_clone().unwrap()).stderr(out).spawn().unwrap();
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if std::fs::read_to_string(&log).unwrap_or_default().contains("Relay listening") {
            let fp = Sha256::digest(std::fs::read(dir.path().join("rd/relay_cert.der")).unwrap()).to_vec();
            return RealRelay { child, addr: format!("127.0.0.1:{port}").parse().unwrap(), fp, _dir: dir };
        }
    }
    panic!("relay did not start: {}", std::fs::read_to_string(&log).unwrap_or_default());
}

/// How a byte string looks inside a Farder frame (msgpack writes a Vec<u8> as an array of numbers, not as raw bytes).
fn in_frame_form(b: &[u8]) -> Vec<u8> {
    let e = codec::encode(&b.to_vec()).unwrap();
    assert_eq!(e[0], 0xdc, "array16 header");
    e[3..].to_vec()
}

fn has(hay: &[u8], needle: &[u8]) -> bool { !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle) }

/// Opus-like bytes nobody would produce by accident.
fn opus(k: u8) -> Vec<u8> { (0..90u32).map(|i| (i as u8).wrapping_mul(37).wrapping_add(k.wrapping_mul(101)) ^ 0xA7).collect() }

async fn one_way(from: &mut Conn, to: &mut Conn, tx: &mut farder_web::voice::SenderCore, rx: &mut farder_web::voice::ReceiverCore, base: u8, who: &str) {
    let mut sent = vec![];
    for k in 0..5u8 {
        let o = opus(k + base);
        for d in tx.seal(&o).unwrap() { from.send_dgram(&d).await; }
        sent.push(o);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut opened = vec![];
    while opened.len() < sent.len() {
        let d = to.dgram(Duration::from_secs(5)).await.unwrap_or_else(|| panic!("{who}: only {} of {} frames arrived", opened.len(), sent.len()));
        if let Some((_, o)) = rx.open(&d).unwrap() { opened.push(o); }
    }
    assert_eq!(opened, sent, "{who}: what was heard is what was sent");
}

fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() }

impl Conn {
    /// Send an already encoded request (id `id`) and wait for its answer.
    async fn ask_bytes(&mut self, id: u32, bytes: Vec<u8>) -> ServerResponse {
        self.send_bytes(&bytes).await;
        loop {
            if let Some(i) = self.responses.iter().position(|(r, _)| *r == id) { return self.responses.remove(i).1; }
            assert!(self.pump(Duration::from_secs(10)).await, "no answer to request {id}");
        }
    }
}

/// The owner claims the server and makes a session whose link is signed into the history (as the app does).
/// Returns the owner's connection (keep it), the session's channel and its code.
async fn owner_makes_session(gw: SocketAddr, name: &str, token: &str) -> (Conn, u64, String) {
    let (owner, dev) = (Keypair::generate(), Keypair::generate());
    let mut o = Conn::open(gw, name, false, &new_tap()).await;
    o.login(&owner, None, Some(token.to_string())).await;
    let ServerResponse::ServerInfo { server_id: Some(sid), .. } = o.ask(1, ServerRequest::GetServerInfo).await else { panic!("info") };
    let now = now_secs();
    let da = Event::next(&dev, owner.public_key(), sid.clone(), None, 0, now, EventPayload::DeviceAuthorized { cert: DeviceCert::create(&owner, &dev.public_key(), now) });
    assert!(!matches!(o.ask(2, ServerRequest::SubmitEvent { event: da.clone() }).await, ServerResponse::Error { .. }));
    let ServerResponse::SessionCreated { session, code } = o.ask(3, ServerRequest::CreateSession { name: "call".into(), end_mode: SessionEndMode::Manual, duration_secs: None, allow_sharing: true, max_uses: None }).await else { panic!("no session") };
    let inv = Event::next(&dev, owner.public_key(), sid, Some(&da), da.core.lamport, now, EventPayload::InviteCreated { code_hash: invite_code_hash(&code), max_uses: 100, expires_at: now + 3600, requires_approval: false });
    let r = o.ask(4, ServerRequest::SubmitEvent { event: inv }).await;
    assert!(!matches!(r, ServerResponse::Error { .. }), "{r:?}");
    (o, session.channel_id, code)
}

/// What the guest page does to join with a session link: sign in with the code, authorise its device,
/// find the invite in the history, join.
async fn guest_joins(c: &mut Conn, kp: &Keypair, code: &str) {
    c.login(kp, Some(code.to_string()), None).await;
    let ServerResponse::ServerInfo { server_id: Some(sid), .. } = c.ask(1, ServerRequest::GetServerInfo).await else { panic!("info") };
    let (first, bytes) = farder_web::begin_join(kp, 2, &sid, now_secs()).unwrap();
    let r = c.ask_bytes(2, bytes).await;
    assert!(!matches!(r, ServerResponse::Error { .. }), "device: {r:?}");
    let ServerResponse::InviteResolved { invite_event: Some(ie) } = c.ask(3, ServerRequest::ResolveInvite { code: code.to_string() }).await else { panic!("invite not in the history") };
    let bytes = farder_web::finish_join(kp, 4, &sid, &ie, &first, now_secs()).unwrap();
    let r = c.ask_bytes(4, bytes).await;
    assert!(!matches!(r, ServerResponse::Error { .. }), "join: {r:?}");
}

/// A call between two guests of one session, as the browser page will make it. Returns what passed
/// through the gateway (every message either way) and the stream keys.
async fn a_call(gw: SocketAddr, name: &str, token: &str) -> (Vec<u8>, Vec<[u8; 32]>) {
    let tap = new_tap();
    let (_owner, channel_id, code) = owner_makes_session(gw, name, token).await;
    let (ka, kb) = (Keypair::generate(), Keypair::generate());
    let mut a = Conn::open(gw, name, true, &tap).await;
    let mut b = Conn::open(gw, name, true, &tap).await;
    guest_joins(&mut a, &ka, &code).await;
    guest_joins(&mut b, &kb, &code).await;

    for (i, c) in [&mut a, &mut b].into_iter().enumerate() {
        let r = c.ask(10 + i as u32, ServerRequest::Subscribe { channel_ids: vec![channel_id] }).await;
        assert!(!matches!(r, ServerResponse::Error { .. }), "{r:?}");
    }
    // Chat first: the control (something in the clear IS in the capture).
    for c in [&mut a, &mut b] { let r = c.ask(1, ServerRequest::JoinChannelMedia { channel_id }).await; assert!(!matches!(r, ServerResponse::Error { .. }), "{r:?}"); }
    let line = "gateway-capture-control-line";
    assert!(matches!(a.ask(2, ServerRequest::SendMessage { channel_id, content: line.into(), reply_to: None, attachment_ids: vec![] }).await, ServerResponse::MessageSent { .. }));
    let heard = b.event(|e| match e { ServerEvent::NewMessage { message } => Some(message.content.clone()), _ => None }).await;
    assert_eq!(heard, line);

    // The order the app uses (voice/mod.rs): JoinStream, offer the key to each peer, EnableTrack.
    let ServerResponse::StreamSessionStarted { session_id: sid_a } = a.ask(3, ServerRequest::JoinStream { channel_id }).await else { panic!() };
    let ServerResponse::StreamSessionStarted { session_id: sid_b } = b.ask(3, ServerRequest::JoinStream { channel_id }).await else { panic!() };
    let mut tx_a = farder_web::voice::SenderCore::new(ka.signing_key_bytes(), &sid_a).unwrap();
    let mut tx_b = farder_web::voice::SenderCore::new(kb.signing_key_bytes(), &sid_b).unwrap();
    let to_b = tx_a.wrap_for(kb.public_key().as_bytes()).unwrap();
    let to_a = tx_b.wrap_for(ka.public_key().as_bytes()).unwrap();
    assert!(matches!(a.ask(4, ServerRequest::OfferStreamKey { kind: TrackKind::Audio, wrapped_keys: vec![(kb.public_key(), to_b.clone())] }).await, ServerResponse::Ok));
    assert!(matches!(b.ask(4, ServerRequest::OfferStreamKey { kind: TrackKind::Audio, wrapped_keys: vec![(ka.public_key(), to_a.clone())] }).await, ServerResponse::Ok));
    let offer_b = b.event(|e| match e { ServerEvent::StreamKeyOffer { sender, session_id, wrapped_key, .. } => Some((sender.clone(), *session_id, wrapped_key.clone())), _ => None }).await;
    let offer_a = a.event(|e| match e { ServerEvent::StreamKeyOffer { sender, session_id, wrapped_key, .. } => Some((sender.clone(), *session_id, wrapped_key.clone())), _ => None }).await;
    let mut rx_b = farder_web::voice::ReceiverCore::new(kb.signing_key_bytes(), &offer_b.1, offer_b.0.as_bytes(), &offer_b.2).unwrap();
    let mut rx_a = farder_web::voice::ReceiverCore::new(ka.signing_key_bytes(), &offer_a.1, offer_a.0.as_bytes(), &offer_a.2).unwrap();
    assert!(matches!(a.ask(5, ServerRequest::EnableTrack { kind: TrackKind::Audio }).await, ServerResponse::Ok));
    assert!(matches!(b.ask(5, ServerRequest::EnableTrack { kind: TrackKind::Audio }).await, ServerResponse::Ok));
    b.event(|e| matches!(e, ServerEvent::TrackEnabled { session_id, .. } if *session_id == sid_a).then_some(())).await;

    // Voice both ways: each one opens the other's frames.
    one_way(&mut a, &mut b, &mut tx_a, &mut rx_b, 0, "a to b").await;
    one_way(&mut b, &mut a, &mut tx_b, &mut rx_a, 50, "b to a").await;
    // The stream keys themselves (opened here only to look for them in the capture).
    let keys = vec![
        farder_crypto::media::unwrap_stream_key(&to_b, kb.signing_key_bytes(), ka.public_key().as_bytes()).unwrap(),
        farder_crypto::media::unwrap_stream_key(&to_a, ka.signing_key_bytes(), kb.public_key().as_bytes()).unwrap(),
    ];
    for w in [&to_a, &to_b] { assert!(has(&tap.lock().unwrap(), &in_frame_form(w)), "CONTROL: the WRAPPED key is in the capture, in the form a frame carries it (it is meant to be)"); }
    let captured = tap.lock().unwrap().clone();
    assert!(has(&captured, line.as_bytes()), "CONTROL: a chat line IS found in the capture, so the capture sees what is in the clear");
    let _ = (&a, &b);
    (captured, keys)
}

fn assert_cannot_listen_in(captured: &[u8], keys: &[[u8; 32]]) {
    for k in 0..5u8 {
        for base in [0u8, 50] {
            let o = opus(k + base);
            assert!(!has(captured, &o), "the Opus bytes of packet {k} (base {base}) appear in what passed through the gateway");
            assert!(!has(captured, &in_frame_form(&o)), "the Opus bytes appear in the form a frame carries them");
            assert!(!has(captured, &o[8..40]), "part of the Opus bytes appear in what passed through the gateway");
        }
    }
    for key in keys {
        assert!(!has(captured, key), "a stream key appears in what passed through the gateway");
        assert!(!has(captured, &in_frame_form(key)), "a stream key appears, in the form a frame carries it");
    }
}

#[tokio::test]
async fn two_guests_of_one_session_talk_through_the_gateway_and_it_cannot_listen_in() {
    let srv = real_server().await;
    let gw = start_gateway(cfg_with("real", srv.addr, None)).await;
    let (captured, keys) = a_call(gw, "real", &srv.token).await;
    assert!(captured.len() > 1000);
    assert_cannot_listen_in(&captured, &keys);
}

#[tokio::test]
async fn a_server_behind_the_real_relay_carries_chat_and_voice_through_the_gateway() {
    let relay = real_relay().await;
    let srv = real_server_with(Some(relay.addr)).await;
    assert_eq!(srv.id_hex.len(), 64);
    let mut cfg = GatewayConfig::default();
    cfg.relay = Some(RelayRoute { addr: relay.addr, cert_fp: relay.fp.clone() });
    let gw = start_gateway(cfg).await;
    let (captured, keys) = a_call(gw, &srv.id_hex, &srv.token).await;
    assert_cannot_listen_in(&captured, &keys);
}

#[tokio::test]
async fn a_wrong_relay_fingerprint_gets_no_frame_through_and_an_unknown_server_id_is_closed_with_a_reason() {
    let relay = real_relay().await;
    let srv = real_server_with(Some(relay.addr)).await;
    // Wrong pin: the page is told, and no frame (not even the server's Challenge) arrives.
    let mut bad = GatewayConfig::default();
    bad.relay = Some(RelayRoute { addr: relay.addr, cert_fp: vec![9u8; 32] });
    let gw = start_gateway(bad).await;
    let mut c = Conn::open(gw, &srv.id_hex, true, &new_tap()).await;
    assert!(c.until_closed(Duration::from_secs(10)).await.is_some());
    assert!(c.plain.is_empty() && c.closed.as_deref().map(|r| !r.is_empty()).unwrap_or(false), "closed with a reason, no frame: {:?}", c.closed);
    // Right pin, but an id the relay does not know: closed promptly, with a reason a page can show.
    let mut good = GatewayConfig::default();
    good.relay = Some(RelayRoute { addr: relay.addr, cert_fp: relay.fp.clone() });
    let gw = start_gateway(good).await;
    let t = std::time::Instant::now();
    let mut c = Conn::open(gw, &"ab".repeat(32), true, &new_tap()).await;
    assert!(c.until_closed(Duration::from_secs(5)).await.is_some());
    assert!(t.elapsed() < Duration::from_secs(3), "must not hang: {:?}", t.elapsed());
    let reason = c.closed.clone().expect("a close frame with a reason");
    assert!(reason.contains("relay"), "{reason}");
    // The real one still works with the right pin.
    let mut ok = Conn::open(gw, &srv.id_hex, false, &new_tap()).await;
    assert!(matches!(ok.plain_frame().await, ServerFrame::Challenge { .. }));
    // Not 64 hex characters: a plain 404, as without --relay. And without --relay the same id is a 404.
    assert!(tokio_tungstenite::connect_async(format!("ws://{gw}/ws/{}", "ab".repeat(31))).await.is_err());
    assert!(tokio_tungstenite::connect_async(format!("ws://{gw}/ws/{}", "zz".repeat(32))).await.is_err());
    let none = start_gateway(cfg_with("x", "127.0.0.1:9".parse().unwrap(), None)).await;
    assert!(tokio_tungstenite::connect_async(format!("ws://{none}/ws/{}", srv.id_hex)).await.is_err());
}

#[tokio::test]
async fn a_named_route_wins_over_the_relay_and_an_unreachable_server_ends_within_the_time_limit() {
    let (srv, fp, _) = dg_server().await;
    let relay = real_relay().await;
    let id = "cd".repeat(32);
    let mut cfg = cfg_with(&id, srv, Some(fp));
    cfg.relay = Some(RelayRoute { addr: relay.addr, cert_fp: relay.fp.clone() });
    let gw = start_gateway(cfg).await;
    let mut w = ws(gw, &id).await.unwrap();
    assert_eq!(next_bin(&mut w).await.unwrap(), b"hello", "the --route entry named like an id is used, not the relay");
    // A server nobody answers for: closed with a reason after the connect limit, not hung.
    let mut slow = cfg_with("dead", "127.0.0.1:9".parse().unwrap(), None);
    slow.connect_timeout = Duration::from_millis(800);
    let gw = start_gateway(slow).await;
    let mut c = Conn::open(gw, "dead", true, &new_tap()).await;
    let took = c.until_closed(Duration::from_secs(6)).await.expect("ended");
    assert!(took < Duration::from_secs(3), "{took:?}");
    assert!(c.closed.is_some_and(|r| !r.is_empty()));
}

#[tokio::test]
async fn an_old_style_guest_in_a_call_chats_and_never_receives_a_datagram_while_a_voice_guest_speaks() {
    let srv = real_server().await;
    let gw = start_gateway(cfg_with("real", srv.addr, None)).await;
    let (_owner, channel_id, code) = owner_makes_session(gw, "real", &srv.token).await;
    let (kv, ko) = (Keypair::generate(), Keypair::generate());
    let tap = new_tap();
    let mut v = Conn::open(gw, "real", true, &tap).await;
    let mut old = Conn::open(gw, "real", false, &new_tap()).await;
    guest_joins(&mut v, &kv, &code).await;
    guest_joins(&mut old, &ko, &code).await;
    for c in [&mut v, &mut old] {
        c.ask(20, ServerRequest::Subscribe { channel_ids: vec![channel_id] }).await;
        c.ask(21, ServerRequest::JoinChannelMedia { channel_id }).await;
    }
    let ServerResponse::StreamSessionStarted { session_id } = v.ask(2, ServerRequest::JoinStream { channel_id }).await else { panic!() };
    assert!(matches!(old.ask(2, ServerRequest::JoinStream { channel_id }).await, ServerResponse::StreamSessionStarted { .. }));
    let mut tx = farder_web::voice::SenderCore::new(kv.signing_key_bytes(), &session_id).unwrap();
    v.ask(3, ServerRequest::EnableTrack { kind: TrackKind::Audio }).await;
    for k in 0..30u8 { for d in tx.seal(&opus(k)).unwrap() { v.send_dgram(&d).await; } tokio::time::sleep(Duration::from_millis(20)).await; }
    // Everything the old-style connection receives decodes as a Farder frame (a datagram would not), and it can chat.
    let line = "from the old page";
    assert!(matches!(old.ask(9, ServerRequest::SendMessage { channel_id, content: line.into(), reply_to: None, attachment_ids: vec![] }).await, ServerResponse::MessageSent { .. }));
    while old.pump(Duration::from_millis(500)).await {}
    assert!(v.event(|e| match e { ServerEvent::NewMessage { message } => Some(message.content.clone()), _ => None }).await == line);
}

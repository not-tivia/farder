//! Browser gateway: turns a WebSocket (what a browser can open) into the QUIC stream a Farder
//! server expects (what a browser cannot open). See docs/web-guest-join-design.md, step 2.
//!
//! It is a DUMB FRAME PUMP, on purpose:
//!
//! * One WebSocket binary message = one Farder frame (the server's own 4-byte length prefix is
//!   added/removed here). The gateway never decodes, signs or invents a frame, and never holds a
//!   key: the guest's identity lives in the browser, so the gateway cannot speak for the guest.
//! * It does see normal-channel traffic in the clear, exactly as a relay does today. The guest
//!   page says so.
//! * The server's MAIN stream is carried (chat, history, members). No uploads.
//! * Voice (opt in with the WebSocket subprotocol `farder-voice-1`): every binary message then starts
//!   with one byte, `0` = a Farder frame, `1` = one media datagram (QUIC datagram). The gateway never
//!   opens or changes a datagram's payload (it holds no key); it only checks the outer header.
//! * A server behind a relay is reached with `--relay`: `/ws/<64 hex>` connects to the relay (pinned
//!   certificate), `RelayConnect`, then the primary stream, as the app's `connect_via_relay` does.
//!
//! Guardrails: a route table (a browser can only reach servers the host listed), a cap on
//! simultaneous connections per client address, a cap on frame size, a connect time limit, a rate cap
//! on datagrams, and an idle timeout (reset by traffic either way).

use anyhow::{bail, Context, Result};
use farder_protocol::media_datagram::OuterHeader;
use farder_protocol::messages::Message;
use farder_protocol::server::{RelayStreamRole, TrackKind};
use farder_protocol::codec;
use futures_util::{SinkExt, StreamExt};
use quinn::{ClientConfig, Endpoint};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message as Ws;

/// A server the gateway may reach.
#[derive(Clone, Debug)]
pub struct Route {
    pub addr: SocketAddr,
    /// SHA-256 of the server's certificate. `None` means "do not check" and is for a server on
    /// the same machine or LAN only (the server makes a fresh certificate each start).
    pub cert_fp: Option<Vec<u8>>,
}

/// The relay that servers behind it register with. The fingerprint is required.
#[derive(Clone, Debug)]
pub struct RelayRoute {
    pub addr: SocketAddr,
    /// SHA-256 of the relay's certificate.
    pub cert_fp: Vec<u8>,
}

/// The WebSocket subprotocol that turns voice datagrams on.
pub const VOICE_SUBPROTOCOL: &str = "farder-voice-1";
/// First byte of a binary message on a `farder-voice-1` connection: a Farder frame / a media datagram.
const TAG_FRAME: u8 = 0;
const TAG_DATAGRAM: u8 = 1;
/// Largest media datagram carried either way (a datagram is under the QUIC packet size).
const MAX_DATAGRAM: usize = 1500;

#[derive(Clone, Debug)]
pub struct GatewayConfig {
    /// URL path name (`/ws/<name>`) -> server.
    pub routes: HashMap<String, Route>,
    /// Simultaneous connections allowed from one client address.
    pub max_per_ip: usize,
    /// The web server in front, when it is not on this machine's localhost (Caddy in its own container): peers in this
    /// network are believed about who the visitor is, as localhost always is. Never a network visitors can come from.
    pub trust_proxy: Option<Network>,
    /// A connection with no traffic either way for this long is closed.
    pub idle: Duration,
    /// Largest frame a browser may send (the server accepts more; a guest has no need).
    pub max_frame: usize,
    /// Servers behind a relay: `/ws/<64 hex>` (a name in `routes` wins over this).
    pub relay: Option<RelayRoute>,
    /// Media datagrams per second one browser connection may send (what is over it is dropped).
    pub datagram_rate: u32,
    /// How many datagrams may go at once before the rate applies.
    pub datagram_burst: u32,
    /// Towards the browser: datagrams kept while it is slow (the OLDEST is dropped when full) ...
    pub down_queue: usize,
    /// ... and how long one may wait before it is dropped.
    pub down_queue_age: Duration,
    /// Time allowed to reach the server or the relay (handshake, relay hand-over, main stream).
    pub connect_timeout: Duration,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            routes: HashMap::new(),
            max_per_ip: 8,
            trust_proxy: None,
            idle: Duration::from_secs(300),
            max_frame: 1024 * 1024,
            relay: None,
            datagram_rate: 100,
            datagram_burst: 20,
            down_queue: 50,
            down_queue_age: Duration::from_secs(1),
            connect_timeout: Duration::from_secs(10),
        }
    }
}

#[derive(Debug)]
struct PinVerifier(Option<Vec<u8>>);
impl rustls::client::danger::ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _i: &[rustls::pki_types::CertificateDer<'_>],
        _n: &rustls::pki_types::ServerName<'_>,
        _o: &[u8],
        _t: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if let Some(fp) = &self.0 {
            if Sha256::digest(end_entity.as_ref()).as_slice() != fp.as_slice() {
                return Err(rustls::Error::General("server certificate does not match the pinned fingerprint".into()));
            }
        }
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _m: &[u8], _c: &rustls::pki_types::CertificateDer<'_>, _d: &rustls::DigitallySignedStruct) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(&self, _m: &[u8], _c: &rustls::pki_types::CertificateDer<'_>, _d: &rustls::DigitallySignedStruct) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider().signature_verification_algorithms.supported_schemes()
    }
}

fn client_endpoint(fp: Option<Vec<u8>>) -> Result<Endpoint> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let crypto = rustls::ClientConfig::builder().dangerous().with_custom_certificate_verifier(Arc::new(PinVerifier(fp))).with_no_client_auth();
    let mut cfg = ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(crypto)?));
    // As the app does: keep-alive, and datagram buffers (voice).
    let mut transport = quinn::TransportConfig::default();
    transport.keep_alive_interval(Some(Duration::from_secs(15)));
    transport.datagram_receive_buffer_size(Some(1 << 20));
    transport.datagram_send_buffer_size(1 << 20);
    cfg.transport_config(Arc::new(transport));
    let mut ep = Endpoint::client("0.0.0.0:0".parse().unwrap())?;
    ep.set_default_client_config(cfg);
    Ok(ep)
}

/// Counts open connections per client address; a slot is released when its guard drops.
#[derive(Default)]
struct Limiter(Mutex<HashMap<IpAddr, usize>>);
struct Slot(Arc<Limiter>, IpAddr);
impl Limiter {
    fn take(self: &Arc<Self>, ip: IpAddr, max: usize) -> Option<Slot> {
        let mut m = self.0.lock().unwrap();
        let n = m.entry(ip).or_insert(0);
        if *n >= max { return None; }
        *n += 1;
        Some(Slot(self.clone(), ip))
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        let mut m = self.0 .0.lock().unwrap();
        if let Some(n) = m.get_mut(&self.1) {
            *n = n.saturating_sub(1);
            if *n == 0 { m.remove(&self.1); }
        }
    }
}

/// Serve forever on an already-bound listener.
pub async fn serve(listener: TcpListener, cfg: GatewayConfig) -> Result<()> {
    let cfg = Arc::new(cfg);
    let limiter = Arc::new(Limiter::default());
    loop {
        let (tcp, peer) = listener.accept().await?;
        // Voice is many tiny messages: without this the system holds each back until the last one is confirmed, which over
        // the internet arrives late and in bunches.
        let _ = tcp.set_nodelay(true);
        let (cfg, limiter) = (cfg.clone(), limiter.clone());
        tokio::spawn(async move {
            if let Err(e) = handle(tcp, peer.ip(), cfg, limiter).await {
                tracing::debug!("gateway connection from {peer} ended: {e:#}");
            }
        });
    }
}

/// Where a connection goes.
enum Target {
    Server(Route),
    /// A server registered at the relay under this id.
    Relayed(Vec<u8>),
}

/// A close frame whose reason a page can show (a custom 4xxx code; reasons are limited to 123 bytes).
fn close_with(reason: &str) -> Ws {
    let mut r = reason.to_string();
    while r.len() > 120 { r.pop(); }
    Ws::Close(Some(CloseFrame { code: CloseCode::from(4404u16), reason: r.into() }))
}

/// One QUIC connection to the server (directly or through the relay) with its main stream.
struct Upstream {
    conn: quinn::Connection,
    send: quinn::SendStream,
    recv: quinn::RecvStream,
    _ep: Endpoint,
}

async fn read_len_frame(r: &mut quinn::RecvStream) -> Result<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let n = u32::from_be_bytes(len) as usize;
    if n > 16 * 1024 * 1024 { bail!("frame too large: {n}"); }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf).await?;
    Ok(buf)
}

async fn write_len_frame(s: &mut quinn::SendStream, b: &[u8]) -> Result<()> {
    s.write_all(&(b.len() as u32).to_be_bytes()).await?;
    s.write_all(b).await?;
    Ok(())
}

/// What the browser is told when it cannot be connected (shown by the page).
struct Refused(String);
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.0) }
}
impl std::fmt::Debug for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.0) }
}
impl std::error::Error for Refused {}

async fn connect_upstream(target: &Target, cfg: &GatewayConfig) -> Result<Upstream> {
    match target {
        Target::Server(route) => {
            let ep = client_endpoint(route.cert_fp.clone())?;
            let conn = ep.connect(route.addr, "farder-server")?.await.context("could not reach the server")?;
            // The server opens the main stream (Challenge first); accept it.
            let (send, recv) = conn.accept_bi().await.context("server did not open its main stream")?;
            Ok(Upstream { conn, send, recv, _ep: ep })
        }
        Target::Relayed(id) => {
            // Exactly what the app's `connect_via_relay` does up to the login (the login is the browser's).
            let relay = cfg.relay.as_ref().context("no relay configured")?;
            let ep = client_endpoint(Some(relay.cert_fp.clone()))?;
            let conn = ep.connect(relay.addr, "farder-relay")?.await.context("could not reach the relay")?;
            let (mut rc_send, mut rc_recv) = conn.open_bi().await.context("open relay control stream")?;
            write_len_frame(&mut rc_send, &codec::encode(&Message::RelayConnect { destination_id: id.clone() })?).await?;
            match codec::decode::<Message>(&read_len_frame(&mut rc_recv).await?)? {
                Message::RelayConnected => {}
                Message::RelayError { reason } => return Err(Refused(format!("the relay refused: {reason}")).into()),
                other => bail!("unexpected relay reply: {other:?}"),
            }
            let _ = rc_send.finish();
            let (mut send, recv) = conn.open_bi().await.context("open primary stream")?;
            write_len_frame(&mut send, &codec::encode(&RelayStreamRole::Primary)?).await?;
            Ok(Upstream { conn, send, recv, _ep: ep })
        }
    }
}

/// A token bucket: `rate` per second, up to `burst` at once.
struct Bucket { tokens: f64, rate: f64, burst: f64, last: Instant }
impl Bucket {
    fn new(rate: u32, burst: u32) -> Self { Self { tokens: burst as f64, rate: rate as f64, burst: burst as f64, last: Instant::now() } }
    fn take(&mut self) -> bool {
        let now = Instant::now();
        self.tokens = (self.tokens + now.duration_since(self.last).as_secs_f64() * self.rate).min(self.burst);
        self.last = now;
        if self.tokens >= 1.0 { self.tokens -= 1.0; true } else { false }
    }
}

/// Datagrams waiting for a slow browser: bounded, the OLDEST is dropped when full or too old.
struct DownQueue { items: Mutex<VecDeque<(Instant, Vec<u8>)>>, wake: tokio::sync::Notify, cap: usize, max_age: Duration }
impl DownQueue {
    fn push(&self, d: Vec<u8>) {
        let mut q = self.items.lock().unwrap();
        while q.len() >= self.cap { q.pop_front(); }
        q.push_back((Instant::now(), d));
        drop(q);
        self.wake.notify_one();
    }
    /// The oldest datagram that is not too old (older ones are dropped here).
    fn pop(&self) -> Option<Vec<u8>> {
        let mut q = self.items.lock().unwrap();
        while let Some((at, d)) = q.pop_front() {
            if at.elapsed() <= self.max_age { return Some(d); }
        }
        None
    }
}

/// A datagram the gateway will carry: a media datagram (outer header parses) and audio. It looks at
/// the 26-byte header only, never the payload.
fn carried(d: &[u8]) -> bool {
    d.len() <= MAX_DATAGRAM && matches!(OuterHeader::parse(d), Ok((h, _)) if h.track_kind == TrackKind::Audio)
}

/// An address range, written `172.18.0.0/16` (or one address).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Network { addr: IpAddr, prefix: u32 }

impl std::str::FromStr for Network {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        let (a, p) = s.split_once('/').map_or((s, None), |(a, p)| (a, Some(p)));
        let addr: IpAddr = a.parse().context("not an address or a range such as 172.18.0.0/16")?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = p.map_or(Ok(max), str::parse::<u32>)?;
        // A /0 would believe every visitor about who they are.
        anyhow::ensure!((1..=max).contains(&prefix), "the length after / must be 1 to {max}");
        Ok(Self { addr, prefix })
    }
}

impl Network {
    fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip.to_canonical()) {
            (IpAddr::V4(n), IpAddr::V4(i)) => (u32::from(n) ^ u32::from(i)) >> (32 - self.prefix) == 0,
            (IpAddr::V6(n), IpAddr::V6(i)) => (u128::from(n) ^ u128::from(i)) >> (128 - self.prefix) == 0,
            _ => false,
        }
    }
}

/// Whose connection this is. A web server on this machine (or in `trust_proxy`) passes everybody on from its own address and
/// names the visitor in the LAST `X-Forwarded-For` entry (earlier ones are whatever the visitor sent). From anywhere else it is
/// not believed.
fn visitor(peer: IpAddr, trust: Option<Network>, req: &Request) -> IpAddr {
    if !peer.is_loopback() && !trust.is_some_and(|n| n.contains(peer)) { return peer; }
    req.headers().get_all("x-forwarded-for").iter().last().and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next()).and_then(|v| v.trim().parse().ok()).unwrap_or(peer)
}

async fn handle(tcp: TcpStream, peer: IpAddr, cfg: Arc<GatewayConfig>, limiter: Arc<Limiter>) -> Result<()> {
    let mut ip = peer;
    let mut chosen: Option<Target> = None;
    let mut voice = false;
    let routes = cfg.routes.clone();
    let relay_on = cfg.relay.is_some();
    let mut ws = tokio_tungstenite::accept_hdr_async_with_config(
        tcp,
        |req: &Request, mut resp: Response| -> std::result::Result<Response, ErrorResponse> {
            ip = visitor(peer, cfg.trust_proxy, req);
            let name = req.uri().path().strip_prefix("/ws/").unwrap_or("");
            if let Some(r) = routes.get(name) {
                chosen = Some(Target::Server(r.clone()));
            } else if relay_on && name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()) {
                chosen = Some(Target::Relayed(hex::decode(name).unwrap()));
            } else {
                return Err(tokio_tungstenite::tungstenite::http::Response::builder().status(StatusCode::NOT_FOUND).body(Some("no such server".to_string())).unwrap());
            }
            // Opt in to voice: answer with the subprotocol only when it was asked for. Others are ignored.
            let asked = req.headers().get_all("sec-websocket-protocol").iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).any(|p| p.trim() == VOICE_SUBPROTOCOL);
            if asked {
                voice = true;
                resp.headers_mut().insert("Sec-WebSocket-Protocol", VOICE_SUBPROTOCOL.parse().unwrap());
            }
            Ok(resp)
        },
        Some({
            let mut c = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
            c.max_message_size = Some(cfg.max_frame + 1);
            c.max_frame_size = Some(cfg.max_frame + 1);
            c
        }),
    )
    .await
    .context("websocket handshake")?;
    let target = chosen.context("no route")?;
    let _slot = limiter.take(ip, cfg.max_per_ip).context("too many connections from this address")?;

    let up = match tokio::time::timeout(cfg.connect_timeout, connect_upstream(&target, &cfg)).await {
        Ok(Ok(u)) => u,
        Ok(Err(e)) => {
            let why = match e.downcast_ref::<Refused>() {
                Some(r) => r.0.clone(),
                None => "could not reach the server".to_string(),
            };
            let _ = ws.send(close_with(&why)).await;
            return Err(e);
        }
        Err(_) => {
            let _ = ws.send(close_with("timed out reaching the server")).await;
            bail!("timed out reaching the server");
        }
    };
    let Upstream { conn, send: mut qsend, recv: mut qrecv, _ep } = up;
    let (mut wtx, mut wrx) = ws.split();

    let idle = cfg.idle;
    let max_frame = cfg.max_frame;
    // Time of the last traffic in either direction (resets the idle timeout).
    let last = Arc::new(Mutex::new(Instant::now()));
    let touch = { let last = last.clone(); move || { *last.lock().unwrap() = Instant::now(); } };

    // server -> browser. Farder frames go first; datagrams wait in a bounded queue.
    let (frame_tx, mut frame_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    let dq = Arc::new(DownQueue { items: Mutex::new(VecDeque::new()), wake: tokio::sync::Notify::new(), cap: cfg.down_queue, max_age: cfg.down_queue_age });
    // When the server's stream ends, the frames already read are still written (a refusal comes just
    // before the end): the sender is dropped here and the writer finishes once the channel is empty.
    let touch_in = touch.clone();
    let frames_in = async move {
        loop {
            let Ok(buf) = read_len_frame(&mut qrecv).await else { return };
            touch_in();
            if frame_tx.send(buf).await.is_err() { return; }
        }
    };
    let dgrams_in = async {
        if !voice { std::future::pending::<()>().await; }
        loop {
            let d = conn.read_datagram().await?;
            touch();
            if carried(&d) { dq.push(d.to_vec()); }
        }
        #[allow(unreachable_code)]
        Ok::<(), anyhow::Error>(())
    };
    let writer = async {
        loop {
            // Frames first; a datagram only when no frame is waiting.
            let msg = loop {
                if let Ok(f) = frame_rx.try_recv() {
                    break if voice { let mut m = Vec::with_capacity(f.len() + 1); m.push(TAG_FRAME); m.extend_from_slice(&f); m } else { f };
                }
                if voice {
                    if let Some(d) = dq.pop() {
                        let mut m = Vec::with_capacity(d.len() + 1);
                        m.push(TAG_DATAGRAM);
                        m.extend_from_slice(&d);
                        break m;
                    }
                }
                tokio::select! {
                    f = frame_rx.recv() => match f {
                        Some(f) => break if voice { let mut m = Vec::with_capacity(f.len() + 1); m.push(TAG_FRAME); m.extend_from_slice(&f); m } else { f },
                        None => return Ok::<(), anyhow::Error>(()),
                    },
                    _ = dq.wake.notified() => {}
                }
            };
            wtx.send(Ws::Binary(msg)).await?;
        }
    };
    // browser -> server
    let mut bucket = Bucket::new(cfg.datagram_rate, cfg.datagram_burst);
    let from_browser = async {
        while let Some(msg) = wrx.next().await {
            let msg = msg?;
            touch();
            match msg {
                Ws::Binary(b) => {
                    if !voice {
                        if b.len() > max_frame { bail!("browser frame too large"); }
                        write_len_frame(&mut qsend, &b).await?;
                        continue;
                    }
                    match b.first() {
                        Some(&TAG_FRAME) => {
                            if b.len() - 1 > max_frame { bail!("browser frame too large"); }
                            write_len_frame(&mut qsend, &b[1..]).await?;
                        }
                        Some(&TAG_DATAGRAM) => {
                            // Best effort: over the rate, not audio, or refused by QUIC: dropped, the connection stays.
                            if carried(&b[1..]) && bucket.take() {
                                let _ = conn.send_datagram(b[1..].to_vec().into());
                            }
                        }
                        _ => bail!("bad first byte on a voice connection"),
                    }
                }
                Ws::Close(_) => break,
                Ws::Ping(_) | Ws::Pong(_) => {}
                // Text frames are not part of the protocol.
                _ => bail!("only binary messages are allowed"),
            }
        }
        Ok::<(), anyhow::Error>(())
    };
    // Going quiet (no traffic either way) for `idle` ends it.
    let idle_watch = async {
        loop {
            let due = *last.lock().unwrap() + idle;
            if Instant::now() >= due { return; }
            tokio::time::sleep_until(tokio::time::Instant::from_std(due)).await;
        }
    };
    // Any side finishing ends the connection.
    // `frames_in` ending does not end the connection by itself: the writer does, once it has written everything.
    let frames_in = async { frames_in.await; std::future::pending::<()>().await };
    tokio::select! {
        _ = frames_in => Ok(()),
        r = dgrams_in => r,
        r = writer => r,
        r = from_browser => r,
        _ = idle_watch => { tracing::debug!("idle timeout"); Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_web_server_in_another_container_is_believed_only_when_its_network_is_trusted() {
        let req = Request::builder().uri("/ws/t").header("x-forwarded-for", "198.51.100.9, 203.0.113.1").body(()).unwrap();
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let net = Some("172.18.0.0/16".parse::<Network>().unwrap());
        let named = ip("203.0.113.1");
        assert_eq!(visitor(ip("172.18.0.5"), net, &req), named, "the trusted web server names the visitor");
        assert_eq!(visitor(ip("172.18.0.5"), None, &req), ip("172.18.0.5"), "not without the option");
        assert_eq!(visitor(ip("172.19.0.5"), net, &req), ip("172.19.0.5"), "not from another network");
        assert_eq!(visitor(ip("127.0.0.1"), net, &req), named, "localhost still is");
        for bad in ["0.0.0.0/0", "172.18.0.0/33", "web", "172.18.0.0/x"] { assert!(bad.parse::<Network>().is_err(), "{bad}"); }
        assert!("10.0.0.7".parse::<Network>().unwrap().contains(ip("10.0.0.7")));
        assert!(!"10.0.0.7".parse::<Network>().unwrap().contains(ip("10.0.0.8")));
    }
}

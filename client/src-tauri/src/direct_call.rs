//! Direct calls (docs/modules/direct-calls.md): in a call between two people who both switched it on, sound and pictures go
//! straight from one computer to the other. The server still carries the call itself and takes the sound back when the direct
//! line drops. Each then sees the other's internet address, which is why it is off until somebody turns it on.
//!
//! The two find each other through the server, which only passes on sealed letters: first `Hello` ("I am willing"), then, only to
//! somebody who said that too, `Here` (addresses and the certificate to expect). Both then call each other at the same moment, so
//! that both routers have seen something go out before something comes in.

use crate::state::AppState;
use farder_crypto::{encryption, identity::PublicKey, key_exchange::derive_dm_shared_secret};
use farder_protocol::{codec, messages::Message, server::{ServerRequest, ServerResponse}};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::{IpAddr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

/// How long one round of calling each other lasts, and the wait before the next.
const ROUND: Duration = Duration::from_secs(8);
const PAUSE: Duration = Duration::from_secs(12);
const ROUNDS: usize = 5;
/// A line that is silent for this long is gone (each side says something every second); the server takes over.
const SILENT: Duration = Duration::from_secs(3);
const MOST_ADDRESSES: usize = 4;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
enum Letter {
    Hello { from: PublicKey, mine: [u8; 16] },
    /// `yours` = the number in the other's `Hello`: an answer to this call, not an old letter.
    Here { from: PublicKey, mine: [u8; 16], yours: [u8; 16], addresses: Vec<SocketAddrV4>, seen_as: Option<SocketAddrV4>, cert_fp: [u8; 32] },
}

/// Everything about one call that both sides know and nobody else does.
fn call_key(my_sk: &[u8; 32], peer: &PublicKey, channel_id: u64) -> Result<[u8; 32], String> {
    let shared = derive_dm_shared_secret(my_sk, peer.as_bytes())?;
    Ok(Sha256::new().chain_update(b"farder direct call 1").chain_update(shared).chain_update(channel_id.to_be_bytes()).finalize().into())
}

/// The line of one call. Made with the call, whether or not it is ever used, and closed with it.
pub struct Line {
    pub server_id: String,
    pub channel_id: u64,
    live: Mutex<Vec<quinn::Connection>>,
    letters: mpsc::Sender<(PublicKey, Vec<u8>)>,
    waiting: Mutex<Option<mpsc::Receiver<(PublicKey, Vec<u8>)>>>,
    over: watch::Sender<bool>,
}

impl Line {
    pub fn new(server_id: String, channel_id: u64) -> Arc<Self> {
        let (letters, rx) = mpsc::channel(16);
        Arc::new(Self { server_id, channel_id, live: Mutex::default(), letters, waiting: Mutex::new(Some(rx)), over: watch::channel(false).0 })
    }

    fn connection(&self) -> Option<quinn::Connection> {
        let mut live = self.live.lock().unwrap();
        live.retain(|c| c.close_reason().is_none());
        live.first().cloned()
    }

    /// Straight to the other one, if there is a line. `false`: send it through the server.
    pub fn send(&self, datagram: &bytes::Bytes) -> bool {
        self.connection().is_some_and(|c| c.send_datagram(datagram.clone()).is_ok())
    }

    /// How much waits on the line that `send` takes, if there is one.
    pub fn waiting(&self) -> Option<usize> { self.connection().map(|c| farder_tls::waiting(&c)) }

    pub fn close(&self) {
        self.over.send_replace(true);
        for c in self.live.lock().unwrap().drain(..) { c.close(0u32.into(), b"the call is over"); }
    }

    fn is_over(&self) -> bool { *self.over.borrow() }
}

/// A letter arrived through the server. Kept until this side is ready for it.
pub fn on_letter(state: &AppState, server_id: &str, channel_id: u64, from: PublicKey, sealed: Vec<u8>) {
    let line = state.direct_line.lock().unwrap().clone();
    if let Some(l) = line.filter(|l| l.server_id == server_id && l.channel_id == channel_id) { let _ = l.letters.try_send((from, sealed)); }
}

/// What the rest of the app gives: letters out, sound in, and word of the line coming and going.
#[async_trait::async_trait]
pub trait Around: Send + Sync + 'static {
    async fn post(&self, sealed: Vec<u8>) -> Result<(), String>;
    async fn heard(&self, datagram: bytes::Bytes);
    fn direct(&self, on: bool);
    /// The relays to ask for our own address, the first that answers counts.
    fn relays(&self) -> Vec<(SocketAddr, Vec<u8>)>;
}

fn transport() -> Arc<quinn::TransportConfig> {
    let mut t = farder_tls::transport();
    t.keep_alive_interval(Some(Duration::from_secs(1)));
    t.max_idle_timeout(Some(SILENT.try_into().expect("a short time")));
    Arc::new(t)
}

/// One socket for asking, calling and being called: a router gives each socket an address of its own.
fn open_socket() -> anyhow::Result<(quinn::Endpoint, [u8; 32])> {
    let cert = rcgen::generate_simple_self_signed(vec!["farder-call".to_string()])?;
    let der = cert.cert.der().clone();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der());
    let mut server = quinn::ServerConfig::with_single_cert(vec![der.clone()], key.into())?;
    server.transport_config(transport());
    Ok((quinn::Endpoint::server(server, "0.0.0.0:0".parse()?)?, farder_tls::fingerprint(&der)))
}

async fn my_address(ep: &quinn::Endpoint, relay: SocketAddr, fp: Vec<u8>) -> anyhow::Result<SocketAddrV4> {
    let conn = ep.connect_with(farder_tls::client_config(Some(fp))?, relay, "farder-relay")?.await?;
    let (mut send, mut recv) = conn.open_bi().await?;
    crate::connection::write_frame(&mut send, &codec::encode(&Message::RelayWhereAmI)?).await?;
    let answer: Message = codec::decode(&crate::connection::read_frame(&mut recv).await?)?;
    conn.close(0u32.into(), b"");
    match answer { Message::RelayYouAreAt { address } => Ok(address.parse()?), other => anyhow::bail!("unexpected answer: {other:?}") }
}

/// This computer's address in its own network (nothing is sent to find it).
fn home_address(relay: SocketAddr, port: u16) -> Option<SocketAddrV4> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect(relay).ok()?;
    match s.local_addr().ok()?.ip() { IpAddr::V4(ip) if !ip.is_unspecified() => Some(SocketAddrV4::new(ip, port)), _ => None }
}

fn is_public(a: &SocketAddrV4) -> bool {
    let ip = a.ip();
    let shared = ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]);
    !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_multicast() || ip.is_broadcast() || ip.is_unspecified() || shared)
}

/// Which of the other's addresses to call. Those inside a home network only when both are behind the same router: anywhere else
/// they would be some other device of ours.
fn worth_calling(seen_as: Option<SocketAddrV4>, theirs: &[SocketAddrV4], they_are_seen_as: Option<SocketAddrV4>) -> Vec<SocketAddr> {
    let same_home = match (seen_as, they_are_seen_as) { (Some(a), Some(b)) => a.ip() == b.ip(), _ => true };
    theirs.iter().chain(they_are_seen_as.iter()).filter(|a| a.port() >= 1024 && (is_public(a) || (same_home && a.ip().is_private())))
        .map(|a| SocketAddr::V4(*a)).collect::<std::collections::BTreeSet<_>>().into_iter().take(MOST_ADDRESSES).collect()
}

/// Both prove, over this very connection, that they know the key of the call.
fn proof_text(conn: &quinn::Connection, role: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut on_this_line = [0u8; 32];
    conn.export_keying_material(&mut on_this_line, b"farder direct call", role).map_err(|_| anyhow::anyhow!("no keying material"))?;
    Ok(on_this_line.to_vec())
}

async fn prove(conn: &quinn::Connection, key: &[u8; 32], i_called: bool) -> anyhow::Result<()> {
    let (mine, theirs): (&[u8], &[u8]) = if i_called { (b"caller", b"called") } else { (b"called", b"caller") };
    let (mut send, mut recv) = if i_called { conn.open_bi().await? } else { conn.accept_bi().await? };
    crate::connection::write_frame(&mut send, &encryption::encrypt(key, &proof_text(conn, mine)?)?).await?;
    let said = encryption::decrypt(key, &recv_small(&mut recv).await?)?;
    anyhow::ensure!(said == proof_text(conn, theirs)?, "not the one we are in a call with");
    Ok(())
}

async fn recv_small(recv: &mut quinn::RecvStream) -> anyhow::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    recv.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    anyhow::ensure!(len <= 256, "too long");
    let mut buf = vec![0; len];
    recv.read_exact(&mut buf).await?;
    Ok(buf)
}

/// Runs for as long as the call, once this side is willing.
pub async fn run(line: Arc<Line>, around: Arc<dyn Around>, my_sk: [u8; 32], peer: PublicKey) {
    let Some(mut letters) = line.waiting.lock().unwrap().take() else { return };
    let mut over = line.over.subscribe();
    let _ = tokio::select! {
        r = go(&line, &around, &mut letters, my_sk, peer) => { if let Err(e) = &r { eprintln!("[direct call] stays on the server: {e}"); } r }
        _ = over.wait_for(|o| *o) => Ok(()),
    };
}

async fn go(line: &Arc<Line>, around: &Arc<dyn Around>, letters: &mut mpsc::Receiver<(PublicKey, Vec<u8>)>, my_sk: [u8; 32], peer: PublicKey) -> Result<(), String> {
    let key = call_key(&my_sk, &peer, line.channel_id)?;
    let me = farder_crypto::identity::Keypair::from_signing_key_bytes(&my_sk).public_key();
    let mine: [u8; 16] = rand::random();
    let post = |l: Letter| { let around = Arc::clone(around); async move { around.post(encryption::encrypt(&key, &codec::encode(&l).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?).await } };
    post(Letter::Hello { from: me.clone(), mine }).await?;

    let mut socket: Option<(quinn::Endpoint, [u8; 32], Vec<SocketAddrV4>, Option<SocketAddrV4>)> = None;
    let mut told: Option<[u8; 16]> = None;
    let (theirs, they_are_seen_as, their_cert) = loop {
        let Some((from, sealed)) = letters.recv().await else { return Ok(()) };
        if from != peer { continue; }
        let Some(letter) = encryption::decrypt(&key, &sealed).ok().and_then(|b| codec::decode::<Letter>(&b).ok()) else { continue };
        let (number, here) = match letter {
            Letter::Hello { from, mine } if from == peer => (mine, None),
            Letter::Here { from, mine: number, yours, addresses, seen_as, cert_fp } if from == peer && yours == mine => (number, Some((addresses, seen_as, cert_fp))),
            _ => continue, // our own letter sent back to us, or one of another call
        };
        if told != Some(number) {
            if socket.is_none() {
                let (ep, fp) = open_socket().map_err(|e| e.to_string())?;
                let port = ep.local_addr().map_err(|e| e.to_string())?.port();
                let relays = around.relays();
                let home = relays.first().and_then(|(r, _)| home_address(*r, port));
                let mut seen_as = None;
                for (relay, fp) in relays {
                    if let Ok(Ok(a)) = tokio::time::timeout(crate::default_relay::TRY_NEXT, my_address(&ep, relay, fp)).await { seen_as = Some(a); break; }
                }
                socket = Some((ep, fp, home.into_iter().collect(), seen_as));
            }
            let (_, cert_fp, addresses, seen_as) = socket.as_ref().expect("made above");
            post(Letter::Here { from: me.clone(), mine, yours: number, addresses: addresses.clone(), seen_as: *seen_as, cert_fp: *cert_fp }).await?;
            told = Some(number);
        }
        if let Some((addresses, seen_as, cert_fp)) = here { break (addresses, seen_as, cert_fp); }
    };
    let (ep, _, _, seen_as) = socket.expect("made before the first answer");
    let to = worth_calling(seen_as, &theirs, they_are_seen_as);
    let mut client = farder_tls::client_config(Some(their_cert.to_vec())).map_err(|e| e.to_string())?;
    client.transport_config(transport());

    // Whoever calls us, for as long as the call lasts. At most a few at a time: anybody can knock.
    let accept = async {
        let slots = Arc::new(tokio::sync::Semaphore::new(8));
        while let Some(incoming) = ep.accept().await {
            let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else { incoming.refuse(); continue };
            let (line, around) = (Arc::clone(line), Arc::clone(around));
            tokio::spawn(async move {
                if let Ok(Ok(conn)) = tokio::time::timeout(ROUND, incoming).await { use_line(&line, &around, conn, &key, false).await; }
                drop(slot);
            });
        }
    };
    let call = async {
        let mut left = ROUNDS; // after a line that worked, as many again
        loop {
            if line.connection().is_some() { left = ROUNDS; }
            else if left > 0 {
                left -= 1;
                let mut tries = tokio::task::JoinSet::new();
                for a in &to {
                    let Ok(connecting) = ep.connect_with(client.clone(), *a, "farder-call") else { continue };
                    let (line, around) = (Arc::clone(line), Arc::clone(around));
                    tries.spawn(async move { if let Ok(Ok(conn)) = tokio::time::timeout(ROUND, connecting).await { use_line(&line, &around, conn, &key, true).await; } });
                }
                while tries.join_next().await.is_some() {}
            }
            tokio::time::sleep(PAUSE).await;
        }
    };
    tokio::select! { _ = accept => {}, _ = call => {} }
    Ok(())
}

/// Checks who it is and hears them until the line drops.
async fn use_line(line: &Arc<Line>, around: &Arc<dyn Around>, conn: quinn::Connection, key: &[u8; 32], i_called: bool) {
    if !matches!(tokio::time::timeout(ROUND, prove(&conn, key, i_called)).await, Ok(Ok(()))) { conn.close(1u32.into(), b"who are you?"); return; }
    {
        let mut live = line.live.lock().unwrap();
        if line.is_over() { conn.close(0u32.into(), b"the call is over"); return; }
        live.push(conn.clone());
    }
    around.direct(true);
    while let Ok(d) = conn.read_datagram().await { around.heard(d).await; }
    if line.connection().is_none() && !line.is_over() { around.direct(false); }
}

// --- the app around it --------------------------------------------------------------------------

const SETTING: &str = "direct_calls";
fn switched_on() -> bool { crate::commands::settings_get(SETTING).and_then(|v| v.as_bool()).unwrap_or(false) }

struct InTheApp { app: tauri::AppHandle, state: Arc<AppState>, server_id: String, channel_id: u64 }

#[async_trait::async_trait]
impl Around for InTheApp {
    async fn post(&self, sealed: Vec<u8>) -> Result<(), String> {
        match crate::bridge::send_request(&self.state, &self.server_id, ServerRequest::CallLetter { channel_id: self.channel_id, sealed }).await.map_err(|e| e.to_string())? {
            ServerResponse::Ok => Ok(()),
            ServerResponse::Error { reason } => Err(reason),
            other => Err(format!("unexpected response: {other:?}")),
        }
    }
    async fn heard(&self, datagram: bytes::Bytes) {
        if let Ok(c) = self.state.get_server(&self.server_id) { c.media_dispatcher.dispatch(datagram).await; }
    }
    fn direct(&self, on: bool) {
        use tauri::Emitter;
        let _ = self.app.emit("voice://direct", serde_json::json!({ "server_id": self.server_id, "channel_id": self.channel_id, "on": on }));
    }
    fn relays(&self) -> Vec<(SocketAddr, Vec<u8>)> { farder_protocol::default_relay::relays() }
}

#[tauri::command]
pub fn get_direct_calls() -> bool { switched_on() }

/// Off ends the direct line of a call at once; the call goes on through the server.
#[tauri::command]
pub fn set_direct_calls(app: tauri::AppHandle, state: tauri::State<'_, Arc<AppState>>, on: bool) -> Result<(), String> {
    crate::commands::settings_set(SETTING, on.into())?;
    if let Some(l) = state.direct_line.lock().unwrap().as_ref().filter(|_| !on) {
        use tauri::Emitter;
        l.close();
        let _ = app.emit("voice://direct", serde_json::json!({ "server_id": l.server_id, "channel_id": l.channel_id, "on": false }));
    }
    Ok(())
}

/// The call of this direct message is on: try to reach `peer` directly. Does nothing when it is switched off or the server is too old.
#[tauri::command]
pub async fn start_direct_call(app: tauri::AppHandle, state: tauri::State<'_, Arc<AppState>>, server_id: String, channel_id: u64, peer: String) -> Result<(), String> {
    if !switched_on() { return Ok(()); }
    let conn = state.get_server(&server_id)?;
    if conn.server_version.load(std::sync::atomic::Ordering::Relaxed) < farder_protocol::server::MIN_VERSION_FOR_DIRECT_CALLS { return Ok(()); }
    let line = state.direct_line.lock().unwrap().clone().filter(|l| l.server_id == server_id && l.channel_id == channel_id).ok_or("no call is on")?;
    let my_sk = state.signing_key_bytes.lock().unwrap().ok_or("unlock your identity first")?;
    let peer = crate::commands::parse_public_key(&peer)?;
    let around = Arc::new(InTheApp { app, state: Arc::clone(&state), server_id, channel_id });
    tokio::spawn(run(line, around, my_sk, peer));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use farder_crypto::identity::Keypair;

    struct Side { to: Arc<Line>, me: PublicKey, heard: mpsc::UnboundedSender<bytes::Bytes>, on: watch::Sender<bool>, posted: Mutex<Vec<Vec<u8>>> }
    #[async_trait::async_trait]
    impl Around for Side {
        async fn post(&self, sealed: Vec<u8>) -> Result<(), String> {
            self.posted.lock().unwrap().push(sealed.clone());
            let _ = self.to.letters.try_send((self.me.clone(), sealed));
            Ok(())
        }
        async fn heard(&self, d: bytes::Bytes) { let _ = self.heard.send(d); }
        fn direct(&self, on: bool) { self.on.send_replace(on); }
        // Nobody answers there; it only tells which way is out.
        fn relays(&self) -> Vec<(SocketAddr, Vec<u8>)> { vec![("192.0.2.1:9".parse().unwrap(), vec![0; 32])] }
    }

    struct Two { a: Arc<Line>, b: Arc<Line>, sa: Arc<Side>, sb: Arc<Side>, ha: mpsc::UnboundedReceiver<bytes::Bytes>, hb: mpsc::UnboundedReceiver<bytes::Bytes>, ka: Keypair, kb: Keypair }
    fn two() -> Two {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (ka, kb) = (Keypair::generate(), Keypair::generate());
        let (a, b) = (Line::new("s".into(), 7), Line::new("s".into(), 7));
        let side = |to: &Arc<Line>, k: &Keypair| { let (tx, rx) = mpsc::unbounded_channel(); (Arc::new(Side { to: Arc::clone(to), me: k.public_key(), heard: tx, on: watch::channel(false).0, posted: Mutex::default() }), rx) };
        let ((sa, ha), (sb, hb)) = (side(&b, &ka), side(&a, &kb));
        Two { a, b, sa, sb, ha, hb, ka, kb }
    }
    fn start(line: &Arc<Line>, side: &Arc<Side>, me: &Keypair, peer: &Keypair) { tokio::spawn(run(Arc::clone(line), Arc::clone(side) as Arc<dyn Around>, *me.signing_key_bytes(), peer.public_key())); }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_who_are_both_willing_hear_each_other_directly_until_the_call_is_over() {
        let mut t = two();
        assert!(!t.a.send(&"too early".into()), "no line yet: through the server");
        start(&t.a, &t.sa, &t.ka, &t.kb);
        tokio::time::sleep(Duration::from_millis(300)).await; // the other one is a little later, as in a real call
        start(&t.b, &t.sb, &t.kb, &t.ka);
        for s in [&t.sa, &t.sb] { tokio::time::timeout(Duration::from_secs(15), s.on.subscribe().wait_for(|o| *o)).await.expect("a line in time").unwrap(); }
        assert!(t.a.send(&"hello b".into()) && t.b.send(&"hello a".into()));
        assert_eq!(tokio::time::timeout(Duration::from_secs(5), t.hb.recv()).await.unwrap().unwrap(), "hello b");
        assert_eq!(tokio::time::timeout(Duration::from_secs(5), t.ha.recv()).await.unwrap().unwrap(), "hello a");
        // What went through the server: nothing readable, no address in it.
        let port = |s: &Side| s.posted.lock().unwrap().iter().all(|p| !p.windows(9).any(|w| w == b"addresses") && !p.windows(4).any(|w| w == b"Here"));
        assert!(port(&t.sa) && port(&t.sb));
        // One hangs up: both are off the line at once.
        t.a.close();
        tokio::time::timeout(Duration::from_secs(5), t.sb.on.subscribe().wait_for(|o| !*o)).await.expect("b notices").unwrap();
        assert!(!t.a.send(&"x".into()) && !t.b.send(&"x".into()));
    }

    /// `FARDER_ASK_RELAY=1 cargo test asks_the_real_relay -- --ignored --nocapture`. An older relay hangs up: no address, no wait.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn asks_the_real_relay() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (ep, _) = open_socket().unwrap();
        let (relay, fp) = farder_protocol::default_relay::relays().remove(0);
        let start = std::time::Instant::now();
        let answer = tokio::time::timeout(crate::default_relay::TRY_NEXT, my_address(&ep, relay, fp)).await;
        println!("answered {} after {:?}", matches!(answer, Ok(Ok(_))), start.elapsed());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_address_is_told_only_to_somebody_who_is_willing_too() {
        let t = two();
        start(&t.a, &t.sa, &t.ka, &t.kb);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(t.sa.posted.lock().unwrap().len(), 1, "only that a is willing");
        let key = call_key(t.kb.signing_key_bytes(), &t.ka.public_key(), 7).unwrap();
        let said: Letter = codec::decode(&encryption::decrypt(&key, &t.sa.posted.lock().unwrap()[0]).unwrap()).unwrap();
        assert!(matches!(said, Letter::Hello { .. }));
        // Its own letter sent back by the server is not an answer.
        let own = t.sa.posted.lock().unwrap()[0].clone();
        let _ = t.a.letters.try_send((t.kb.public_key(), own));
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(t.sa.posted.lock().unwrap().len(), 1);
    }

    #[test]
    fn devices_in_our_own_home_are_not_called_for_somebody_elsewhere() {
        let a = |s: &str| s.parse::<SocketAddrV4>().unwrap();
        let (me, there) = (Some(a("203.0.113.5:40000")), Some(a("198.51.100.7:41000")));
        assert_eq!(worth_calling(me, &[a("192.168.1.1:5000")], there), vec![SocketAddr::V4(a("198.51.100.7:41000"))]);
        assert_eq!(worth_calling(me, &[a("192.168.1.1:5000")], Some(a("203.0.113.5:41000"))).len(), 2, "behind the same router");
        assert!(worth_calling(me, &[a("127.0.0.1:5000"), a("8.8.8.8:53"), a("224.0.0.1:5000"), a("100.100.0.1:5000")], None).is_empty());
        let many: Vec<_> = (1..30).map(|n| a(&format!("9.9.9.{n}:5000"))).collect();
        assert_eq!(worth_calling(me, &many, None).len(), MOST_ADDRESSES);
    }
}

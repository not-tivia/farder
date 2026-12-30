//! How fast a connection of Farder's may send (docs/modules/tls.md).
//!
//! QUIC's own rule is made for downloads: at every lost packet it takes a third off its pace. A shared picture then no longer fits
//! through, waits in a queue, and every voice waits behind it. With 5 packets lost in 1000, on a 36 ms line, whole pictures came half
//! a second late; with 20, voices were seconds late and whole pictures never came. A call sends no more than it needs anyway, so its pace does
//! not go below what a call needs, unless nothing gets through at all.
use quinn::congestion::{Controller, ControllerFactory, ControllerMetrics, CubicConfig};
use socket2::{Domain, Protocol, Socket, Type};
use std::{any::Any, net::SocketAddr, sync::Arc, time::{Duration, Instant}};

/// This much may always be on its way: about 20 Mbit/s on a line with an answer after 40 ms, 5 at 160 ms.
const AT_LEAST: u64 = 96 * 1024;
/// How long the ordinary rule holds after nothing got through.
const REST: Duration = Duration::from_secs(3);
/// What waits to be sent, for all kinds together. More than that, and the oldest is thrown away.
const QUEUE: usize = 1 << 20;

#[derive(Clone, Copy)]
struct Line;
impl ControllerFactory for Line {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        Box::new(Paced { usual: Arc::new(CubicConfig::default()).build(now, mtu), rests_until: None })
    }
}

struct Paced { usual: Box<dyn Controller>, rests_until: Option<Instant> }
impl Controller for Paced {
    fn on_sent(&mut self, now: Instant, bytes: u64, last: u64) { self.usual.on_sent(now, bytes, last); }
    fn on_ack(&mut self, now: Instant, sent: Instant, bytes: u64, app_limited: bool, rtt: &quinn_proto::RttEstimator) {
        if self.rests_until.is_some_and(|t| now >= t) { self.rests_until = None; }
        self.usual.on_ack(now, sent, bytes, app_limited, rtt);
    }
    fn on_end_acks(&mut self, now: Instant, in_flight: u64, app_limited: bool, largest: Option<u64>) { self.usual.on_end_acks(now, in_flight, app_limited, largest); }
    fn on_congestion_event(&mut self, now: Instant, sent: Instant, nothing_got_through: bool, lost: u64) {
        if nothing_got_through { self.rests_until = Some(now + REST); }
        self.usual.on_congestion_event(now, sent, nothing_got_through, lost);
    }
    fn on_mtu_update(&mut self, mtu: u16) { self.usual.on_mtu_update(mtu); }
    fn window(&self) -> u64 { if self.rests_until.is_some() { self.usual.window() } else { self.usual.window().max(AT_LEAST) } }
    fn metrics(&self) -> ControllerMetrics { let mut m = self.usual.metrics(); m.congestion_window = self.window(); m }
    fn clone_box(&self) -> Box<dyn Controller> { Box::new(Paced { usual: self.usual.clone_box(), rests_until: self.rests_until }) }
    fn initial_window(&self) -> u64 { self.usual.initial_window() }
    fn into_any(self: Box<Self>) -> Box<dyn Any> { self }
}

/// The settings every connection of Farder's starts from, at both ends: loose pieces (voice, pictures) are allowed, and the pace is a call's.
pub fn transport() -> quinn::TransportConfig {
    let mut t = quinn::TransportConfig::default();
    t.datagram_receive_buffer_size(Some(QUEUE));
    t.datagram_send_buffer_size(QUEUE);
    t.congestion_controller_factory(Arc::new(Line));
    t
}

/// What the system may keep for us until we read it. Windows keeps 64 KB unless asked: about 55 packets, and one whole picture sent twice
/// is more than that. What does not fit is thrown away without a word.
const KEPT: usize = 2 << 20;

fn socket(addr: SocketAddr) -> std::io::Result<std::net::UdpSocket> {
    let s = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
    if addr.is_ipv6() { let _ = s.set_only_v6(false); }
    // Linux gives less than asked where its own limit is lower; macOS refuses, so ask for less there.
    for size in [KEPT, KEPT / 4] { if s.set_recv_buffer_size(size).is_ok() { break; } }
    for size in [KEPT, KEPT / 4] { if s.set_send_buffer_size(size).is_ok() { break; } }
    s.bind(&addr.into())?;
    Ok(s.into())
}

fn endpoint(server: Option<quinn::ServerConfig>, addr: SocketAddr) -> std::io::Result<quinn::Endpoint> {
    let runtime = quinn::default_runtime().ok_or_else(|| std::io::Error::other("no async runtime found"))?;
    quinn::Endpoint::new(quinn::EndpointConfig::default(), server, socket(addr)?, runtime)
}

/// Like `quinn::Endpoint::client`, with room for a call's pictures.
pub fn calling(addr: SocketAddr) -> std::io::Result<quinn::Endpoint> { endpoint(None, addr) }

/// Like `quinn::Endpoint::server`, with room for a call's pictures.
pub fn listening(config: quinn::ServerConfig, addr: SocketAddr) -> std::io::Result<quinn::Endpoint> { endpoint(Some(config), addr) }

/// How many bytes of loose pieces wait to be sent. What is sent now comes after them.
pub fn waiting(conn: &quinn::Connection) -> usize { QUEUE.saturating_sub(conn.datagram_send_buffer_space()) }

/// So much may wait before pictures are left out, so that voices are not late: a whole picture, sent twice, still fits.
pub const PICTURES_WAIT: usize = 256 * 1024;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn losing_packets_does_not_take_the_pace_of_a_call_unless_nothing_gets_through() {
        let now = Instant::now();
        let mut line = Arc::new(Line).build(now, 1200);
        for i in 1..50 { line.on_congestion_event(now + Duration::from_secs(i), now + Duration::from_secs(i), false, 1200); }
        assert_eq!(line.window(), AT_LEAST);
        line.on_congestion_event(now + Duration::from_secs(60), now + Duration::from_secs(60), true, 1200);
        assert!(line.window() < 5_000, "a dead line is not flooded: {}", line.window());
        assert!(line.clone_box().window() < 5_000);
    }

    fn near_end() -> quinn::Endpoint {
        let mut cfg = crate::client_config(None).unwrap();
        cfg.transport_config(Arc::new(transport()));
        let mut e = calling("127.0.0.1:0".parse().unwrap()).unwrap();
        e.set_default_client_config(cfg);
        e
    }

    /// How many pieces of each whole picture came, of how many, and after how many milliseconds the last of them. A shared picture at 3 Mbit/s:
    /// a whole one every two seconds, sent twice, over a line that takes 18 ms each way and loses `loss` packets in 1000.
    async fn over_a_line(loss: u32, frames: u32) -> Vec<(u32, u32, u128)> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let mut sc = quinn::ServerConfig::with_single_cert(vec![cert.cert.der().clone()], rustls::pki_types::PrivateKeyDer::Pkcs8(cert.key_pair.serialize_der().into())).unwrap();
        sc.transport_config(std::sync::Arc::new(transport()));
        let far = listening(sc, "127.0.0.1:0".parse().unwrap()).unwrap();
        // The line: 18 ms each way.
        let line = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let (at, to) = (line.local_addr().unwrap(), far.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel::<(Instant, Vec<u8>, std::net::SocketAddr)>();
        let out = line.try_clone().unwrap();
        std::thread::spawn(move || for (n, (when, b, whom)) in rx.into_iter().enumerate() { if (n as u32).wrapping_mul(2654435761) % 1000 < loss { continue; } std::thread::sleep(when.saturating_duration_since(Instant::now())); let _ = out.send_to(&b, whom); });
        std::thread::spawn(move || {
            let (mut b, mut near) = ([0u8; 65536], None);
            loop { if let Ok((n, from)) = line.recv_from(&mut b) {
                let whom = if from == to { match near { Some(a) => a, None => continue } } else { near = Some(from); to };
                if tx.send((Instant::now() + Duration::from_millis(18), b[..n].to_vec(), whom)).is_err() { return; }
            } }
        });
        let accept = tokio::spawn(async move { far.accept().await.unwrap().await.unwrap() });
        let near = near_end();
        let c = near.connect(at, "localhost").unwrap().await.unwrap();
        let s = accept.await.unwrap();
        let got: std::sync::Arc<std::sync::Mutex<HashMap<u32, (HashSet<u32>, Instant)>>> = Default::default();
        let g = got.clone();
        tokio::spawn(async move { while let Ok(d) = s.read_datagram().await {
            let n = |i: usize| u32::from_be_bytes(d[i..i + 4].try_into().unwrap());
            let mut g = g.lock().unwrap(); let e = g.entry(n(0)).or_insert_with(|| (HashSet::new(), Instant::now())); e.0.insert(n(4)); e.1 = Instant::now();
        } });
        let mut sent = Vec::new();
        for f in 0..frames {
            let whole = f % 60 == 0;
            let n = if whole { 86u32 } else { 10 };
            sent.push((f, n, whole, Instant::now()));
            for _ in 0..if whole { 2 } else { 1 } { for i in 0..n {
                let mut d = vec![0u8; 1130]; d[..4].copy_from_slice(&f.to_be_bytes()); d[4..8].copy_from_slice(&i.to_be_bytes());
                c.send_datagram(d.into()).unwrap();
            } }
            tokio::time::sleep(Duration::from_millis(33)).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        println!("{loss} in 1000 lost, in the end: {:?}", c.stats().path);
        let g = got.lock().unwrap();
        sent.iter().filter(|(.., whole, _)| *whole).map(|(f, n, _, at)| g.get(f).map_or((0, *n, 0), |(k, last)| (k.len() as u32, *n, last.duration_since(*at).as_millis()))).collect()
    }

    #[test]
    fn the_system_keeps_a_whole_picture_until_we_read_it() {
        let (far, near) = (socket("127.0.0.1:0".parse().unwrap()).unwrap(), std::net::UdpSocket::bind("127.0.0.1:0").unwrap());
        for _ in 0..90 { near.send_to(&[0; 1200], far.local_addr().unwrap()).unwrap(); }
        far.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
        let mut b = [0; 2000];
        assert_eq!((0..90).take_while(|_| far.recv(&mut b).is_ok()).count(), 90);
    }

    /// Like a call on one PC: 50 small pieces a second for 10 seconds from one end to the other, with nothing else going on.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn every_piece_of_a_voice_arrives_in_order() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        for ours in [true, false] {
            let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
            let mut sc = quinn::ServerConfig::with_single_cert(vec![cert.cert.der().clone()], rustls::pki_types::PrivateKeyDer::Pkcs8(cert.key_pair.serialize_der().into())).unwrap();
            sc.transport_config(Arc::new(transport()));
            let any: SocketAddr = "127.0.0.1:0".parse().unwrap();
            let far = if ours { listening(sc, any) } else { quinn::Endpoint::server(sc, any) }.unwrap();
            let to = far.local_addr().unwrap();
            let accept = tokio::spawn(async move { far.accept().await.unwrap().await.unwrap() });
            let near = near_end();
            let c = near.connect(to, "localhost").unwrap().await.unwrap();
            let s = accept.await.unwrap();
            let got = Arc::new(std::sync::Mutex::new(Vec::new()));
            let (g, r) = (got.clone(), s.clone());
            tokio::spawn(async move { while let Ok(d) = r.read_datagram().await { g.lock().unwrap().push(u32::from_be_bytes(d[..4].try_into().unwrap())); } });
            for i in 0..500u32 {
                let mut d = vec![0u8; 150]; d[..4].copy_from_slice(&i.to_be_bytes());
                c.send_datagram(d.into()).unwrap();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            let got = got.lock().unwrap().clone();
            println!("our socket {ours}: {} of 500 came, {} out of order; sender {:?}", got.len(), got.windows(2).filter(|w| w[0] > w[1]).count(), c.stats().path);
            assert!(got.len() >= 498 && got.windows(2).all(|w| w[0] < w[1]));
        }
    }

    /// Measured against the clock, so not among the ordinary tests: `cargo test -p farder-tls -- --ignored --nocapture`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn whole_pictures_are_there_soon_on_a_line_that_loses_packets() {
        for loss in [0, 5, 10, 20] {
            let whole = over_a_line(loss, 450).await;
            println!("{whole:?}");
            assert!(whole[1..].iter().all(|w| w.0 == w.1 && w.2 < 250), "{loss} in 1000 lost");
        }
    }
}

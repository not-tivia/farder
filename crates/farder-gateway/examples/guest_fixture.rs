//! Test fixture for the browser guest page: starts a real farder-server and the gateway, plays the
//! OWNER (claims the server, turns guest links on, makes a guest link with its signed invite event,
//! posts a first message) and prints the link parts. Leave it running while a browser opens the page.
//!
//!   cargo build -p farder-server && cargo run -p farder-gateway --example guest_fixture
//!
//! `GUEST_RELAY=1` (needs `cargo build -p farder-relay`): the server listens on no port and registers at a real relay;
//! the gateway reaches it there under its 64-hex id, which is then the printed `server=`.
//! `GUEST_RELAY_AT=<ip:port>,fp=<hex>`: the same at a relay that already runs, such as the public one (`guest-live.sh`).
use farder_crypto::event_log::{invite_code_hash, DeviceCert, Event, EventPayload};
use farder_crypto::{identity::Keypair, login::LoginTo};
use farder_gateway::{serve, GatewayConfig, Route};
use farder_protocol::{codec, server::*};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message as Ws;

type W = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
async fn recv(w: &mut W) -> ServerFrame {
    loop {
        if let Some(Ok(Ws::Binary(b))) = w.next().await { return codec::decode(&b).unwrap(); }
    }
}
async fn ask(w: &mut W, id: u32, body: ServerRequest) -> ServerResponse {
    w.send(Ws::Binary(codec::encode(&ClientFrame::Request { id, body }).unwrap())).await.unwrap();
    loop { if let ServerFrame::Response { request_id, body } = recv(w).await { if request_id == id { return body; } } }
}

/// A real farder-relay of our own on a free port, and how the gateway reaches it.
async fn start_relay(dir: &std::path::Path) -> (std::process::Child, farder_gateway::RelayRoute) {
    use sha2::{Digest, Sha256};
    let port = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let web = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let log = dir.join("relay.log");
    let out = std::fs::File::create(&log).unwrap();
    let child = std::process::Command::new(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/farder-relay"))
        .args(["--bind", &format!("127.0.0.1:{port}"), "--webhook-bind", &format!("127.0.0.1:{web}"), "--data-dir"]).arg(dir.join("rd"))
        .stdout(out.try_clone().unwrap()).stderr(out).spawn().expect("build the relay first: cargo build -p farder-relay");
    while !std::fs::read_to_string(&log).unwrap_or_default().contains("Relay listening") { tokio::time::sleep(std::time::Duration::from_millis(100)).await; }
    let cert_fp = Sha256::digest(std::fs::read(dir.join("rd/relay_cert.der")).unwrap()).to_vec();
    (child, farder_gateway::RelayRoute { addr: format!("127.0.0.1:{port}").parse().unwrap(), cert_fp })
}

#[tokio::main]
async fn main() {
    let port: u16 = { let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap(); s.local_addr().unwrap().port() };
    let dir = std::env::temp_dir().join("farder-guest-fixture");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/farder-server");
    let log = dir.join("server.log");
    let out = std::fs::File::create(&log).unwrap();
    let relay = if let Ok(at) = std::env::var("GUEST_RELAY_AT") {
        let (addr, fp) = at.split_once(",fp=").expect("GUEST_RELAY_AT=<ip:port>,fp=<hex>");
        Some((None, farder_gateway::RelayRoute { addr: addr.parse().unwrap(), cert_fp: hex::decode(fp).unwrap() }))
    } else if std::env::var("GUEST_RELAY").is_ok() { let (c, r) = start_relay(&dir).await; Some((Some(c), r)) } else { None };
    let mut cmd = std::process::Command::new(&bin);
    if let Some((_, r)) = &relay { cmd.arg("--relay").arg(r.addr.to_string()); }
    let ready = if relay.is_some() { "registered with relay" } else { "Server listening" };
    let mut child = cmd
        .args(["--bind", &format!("127.0.0.1:{port}"), "--name", "Friends Server", "--db"]).arg(dir.join("s.db"))
        .arg("--storage-dir").arg(dir.join("files")).arg("--data-dir").arg(dir.join("sd"))
        .stdout(out.try_clone().unwrap()).stderr(out).spawn().unwrap();
    let token = loop {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let t = std::fs::read_to_string(&log).unwrap_or_default();
        if t.contains(ready) {
            let clean: String = t.chars().filter(|c| !c.is_control() || *c == '\n').collect();
            break clean.split("token instead: ").nth(1).unwrap().split_whitespace().next().unwrap().trim_matches(|c: char| !c.is_ascii_hexdigit()).to_string();
        }
    };
    let mut cfg = GatewayConfig::default();
    let name = if relay.is_some() { hex::encode(std::fs::read(dir.join("sd/server_id")).unwrap()) } else { "friends".to_string() };
    let mut relay_child = None;
    if let Some((c, r)) = relay { relay_child = c; cfg.relay = Some(r); }
    else { cfg.routes.insert(name.clone(), Route { addr: format!("127.0.0.1:{port}").parse().unwrap(), cert_fp: None }); }
    let l = tokio::net::TcpListener::bind("127.0.0.1:8480").await.unwrap();
    tokio::spawn(async move { let _ = serve(l, cfg).await; });

    // The owner, through the gateway.
    let owner = Keypair::generate();
    let dev = Keypair::generate();
    let (mut w, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:8480/ws/{name}")).await.unwrap();
    let to = match hex::decode(&name).ok().and_then(|id| LoginTo::relayed(&id).ok()) {
        Some(to) => to,
        None => {
            let Some(Ok(Ws::Text(t))) = w.next().await else { panic!("the gateway did not say which server this is") };
            LoginTo::Direct(hex::decode(&t[9..73]).unwrap().try_into().unwrap())
        }
    };
    let ServerFrame::Challenge { nonce } = recv(&mut w).await else { panic!() };
    w.send(Ws::Binary(codec::encode(&ClientFrame::Authenticate { public_key: owner.public_key(), signed_challenge: to.sign(&owner, &nonce), invite_code: None, setup_token: Some(token) }).unwrap())).await.unwrap();
    assert!(matches!(recv(&mut w).await, ServerFrame::Authenticated { .. }));
    let ServerResponse::ServerInfo { server_id: Some(sid), channels, .. } = ask(&mut w, 1, ServerRequest::GetServerInfo).await else { panic!("info") };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let da = Event::next(&dev, owner.public_key(), sid.clone(), None, 0, now, EventPayload::DeviceAuthorized { cert: DeviceCert::create(&owner, &dev.public_key(), now) });
    assert!(!matches!(ask(&mut w, 2, ServerRequest::SubmitEvent { event: da.clone() }).await, ServerResponse::Error { .. }), "owner device");
    assert!(matches!(ask(&mut w, 3, ServerRequest::SetGuestLinks { enabled: true }).await, ServerResponse::GuestLinks { enabled: true }));
    let ServerResponse::InviteCreated { code } = ask(&mut w, 4, ServerRequest::CreateGuestInvite { max_uses: Some(5), expires_in_secs: Some(3600) }).await else { panic!("invite") };
    let inv = Event::next(&dev, owner.public_key(), sid.clone(), Some(&da), da.core.lamport, now, EventPayload::InviteCreated { code_hash: invite_code_hash(&code), max_uses: 5, expires_at: now + 3600, requires_approval: false });
    let r = ask(&mut w, 5, ServerRequest::SubmitEvent { event: inv.clone() }).await;
    assert!(!matches!(r, ServerResponse::Error { .. }), "invite event: {r:?}");
    let general = channels.iter().find(|c| c.name == "general").unwrap().id;
    let r = ask(&mut w, 6, ServerRequest::SendMessage { channel_id: general, content: "Welcome to the friends server!".into(), reply_to: None, attachment_ids: vec![] }).await;
    assert!(matches!(r, ServerResponse::MessageSent { .. }), "{r:?}");
    // A temporary session (30 min, friends may bring friends), its invite signed into the history as the app does.
    let ServerResponse::SessionCreated { session, code: party } = ask(&mut w, 7, ServerRequest::CreateSession {
        name: "Game night".into(), end_mode: SessionEndMode::Timed, duration_secs: Some(1800), allow_sharing: true, max_uses: None,
    }).await else { panic!("session") };
    let inv2 = Event::next(&dev, owner.public_key(), sid.clone(), Some(&inv), inv.core.lamport, now, EventPayload::InviteCreated { code_hash: invite_code_hash(&party), max_uses: 1000, expires_at: now + 7 * 86400, requires_approval: false });
    let r = ask(&mut w, 8, ServerRequest::SubmitEvent { event: inv2 }).await;
    assert!(!matches!(r, ServerResponse::Error { .. }), "session invite event: {r:?}");
    let r = ask(&mut w, 9, ServerRequest::SendMessage { channel_id: session.channel_id, content: "Welcome to game night!".into(), reply_to: None, attachment_ids: vec![] }).await;
    assert!(matches!(r, ServerResponse::MessageSent { .. }), "{r:?}");
    let r = ask(&mut w, 10, ServerRequest::Subscribe { channel_ids: vec![session.channel_id] }).await;
    assert!(!matches!(r, ServerResponse::Error { .. }), "{r:?}");
    println!("GUEST_READY server={name} code={code} session={party}");
    // Stay connected until killed. The browser test says when to end the session, in the chat.
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            f = recv(&mut w) => if let ServerFrame::Event(ServerEvent::NewMessage { message, .. }) = f {
                if message.content == "please end the session" {
                    let r = ask(&mut w, 11, ServerRequest::EndSession { session_id: session.id }).await;
                    println!("ended the session: {r:?}");
                }
            }
        }
    }
    let _ = child.kill();
    if let Some(mut c) = relay_child { let _ = c.kill(); }
}

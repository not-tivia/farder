//! Temporary sessions, step 1 (docs/modules/sessions.md): create, the gate, the scoping, end, keep.
//!
//! Two layers. The in-process tests drive the REAL `handle_request` and the REAL sign-in functions
//! against a database. The last test goes further: a real QUIC server, real connections, and it
//! OBSERVES what a connected temporary member is sent and that the server closes the connection.

use farder_crypto::identity::{Keypair, PublicKey};
use farder_protocol::server::*;
use farder_server::state::ServerState;
use farder_server::{auth, channels, db, handlers, invites, members, permissions, sessions};
use rusqlite::Connection;
use std::sync::Arc;

const ENDED: &str = "this session has ended";

fn make_db(everyone_perms: u64) -> Connection {
    let conn = db::open_in_memory().unwrap();
    members::create_role(&conn, "@everyone", everyone_perms, None, 0, true, false).unwrap();
    conn
}

fn add_member(conn: &Connection, name: &str) -> PublicKey {
    let pk = Keypair::generate().public_key();
    members::register_member(conn, &pk, name).unwrap();
    let eid: u64 = conn.query_row("SELECT id FROM roles WHERE name='@everyone'", [], |r| Ok(r.get::<_, i64>(0)? as u64)).unwrap();
    members::assign_role(conn, &pk, eid).unwrap();
    pk
}

fn ask(conn: &Connection, st: &Arc<ServerState>, who: &PublicKey, owner: bool, req: ServerRequest) -> ServerResponse {
    handlers::handle_request(conn, who, owner, req, "", st).unwrap().response
}

fn is_err(r: &ServerResponse) -> bool { matches!(r, ServerResponse::Error { .. }) }
fn reason(r: &ServerResponse) -> String { match r { ServerResponse::Error { reason } => reason.clone(), o => panic!("expected an error, got {o:?}") } }

fn state() -> Arc<ServerState> { Arc::new(ServerState::new_for_test().unwrap()) }

struct World {
    conn: Connection,
    st: Arc<ServerState>,
    owner: PublicKey,
    general: u64,
}

fn world() -> World {
    let conn = make_db(permissions::DEFAULT_EVERYONE);
    let owner = add_member(&conn, "Owner");
    let general = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
    World { conn, st: state(), owner, general }
}

impl World {
    fn create(&self, who: &PublicKey, is_owner: bool, mode: SessionEndMode, sharing: bool, max_uses: Option<u32>) -> ServerResponse {
        ask(&self.conn, &self.st, who, is_owner, ServerRequest::CreateSession {
            name: "game night".into(), end_mode: mode, duration_secs: Some(3600), allow_sharing: sharing, max_uses,
        })
    }
    fn session(&self, mode: SessionEndMode, sharing: bool, max_uses: Option<u32>) -> (SessionInfo, String) {
        match self.create(&self.owner.clone(), true, mode, sharing, max_uses) {
            ServerResponse::SessionCreated { session, code } => (session, code),
            o => panic!("create failed: {o:?}"),
        }
    }
    /// Someone signs in for the first time with `code`, through the real sign-in function.
    fn join(&self, code: &str) -> Result<PublicKey, String> {
        let pk = Keypair::generate().public_key();
        match auth::authenticate_new_member(&self.conn, &pk, "Friend", Some(code), None, None).unwrap() {
            Ok(_) => Ok(pk),
            Err(e) => Err(e),
        }
    }
}

#[test]
fn an_owner_creates_a_session_and_gets_a_voice_channel_and_a_code() {
    let w = world();
    let (s, code) = w.session(SessionEndMode::Manual, false, None);
    let ch = channels::get_channel(&w.conn, s.channel_id).unwrap().expect("the session channel exists");
    assert_eq!(ch.channel_type, ChannelType::Voice);
    assert_eq!(ch.name, "game night");
    let info = invites::validate_invite(&w.conn, &code).unwrap().expect("the code works");
    assert_eq!(info.session_id, Some(s.id));
    let ServerResponse::Sessions { sessions: open } = ask(&w.conn, &w.st, &w.owner, true, ServerRequest::ListSessions) else { panic!() };
    assert_eq!(open.len(), 1);
}

#[test]
fn a_member_without_create_invites_is_refused_and_a_fourth_open_session_is_refused() {
    let conn = make_db(permissions::DEFAULT_EVERYONE & !permissions::CREATE_INVITES);
    let st = state();
    let plain = add_member(&conn, "Plain");
    let r = ask(&conn, &st, &plain, false, ServerRequest::CreateSession {
        name: "x".into(), end_mode: SessionEndMode::Manual, duration_secs: None, allow_sharing: false, max_uses: None,
    });
    assert!(reason(&r).contains("CREATE_INVITES"), "{r:?}");
    assert_eq!(sessions::list_open(&conn).unwrap().len(), 0, "a refused request made nothing");

    // The owner can; the 4th open one is refused, ending one frees a slot.
    let w = world();
    let mut ids = vec![];
    for _ in 0..3 { ids.push(w.session(SessionEndMode::Manual, false, None).0.id); }
    let r = w.create(&w.owner.clone(), true, SessionEndMode::Manual, false, None);
    assert!(reason(&r).contains("3 open sessions"), "{r:?}");
    assert!(!is_err(&ask(&w.conn, &w.st, &w.owner, true, ServerRequest::EndSession { session_id: ids[0] })));
    assert!(!is_err(&w.create(&w.owner.clone(), true, SessionEndMode::Manual, false, None)));
}

#[test]
fn making_a_session_does_not_use_the_bulk_damage_brake() {
    let w = world();
    let before = w.st.brake.check(w.owner.as_bytes(), db::now()).is_ok();
    assert!(before);
    // Make and end more sessions than the brake budget allows destructive changes.
    for _ in 0..(w.st.brake.budget + 2) {
        let (s, _) = w.session(SessionEndMode::Manual, false, None);
        assert!(!is_err(&ask(&w.conn, &w.st, &w.owner, true, ServerRequest::EndSession { session_id: s.id })));
    }
    assert!(w.st.brake.check(w.owner.as_bytes(), db::now()).is_ok(), "the brake budget is untouched");
}

#[test]
fn a_session_member_is_marked_can_post_in_the_session_channel_and_is_refused_everywhere_else() {
    let w = world();
    let (s, code) = w.session(SessionEndMode::Manual, true, None);
    let friend = w.join(&code).unwrap();
    let other = add_member(&w.conn, "Regular");
    assert_eq!(sessions::member_session(&w.conn, &friend).unwrap().id, s.id, "marked");
    let g = |req| ask(&w.conn, &w.st, &friend, false, req);

    // In the session channel: post, read, voice.
    let sent = g(ServerRequest::SendMessage { channel_id: s.channel_id, content: "hi".into(), reply_to: None, attachment_ids: vec![] });
    let ServerResponse::MessageSent { id: msg_id, .. } = sent else { panic!("post in the session channel: {sent:?}") };
    assert!(matches!(g(ServerRequest::FetchHistory { channel_id: s.channel_id, before_id: None, limit: 50 }), ServerResponse::History { .. }));
    assert!(!is_err(&g(ServerRequest::JoinChannelMedia { channel_id: s.channel_id })), "unlike a guest, a session member can use voice");
    assert!(!is_err(&g(ServerRequest::EditMessage { message_id: msg_id, new_content: "hi!".into() })));
    assert!(!is_err(&g(ServerRequest::AddReaction { message_id: msg_id, emoji: "x".into(), file_id: None })));
    assert!(!is_err(&g(ServerRequest::DeleteMessage { message_id: msg_id })));
    assert!(!is_err(&g(ServerRequest::LeaveChannelMedia { channel_id: s.channel_id })));

    // Another channel: history, send, voice.
    for (name, r) in [
        ("history", g(ServerRequest::FetchHistory { channel_id: w.general, before_id: None, limit: 50 })),
        ("history v2", g(ServerRequest::FetchHistoryV2 { channel_id: w.general, before_id: None, limit: 50 })),
        ("send", g(ServerRequest::SendMessage { channel_id: w.general, content: "no".into(), reply_to: None, attachment_ids: vec![] })),
        ("typing", g(ServerRequest::Typing { channel_id: w.general })),
        ("media state", g(ServerRequest::GetMediaState { channel_id: w.general })),
        ("join voice elsewhere", g(ServerRequest::JoinChannelMedia { channel_id: w.general })),
        // Others' people, DMs, search, invites, settings, and the rest.
        ("member profile of someone else", g(ServerRequest::GetMemberProfile { member_key: other.clone() })),
        ("open a DM", g(ServerRequest::OpenDm { target_key: other.clone() })),
        ("list DMs", g(ServerRequest::ListDms)),
        ("search", g(ServerRequest::Search { query: "hi".into(), channel_id: None, limit: 10 })),
        ("search in the session channel", g(ServerRequest::Search { query: "hi".into(), channel_id: Some(s.channel_id), limit: 10 })),
        ("create invite", g(ServerRequest::CreateInvite { max_uses: None, expires_in_secs: None, target_channel: None })),
        ("resolve invite", g(ServerRequest::ResolveInvite { code: code.clone() })),
        ("create session", g(ServerRequest::CreateSession { name: "x".into(), end_mode: SessionEndMode::Manual, duration_secs: None, allow_sharing: true, max_uses: None })),
        ("end session", g(ServerRequest::EndSession { session_id: s.id })),
        ("settings: activity logging", g(ServerRequest::SetActivityLogging { enabled: true, retention_days: 30 })),
        ("settings: guest links", g(ServerRequest::SetGuestLinks { enabled: true })),
        ("create channel", g(ServerRequest::CreateChannel { name: "mine".into(), channel_type: ChannelType::Text, category_id: None, position: None })),
        ("create role", g(ServerRequest::CreateRole { name: "r".into(), permissions: 0, color: None, position: None, hoist: None })),
        ("kick", g(ServerRequest::KickMember { member_key: other.clone() })),
        ("fetch the whole log", g(ServerRequest::FetchLog { after: 0, limit: 10 })),
        ("fetch a url", g(ServerRequest::FetchUrl { url: "http://example.invalid/".into(), channel_id: s.channel_id })),
        ("update presence", g(ServerRequest::UpdatePresence { presence: None })),
    ] {
        assert!(is_err(&r), "{name} must be refused for a session member, got {r:?}");
    }

    // What they do see is only their own session.
    let ServerResponse::Members { members: seen } = g(ServerRequest::GetMembers) else { panic!() };
    let seen: Vec<_> = seen.into_iter().map(|m| m.public_key).collect();
    assert!(seen.contains(&friend) && seen.contains(&w.owner), "themselves and the creator");
    assert!(!seen.contains(&other), "not the other members");
    let ServerResponse::ServerInfo { channels: chans, roles, .. } = g(ServerRequest::GetServerInfo) else { panic!() };
    assert_eq!(chans.iter().map(|c| c.id).collect::<Vec<_>>(), vec![s.channel_id], "only the session channel");
    assert!(roles.is_empty());
    // A message in another channel cannot be edited, reacted to or deleted through its id.
    let theirs = ask(&w.conn, &w.st, &other, false, ServerRequest::SendMessage { channel_id: w.general, content: "x".into(), reply_to: None, attachment_ids: vec![] });
    let ServerResponse::MessageSent { id: other_msg, .. } = theirs else { panic!() };
    assert!(is_err(&g(ServerRequest::AddReaction { message_id: other_msg, emoji: "x".into(), file_id: None })));
    assert!(is_err(&g(ServerRequest::DeleteMessage { message_id: other_msg })));
    // The signed history: only joining and posting, and posting only in the session channel.
    // (Its content is checked by the same guard that holds guests; here the gate lets it reach it.)
    assert!(matches!(sessions::gate_request(&w.conn, &friend, &ServerRequest::SubmitEvent { event: dummy_event() }), Ok(Some(_))));

    // The creator is an ordinary member: none of this applies to them.
    assert!(matches!(ask(&w.conn, &w.st, &w.owner, true, ServerRequest::FetchHistory { channel_id: w.general, before_id: None, limit: 5 }), ServerResponse::History { .. }));
    // And a session channel is the only place they hold the powers: perms elsewhere are zero.
    assert!(is_err(&g(ServerRequest::JoinChannelMedia { channel_id: w.general })));
}

fn dummy_event() -> farder_crypto::event_log::Event {
    let kp = Keypair::generate();
    farder_crypto::event_log::Event::next(&kp, kp.public_key(), "x".into(), None, 0, 1,
        farder_crypto::event_log::EventPayload::DeviceAuthorized { cert: farder_crypto::event_log::DeviceCert::create(&kp, &kp.public_key(), 1) })
}

#[test]
fn ending_a_session_gates_its_members_and_tears_everything_down() {
    let w = world();
    let (s, code) = w.session(SessionEndMode::Manual, true, None);
    let friend = w.join(&code).unwrap();
    for who in [(&friend, false), (&w.owner, true)] {
        assert!(!is_err(&ask(&w.conn, &w.st, who.0, who.1, ServerRequest::JoinChannelMedia { channel_id: s.channel_id })));
    }
    w.st.session_scope.write().unwrap().insert(*friend.as_bytes(), s.channel_id);

    // A stranger cannot end it; the creator can.
    let stranger = add_member(&w.conn, "Stranger");
    assert!(is_err(&ask(&w.conn, &w.st, &stranger, false, ServerRequest::EndSession { session_id: s.id })));
    let r = handlers::handle_request(&w.conn, &w.owner, true, ServerRequest::EndSession { session_id: s.id }, "", &w.st).unwrap();
    assert!(matches!(r.response, ServerResponse::Ok), "{:?}", r.response);

    // They are told, taken out of voice (everyone hears MediaLeft), and queued for closing.
    let targets_friend = |e: &farder_server::events::BroadcastEvent| matches!(&e.target, farder_server::events::EventTarget::Members(m) if m.contains(&friend));
    assert!(r.events.iter().any(|e| targets_friend(e) && matches!(e.event, ServerEvent::SessionEnded { session_id } if session_id == s.id)));
    for who in [&friend, &w.owner] {
        assert!(r.events.iter().any(|e| matches!(&e.event, ServerEvent::MediaLeft { channel_id, public_key } if *channel_id == s.channel_id && public_key == who)), "MediaLeft for {who:?}");
    }
    assert!(r.events.iter().any(|e| matches!(e.event, ServerEvent::ChannelDeleted { channel_id } if channel_id == s.channel_id)));
    assert!(channels::get_voice_participants(&w.conn, s.channel_id).unwrap().is_empty(), "the voice roster is empty");
    assert!(w.st.pending_closes.lock().unwrap().contains(friend.as_bytes()), "their connection is queued to be closed");
    assert!(!w.st.pending_closes.lock().unwrap().contains(w.owner.as_bytes()), "the creator is not closed");
    assert!(!w.st.session_scope.read().unwrap().contains_key(friend.as_bytes()));

    // The channel is gone, the invite no longer works, the session is no longer listed.
    assert!(channels::get_channel(&w.conn, s.channel_id).unwrap().is_none());
    assert!(invites::validate_invite(&w.conn, &code).unwrap().is_err(), "the invite is revoked");
    assert!(w.join(&code).is_err());
    let ServerResponse::Sessions { sessions: open } = ask(&w.conn, &w.st, &w.owner, true, ServerRequest::ListSessions) else { panic!() };
    assert!(open.is_empty());

    // The gate: their next request, and signing in, are refused with the plain reason.
    for req in [
        ServerRequest::GetServerInfo,
        ServerRequest::GetMembers,
        ServerRequest::FetchHistory { channel_id: s.channel_id, before_id: None, limit: 5 },
        ServerRequest::SendMessage { channel_id: s.channel_id, content: "x".into(), reply_to: None, attachment_ids: vec![] },
    ] {
        let r = ask(&w.conn, &w.st, &friend, false, req);
        assert_eq!(reason(&r), ENDED);
    }
    assert_eq!(auth::authenticate_existing_member(&w.conn, &friend).unwrap().unwrap_err(), ENDED);
    // The ordinary creator is untouched, and ending twice says so.
    assert!(auth::authenticate_existing_member(&w.conn, &w.owner).unwrap().is_ok());
    assert!(is_err(&ask(&w.conn, &w.st, &w.owner, true, ServerRequest::EndSession { session_id: s.id })));
}

#[test]
fn a_kept_member_is_an_ordinary_member_after_the_end() {
    let w = world();
    let (s, code) = w.session(SessionEndMode::Manual, true, None);
    let (kept, dropped) = (w.join(&code).unwrap(), w.join(&code).unwrap());
    // Only the creator or the owner can keep; the member themselves cannot.
    assert!(is_err(&ask(&w.conn, &w.st, &kept, false, ServerRequest::KeepSessionMember { member: kept.clone() })));
    assert!(!is_err(&ask(&w.conn, &w.st, &w.owner, true, ServerRequest::KeepSessionMember { member: kept.clone() })));
    assert!(is_err(&ask(&w.conn, &w.st, &w.owner, true, ServerRequest::KeepSessionMember { member: kept.clone() })), "already ordinary");
    assert!(sessions::member_session(&w.conn, &kept).is_none());

    assert!(!is_err(&ask(&w.conn, &w.st, &w.owner, true, ServerRequest::EndSession { session_id: s.id })));
    assert!(auth::authenticate_existing_member(&w.conn, &kept).unwrap().is_ok(), "kept: still a member");
    assert!(matches!(ask(&w.conn, &w.st, &kept, false, ServerRequest::FetchHistory { channel_id: w.general, before_id: None, limit: 5 }), ServerResponse::History { .. }),
        "kept: full member rights again");
    assert_eq!(auth::authenticate_existing_member(&w.conn, &dropped).unwrap().unwrap_err(), ENDED, "the one not kept is refused");
}

#[test]
fn a_normal_invite_after_the_end_makes_the_person_an_ordinary_member_again() {
    let w = world();
    let (s, code) = w.session(SessionEndMode::Manual, true, None);
    let friend = w.join(&code).unwrap();
    assert!(!is_err(&ask(&w.conn, &w.st, &w.owner, true, ServerRequest::EndSession { session_id: s.id })));
    assert_eq!(auth::authenticate_existing_member(&w.conn, &friend).unwrap().unwrap_err(), ENDED);

    let normal = invites::create_invite(&w.conn, &w.owner, None, None, None).unwrap();
    // The sign-in path (connection.rs) applies the invite, then checks the member.
    auth::apply_invite_to_temporary_member(&w.conn, &friend, &normal).unwrap();
    assert!(sessions::member_session(&w.conn, &friend).is_none(), "the mark is cleared");
    assert!(auth::authenticate_existing_member(&w.conn, &friend).unwrap().is_ok());
    assert!(matches!(ask(&w.conn, &w.st, &friend, false, ServerRequest::FetchHistory { channel_id: w.general, before_id: None, limit: 5 }), ServerResponse::History { .. }));

    // An ordinary member who re-sends a code does not use it up.
    let uses = |c: &str| w.conn.query_row("SELECT use_count FROM invites WHERE code=?1", [c], |r| r.get::<_, i64>(0)).unwrap();
    let before = uses(&normal);
    auth::apply_invite_to_temporary_member(&w.conn, &friend, &normal).unwrap();
    assert_eq!(uses(&normal), before);
}

#[test]
fn with_sharing_off_the_invite_stops_after_max_uses_and_with_sharing_on_it_does_not() {
    let w = world();
    let (_, code) = w.session(SessionEndMode::Manual, false, Some(2));
    assert!(w.join(&code).is_ok());
    assert!(w.join(&code).is_ok());
    let third = w.join(&code).unwrap_err();
    assert!(third.contains("maximum uses"), "{third}");

    let (s, shared) = w.session(SessionEndMode::Manual, true, Some(1));
    assert_eq!(s.max_uses, None);
    for _ in 0..6 { assert!(w.join(&shared).is_ok()); }

    // Default N is 5 when the creator gave none.
    let (s, five) = w.session(SessionEndMode::Manual, false, None);
    assert_eq!(s.max_uses, Some(5));
    for _ in 0..5 { assert!(w.join(&five).is_ok()); }
    assert!(w.join(&five).is_err());
}

// ---------------------------------------------------------------------------
// Real connections
// ---------------------------------------------------------------------------

mod wire {
    use super::*;
    use quinn::{Endpoint, RecvStream, SendStream};
    use std::net::SocketAddr;
    use std::time::Duration;

    #[derive(Debug)]
    struct SkipVerify;
    impl rustls::client::danger::ServerCertVerifier for SkipVerify {
        fn verify_server_cert(&self, _: &rustls::pki_types::CertificateDer<'_>, _: &[rustls::pki_types::CertificateDer<'_>], _: &rustls::pki_types::ServerName<'_>, _: &[u8], _: rustls::pki_types::UnixTime) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> { Ok(rustls::client::danger::ServerCertVerified::assertion()) }
        fn verify_tls12_signature(&self, _: &[u8], _: &rustls::pki_types::CertificateDer<'_>, _: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> { Ok(rustls::client::danger::HandshakeSignatureValid::assertion()) }
        fn verify_tls13_signature(&self, _: &[u8], _: &rustls::pki_types::CertificateDer<'_>, _: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> { Ok(rustls::client::danger::HandshakeSignatureValid::assertion()) }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> { rustls::crypto::ring::default_provider().signature_verification_algorithms.supported_schemes() }
    }

    async fn write_frame(s: &mut SendStream, data: &[u8]) {
        s.write_all(&(data.len() as u32).to_be_bytes()).await.unwrap();
        s.write_all(data).await.unwrap();
    }
    /// `None` when the stream or connection has ended.
    async fn read_frame(r: &mut RecvStream) -> Option<Vec<u8>> {
        let mut len = [0u8; 4];
        r.read_exact(&mut len).await.ok()?;
        let mut b = vec![0u8; u32::from_be_bytes(len) as usize];
        r.read_exact(&mut b).await.ok()?;
        Some(b)
    }

    pub struct Client {
        _ep: Endpoint,
        conn: quinn::Connection,
        send: SendStream,
        recv: RecvStream,
        next_id: u32,
        /// Every event this connection was sent, in order.
        pub events: Vec<ServerEvent>,
    }

    impl Client {
        /// Connect and sign in; `Err(reason)` is the server's AuthError.
        pub async fn connect(addr: SocketAddr, key: &Keypair, invite: Option<&str>) -> Result<Client, String> {
            let _ = rustls::crypto::ring::default_provider().install_default();
            let crypto = rustls::ClientConfig::builder().dangerous().with_custom_certificate_verifier(Arc::new(SkipVerify)).with_no_client_auth();
            let cfg = quinn::ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(crypto).unwrap()));
            let mut ep = Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
            ep.set_default_client_config(cfg);
            let conn = ep.connect(addr, "farder-server").unwrap().await.unwrap();
            let (mut send, mut recv) = conn.accept_bi().await.unwrap();
            let ServerFrame::Challenge { nonce } = codec::decode(&read_frame(&mut recv).await.unwrap()).unwrap() else { panic!("no challenge") };
            let auth = ClientFrame::Authenticate { public_key: key.public_key(), signed_challenge: key.sign(&nonce), invite_code: invite.map(String::from), setup_token: None };
            write_frame(&mut send, &codec::encode(&auth).unwrap()).await;
            match codec::decode(&read_frame(&mut recv).await.ok_or("closed before a verdict")?).unwrap() {
                ServerFrame::Authenticated { .. } => {}
                ServerFrame::AuthError { reason } => return Err(reason),
                o => panic!("unexpected {o:?}"),
            }
            Ok(Client { _ep: ep, conn, send, recv, next_id: 1, events: vec![] })
        }

        /// Send a request and wait for its answer, keeping every event seen meanwhile.
        pub async fn ask(&mut self, body: ServerRequest) -> ServerResponse {
            let id = self.next_id;
            self.next_id += 1;
            write_frame(&mut self.send, &codec::encode(&ClientFrame::Request { id, body }).unwrap()).await;
            loop {
                let bytes = tokio::time::timeout(Duration::from_secs(10), read_frame(&mut self.recv)).await.expect("timed out waiting for an answer")
                    .expect("the connection closed while waiting for an answer");
                match codec::decode::<ServerFrame>(&bytes).unwrap() {
                    ServerFrame::Response { request_id, body } if request_id == id => return body,
                    ServerFrame::Event(e) => self.events.push(e),
                    _ => {}
                }
            }
        }

        /// Read until the SERVER closes the connection (or `secs` pass). Returns whether it closed.
        pub async fn read_until_closed(&mut self, secs: u64) -> bool {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
            loop {
                match tokio::time::timeout_at(deadline, read_frame(&mut self.recv)).await {
                    Err(_) => return false,
                    Ok(None) => return true,
                    Ok(Some(b)) => if let ServerFrame::Event(e) = codec::decode::<ServerFrame>(&b).unwrap() { self.events.push(e) },
                }
            }
        }

        /// Read events for up to `secs` or until `done` says so.
        pub async fn read_until(&mut self, secs: u64, done: impl Fn(&[ServerEvent]) -> bool) {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
            while !done(&self.events) {
                match tokio::time::timeout_at(deadline, read_frame(&mut self.recv)).await {
                    Ok(Some(b)) => if let ServerFrame::Event(e) = codec::decode::<ServerFrame>(&b).unwrap() { self.events.push(e) },
                    _ => return,
                }
            }
        }

        /// Whether the connection itself is closed (the server called `close`).
        pub fn connection_closed(&self) -> bool { self.conn.close_reason().is_some() }
    }

    pub async fn start(state: Arc<ServerState>) -> SocketAddr {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let certified = rcgen::generate_simple_self_signed(vec!["farder-server".to_string()]).unwrap();
        let cert = rustls::pki_types::CertificateDer::from(certified.cert.der().to_vec());
        let key = rustls::pki_types::PrivateKeyDer::try_from(certified.key_pair.serialize_der()).unwrap();
        let crypto = rustls::ServerConfig::builder().with_no_client_auth().with_single_cert(vec![cert], key).unwrap();
        let mut cfg = quinn::ServerConfig::with_crypto(Arc::new(quinn::crypto::rustls::QuicServerConfig::try_from(crypto).unwrap()));
        let mut t = quinn::TransportConfig::default();
        t.datagram_receive_buffer_size(Some(1 << 20));
        cfg.transport_config(Arc::new(t));
        let ep = Endpoint::server(cfg, "127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = ep.local_addr().unwrap();
        tokio::spawn(async move {
            while let Some(incoming) = ep.accept().await {
                let st = Arc::clone(&state);
                tokio::spawn(async move {
                    if let Ok(conn) = incoming.await { let _ = farder_server::connection::handle_connection(st, conn).await; }
                });
            }
        });
        addr
    }
}

use farder_protocol::codec;

#[tokio::test]
async fn over_real_connections_ending_a_session_tells_removes_and_closes_its_members() {
    // A server without a signed history (legacy mode), so a person who signs in with an invite code is
    // a member at once. (Joining through the signed history is the app step's flow: not exercised here.)
    let st = state();
    let (owner_key, friend_key) = (Keypair::generate(), Keypair::generate());
    let general = {
        let conn = st.db.lock().unwrap();
        members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
        members::register_member(&conn, &owner_key.public_key(), "Owner").unwrap();
        let eid: u64 = conn.query_row("SELECT id FROM roles WHERE name='@everyone'", [], |r| Ok(r.get::<_, i64>(0)? as u64)).unwrap();
        members::assign_role(&conn, &owner_key.public_key(), eid).unwrap();
        channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap()
    };
    *st.owner.write().await = Some(owner_key.public_key());
    let addr = wire::start(Arc::clone(&st)).await;
    let mut owner = wire::Client::connect(addr, &owner_key, None).await.expect("owner signs in");

    let ServerResponse::SessionCreated { session, code } = owner.ask(ServerRequest::CreateSession {
        name: "friday".into(), end_mode: SessionEndMode::Manual, duration_secs: None, allow_sharing: true, max_uses: None,
    }).await else { panic!("create") };

    // A friend signs in with the code, works inside the session, and is held out of everything else.
    let mut friend = wire::Client::connect(addr, &friend_key, Some(&code)).await.expect("friend joins with the code");
    assert!(matches!(friend.ask(ServerRequest::NegotiateProtocol { client_version: 2 }).await, ServerResponse::ProtocolVersion { .. }));
    let sub = friend.ask(ServerRequest::Subscribe { channel_ids: vec![general, session.channel_id] }).await;
    assert!(matches!(sub, ServerResponse::Ok), "{sub:?}");
    assert!(matches!(friend.ask(ServerRequest::SendMessage { channel_id: session.channel_id, content: "hello".into(), reply_to: None, attachment_ids: vec![] }).await, ServerResponse::MessageSent { .. }));
    assert!(is_err(&friend.ask(ServerRequest::FetchHistory { channel_id: general, before_id: None, limit: 10 }).await));
    assert!(is_err(&friend.ask(ServerRequest::OpenDm { target_key: owner_key.public_key() }).await));
    assert!(matches!(friend.ask(ServerRequest::JoinChannelMedia { channel_id: session.channel_id }).await, ServerResponse::Ok));
    assert!(matches!(owner.ask(ServerRequest::JoinChannelMedia { channel_id: session.channel_id }).await, ServerResponse::Ok));
    // The subscription list was cut down: a post in general never reaches the friend.
    assert!(matches!(owner.ask(ServerRequest::SendMessage { channel_id: general, content: "private to members".into(), reply_to: None, attachment_ids: vec![] }).await, ServerResponse::MessageSent { .. }));

    // The owner ends it.
    assert!(matches!(owner.ask(ServerRequest::EndSession { session_id: session.id }).await, ServerResponse::Ok));

    // OBSERVED on the friend's connection: told, and then the SERVER closes it.
    assert!(friend.read_until_closed(10).await, "the server must close the member's connection");
    assert!(friend.events.iter().any(|e| matches!(e, ServerEvent::SessionEnded { session_id } if *session_id == session.id)), "told: {:?}", friend.events);
    assert!(!friend.events.iter().any(|e| matches!(e, ServerEvent::NewMessage { message } if message.content.contains("private"))), "nothing from other channels reached them");
    // Observed on the owner's connection: the friend left the voice roster.
    owner.read_until(10, |evs| evs.iter().any(|e| matches!(e, ServerEvent::MediaLeft { public_key, .. } if *public_key == friend_key.public_key()))).await;
    assert!(owner.events.iter().any(|e| matches!(e, ServerEvent::MediaLeft { channel_id, public_key } if *channel_id == session.channel_id && *public_key == friend_key.public_key())), "{:?}", owner.events);
    {
        let conn = st.db.lock().unwrap();
        assert!(channels::get_voice_participants(&conn, session.channel_id).unwrap().iter().all(|(pk, _)| *pk != friend_key.public_key()));
        assert!(channels::get_channel(&conn, session.channel_id).unwrap().is_none(), "the channel is gone");
    }

    // Signing in again is refused with the plain reason, with or without the (revoked) code.
    assert_eq!(wire::Client::connect(addr, &friend_key, None).await.err().unwrap(), ENDED);
    assert_eq!(wire::Client::connect(addr, &friend_key, Some(&code)).await.err().unwrap(), ENDED);
    // A stranger cannot use the code any more.
    assert!(wire::Client::connect(addr, &Keypair::generate(), Some(&code)).await.err().unwrap().contains("invalid invite"));

    // A NORMAL invite brings the same person back as an ordinary member.
    let ServerResponse::InviteCreated { code: normal } = owner.ask(ServerRequest::CreateInvite { max_uses: None, expires_in_secs: None, target_channel: None }).await else { panic!() };
    let mut back = wire::Client::connect(addr, &friend_key, Some(&normal)).await.expect("a normal invite lets them back in");
    assert!(matches!(back.ask(ServerRequest::FetchHistory { channel_id: general, before_id: None, limit: 10 }).await, ServerResponse::History { .. }), "an ordinary member again");
    let _ = back.connection_closed();
}

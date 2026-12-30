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

/// What the app shows: the member list marks a temporary member (the clock badge, Keep), and the session's link
/// goes to its creator always, and to the people in it only when friends may bring friends.
#[test]
fn the_member_list_marks_temporary_members_and_the_link_goes_only_where_it_should() {
    let w = world();
    let plain = add_member(&w.conn, "Regular");
    for sharing in [false, true] {
        let (s, code) = w.session(SessionEndMode::Manual, sharing, Some(3));
        let guest = w.join(&code).expect("joins with the session link");
        let ServerResponse::Members { members } = ask(&w.conn, &w.st, &w.owner, true, ServerRequest::GetMembers) else { panic!() };
        let mark = |pk: &PublicKey| members.iter().find(|m| &m.public_key == pk).map(|m| m.session_id);
        assert_eq!(mark(&guest), Some(Some(s.id)), "the temporary member is marked with its session");
        assert_eq!(mark(&plain), Some(None), "an ordinary member is not");
        let code_for = |who: &PublicKey, owner: bool| match ask(&w.conn, &w.st, who, owner, ServerRequest::ListSessions) {
            ServerResponse::Sessions { sessions } => sessions.into_iter().find(|x| x.id == s.id).and_then(|x| x.invite_code),
            o => panic!("list: {o:?}"),
        };
        assert_eq!(code_for(&w.owner, true).as_deref(), Some(code.as_str()), "the creator always gets the link");
        let for_guest = code_for(&guest, false);
        if sharing { assert_eq!(for_guest.as_deref(), Some(code.as_str()), "friends may bring friends: the guest gets it"); }
        else { assert_eq!(for_guest, None, "sharing off: the guest does not get the link"); }
        assert!(matches!(ask(&w.conn, &w.st, &w.owner, true, ServerRequest::EndSession { session_id: s.id }), ServerResponse::Ok));
        let ServerResponse::Members { members } = ask(&w.conn, &w.st, &w.owner, true, ServerRequest::GetMembers) else { panic!() };
        assert!(members.iter().all(|m| m.session_id.is_none()), "after the end nobody is marked as in an open session");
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
        ("deleted channels", g(ServerRequest::GetDeletedChannels)),
        ("bring a channel back", g(ServerRequest::RestoreChannel { channel_id: w.general })),
        ("what someone else says about themselves", g(ServerRequest::GetAbout { member_key: other.clone() })),
        ("member profile of someone else", g(ServerRequest::GetMemberProfile { member_key: other.clone() })),
        ("open a DM", g(ServerRequest::OpenDm { target_key: other.clone() })),
        ("list DMs", g(ServerRequest::ListDms)),
        ("make a group chat", g(ServerRequest::CreateGroup { name: "x".into(), members: vec![other.clone()] })),
        ("list group chats", g(ServerRequest::ListGroups)),
        ("search", g(ServerRequest::Search { query: "hi".into(), channel_id: None, limit: 10 })),
        ("search in the session channel", g(ServerRequest::Search { query: "hi".into(), channel_id: Some(s.channel_id), limit: 10 })),
        ("create invite", g(ServerRequest::CreateInvite { max_uses: None, expires_in_secs: None, target_channel: None })),
        // Step 2: their OWN session's invite resolves (to join the signed history); any other does not.
        ("resolve another invite", g(ServerRequest::ResolveInvite { code: "not-this-sessions-code".into() })),
        ("create session", g(ServerRequest::CreateSession { name: "x".into(), end_mode: SessionEndMode::Manual, duration_secs: None, allow_sharing: true, max_uses: None })),
        ("end session", g(ServerRequest::EndSession { session_id: s.id })),
        ("settings: activity logging", g(ServerRequest::SetActivityLogging { enabled: true, retention_days: 30 })),
        ("settings: guest links", g(ServerRequest::SetGuestLinks { enabled: true })),
        ("create channel", g(ServerRequest::CreateChannel { name: "mine".into(), channel_type: ChannelType::Text, category_id: None, position: None })),
        ("create role", g(ServerRequest::CreateRole { name: "r".into(), permissions: 0, color: None, position: None, hoist: None })),
        ("kick", g(ServerRequest::KickMember { member_key: other.clone() })),
        ("fetch the whole log", g(ServerRequest::FetchLog { after: 0, limit: 10 })),
        ("fetch a url", g(ServerRequest::FetchUrl { url: "http://example.invalid/".into(), channel_id: s.channel_id })),
        ("update presence", g(ServerRequest::UpdatePresence { presence: None, availability: None })),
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
            Self::connect_naming(addr, key, invite, None).await
        }
        /// The same, but the login names another server's certificate.
        pub async fn connect_naming(addr: SocketAddr, key: &Keypair, invite: Option<&str>, other: Option<farder_tls::Fingerprint>) -> Result<Client, String> {
            let _ = rustls::crypto::ring::default_provider().install_default();
            let crypto = rustls::ClientConfig::builder().dangerous().with_custom_certificate_verifier(Arc::new(SkipVerify)).with_no_client_auth();
            let cfg = quinn::ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(crypto).unwrap()));
            let mut ep = Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
            ep.set_default_client_config(cfg);
            let conn = ep.connect(addr, "farder-server").unwrap().await.unwrap();
            let (mut send, mut recv) = conn.accept_bi().await.unwrap();
            let ServerFrame::Challenge { nonce } = codec::decode(&read_frame(&mut recv).await.unwrap()).unwrap() else { panic!("no challenge") };
            let auth = ClientFrame::Authenticate { public_key: key.public_key(), signed_challenge: farder_crypto::login::LoginTo::Direct(other.unwrap_or(farder_tls::peer_fingerprint(&conn).unwrap())).sign(key, &nonce), invite_code: invite.map(String::from), setup_token: None };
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

        /// The first `cut` bytes of a request on the wire, and the rest for [`Client::send_rest`].
        pub async fn send_start(&mut self, body: ServerRequest, cut: usize) -> Vec<u8> {
            let data = codec::encode(&ClientFrame::Request { id: 0, body }).unwrap();
            let mut all = (data.len() as u32).to_be_bytes().to_vec();
            all.extend(data);
            let rest = all.split_off(cut);
            self.send.write_all(&all).await.unwrap();
            rest
        }
        pub async fn send_rest(&mut self, rest: &[u8]) { self.send.write_all(rest).await.unwrap(); }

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
        let cert_fp = farder_tls::fingerprint(&cert);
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
                    if let Ok(conn) = incoming.await { let _ = farder_server::connection::handle_connection(st, conn, cert_fp).await; }
                });
            }
        });
        addr
    }
}

use farder_protocol::codec;

/// An event for somebody whose request is only half in: the server goes on reading where it was. It used to start over in the
/// middle of the request, take what came next for the length of another one, and end the connection.
#[tokio::test]
async fn an_event_in_the_middle_of_a_request_does_not_end_the_connection() {
    let st = state();
    let (one, two) = (Keypair::generate(), Keypair::generate());
    let general = {
        let conn = st.db.lock().unwrap();
        members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
        let eid: u64 = conn.query_row("SELECT id FROM roles WHERE name='@everyone'", [], |r| Ok(r.get::<_, i64>(0)? as u64)).unwrap();
        for k in [&one, &two] {
            members::register_member(&conn, &k.public_key(), "Somebody").unwrap();
            members::assign_role(&conn, &k.public_key(), eid).unwrap();
        }
        channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap()
    };
    let addr = wire::start(Arc::clone(&st)).await;
    let (mut a, mut b) = (wire::Client::connect(addr, &one, None).await.unwrap(), wire::Client::connect(addr, &two, None).await.unwrap());
    assert!(matches!(a.ask(ServerRequest::Subscribe { channel_ids: vec![general] }).await, ServerResponse::Ok));
    let say = |text: String| ServerRequest::SendMessage { channel_id: general, content: text, reply_to: None, attachment_ids: vec![] };
    // Broken off in the length, right after it, and in the request itself.
    for cut in [2, 4, 9] {
        let rest = a.send_start(say(format!("from a, cut at {cut}")), cut).await;
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        assert!(matches!(b.ask(say(format!("from b, {cut}"))).await, ServerResponse::MessageSent { .. }));
        let is = |e: &ServerEvent, text: &str| matches!(e, ServerEvent::NewMessage { message } if message.content == text);
        a.read_until(5, |evs| evs.iter().any(|e| is(e, &format!("from b, {cut}")))).await;
        assert!(a.events.iter().any(|e| is(e, &format!("from b, {cut}"))), "the event itself arrives");
        a.send_rest(&rest).await;
        a.read_until(5, |evs| evs.iter().any(|e| is(e, &format!("from a, cut at {cut}")))).await;
        assert!(!a.connection_closed(), "cut at {cut}: the server ended the connection");
        assert!(a.events.iter().any(|e| is(e, &format!("from a, cut at {cut}"))), "cut at {cut}: the request was carried out");
    }
}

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
    // The server's own bots are members whose keys are in its database, and so in every copy of it.
    let bot = { let conn = st.db.lock().unwrap(); let pk = farder_server::bots::get_or_create_system_identity(&conn).unwrap(); farder_server::bots::get_bot_secret(&conn, &pk).unwrap().unwrap() };
    assert!(wire::Client::connect(addr, &Keypair::from_signing_key_bytes(&bot), None).await.err().unwrap().contains("own bots"));
    // A login that names another server's certificate (somebody passing the owner's answer on) gets in nowhere.
    assert!(wire::Client::connect_naming(addr, &owner_key, None, Some([8; 32])).await.err().unwrap().contains("signature"));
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

// ===========================================================================
// Step 2: the sweeper, ExtendSession, joining a server that has a signed history.
// ===========================================================================

use farder_crypto::event_log::{invite_code_hash, DeviceCert, Event, EventPayload, Genesis};
use farder_server::sessions::SweepClock;
use std::time::Duration;

fn t() -> u64 { db::now() }
fn fast(empty_after_secs: u64) -> SweepClock { SweepClock { every: Duration::from_millis(100), empty_after: Duration::from_secs(empty_after_secs) } }

/// A server state whose own database is the one the sweeper looks at, with an owner and `general`.
fn swept_state() -> (Arc<ServerState>, PublicKey) {
    let st = state();
    let conn = st.db.lock().unwrap();
    members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
    let owner = add_member(&conn, "Owner");
    channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
    drop(conn);
    (st, owner)
}

fn make(st: &Arc<ServerState>, owner: &PublicKey, mode: SessionEndMode) -> (SessionInfo, String) {
    let conn = st.db.lock().unwrap();
    match ask(&conn, st, owner, true, ServerRequest::CreateSession { name: "night".into(), end_mode: mode, duration_secs: Some(3600), allow_sharing: true, max_uses: None }) {
        ServerResponse::SessionCreated { session, code } => (session, code),
        o => panic!("create failed: {o:?}"),
    }
}

fn join_with(st: &Arc<ServerState>, code: &str) -> PublicKey {
    let pk = Keypair::generate().public_key();
    let conn = st.db.lock().unwrap();
    auth::authenticate_new_member(&conn, &pk, "Friend", Some(code), None, None).unwrap().expect("joins");
    pk
}

fn is_open(st: &Arc<ServerState>, id: u64) -> bool { sessions::get(&st.db.lock().unwrap(), id).unwrap().unwrap().is_open() }
fn ends_at(st: &Arc<ServerState>, id: u64) -> u64 { sessions::get(&st.db.lock().unwrap(), id).unwrap().unwrap().ends_at.unwrap() }
fn set_ends_at(st: &Arc<ServerState>, id: u64, at: u64) {
    st.db.lock().unwrap().execute("UPDATE sessions SET ends_at = ?2 WHERE id = ?1", rusqlite::params![id as i64, at as i64]).unwrap();
}
fn extend(st: &Arc<ServerState>, who: &PublicKey, owner: bool, id: u64) -> ServerResponse {
    ask(&st.db.lock().unwrap(), st, who, owner, ServerRequest::ExtendSession { session_id: id })
}

#[tokio::test]
async fn a_timed_session_ends_by_itself_and_extend_moves_the_end_for_members_and_the_creator_only() {
    let (st, owner) = swept_state();
    let (a, code_a) = make(&st, &owner, SessionEndMode::Timed);
    let (b, code_b) = make(&st, &owner, SessionEndMode::Timed);
    let (c, _) = make(&st, &owner, SessionEndMode::Timed);
    let (friend_a, friend_b) = (join_with(&st, &code_a), join_with(&st, &code_b));
    for s in [&a, &b, &c] { set_ends_at(&st, s.id, t() + 2); }

    // A temporary member of A adds time: end = max(now, end) + 10 min.
    let before = t();
    assert!(matches!(extend(&st, &friend_a, false, a.id), ServerResponse::Ok));
    assert!(ends_at(&st, a.id) >= before + 2 + 600 - 1 && ends_at(&st, a.id) <= t() + 2 + 600, "moved by ten minutes: {}", ends_at(&st, a.id) - before);
    // The creator (here also the owner) can too.
    assert!(matches!(extend(&st, &owner, true, b.id), ServerResponse::Ok));
    assert!(ends_at(&st, b.id) >= before + 600);
    // A temporary member of ANOTHER session is refused, and nothing moved.
    let end_c = ends_at(&st, c.id);
    let r = extend(&st, &friend_b, false, c.id);
    assert_eq!(reason(&r), "not available in a temporary session");
    assert_eq!(ends_at(&st, c.id), end_c);
    let r = extend(&st, &friend_b, false, a.id);
    assert_eq!(reason(&r), "not available in a temporary session");
    // The cap: never more than 24 h from now.
    set_ends_at(&st, b.id, t() + 23 * 3600 + 3400);
    assert!(matches!(extend(&st, &owner, true, b.id), ServerResponse::Ok));
    assert!(ends_at(&st, b.id) <= t() + 24 * 3600 && ends_at(&st, b.id) >= t() + 24 * 3600 - 2, "capped at 24 h from now");
    // An end time already past counts from now.
    set_ends_at(&st, b.id, t() - 5000);
    assert!(matches!(extend(&st, &owner, true, b.id), ServerResponse::Ok));
    assert!(ends_at(&st, b.id) >= t() + 599 && ends_at(&st, b.id) <= t() + 601);
    // The members hear about it.
    let ev = {
        let conn = st.db.lock().unwrap();
        handlers::handle_request(&conn, &friend_a, false, ServerRequest::ExtendSession { session_id: a.id }, "", &st).unwrap().events
    };
    assert!(ev.iter().any(|e| matches!(&e.event, ServerEvent::SessionUpdated { session } if session.id == a.id)
        && matches!(&e.target, farder_server::events::EventTarget::Members(m) if m.contains(&friend_a) && m.contains(&owner))), "{ev:?}");

    // The sweeper ends C (not extended) after its time, and leaves the extended A and B open.
    let _sweeper = sessions::spawn_sweeper(Arc::clone(&st), fast(120));
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(is_open(&st, c.id), "not before its time");
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert!(!is_open(&st, c.id), "ended by itself after its time");
    assert!(is_open(&st, a.id) && is_open(&st, b.id), "extended sessions stay open");
}

#[test]
fn the_seven_day_cap_ends_every_mode_and_manual_is_otherwise_never_swept() {
    let (st, owner) = swept_state();
    let (m, _) = make(&st, &owner, SessionEndMode::Manual);
    let (e, _) = make(&st, &owner, SessionEndMode::Empty);
    let conn = st.db.lock().unwrap();
    assert!(sessions::sweep(&conn, t() + 6 * 24 * 3600, 120).unwrap().is_empty(), "nothing is due before 7 days");
    let ended = sessions::sweep(&conn, t() + 7 * 24 * 3600 + 5, 120).unwrap();
    assert_eq!(ended.len(), 2);
    assert!(ended.iter().any(|x| x.session.id == m.id) && ended.iter().any(|x| x.session.id == e.id));
}

#[tokio::test]
async fn an_empty_session_ends_two_minutes_after_the_last_person_left_not_before_and_never_if_nobody_came() {
    let (st, owner) = swept_state();
    let (used, code) = make(&st, &owner, SessionEndMode::Empty);
    let (never, _) = make(&st, &owner, SessionEndMode::Empty);
    let (manual, _) = make(&st, &owner, SessionEndMode::Manual);
    assert!(is_err(&extend(&st, &owner, true, manual.id)), "only a timed session can be extended");
    let friend = join_with(&st, &code);
    let _sweeper = sessions::spawn_sweeper(Arc::clone(&st), fast(2));

    // Nobody in the channel yet: the clock does not run.
    tokio::time::sleep(Duration::from_millis(2600)).await;
    assert!(is_open(&st, used.id) && is_open(&st, never.id), "an unused session does not end by itself");
    // Someone joins and stays: still open well past the wait.
    channels::join_voice(&st.db.lock().unwrap(), used.channel_id, &friend).unwrap();
    tokio::time::sleep(Duration::from_millis(2600)).await;
    assert!(is_open(&st, used.id), "occupied: open");
    // They leave. Not before the wait...
    channels::leave_voice(&st.db.lock().unwrap(), used.channel_id, &friend).unwrap();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(is_open(&st, used.id), "not before the wait is over");
    // ...and after it.
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert!(!is_open(&st, used.id), "ended after the wait");
    assert!(is_open(&st, never.id), "a session nobody ever joined stays open");
    assert!(is_open(&st, manual.id), "a manual session is never ended by the sweeper, even when its channel was used and left");
}

#[tokio::test]
async fn after_a_restart_an_empty_session_gets_its_wait_again() {
    let (st, owner) = swept_state();
    let (s, code) = make(&st, &owner, SessionEndMode::Empty);
    let friend = join_with(&st, &code);
    // Someone was in, and it has been empty "for ages" by the stored clock.
    {
        let conn = st.db.lock().unwrap();
        channels::join_voice(&conn, s.channel_id, &friend).unwrap();
        assert!(sessions::sweep(&conn, t(), 2).unwrap().is_empty());
        channels::leave_voice(&conn, s.channel_id, &friend).unwrap();
        conn.execute("UPDATE sessions SET empty_since = ?2 WHERE id = ?1", rusqlite::params![s.id as i64, t() as i64 - 1000]).unwrap();
    }
    // The server "restarts": a sweeper starts. The old clock must not count.
    let _sweeper = sessions::spawn_sweeper(Arc::clone(&st), fast(2));
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(is_open(&st, s.id), "the grace period: the clock started again at the restart");
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert!(!is_open(&st, s.id), "and it still ends once the wait after the restart has passed");
}

#[tokio::test]
async fn a_read_only_server_never_sweeps_and_a_promoted_one_does() {
    use std::sync::atomic::Ordering;
    let owner_kp = Keypair::generate();
    let genesis = Genesis { version: 1, name: "t".into(), owner: owner_kp.public_key(), created_at: 1, nonce: [0u8; 16] };
    let host = [5u8; 32];
    let (st, owner) = swept_state();
    let (s, _) = make(&st, &owner, SessionEndMode::Timed);
    set_ends_at(&st, s.id, t() + 1);
    st.read_only.store(true, Ordering::SeqCst);
    *st.host_identity.lock().unwrap() = Some(host);
    *st.log_state.lock().unwrap() = Some(farder_crypto::event_log_state::LogState::from_genesis(&genesis));
    *st.on_promoted.lock().unwrap() = Some(farder_server::promotion::promoted_hook(&st, 3600, None, fast(120)));

    // Read-only: even a sweeper someone starts by mistake stands still, and nothing else runs it.
    let stray = sessions::spawn_sweeper(Arc::clone(&st), fast(120));
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert!(is_open(&st, s.id), "a read-only copy never ends a session");
    stray.abort();

    // Promotion starts it (through the real `promote`).
    let scratch = db::open_in_memory().unwrap();
    let term = farder_crypto::host_term::HostTerm::sign(&owner_kp, genesis.server_id(), 1, host, vec![], farder_server::promotion::log_head(&scratch).unwrap(), 1);
    farder_server::promotion::promote(&scratch, &st, term).unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!is_open(&st, s.id), "after promotion the sweeper ends it");
}

// --- Joining a server with a signed history -------------------------------------------------------

#[test]
fn on_a_server_with_a_signed_history_a_session_guest_joins_it_posts_in_the_session_channel_only_and_is_refused_after_the_end() {
    let owner_kp = Keypair::generate();
    let owner_dev = Keypair::generate();
    let genesis = Genesis { version: 1, name: "t".into(), owner: owner_kp.public_key(), created_at: 1, nonce: [0u8; 16] };
    let sid = genesis.server_id();
    let st = state();
    let conn = st.db.lock().unwrap();
    members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
    let owner = owner_kp.public_key();
    members::register_member(&conn, &owner, "Owner").unwrap();
    let eid: u64 = conn.query_row("SELECT id FROM roles WHERE name='@everyone'", [], |r| Ok(r.get::<_, i64>(0)? as u64)).unwrap();
    members::assign_role(&conn, &owner, eid).unwrap();
    let general = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
    farder_server::event_ingest::save_genesis(&conn, &genesis).unwrap();
    *st.log_state.lock().unwrap() = Some(farder_crypto::event_log_state::LogState::from_genesis(&genesis));
    let now = t();
    let submit = |who: &PublicKey, is_owner: bool, ev: &Event| ask(&conn, &st, who, is_owner, ServerRequest::SubmitEvent { event: ev.clone() });
    let accepted = |r: &ServerResponse| matches!(r, ServerResponse::EventAccepted { .. });

    // The owner authorizes a device and starts a session; the creator's app would sign the invite's record.
    let da = Event::next(&owner_dev, owner.clone(), sid.clone(), None, 0, now, EventPayload::DeviceAuthorized { cert: DeviceCert::create(&owner_kp, &owner_dev.public_key(), now) });
    assert!(accepted(&submit(&owner, true, &da)));
    let ServerResponse::SessionCreated { session, code } = ask(&conn, &st, &owner, true, ServerRequest::CreateSession {
        name: "friday".into(), end_mode: SessionEndMode::Manual, duration_secs: None, allow_sharing: true, max_uses: None,
    }) else { panic!("create") };
    let inv = Event::next(&owner_dev, owner.clone(), sid.clone(), Some(&da), da.core.lamport, now, EventPayload::InviteCreated { code_hash: invite_code_hash(&code), max_uses: 5, expires_at: now + 3600, requires_approval: false });
    assert!(accepted(&submit(&owner, true, &inv)));
    // An ordinary invite exists in the history too (the friend must not be able to use it).
    let ServerResponse::InviteCreated { code: other_code } = ask(&conn, &st, &owner, true, ServerRequest::CreateInvite { max_uses: None, expires_in_secs: None, target_channel: None }) else { panic!() };
    let other_inv = Event::next(&owner_dev, owner.clone(), sid.clone(), Some(&inv), inv.core.lamport, now, EventPayload::InviteCreated { code_hash: invite_code_hash(&other_code), max_uses: 5, expires_at: now + 3600, requires_approval: false });
    assert!(accepted(&submit(&owner, true, &other_inv)));

    // The friend signs in with the session invite (marked), then joins the signed history.
    let (friend_kp, friend_dev) = (Keypair::generate(), Keypair::generate());
    let friend = friend_kp.public_key();
    auth::authenticate_new_member(&conn, &friend, "Friend", Some(&code), None, None).unwrap().expect("signs in");
    let ServerResponse::InviteResolved { invite_event: Some(h) } = ask(&conn, &st, &friend, false, ServerRequest::ResolveInvite { code: code.clone() }) else { panic!("the session invite resolves") };
    assert_eq!(h, inv.hash());
    // ...but not someone else's invite, or a made-up one.
    assert_eq!(reason(&ask(&conn, &st, &friend, false, ServerRequest::ResolveInvite { code: other_code.clone() })), "not available in a temporary session");
    assert_eq!(reason(&ask(&conn, &st, &friend, false, ServerRequest::ResolveInvite { code: "nonsense".into() })), "not available in a temporary session");
    let fda = Event::next(&friend_dev, friend.clone(), sid.clone(), None, 0, now + 1, EventPayload::DeviceAuthorized { cert: DeviceCert::create(&friend_kp, &friend_dev.public_key(), now + 1) });
    assert!(accepted(&submit(&friend, false, &fda)), "the guard accepts the session member's DeviceAuthorized");
    let joined = Event::next(&friend_dev, friend.clone(), sid.clone(), Some(&fda), fda.core.lamport, now + 1, EventPayload::MemberJoined { member: friend.clone(), invite: h.clone() });
    let r = submit(&friend, false, &joined);
    assert!(accepted(&r), "the guard accepts the session member's MemberJoined: {r:?}");
    assert!(st.log_state.lock().unwrap().as_ref().unwrap().is_member(&friend), "they are in the signed history");

    // They post in the session channel, and are refused in another channel.
    let post = |ch: u64, prev: &Event, n: &str| Event::next(&friend_dev, friend.clone(), sid.clone(), Some(prev), prev.core.lamport, now + 2, EventPayload::MessagePosted { channel_id: ch, content: n.into(), reply_to: None, attachments: vec![] });
    let m1 = post(session.channel_id, &joined, "hello session");
    let r = submit(&friend, false, &m1);
    assert!(accepted(&r), "a post in the session channel is accepted: {r:?}");
    let m2 = post(general, &m1, "hello general");
    assert_eq!(reason(&submit(&friend, false, &m2)), "not available in a temporary session");
    // Nor can they sign anything but joining and posting (here: another invite).
    let sneaky = Event::next(&friend_dev, friend.clone(), sid.clone(), Some(&m1), m1.core.lamport, now + 2, EventPayload::InviteCreated { code_hash: invite_code_hash("x"), max_uses: 9, expires_at: now + 3600, requires_approval: false });
    assert_eq!(reason(&submit(&friend, false, &sneaky)), "temporary members can only join and post messages");

    // The session ends: refused from then on, though the signed history still lists them.
    assert!(matches!(ask(&conn, &st, &owner, true, ServerRequest::EndSession { session_id: session.id }), ServerResponse::Ok));
    assert!(st.log_state.lock().unwrap().as_ref().unwrap().is_member(&friend), "the history cannot remove them");
    let m3 = post(session.channel_id, &m1, "after the end");
    assert_eq!(reason(&submit(&friend, false, &m3)), ENDED);
    assert_eq!(reason(&ask(&conn, &st, &friend, false, ServerRequest::ResolveInvite { code })), ENDED);
}

/// `misuse.rs`: after enough stopped messages the server gives a timeout; not to who moderates, and only once it is switched on.
#[test]
fn who_keeps_writing_what_the_filter_stops_gets_a_timeout() {
    let (conn, st) = (make_db(permissions::DEFAULT_EVERYONE), state());
    let (owner, bad, helper) = (add_member(&conn, "Owner"), add_member(&conn, "Bad"), add_member(&conn, "Helper"));
    *st.owner.try_write().unwrap() = Some(owner.clone());
    let general = channels::create_channel(&conn, "general", ChannelType::Text, None, 0).unwrap();
    let role = members::create_role(&conn, "Mods", permissions::DEFAULT_EVERYONE | permissions::TIMEOUT_MEMBERS, None, 1, false, false).unwrap();
    members::assign_role(&conn, &helper, role).unwrap();
    let filter = WordFilter { words: vec!["badger".into()], ..Default::default() };
    assert!(!is_err(&ask(&conn, &st, &owner, true, ServerRequest::SetWordFilter { filter })));
    let write = |who: &PublicKey, text: &str| handlers::handle_request(&conn, who, *who == owner, ServerRequest::SendMessage { channel_id: general, content: text.into(), reply_to: None, attachment_ids: vec![] }, "", &st).unwrap();
    let hit = |r: &handlers::HandleResult| r.events.iter().find_map(|e| match &e.event { ServerEvent::MemberTimeoutChanged { public_key, until_ms: Some(_), .. } => Some(public_key.clone()), _ => None });

    for _ in 0..9 { let r = write(&bad, "a badger"); assert!(is_err(&r.response) && hit(&r).is_none(), "off until somebody sets it"); }
    assert!(is_err(&ask(&conn, &st, &bad, false, ServerRequest::SetHelper { change: HelperChange::Misuse { most: 0, minutes: 5, timeout_minutes: 5 } })));
    assert!(is_err(&ask(&conn, &st, &bad, false, ServerRequest::SetHelper { change: HelperChange::Counting { channel: Some(general), start_again: true } })));
    assert!(is_err(&ask(&conn, &st, &owner, true, ServerRequest::SetHelper { change: HelperChange::Misuse { most: 1, minutes: 5, timeout_minutes: 5 } })));
    assert!(!is_err(&ask(&conn, &st, &owner, true, ServerRequest::SetHelper { change: HelperChange::Misuse { most: 3, minutes: 5, timeout_minutes: 60 } })));

    for who in [&helper, &owner] { for _ in 0..5 { assert!(hit(&write(who, "a badger")).is_none()); } }
    assert!(hit(&write(&bad, "a badger")).is_none() && hit(&write(&bad, "a badger")).is_none());
    assert!(!is_err(&write(&bad, "a fox").response), "what is allowed still goes");
    let last = write(&bad, "a badger");
    assert!(reason(&last.response).contains("not allowed"));
    assert_eq!(hit(&last), Some(bad.clone()));
    assert!(is_err(&write(&bad, "a fox").response), "and now nothing goes");
    assert!(members::is_timed_out(&conn, &helper, 0).unwrap().is_none());
    let rows = farder_server::audit::list(&conn, None, 50).unwrap();
    assert_eq!(rows.iter().filter(|e| e.action == "auto_timeout").count(), 1);
}

/// `crowd.rs`: at a real door. The invite is not used up by those who are sent away.
#[tokio::test]
async fn over_real_connections_too_many_newcomers_wait_and_come_in_later_with_the_same_invite() {
    let st = state();
    let owner_key = Keypair::generate();
    let code = {
        let conn = st.db.lock().unwrap();
        members::create_role(&conn, "@everyone", permissions::DEFAULT_EVERYONE, None, 0, true, false).unwrap();
        members::register_member(&conn, &owner_key.public_key(), "Owner").unwrap();
        conn.execute("UPDATE members SET joined_at = 0", []).unwrap();
        invites::create_invite(&conn, &owner_key.public_key(), Some(3), None, None).unwrap()
    };
    *st.owner.write().await = Some(owner_key.public_key());
    let addr = wire::start(Arc::clone(&st)).await;
    let mut owner = wire::Client::connect(addr, &owner_key, None).await.expect("owner signs in");
    let set = |change| ServerRequest::SetHelper { change };
    assert!(matches!(owner.ask(set(HelperChange::Crowd { most: 2, minutes: 5, close_minutes: 30 })).await, ServerResponse::Helpers { helpers } if helpers.crowd.most == 2));
    let people: Vec<Keypair> = (0..3).map(|_| Keypair::generate()).collect();
    for p in &people[..2] { wire::Client::connect(addr, p, Some(&code)).await.expect("two may come"); }
    let no = wire::Client::connect(addr, &people[2], Some(&code)).await.err().expect("the third waits");
    assert!(no.contains("nobody new") && no.contains("30 minutes"), "{no}");
    wire::Client::connect(addr, &people[0], None).await.expect("who is in stays in, and comes back");
    assert!(matches!(owner.ask(set(HelperChange::Door { closed_minutes: 0 })).await, ServerResponse::Helpers { .. }));
    wire::Client::connect(addr, &people[2], Some(&code)).await.expect("the same invite, once it is open");
}

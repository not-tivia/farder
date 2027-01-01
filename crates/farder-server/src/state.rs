use crate::db;
use crate::lines::{LineId, Lines};
use crate::media_stream;
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{Presence, ServerEvent};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, RwLock as StdRwLock};
use tokio::sync::{mpsc, RwLock};

/// Where a member's voice datagrams are sent. Direct clients have their own
/// QUIC connection; relayed clients share the server's single relay connection
/// and are addressed by their relay-assigned routing handle (Phase 5b).
pub enum VoiceSink {
    Direct(quinn::Connection),
    Relayed { relay: quinn::Connection, handle: u32 },
}

impl VoiceSink {
    /// Waits so much already that more pictures would hold up the voices?
    pub fn is_behind(&self) -> bool {
        match self { VoiceSink::Direct(c) | VoiceSink::Relayed { relay: c, .. } => farder_tls::waiting(c) > farder_tls::PICTURES_WAIT }
    }

    pub fn send_datagram(&self, frame: bytes::Bytes) -> Result<(), quinn::SendDatagramError> {
        match self {
            VoiceSink::Direct(c) => c.send_datagram(frame),
            VoiceSink::Relayed { relay, handle } => {
                let mut tagged = Vec::with_capacity(4 + frame.len());
                tagged.extend_from_slice(&handle.to_be_bytes());
                tagged.extend_from_slice(&frame);
                relay.send_datagram(tagged.into())
            }
        }
    }
}

pub struct RateLimiter {
    pub users: Mutex<HashMap<[u8; 32], VecDeque<u64>>>,
    pub max_per_window: usize,
    pub window_secs: u64,
}

impl RateLimiter {
    pub fn new(max_per_window: usize, window_secs: u64) -> Self {
        Self {
            users: Mutex::new(HashMap::new()),
            max_per_window,
            window_secs,
        }
    }

    /// Returns true if allowed; false if over the limit. Records the timestamp on success.
    pub fn allow(&self, user: &[u8; 32]) -> bool {
        let now = crate::db::now();
        let mut users = self.users.lock().unwrap();
        let queue = users.entry(*user).or_default();
        while let Some(&front) = queue.front() {
            if now.saturating_sub(front) >= self.window_secs {
                queue.pop_front();
            } else {
                break;
            }
        }
        if queue.len() >= self.max_per_window {
            return false;
        }
        queue.push_back(now);
        true
    }
}

pub struct SessionInfo {
    pub public_key: PublicKey,
    pub is_owner: bool,
    pub expires_at: u64,
}

pub type EventSender = mpsc::Sender<ServerEvent>;

/// One open connection.
pub struct Client {
    pub member: [u8; 32],
    pub sender: EventSender,
}

pub struct ServerState {
    pub db: Mutex<Connection>,
    pub sessions: RwLock<HashMap<[u8; 32], SessionInfo>>,
    /// Every open connection and whose it is: one person may have several (`lines.rs`).
    pub clients: RwLock<HashMap<LineId, Client>>,
    /// The lines of each person, for the request handlers: they are not async. Changed only while `clients` is locked for writing.
    pub lines: StdRwLock<Lines>,
    /// Where each line's sound goes.
    pub voice_connections: RwLock<HashMap<LineId, VoiceSink>>,
    pub relay_voice_handles: RwLock<HashMap<(usize, u32), LineId>>,
    /// The channels each line watches.
    pub subscriptions: RwLock<HashMap<u64, HashSet<LineId>>>,
    pub owner: RwLock<Option<PublicKey>>,
    pub setup_token: Mutex<Option<[u8; 32]>>,
    /// The name this server shows. A `Mutex` because a read-only copy re-reads it when it reloads (`copy_reload.rs`); read with [`ServerState::server_name`].
    pub server_name: Mutex<String>,
    pub storage_dir: String,
    pub max_file_size: u64,
    /// Floods and slow mode.
    pub pace: crate::pace::Pace,
    /// Whose messages were stopped lately.
    pub misuse: crate::misuse::Stopped,
    pub upload_limiter: RateLimiter,    // 10/min per user
    pub reaction_limiter: RateLimiter,  // 60/min per user
    pub presences: StdRwLock<HashMap<[u8; 32], Presence>>,
    /// "away" or "busy", for as long as they are connected. In memory only, like `presences`. Both are what `lines.rs` makes of all their devices.
    pub availabilities: StdRwLock<HashMap<[u8; 32], String>>,
    pub presence_limiter: RateLimiter,  // 2/sec per user
    pub letter_limiter: RateLimiter,    // 30/10s per user (`OwnLetter`)
    pub command_limiter: RateLimiter,   // 5/10s per user
    /// Answers to the check for newcomers (`newcomers.rs`): few, so nobody finds the right one by trying.
    pub check_limiter: RateLimiter,
    pub widget_limiter: RateLimiter,    // 10/10s per user (widget interactions: vote/enter/leave)
    /// Wakes `follows.rs`.
    pub follows_changed: tokio::sync::Notify,
    pub media: media_stream::MediaStateMap,
    pub genesis: std::sync::Mutex<Option<farder_crypto::event_log::Genesis>>,
    pub log_state: std::sync::Mutex<Option<farder_crypto::event_log_state::LogState>>,
    /// Hex of the server's stable RELAY registration id (the value the relay routes
    /// by, distinct from the mesh genesis). Set at startup in relay mode; used to
    /// build webhook URLs. None for direct (non-relay) servers.
    pub relay_server_id: std::sync::Mutex<Option<String>>,

    /// Per-connection negotiated protocol version, keyed by its line
    /// (`lines.rs`). **Absent means v1** — a connection that never sent
    /// `NegotiateProtocol` is old until it proves otherwise, which is the only
    /// direction that fails closed (spec M2). Cleared when the connection drops
    /// so a reconnecting client must negotiate again.
    ///
    /// A `std` lock (like `presences`) rather than a `tokio` one because
    /// `handlers::handle_request` is synchronous and cannot await.
    pub client_protocol: StdRwLock<HashMap<LineId, u32>>,

    /// How long a recovery-key takeover must wait, in seconds, between the claim being
    /// recorded and the server accepting its completion (see docs/recovery-owner-design.md).
    /// The server enforces it with its OWN clock, because event timestamps are chosen by
    /// their author and cannot be trusted to measure a wait.
    pub recovery_wait_secs: u64,

    /// The bulk-damage brake (see `brake.rs`): a limit on destructive changes per account.
    pub brake: crate::brake::Brake,

    /// Snapshots handed to replicas, fetched in pieces (id -> file, size, when made). See `snapshot.rs`.
    pub snapshots: crate::snapshot::Snapshots,

    /// A read-only COPY of a server (`--read-only`): serves history and members from a replica's copy
    /// while the host is down, and refuses everything that writes. SQLite itself is also told not to
    /// write (`query_only`), so the copy cannot change even if a code path forgets to check this.
    ///
    /// Atomic because a read-only copy can be PROMOTED at runtime (`PromoteToHost`): read it with
    /// [`ServerState::is_read_only`]; only `host_term::promote` and start-up write it.
    pub read_only: std::sync::atomic::AtomicBool,

    /// This machine's own host identity: the 32-byte id in `<data_dir>/server_id` (the only stable
    /// identity a server has; its TLS certificate is regenerated on every start). A `HostTerm` is
    /// accepted only if its `host_key` equals this. `None` in unit tests that never set it.
    pub host_identity: std::sync::Mutex<Option<[u8; 32]>>,
    /// This machine's own key, in relay mode (`address`).
    pub server_key: std::sync::OnceLock<std::sync::Arc<farder_crypto::identity::Keypair>>,
    /// Set on a copy that also takes messages while the host is off (`stand_in.rs`). It stays `read_only` for all the rest.
    pub stand_in: std::sync::OnceLock<crate::stand_in::StandIn>,

    /// Set when this server learned (`NotifyHostTerm`) that a newer term moved the host elsewhere:
    /// the new host's addresses, joined for the refusal message. `None` otherwise.
    pub moved_to: std::sync::Mutex<Option<String>>,

    /// Run when a read-only copy becomes the host, to start the background jobs a copy does not run
    /// (set by `main`). `None` in tests.
    pub on_promoted: std::sync::Mutex<Option<Box<dyn Fn() + Send + Sync>>>,

    /// Temporary members who are connected, with their session's channel: the broadcast filter reads
    /// it so an event for "everyone" is not handed to them (see `sessions::may_see_broadcast`).
    /// Filled when they sign in; cleared when their session ends or they are kept.
    pub session_scope: StdRwLock<HashMap<[u8; 32], u64>>,
    /// Connections the server closes (an ended session's members): one signal channel per
    /// line, listened to by `connection::main_loop`.
    pub closers: Mutex<HashMap<LineId, mpsc::UnboundedSender<()>>>,
    /// People whose connection must close once the events already queued for them are sent. A
    /// handler (synchronous) adds them; `main_loop` signals them after it has broadcast.
    pub pending_closes: Mutex<Vec<[u8; 32]>>,
}

/// Default waiting period for a recovery takeover: 72 hours.
pub const DEFAULT_RECOVERY_WAIT_SECS: u64 = 72 * 3600;

impl ServerState {
    /// The name this server shows (a copy of the current value).
    pub fn server_name(&self) -> String { self.server_name.lock().unwrap().clone() }

    pub fn new(conn: Connection, server_name: String, storage_dir: String, max_file_size: u64) -> Self {
        Self {
            db: Mutex::new(conn),
            sessions: RwLock::new(HashMap::new()),
            clients: RwLock::new(HashMap::new()),
            lines: StdRwLock::new(Lines::default()),
            voice_connections: RwLock::new(HashMap::new()),
            relay_voice_handles: RwLock::new(HashMap::new()),
            subscriptions: RwLock::new(HashMap::new()),
            owner: RwLock::new(None),
            setup_token: Mutex::new(None),
            server_name: Mutex::new(server_name),
            storage_dir,
            max_file_size,
            pace: Default::default(),
            misuse: Default::default(),
            upload_limiter: RateLimiter::new(10, 60),
            reaction_limiter: RateLimiter::new(60, 60),
            presences: StdRwLock::new(HashMap::new()),
            availabilities: StdRwLock::new(HashMap::new()),
            presence_limiter: RateLimiter::new(2, 1),
            letter_limiter: RateLimiter::new(30, 10),
            command_limiter: RateLimiter::new(5, 10),
            check_limiter: RateLimiter::new(5, 600),
            widget_limiter: RateLimiter::new(10, 10),
            follows_changed: Default::default(),
            media: media_stream::MediaStateMap::new(),
            genesis: std::sync::Mutex::new(None),
            log_state: std::sync::Mutex::new(None),
            relay_server_id: std::sync::Mutex::new(None),
            client_protocol: StdRwLock::new(HashMap::new()),
            recovery_wait_secs: DEFAULT_RECOVERY_WAIT_SECS,
            brake: crate::brake::Brake::default(),
            snapshots: crate::snapshot::Snapshots::default(),
            read_only: std::sync::atomic::AtomicBool::new(false),
            moved_to: std::sync::Mutex::new(None),
            host_identity: std::sync::Mutex::new(None),
            server_key: std::sync::OnceLock::new(),
            on_promoted: std::sync::Mutex::new(None),
            stand_in: Default::default(),
            session_scope: StdRwLock::new(HashMap::new()),
            closers: Mutex::new(HashMap::new()),
            pending_closes: Mutex::new(Vec::new()),
        }
    }

    /// Whether this server is currently a read-only copy (see the `read_only` field).
    pub fn is_read_only(&self) -> bool {
        self.read_only.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Who the owner is RIGHT NOW. On a server with a signed history the history is the
    /// truth (a recovery takeover changes the owner inside it, and a restart re-folds the
    /// same answer); an older server without one uses the in-memory owner.
    pub async fn current_owner(&self) -> Option<PublicKey> {
        {
            let guard = self.log_state.lock().unwrap();
            if let Some(ls) = guard.as_ref() {
                return Some(ls.owner().clone());
            }
        }
        self.owner.read().await.clone()
    }

    /// `current_owner` for code that cannot wait. `None` also while the owner is just being set.
    pub fn owner_now(&self) -> Option<PublicKey> {
        if let Some(ls) = self.log_state.lock().unwrap().as_ref() { return Some(ls.owner().clone()); }
        self.owner.try_read().ok()?.clone()
    }

    /// `current_owner`, as a yes/no about one person.
    pub async fn is_current_owner(&self, pk: &PublicKey) -> bool {
        self.current_owner().await.as_ref().map(|o| o == pk).unwrap_or(false)
    }

    /// Register an authenticated session by its login token (relay file streams
    /// look this up to learn whose stream they are). The entry is removed when
    /// the primary session ends.
    pub async fn register_session(&self, token: [u8; 32], public_key: PublicKey, is_owner: bool) {
        let mut sessions = self.sessions.write().await;
        sessions.insert(token, SessionInfo { public_key, is_owner, expires_at: u64::MAX });
    }

    /// Look up a session token, returning `(public_key, is_owner)` if present.
    pub async fn lookup_session(&self, token: &[u8; 32]) -> Option<(PublicKey, bool)> {
        let sessions = self.sessions.read().await;
        sessions.get(token).map(|s| (s.public_key.clone(), s.is_owner))
    }

    /// Remove a session token (called when the primary session ends).
    pub async fn remove_session(&self, token: &[u8; 32]) {
        let mut sessions = self.sessions.write().await;
        sessions.remove(token);
    }

    pub fn new_for_test() -> Result<Self> {
        let conn = db::open_in_memory()?;
        let tmp = std::env::temp_dir().join(format!("farder-test-{}", std::process::id()));
        std::fs::create_dir_all(&tmp)?;
        Ok(Self::new(conn, "Test Server".to_string(), tmp.to_string_lossy().to_string(), 50 * 1024 * 1024))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limiter_allows_under_limit() {
        let rl = RateLimiter::new(3, 60);
        let user = [1u8; 32];
        assert!(rl.allow(&user));
        assert!(rl.allow(&user));
        assert!(rl.allow(&user));
        assert!(!rl.allow(&user));
    }

    #[test]
    fn rate_limiter_isolates_users() {
        let rl = RateLimiter::new(1, 60);
        let a = [1u8; 32];
        let b = [2u8; 32];
        assert!(rl.allow(&a));
        assert!(!rl.allow(&a));
        assert!(rl.allow(&b));
    }
}

#[cfg(test)]
mod voice_sink_tests {
    use super::*;
    use bytes::Bytes;

    async fn loopback_pair() -> (quinn::Connection, quinn::Connection) {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let cert = rcgen::generate_simple_self_signed(vec!["t".into()]).unwrap();
        let cert_der = rustls::pki_types::CertificateDer::from(cert.cert.der().to_vec());
        let key = rustls::pki_types::PrivateKeyDer::try_from(cert.key_pair.serialize_der()).unwrap();
        let mut scfg = quinn::ServerConfig::with_single_cert(vec![cert_der], key).unwrap();
        {
            let mut t = farder_tls::transport();
            scfg.transport_config(std::sync::Arc::new(t));
        }
        let sep = quinn::Endpoint::server(scfg, "127.0.0.1:0".parse().unwrap()).unwrap();
        let saddr = sep.local_addr().unwrap();
        #[derive(Debug)] struct Skip;
        impl rustls::client::danger::ServerCertVerifier for Skip {
            fn verify_server_cert(&self,_:&rustls::pki_types::CertificateDer<'_>,_:&[rustls::pki_types::CertificateDer<'_>],_:&rustls::pki_types::ServerName<'_>,_:&[u8],_:rustls::pki_types::UnixTime)->std::result::Result<rustls::client::danger::ServerCertVerified,rustls::Error>{Ok(rustls::client::danger::ServerCertVerified::assertion())}
            fn verify_tls12_signature(&self,_:&[u8],_:&rustls::pki_types::CertificateDer<'_>,_:&rustls::DigitallySignedStruct)->std::result::Result<rustls::client::danger::HandshakeSignatureValid,rustls::Error>{Ok(rustls::client::danger::HandshakeSignatureValid::assertion())}
            fn verify_tls13_signature(&self,_:&[u8],_:&rustls::pki_types::CertificateDer<'_>,_:&rustls::DigitallySignedStruct)->std::result::Result<rustls::client::danger::HandshakeSignatureValid,rustls::Error>{Ok(rustls::client::danger::HandshakeSignatureValid::assertion())}
            fn supported_verify_schemes(&self)->Vec<rustls::SignatureScheme>{rustls::crypto::ring::default_provider().signature_verification_algorithms.supported_schemes()}
        }
        let crypto = rustls::ClientConfig::builder().dangerous().with_custom_certificate_verifier(std::sync::Arc::new(Skip)).with_no_client_auth();
        let mut ccfg = quinn::ClientConfig::new(std::sync::Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(crypto).unwrap()));
        let mut t = farder_tls::transport();
        ccfg.transport_config(std::sync::Arc::new(t));
        let mut cep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        cep.set_default_client_config(ccfg);
        let server_fut = tokio::spawn(async move { sep.accept().await.unwrap().await.unwrap() });
        let client = cep.connect(saddr, "t").unwrap().await.unwrap();
        let server = server_fut.await.unwrap();
        std::mem::forget(cep);
        (client, server)
    }

    #[tokio::test]
    async fn relayed_sink_prefixes_handle_direct_does_not() {
        let (a, b) = loopback_pair().await;
        let sink = VoiceSink::Relayed { relay: a.clone(), handle: 0x01020304 };
        sink.send_datagram(Bytes::from_static(b"frame")).unwrap();
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), b.read_datagram()).await.unwrap().unwrap();
        assert_eq!(got.as_ref(), &[0x01,0x02,0x03,0x04, b'f',b'r',b'a',b'm',b'e']);

        let sink = VoiceSink::Direct(a.clone());
        sink.send_datagram(Bytes::from_static(b"frame")).unwrap();
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), b.read_datagram()).await.unwrap().unwrap();
        assert_eq!(got.as_ref(), b"frame");
    }
}

#[cfg(test)]
mod session_registry_tests {
    use super::*;

    fn empty_state() -> ServerState {
        ServerState::new_for_test().expect("build in-memory ServerState")
    }

    #[tokio::test]
    async fn session_register_lookup_remove() {
        let state = empty_state();
        let pk = farder_crypto::identity::Keypair::generate().public_key();
        let token = [7u8; 32];
        assert!(state.lookup_session(&token).await.is_none());
        state.register_session(token, pk.clone(), true).await;
        let got = state.lookup_session(&token).await.expect("present");
        assert_eq!(got.0, pk);
        assert!(got.1, "is_owner preserved");
        state.remove_session(&token).await;
        assert!(state.lookup_session(&token).await.is_none());
    }
}

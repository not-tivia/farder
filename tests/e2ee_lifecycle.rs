//! Task H1: the lifecycle harness (sub-project 5a).
//!
//! Drives the `farder-e2ee-client` lifecycle primitives — rekey, drift
//! discharge, revocation, group reset, multi-device self-add, store
//! re-provisioning — over a REAL in-process QUIC server (the same shape as
//! `e2ee_two_client.rs`), not the `FakeTransport` the crate's unit tests use.
//! Each of the five spec tests is an OBSERVATION: it drives the real fold on
//! the wire and asserts the observable consequence (a send gate refusal, an
//! un-decryptable ciphertext, a re-join confirmation), not a re-stated code
//! fact.
//!
//! Where a spec test is impractical to trigger exactly (the 500-event
//! freshness ceiling is deterministic but expensive; the "ghost-Welcome" only
//! materializes as drift once its never-confirming holder leaves good
//! standing), the closest faithful analogue is driven and flagged as such in
//! the test's doc comment.

mod common;

use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use farder_crypto::event_log::{
    device_id, invite_code_hash, DeviceCert, Event, EventPayload, E2EE_CHANNEL_ID_FLOOR,
};
use farder_crypto::identity::{Keypair, PublicKey};
use farder_e2ee_client::{
    add_member, add_own_device, bootstrap_group, build_cert_resolver, build_next_event,
    confirm_leaf, create_e2ee_channel, create_joiner_store, discharge_drift, event_now_secs,
    fetch_pending_welcomes, join_channel, publish_key_package, receive_sealed, rekey_channel,
    reprovision_device, reset_group, resume_store, revoke_device, send_sealed,
    dead_leaves, send_sealed_keepalive, Actor, ChainState, KeepaliveAction, KeepaliveRepairs,
    ChannelKey, ChannelSpec, DeviceCertResolver, DriftDischargeContext, E2eeTransport,
    EventAccepted, MlsControl, OwnDeviceContext, RekeyContext, ReprovisionContext,
    ReprovisionLive, ResetContext, SealContext, SealedOutcome, SendEligibility, StewardContext,
    TransportError, Welcomes,
};
use farder_mls::group::{DeclaredMember, MlsChannelGroup};
use farder_mls::store::FarderMlsStore;
use farder_protocol::server::{
    ClientFrame, MessageInfoV2, ServerFrame, ServerRequest, ServerResponse, SERVER_PROTOCOL_VERSION,
};
use farder_protocol::codec;
use quinn::{Connection, Endpoint, RecvStream, SendStream};
use rustls::pki_types::ServerName;

/// Distinctive plaintexts, each asserted (in the observation test) to appear
/// in NO database table at the byte level.
const OWNER_PLAINTEXT: &str = "FARDER-CANARY-lifecycle-owner-sealed-1c8f3a";
const JOINER_PLAINTEXT: &str = "FARDER-CANARY-lifecycle-joiner-sealed-2e7d9b";

static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let n = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "farder-e2ee-lifecycle-{name}-{}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

// ---------------------------------------------------------------------------
// TLS + QUIC + transport (the same shape as `e2ee_two_client.rs`)
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct SkipVerification;

impl rustls::client::danger::ServerCertVerifier for SkipVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dh_params: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dh_params: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn make_client_endpoint() -> Endpoint {
    let crypto = rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(SkipVerification))
        .with_no_client_auth();
    let client_config = quinn::ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(crypto).unwrap(),
    ));
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse().unwrap()).unwrap();
    endpoint.set_default_client_config(client_config);
    endpoint
}

fn make_server_endpoint(bind_addr: SocketAddr) -> (Endpoint, farder_tls::Fingerprint) {
    let certified =
        rcgen::generate_simple_self_signed(vec!["farder-server".to_string()]).unwrap();
    let cert_der = rustls::pki_types::CertificateDer::from(certified.cert.der().to_vec());
    let cert_fp = farder_tls::fingerprint(&cert_der);
    let key_der = rustls::pki_types::PrivateKeyDer::try_from(certified.key_pair.serialize_der())
        .expect("key error");
    let server_crypto = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .unwrap();
    let server_config = quinn::ServerConfig::with_crypto(Arc::new(
        quinn::crypto::rustls::QuicServerConfig::try_from(server_crypto).unwrap(),
    ));
    (Endpoint::server(server_config, bind_addr).unwrap(), cert_fp)
}

async fn read_frame(recv: &mut RecvStream) -> Result<Vec<u8>, String> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf)
        .await
        .map_err(|e| format!("read frame length: {e}"))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    let mut payload = vec![0u8; len];
    recv.read_exact(&mut payload)
        .await
        .map_err(|e| format!("read frame payload: {e}"))?;
    Ok(payload)
}

async fn write_frame(send: &mut SendStream, data: &[u8]) -> Result<(), String> {
    let len = (data.len() as u32).to_be_bytes();
    send.write_all(&len)
        .await
        .map_err(|e| format!("write frame length: {e}"))?;
    send.write_all(data)
        .await
        .map_err(|e| format!("write frame payload: {e}"))?;
    Ok(())
}

async fn send_frame(send: &mut SendStream, frame: &impl serde::Serialize) {
    let data = codec::encode(frame).expect("encode frame");
    write_frame(send, &data).await.expect("write frame");
}

async fn recv_server_frame(recv: &mut RecvStream) -> ServerFrame {
    let data = read_frame(recv).await.expect("read frame");
    codec::decode(&data).expect("decode server frame")
}

struct QuicE2eeTransport {
    send: tokio::sync::Mutex<SendStream>,
    recv: tokio::sync::Mutex<RecvStream>,
    next_id: AtomicU32,
}

impl QuicE2eeTransport {
    fn new(send: SendStream, recv: RecvStream) -> Self {
        Self {
            send: tokio::sync::Mutex::new(send),
            recv: tokio::sync::Mutex::new(recv),
            next_id: AtomicU32::new(1),
        }
    }

    async fn round_trip(&self, body: ServerRequest) -> Result<ServerResponse, TransportError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = ClientFrame::Request { id, body };
        let data = codec::encode(&frame)
            .map_err(|e| TransportError::transport(format!("encode request: {e}")))?;
        {
            let mut send = self.send.lock().await;
            write_frame(&mut send, &data)
                .await
                .map_err(TransportError::transport)?;
        }
        loop {
            let bytes = {
                let mut recv = self.recv.lock().await;
                read_frame(&mut recv)
                    .await
                    .map_err(TransportError::transport)?
            };
            let frame: ServerFrame = codec::decode(&bytes)
                .map_err(|e| TransportError::transport(format!("decode response: {e}")))?;
            match frame {
                ServerFrame::Response { request_id, body } if request_id == id => return Ok(body),
                ServerFrame::Event(_) | ServerFrame::Response { .. } => continue,
                other => {
                    return Err(TransportError::transport(format!(
                        "unexpected frame while awaiting response: {other:?}"
                    )));
                }
            }
        }
    }
}

impl E2eeTransport for QuicE2eeTransport {
    fn submit_event(
        &self,
        event: &Event,
    ) -> impl Future<Output = Result<EventAccepted, TransportError>> + Send {
        let event = event.clone();
        async move {
            match self.round_trip(ServerRequest::SubmitEvent { event }).await? {
                ServerResponse::EventAccepted { event_hash, timestamp } => {
                    Ok(EventAccepted { event_hash, timestamp })
                }
                ServerResponse::Error { reason } => Err(TransportError::rejected(reason)),
                other => Err(TransportError::transport(format!(
                    "unexpected SubmitEvent response: {other:?}"
                ))),
            }
        }
    }

    fn fetch_welcomes(
        &self,
        channel_id: Option<u64>,
        since_accept_seq: u64,
    ) -> impl Future<Output = Result<Welcomes, TransportError>> + Send {
        async move {
            match self
                .round_trip(ServerRequest::FetchWelcomes { channel_id, since_accept_seq })
                .await?
            {
                ServerResponse::Welcomes { events, next_accept_seq, more } => {
                    Ok(Welcomes { events, next_accept_seq, more })
                }
                ServerResponse::Error { reason } => Err(TransportError::rejected(reason)),
                other => Err(TransportError::transport(format!(
                    "unexpected FetchWelcomes response: {other:?}"
                ))),
            }
        }
    }

    fn fetch_mls_control(
        &self,
        channel_id: u64,
        since_accept_seq: u64,
    ) -> impl Future<Output = Result<MlsControl, TransportError>> + Send {
        async move {
            match self
                .round_trip(ServerRequest::FetchMlsControl { channel_id, since_accept_seq })
                .await?
            {
                ServerResponse::MlsControl { events, next_accept_seq, more } => {
                    Ok(MlsControl { events, next_accept_seq, more })
                }
                ServerResponse::Error { reason } => Err(TransportError::rejected(reason)),
                other => Err(TransportError::transport(format!(
                    "unexpected FetchMlsControl response: {other:?}"
                ))),
            }
        }
    }

    fn fetch_key_packages(
        &self,
        member: &PublicKey,
        device: &str,
    ) -> impl Future<Output = Result<Vec<Vec<u8>>, TransportError>> + Send {
        let member = member.clone();
        let device = device.to_string();
        async move {
            match self
                .round_trip(ServerRequest::FetchKeyPackages { member, device })
                .await?
            {
                ServerResponse::KeyPackages { events } => Ok(events),
                ServerResponse::Error { reason } => Err(TransportError::rejected(reason)),
                other => Err(TransportError::transport(format!(
                    "unexpected FetchKeyPackages response: {other:?}"
                ))),
            }
        }
    }

    fn fetch_device_certs(
        &self,
        identity: &PublicKey,
    ) -> impl Future<Output = Result<Vec<Vec<u8>>, TransportError>> + Send {
        let identity = identity.clone();
        async move {
            match self
                .round_trip(ServerRequest::FetchDeviceCerts { identity })
                .await?
            {
                ServerResponse::DeviceCerts { events } => Ok(events),
                ServerResponse::Error { reason } => Err(TransportError::rejected(reason)),
                other => Err(TransportError::transport(format!(
                    "unexpected FetchDeviceCerts response: {other:?}"
                ))),
            }
        }
    }

    fn fetch_own_chain_head(
        &self,
        device: &str,
    ) -> impl Future<Output = Result<Option<Event>, TransportError>> + Send {
        let device = device.to_string();
        async move {
            match self.round_trip(ServerRequest::GetOwnChainHead { device }).await? {
                ServerResponse::OwnChainHead { event } => Ok(event),
                ServerResponse::Error { reason } => Err(TransportError::rejected(reason)),
                other => Err(TransportError::transport(format!(
                    "unexpected GetOwnChainHead response: {other:?}"
                ))),
            }
        }
    }

    fn fetch_history_v2(
        &self,
        channel_id: u64,
        before_id: Option<u64>,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<MessageInfoV2>, TransportError>> + Send {
        async move {
            match self
                .round_trip(ServerRequest::FetchHistoryV2 { channel_id, before_id, limit })
                .await?
            {
                ServerResponse::HistoryV2 { messages } => Ok(messages),
                ServerResponse::Error { reason } => Err(TransportError::rejected(reason)),
                other => Err(TransportError::transport(format!(
                    "unexpected FetchHistoryV2 response: {other:?}"
                ))),
            }
        }
    }
}

async fn connect_identity(
    endpoint: &Endpoint,
    server_addr: SocketAddr,
    keypair: &Keypair,
    invite_code: Option<&str>,
    setup_token: Option<&str>,
) -> (QuicE2eeTransport, Connection) {
    let conn = endpoint
        .connect(server_addr, "farder-server")
        .unwrap()
        .await
        .expect("connect");
    let (mut send, mut recv) = conn.accept_bi().await.expect("accept_bi");

    let frame = recv_server_frame(&mut recv).await;
    let nonce = match frame {
        ServerFrame::Challenge { nonce } => nonce,
        other => panic!("expected Challenge, got {other:?}"),
    };

    let signature = farder_crypto::login::LoginTo::Direct(farder_tls::peer_fingerprint(&conn).unwrap()).sign(keypair, &nonce);
    let auth = ClientFrame::Authenticate {
        public_key: keypair.public_key(),
        signed_challenge: signature,
        invite_code: invite_code.map(|s| s.to_string()),
        setup_token: setup_token.map(|s| s.to_string()),
    };
    send_frame(&mut send, &auth).await;

    let frame = recv_server_frame(&mut recv).await;
    match frame {
        ServerFrame::Authenticated { .. } => {}
        ServerFrame::AuthError { reason } => panic!("auth error: {reason}"),
        other => panic!("expected Authenticated, got {other:?}"),
    }

    let transport = QuicE2eeTransport::new(send, recv);

    let resp = transport
        .round_trip(ServerRequest::NegotiateProtocol {
            client_version: SERVER_PROTOCOL_VERSION,
        })
        .await
        .expect("negotiate protocol");
    match resp {
        ServerResponse::ProtocolVersion { server_version, .. } => {
            assert_eq!(server_version, SERVER_PROTOCOL_VERSION);
        }
        other => panic!("expected ProtocolVersion, got {other:?}"),
    }

    (transport, conn)
}

async fn request(t: &QuicE2eeTransport, body: ServerRequest) -> ServerResponse {
    t.round_trip(body).await.expect("round-trip")
}

async fn submit_raw(t: &QuicE2eeTransport, event: &Event) {
    match request(t, ServerRequest::SubmitEvent { event: event.clone() }).await {
        ServerResponse::EventAccepted { .. } => {}
        other => panic!("expected EventAccepted, got {other:?}"),
    }
}

async fn spawn_server() -> (SocketAddr, Arc<farder_server::state::ServerState>, String) {
    rustls::crypto::ring::default_provider().install_default().ok();

    let bind_addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let (server_endpoint, cert_fp) = make_server_endpoint(bind_addr);
    let actual_addr = server_endpoint.local_addr().unwrap();

    let conn = farder_server::db::open_in_memory().unwrap();
    farder_server::members::create_role(
        &conn,
        "@everyone",
        farder_server::permissions::DEFAULT_EVERYONE,
        None,
        0,
        true,
        false,
    )
    .unwrap();
    let templates = farder_server::templates::list_builtin_templates();
    let blank = templates.iter().find(|t| t.template.name == "Blank").unwrap();
    farder_server::templates::apply_template(&conn, blank).unwrap();

    let tmp_dir = std::env::temp_dir().join(format!("farder-e2ee-lifecycle-{}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let state = Arc::new(farder_server::state::ServerState::new(
        conn,
        "Test Server".to_string(),
        tmp_dir.to_string_lossy().to_string(),
        50 * 1024 * 1024,
    ));
    let setup_token = farder_server::auth::generate_setup_token();
    let setup_hex = hex::encode(&setup_token);
    *state.setup_token.lock().unwrap() = Some(setup_token);

    let server_state = Arc::clone(&state);
    tokio::spawn(async move {
        loop {
            let incoming = match server_endpoint.accept().await {
                Some(inc) => inc,
                None => break,
            };
            let state = Arc::clone(&server_state);
            tokio::spawn(async move {
                let conn = incoming.await.unwrap();
                let _ = farder_server::connection::handle_connection(state, conn, cert_fp).await;
            });
        }
    });

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    (actual_addr, state, setup_hex)
}

async fn fetch_ciphertext_by_author(
    t: &QuicE2eeTransport,
    channel_id: u64,
    author: &PublicKey,
) -> Vec<u8> {
    let msgs = t
        .fetch_history_v2(channel_id, None, 10)
        .await
        .expect("fetch history v2");
    msgs.into_iter()
        .find(|m| m.is_e2ee && &m.base.author == author)
        .and_then(|m| m.sealed)
        .expect("sealed ciphertext for author not found")
}

fn actor<'a>(identity: &'a Keypair, device: &'a Keypair, server_id: &'a str) -> Actor<'a> {
    Actor {
        device,
        identity,
        log_server_id: server_id,
    }
}

// ---------------------------------------------------------------------------
// Setup: an owner, alone (test 4) or owner + joiner (tests 1/2/3/5)
// ---------------------------------------------------------------------------

/// The owner's fully materialized channel state after mesh-join + create +
/// bootstrap (epoch 1, owner's leaf confirmed). Test 4 builds on this.
struct OwnerCore {
    state: Arc<farder_server::state::ServerState>,
    addr: SocketAddr,
    _endpoint: Endpoint,
    owner_kp: Keypair,
    owner_dev: Keypair,
    server_id: String,
    invite_code: String,
    owner_transport: QuicE2eeTransport,
    _owner_conn: Connection,
    owner_chain: ChainState,
    key: ChannelKey,
    owner_store: FarderMlsStore,
    owner_hash: [u8; 32],
    owner_group: MlsChannelGroup,
}

async fn setup_owner_core(channel_id: u64) -> OwnerCore {
    let (addr, state, setup_hex) = spawn_server().await;
    let endpoint = make_client_endpoint();

    let owner_kp = Keypair::generate();
    let owner_dev = Keypair::generate();
    let (owner_transport, owner_conn) =
        connect_identity(&endpoint, addr, &owner_kp, None, Some(&setup_hex)).await;

    // Owner mesh-log join.
    let invite_code = match request(
        &owner_transport,
        ServerRequest::CreateInvite {
            max_uses: Some(5),
            expires_in_secs: None,
            target_channel: None,
        },
    )
    .await
    {
        ServerResponse::InviteCreated { code } => code,
        other => panic!("expected InviteCreated, got {other:?}"),
    };
    let server_id = match request(&owner_transport, ServerRequest::GetServerInfo).await {
        ServerResponse::ServerInfo {
            server_id: Some(id), ..
        } => id,
        other => panic!("expected ServerInfo with server_id, got {other:?}"),
    };

    let now = event_now_secs();
    let owner_cert = DeviceCert::create(&owner_kp, &owner_dev.public_key(), now);
    let owner_da = Event::next(
        &owner_dev,
        owner_kp.public_key(),
        server_id.clone(),
        None,
        0,
        now,
        EventPayload::DeviceAuthorized { cert: owner_cert },
    );
    submit_raw(&owner_transport, &owner_da).await;
    let invite_event = Event::next(
        &owner_dev,
        owner_kp.public_key(),
        server_id.clone(),
        Some(&owner_da),
        owner_da.core.lamport,
        now,
        EventPayload::InviteCreated {
            code_hash: invite_code_hash(&invite_code),
            max_uses: 5,
            expires_at: now + 3600,
            requires_approval: false,
        },
    );
    submit_raw(&owner_transport, &invite_event).await;
    let mut owner_chain = ChainState::default();
    owner_chain.advance(&owner_da);
    owner_chain.advance(&invite_event);

    // The vertical: create + bootstrap.
    let key = ChannelKey::new(server_id.clone(), channel_id).unwrap();
    let owner_dir = temp_dir("owner");
    let owner_actor = actor(&owner_kp, &owner_dev, &server_id);
    let spec = ChannelSpec {
        key: key.clone(),
        name: "lifecycle-vault".to_string(),
        kind: "text".to_string(),
        parent: None,
    };
    let mut created = create_e2ee_channel(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &spec,
        &owner_dir,
    )
    .await
    .unwrap();
    bootstrap_group(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &key,
        &mut created.group,
        &created.store,
        &created.store_instance_hash,
    )
    .await
    .unwrap();

    OwnerCore {
        state,
        addr,
        _endpoint: endpoint,
        owner_kp,
        owner_dev,
        server_id,
        invite_code,
        owner_transport,
        _owner_conn: owner_conn,
        owner_chain,
        key,
        owner_store: created.store,
        owner_hash: created.store_instance_hash,
        owner_group: created.group,
    }
}

/// A two-client channel: owner + joiner, both leaves confirmed (unless
/// `confirm_joiner` is false, in which case the joiner's leaf is left pending —
/// the "ghost-Welcome" state test 2 needs).
struct TwoClientSetup {
    core: OwnerCore,
    joiner_kp: Keypair,
    joiner_dev: Keypair,
    joiner_transport: QuicE2eeTransport,
    _joiner_conn: Connection,
    joiner_store: FarderMlsStore,
    joiner_group: MlsChannelGroup,
    joiner_chain: ChainState,
}

/// A joiner that has mesh-joined the server and published its KeyPackage but
/// has NOT been added to the channel yet.
struct PreparedJoiner {
    joiner_kp: Keypair,
    joiner_dev: Keypair,
    joiner_transport: QuicE2eeTransport,
    joiner_conn: Connection,
    joiner_store: FarderMlsStore,
    joiner_hash: [u8; 32],
    joiner_chain: ChainState,
}

async fn prepare_joiner(core: &OwnerCore) -> PreparedJoiner {
    // Joiner mesh-log join (a second identity over its own connection).
    let joiner_kp = Keypair::generate();
    let joiner_dev = Keypair::generate();
    let (joiner_transport, joiner_conn) = connect_identity(
        &core._endpoint,
        core.addr,
        &joiner_kp,
        Some(&core.invite_code),
        None,
    )
    .await;

    let now = event_now_secs();
    let joiner_cert = DeviceCert::create(&joiner_kp, &joiner_dev.public_key(), now);
    let joiner_da = Event::next(
        &joiner_dev,
        joiner_kp.public_key(),
        core.server_id.clone(),
        None,
        core.owner_chain.lamport,
        now,
        EventPayload::DeviceAuthorized { cert: joiner_cert },
    );
    submit_raw(&joiner_transport, &joiner_da).await;
    let invite_event_hash = match request(
        &joiner_transport,
        ServerRequest::ResolveInvite {
            code: core.invite_code.clone(),
        },
    )
    .await
    {
        ServerResponse::InviteResolved {
            invite_event: Some(h),
        } => h,
        other => panic!("expected a resolved invite event, got {other:?}"),
    };
    let joiner_join = Event::next(
        &joiner_dev,
        joiner_kp.public_key(),
        core.server_id.clone(),
        Some(&joiner_da),
        joiner_da.core.lamport,
        now,
        EventPayload::MemberJoined {
            member: joiner_kp.public_key(),
            invite: invite_event_hash,
        },
    );
    submit_raw(&joiner_transport, &joiner_join).await;
    let mut joiner_chain = ChainState::default();
    joiner_chain.advance(&joiner_da);
    joiner_chain.advance(&joiner_join);

    let joiner_dir = temp_dir("joiner");
    let joiner_actor = actor(&joiner_kp, &joiner_dev, &core.server_id);

    // Joiner publishes its KeyPackage.
    let (joiner_store, joiner_hash) = create_joiner_store(&joiner_dir, &core.key).unwrap();
    publish_key_package(
        &joiner_transport,
        &joiner_actor,
        &mut joiner_chain,
        &joiner_store,
        &joiner_hash,
    )
    .await
    .unwrap();

    PreparedJoiner {
        joiner_kp,
        joiner_dev,
        joiner_transport,
        joiner_conn,
        joiner_store,
        joiner_hash,
        joiner_chain,
    }
}

async fn setup_owner_joiner(channel_id: u64, confirm_joiner: bool) -> TwoClientSetup {
    let mut core = setup_owner_core(channel_id).await;
    let PreparedJoiner {
        joiner_kp,
        joiner_dev,
        joiner_transport,
        joiner_conn,
        joiner_store,
        joiner_hash,
        mut joiner_chain,
    } = prepare_joiner(&core).await;
    let owner_actor = actor(&core.owner_kp, &core.owner_dev, &core.server_id);
    let joiner_actor = actor(&joiner_kp, &joiner_dev, &core.server_id);

    // Owner adds the joiner.
    let member = DeclaredMember {
        identity: joiner_kp.public_key(),
        device: device_id(&joiner_dev.public_key()),
    };
    let steward_ctx = StewardContext {
        key: &core.key,
        generation: 0,
        store: &core.owner_store,
        store_instance_hash: &core.owner_hash,
    };
    add_member(
        &core.owner_transport,
        &owner_actor,
        &mut core.owner_chain,
        &steward_ctx,
        &mut core.owner_group,
        &member,
    )
    .await
    .unwrap();

    // Joiner joins + confirms (unless the caller wants the pending ghost leaf).
    let joiner_group = if confirm_joiner {
        let welcomes =
            fetch_pending_welcomes(&joiner_transport, &joiner_actor, Some(channel_id), 0)
                .await
                .unwrap();
        assert_eq!(welcomes.len(), 1, "the joiner should find exactly one Welcome");
        let pending = &welcomes[0];
        let (group, info) = join_channel(&joiner_store, &pending.welcome).unwrap();
        confirm_leaf(
            &joiner_transport,
            &joiner_actor,
            &mut joiner_chain,
            &core.key,
            &joiner_hash,
            pending,
            &info,
        )
        .await
        .unwrap();
        group
    } else {
        // No join: leave the joiner's leaf pending. Build an empty placeholder
        // group so the struct's field is inhabited (never used by test 2).
        MlsChannelGroup::create(
            &joiner_store,
            &farder_mls::credential::DeviceSigner(&joiner_dev),
            farder_mls::credential::credential_with_key(&joiner_dev, &joiner_kp.public_key()),
            farder_e2ee_client::channel_group_id(&core.server_id, channel_id, 999).as_bytes(),
        )
        .unwrap()
    };

    TwoClientSetup {
        core,
        joiner_kp,
        joiner_dev,
        joiner_transport,
        _joiner_conn: joiner_conn,
        joiner_store,
        joiner_group,
        joiner_chain,
    }
}

// ---------------------------------------------------------------------------
// Test 1 — ban -> send gate -> rekey -> forward secrecy
// ---------------------------------------------------------------------------

/// SPEC TEST 1 (exact): a banned member's confirmed leaf becomes drift
/// (`pending_removals` seals the channel), a sealed send is refused, the drift
/// is discharged and the group rekeyed, and a PRE-rekey snapshot of the channel
/// state (the banned joiner's group at epoch 2) can no longer decrypt the
/// post-rekey traffic (forward secrecy). The plaintext appears in NO table.
#[tokio::test]
async fn ban_send_gate_rekey_forward_secrecy() {
    let channel_id = E2EE_CHANNEL_ID_FLOOR + 50_101;
    let s = setup_owner_joiner(channel_id, true).await;
    let TwoClientSetup {
        core:
            OwnerCore {
                state,
                owner_kp,
                owner_dev,
                server_id,
                owner_transport,
                mut owner_chain,
                key,
                owner_store,
                owner_hash,
                mut owner_group,
                ..
            },
        joiner_kp,
        joiner_dev,
        joiner_transport,
        joiner_store,
        mut joiner_group,
        ..
    } = s;

    let owner_actor = actor(&owner_kp, &owner_dev, &server_id);

    // Positive control: before the ban the joiner (epoch 2) CAN decrypt the
    // owner's traffic — so the later failure is forward secrecy, not a
    // never-working joiner.
    let pre_plain = OWNER_PLAINTEXT;
    let pre_ctx = SealContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        content: pre_plain,
        reply_to: None,
        attachments: &[],
    };
    send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &pre_ctx,
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .unwrap();
    let pre_ct =
        fetch_ciphertext_by_author(&joiner_transport, channel_id, &owner_kp.public_key()).await;
    match receive_sealed(&joiner_store, &mut joiner_group, pre_ct) {
        SealedOutcome::Decrypted(env) => assert_eq!(env.content, pre_plain),
        SealedOutcome::Undecryptable { reason } => {
            panic!("joiner failed the pre-ban positive control: {reason}")
        }
    }

    // Ban the joiner (owner holds the 'ban' capability).
    let ban = build_next_event(
        &owner_dev,
        &owner_kp,
        &server_id,
        &owner_chain,
        event_now_secs(),
        EventPayload::MemberBanned {
            member: joiner_kp.public_key(),
        },
    );
    match owner_transport.submit_event(&ban).await {
        Ok(_) => owner_chain.advance(&ban),
        Err(e) => panic!("ban rejected: {e}"),
    }

    // The send gate engages: the channel is sealed until the drift discharges.
    let blocked_ctx = SealContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        content: "this must not go out",
        reply_to: None,
        attachments: &[],
    };
    let err = send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &blocked_ctx,
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .unwrap_err();
    assert!(
        err.is_sealed_pending_removals(),
        "expected the pending-removals send gate, got {err}"
    );

    // Discharge the drift: remove the banned joiner's confirmed leaf.
    let joiner_member = DeclaredMember {
        identity: joiner_kp.public_key(),
        device: device_id(&joiner_dev.public_key()),
    };
    let dctx = DriftDischargeContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };
    discharge_drift(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &dctx,
        &mut owner_group,
        &[joiner_member],
    )
    .await
    .unwrap();

    // Rekey (self_update): rotate the group's secrets past the removed leaf.
    let rctx = RekeyContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };
    rekey_channel(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &rctx,
        &mut owner_group,
    )
    .await
    .unwrap();

    // Post-rekey traffic.
    let post_plain = JOINER_PLAINTEXT;
    let post_ctx = SealContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        content: post_plain,
        reply_to: None,
        attachments: &[],
    };
    send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &post_ctx,
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .unwrap();
    let post_ct =
        fetch_ciphertext_by_author(&owner_transport, channel_id, &owner_kp.public_key()).await;

    // Forward secrecy: the joiner's PRE-rekey group (epoch 2) cannot decrypt
    // the POST-rekey ciphertext (epoch 4).
    match receive_sealed(&joiner_store, &mut joiner_group, post_ct) {
        SealedOutcome::Undecryptable { reason } => assert!(!reason.is_empty()),
        SealedOutcome::Decrypted(_) => {
            panic!("a banned member's pre-rekey state decrypted post-rekey traffic")
        }
    }

    // Observation: the two plaintexts reached NO table.
    let guard = state.db.lock().unwrap();
    common::assert_no_plaintext_anywhere(&guard, pre_plain);
    common::assert_no_plaintext_anywhere(&guard, post_plain);
}

// ---------------------------------------------------------------------------
// Test 2 — ghost-Welcome drift self-heals
// ---------------------------------------------------------------------------

/// SPEC TEST 2 (closest faithful analogue): a Welcome is staged for a member
/// who never confirms, leaving a PENDING leaf. The pending leaf only becomes
/// *visible* drift once its holder leaves good standing — here, the owner bans
/// the never-confirming joiner, which moves the pending leaf into
/// `pending_removals` and seals the channel. The drift-discharge path drops the
/// unproven leaf and the channel un-seals (a sealed send succeeds again). This
/// exercises `discharge_drift` on a PENDING leaf, the "ghost-Welcome self-heal"
/// path (distinct from test 1, which removes a CONFIRMED leaf).
#[tokio::test]
async fn ghost_welcome_drift_self_heals() {
    let channel_id = E2EE_CHANNEL_ID_FLOOR + 50_102;
    let s = setup_owner_joiner(channel_id, false).await; // joiner never confirms
    let TwoClientSetup {
        core:
            OwnerCore {
                owner_kp,
                owner_dev,
                server_id,
                owner_transport,
                mut owner_chain,
                key,
                owner_store,
                owner_hash,
                mut owner_group,
                ..
            },
        joiner_kp,
        joiner_dev,
        ..
    } = s;

    let owner_actor = actor(&owner_kp, &owner_dev, &server_id);

    // The joiner's leaf is pending, not confirmed — and while it is a member in
    // good standing it produces no drift. Ban it: the ghost leaf becomes drift.
    let ban = build_next_event(
        &owner_dev,
        &owner_kp,
        &server_id,
        &owner_chain,
        event_now_secs(),
        EventPayload::MemberBanned {
            member: joiner_kp.public_key(),
        },
    );
    match owner_transport.submit_event(&ban).await {
        Ok(_) => owner_chain.advance(&ban),
        Err(e) => panic!("ban rejected: {e}"),
    }

    // Visible drift: the channel is sealed.
    let blocked_ctx = SealContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        content: "blocked by the ghost leaf",
        reply_to: None,
        attachments: &[],
    };
    let err = send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &blocked_ctx,
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .unwrap_err();
    assert!(
        err.is_sealed_pending_removals(),
        "expected the pending-removals send gate, got {err}"
    );

    // Drift-discharge drops the unproven (pending) leaf and un-seals.
    let ghost_member = DeclaredMember {
        identity: joiner_kp.public_key(),
        device: device_id(&joiner_dev.public_key()),
    };
    let dctx = DriftDischargeContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };
    discharge_drift(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &dctx,
        &mut owner_group,
        &[ghost_member],
    )
    .await
    .unwrap();

    // Un-sealed: a sealed send succeeds again.
    let ok_ctx = SealContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        content: "the channel self-healed",
        reply_to: None,
        attachments: &[],
    };
    send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &ok_ctx,
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .unwrap();
}

// ---------------------------------------------------------------------------
// Test 3 — stale channel blocks sends, then unblocks after rekey
// ---------------------------------------------------------------------------

/// SPEC TEST 3 (exact — the 500-event freshness ceiling IS deterministic):
/// 500 sealed posts exhaust the freshness budget, the 501st send is refused
/// with the `"freshness ceiling reached"` gate, a rekey (self_update) — which
/// the ceiling override permits regardless of the commit-rate rule — refreshes
/// the budget, and sends succeed again.
#[tokio::test]
async fn stale_channel_blocks_then_unblocks_after_rekey() {
    let channel_id = E2EE_CHANNEL_ID_FLOOR + 50_103;
    let s = setup_owner_joiner(channel_id, true).await;
    let TwoClientSetup {
        core:
            OwnerCore {
                owner_kp,
                owner_dev,
                server_id,
                owner_transport,
                mut owner_chain,
                key,
                owner_store,
                owner_hash,
                mut owner_group,
                ..
            },
        ..
    } = s;

    let owner_actor = actor(&owner_kp, &owner_dev, &server_id);

    // Spend the whole freshness budget at the current epoch (500 sealed posts).
    const CEILING: u32 = 500;
    for i in 0..CEILING {
        let fill_ctx = SealContext {
            key: &key,
            generation: 0,
            store: &owner_store,
            content: "ceil-fill",
            reply_to: None,
            attachments: &[],
        };
        send_sealed(
            &owner_transport,
            &owner_actor,
            &mut owner_chain,
            &fill_ctx,
            &mut owner_group,
            &SendEligibility::confirmed(),
        )
        .await
        .unwrap_or_else(|e| panic!("sealed post {i} should fold, got {e}"));
    }

    // The next send hits the freshness ceiling.
    let over_ctx = SealContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        content: "over the ceiling",
        reply_to: None,
        attachments: &[],
    };
    let err = send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &over_ctx,
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .unwrap_err();
    assert!(
        err.is_freshness_ceiling_reached(),
        "expected the freshness-ceiling gate, got {err}"
    );

    // Rekey: the ceiling override makes this permitted despite the rate rule.
    let rctx = RekeyContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };
    rekey_channel(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &rctx,
        &mut owner_group,
    )
    .await
    .unwrap();

    // Unblocked: a fresh send succeeds at the new epoch.
    let fresh_ctx = SealContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        content: "sends resume after the rekey",
        reply_to: None,
        attachments: &[],
    };
    send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &fresh_ctx,
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .unwrap();
}

// ---------------------------------------------------------------------------
// Test 4 — device-loss rejoin via store re-provisioning
// ---------------------------------------------------------------------------

/// SPEC TEST 4 (exact — the multi-device case C7 names for H1): the owner's
/// SECOND device O2 confirms a leaf, then loses its on-disk store (resume is
/// terminal). The recovery path `reprovision_device` self-revokes the old O2
/// device, discharges the dead leaf's drift, mints a FRESH device O2', and the
/// still-healthy O1 steward self-adds it; O2' then joins and confirms — the
/// identity has rejoined (and the discharge un-seals the channel).
#[tokio::test]
async fn device_loss_rejoin_via_reprovision() {
    let channel_id = E2EE_CHANNEL_ID_FLOOR + 50_104;
    let core = setup_owner_core(channel_id).await;
    let OwnerCore {
        owner_kp,
        owner_dev,
        server_id,
        owner_transport,
        mut owner_chain,
        key,
        owner_store,
        owner_hash,
        mut owner_group,
        ..
    } = core;

    let owner_actor = actor(&owner_kp, &owner_dev, &server_id);

    // 1. Owner self-adds a second device O2.
    let o2_dev = Keypair::generate();
    let o2_dir = temp_dir("o2");
    let (o2_store, o2_hash) = create_joiner_store(&o2_dir, &key).unwrap();
    let steward_ctx = StewardContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };
    let o2_ctx = OwnDeviceContext {
        identity: &owner_kp,
        new_device: &o2_dev,
        new_store: &o2_store,
        new_store_instance_hash: &o2_hash,
        steward: &steward_ctx,
    };
    let mut o2_chain = ChainState::default();
    add_own_device(
        &owner_transport,
        &o2_ctx,
        &mut o2_chain,
        &owner_actor,
        &mut owner_chain,
        &mut owner_group,
    )
    .await
    .unwrap();

    // 2. O2 joins and confirms its leaf.
    let o2_actor = actor(&owner_kp, &o2_dev, &server_id);
    let welcomes = fetch_pending_welcomes(&owner_transport, &o2_actor, Some(channel_id), 0)
        .await
        .unwrap();
    assert_eq!(welcomes.len(), 1, "O2 should find exactly one Welcome");
    let pending = &welcomes[0];
    let (o2_group, o2_join) = join_channel(&o2_store, &pending.welcome).unwrap();
    let confirmation = confirm_leaf(
        &owner_transport,
        &o2_actor,
        &mut o2_chain,
        &key,
        &o2_hash,
        pending,
        &o2_join,
    )
    .await
    .unwrap();
    assert!(confirmation.can_send(), "O2 confirmed its leaf");

    // 3. O2 loses its store: the file is gone, resume is terminal.
    drop(o2_group);
    drop(o2_store);
    std::fs::remove_file(key.mls_store_path(&o2_dir).unwrap()).unwrap();
    match resume_store(&o2_dir, &key) {
        Ok(_) => panic!("resume of a lost store must be terminal"),
        Err(farder_e2ee_client::E2eeError::StoreResumeTerminal(_)) => {}
        Err(other) => panic!("expected StoreResumeTerminal, got {other}"),
    }

    // 4. Reprovision: O2 (key still in hand) self-revokes, and the healthy O1
    //    steward self-adds a FRESH device O2'.
    let o2_fresh_dev = Keypair::generate();
    let o2_fresh_dir = temp_dir("o2-fresh");
    let (o2_fresh_store, o2_fresh_hash) = create_joiner_store(&o2_fresh_dir, &key).unwrap();
    let fresh_steward_ctx = StewardContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };
    let repro_ctx = ReprovisionContext {
        old_device: &o2_dev,
        fresh: OwnDeviceContext {
            identity: &owner_kp,
            new_device: &o2_fresh_dev,
            new_store: &o2_fresh_store,
            new_store_instance_hash: &o2_fresh_hash,
            steward: &fresh_steward_ctx,
        },
    };
    let mut o2_old_chain = o2_chain;
    let mut o2_fresh_chain = ChainState::default();
    let _repro = reprovision_device(
        &owner_transport,
        &repro_ctx,
        ReprovisionLive {
            old_chain: &mut o2_old_chain,
            new_chain: &mut o2_fresh_chain,
            steward: owner_actor,
            steward_chain: &mut owner_chain,
            group: &mut owner_group,
        },
    )
    .await
    .unwrap();

    // 5. O2' joins and confirms: the identity has rejoined.
    let o2_fresh_actor = actor(&owner_kp, &o2_fresh_dev, &server_id);
    let fresh_welcomes =
        fetch_pending_welcomes(&owner_transport, &o2_fresh_actor, Some(channel_id), 0)
            .await
            .unwrap();
    assert_eq!(fresh_welcomes.len(), 1, "O2' should find exactly one Welcome");
    let fresh_pending = &fresh_welcomes[0];
    let (_fresh_group, fresh_join) = join_channel(&o2_fresh_store, &fresh_pending.welcome).unwrap();
    let confirmation2 = confirm_leaf(
        &owner_transport,
        &o2_fresh_actor,
        &mut o2_fresh_chain,
        &key,
        &o2_fresh_hash,
        fresh_pending,
        &fresh_join,
    )
    .await
    .unwrap();
    assert!(confirmation2.can_send(), "the fresh device rejoined the channel");
}

// ---------------------------------------------------------------------------
// Test 5 — partial reset is refused with the exact-cover error
// ---------------------------------------------------------------------------

/// SPEC TEST 5 (exact): `reset_group` with a member MISSING from the reset's
/// member set (empty, in a channel that still owes the joiner a leaf) is
/// rejected by the fold with the `"non-selective reset"` exact-cover error.
#[tokio::test]
async fn partial_reset_is_refused_with_the_exact_cover_error() {
    let channel_id = E2EE_CHANNEL_ID_FLOOR + 50_105;
    let s = setup_owner_joiner(channel_id, true).await;
    let TwoClientSetup {
        core:
            OwnerCore {
                owner_kp,
                owner_dev,
                server_id,
                owner_transport,
                mut owner_chain,
                key,
                owner_store,
                owner_hash,
                ..
            },
        ..
    } = s;

    let owner_actor = actor(&owner_kp, &owner_dev, &server_id);
    let ctx = ResetContext {
        key: &key,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };

    // Reset with NO members: the fold's member_leaf_set still owes the joiner a
    // leaf, so the empty Welcome cover is a non-selective (partial) reset.
    let err = reset_group(&owner_transport, &owner_actor, &mut owner_chain, &ctx, 0, &[])
        .await
        .unwrap_err();

    match err {
        farder_e2ee_client::E2eeError::Transport(t) => {
            assert!(
                t.rejection_reason().contains("non-selective reset"),
                "expected the exact-cover error, got: {}",
                t.rejection_reason()
            );
        }
        other => panic!("expected a Transport rejection, got {other}"),
    }
}

// ---------------------------------------------------------------------------
// Test 6 — a revoked member device's cert no longer resolves (S1/C1)
// ---------------------------------------------------------------------------

/// F2's second clause, end-to-end over the real server: the owner revokes a
/// member's device with `revoke_device` (owner-revoke form — the fold's
/// `is_owner` arm authorizes it), which the server accepts and both serves back
/// through the widened `FetchDeviceCerts` stream (S1) and broadcasts as a
/// server-scoped `MlsControlEvent`. A subsequent `build_cert_resolver` for that
/// member must then NOT return the revoked device's cert (C1's
/// revocation-aware resolver folds the `DeviceRevoked` events it fetched).
#[tokio::test]
async fn a_revoked_members_device_cert_no_longer_resolves() {
    let channel_id = E2EE_CHANNEL_ID_FLOOR + 50_106;
    let s = setup_owner_joiner(channel_id, true).await;
    let TwoClientSetup {
        core:
            OwnerCore {
                owner_kp,
                owner_dev,
                server_id,
                owner_transport,
                mut owner_chain,
                ..
            },
        joiner_kp,
        joiner_dev,
        joiner_transport,
        ..
    } = s;

    let owner_actor = actor(&owner_kp, &owner_dev, &server_id);
    let joiner_member = DeclaredMember {
        identity: joiner_kp.public_key(),
        device: device_id(&joiner_dev.public_key()),
    };

    // Positive control: before the revocation the resolver returns the joiner's
    // genuine cert — so the later negative is revocation, not a broken resolver.
    let before = build_cert_resolver(&joiner_transport, std::slice::from_ref(&joiner_member))
        .await
        .unwrap();
    assert!(
        before
            .device_cert(&joiner_kp.public_key(), &device_id(&joiner_dev.public_key()))
            .is_some(),
        "the joiner's cert must resolve before the revocation"
    );

    // Owner revokes the joiner's device.
    revoke_device(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        device_id(&joiner_dev.public_key()),
    )
    .await
    .unwrap();

    // The revoked device's cert must no longer resolve.
    let after = build_cert_resolver(&joiner_transport, std::slice::from_ref(&joiner_member))
        .await
        .unwrap();
    assert!(
        after
            .device_cert(&joiner_kp.public_key(), &device_id(&joiner_dev.public_key()))
            .is_none(),
        "a revoked device's cert must not resolve"
    );
}

// ---------------------------------------------------------------------------
// Test 7 — the freshness ceiling does not brick a channel (sub-5b K1/K6)
// ---------------------------------------------------------------------------

/// **The test that would have caught the bricking bug.**
///
/// `FRESHNESS_CEILING_EVENTS = 500`: once 500 channel events accumulate with no
/// accepted commit, the fold refuses sealed content "until somebody rekeys".
/// 5a built `rekey_channel` and shipped it dormant — nothing called it, and the
/// client's send path keyed on `stale-epoch` alone. So an ordinary E2EE channel
/// stopped accepting messages after ~500 of them, permanently, reachable by
/// nothing more exotic than using the product.
///
/// This drives a real channel over the ceiling against the real fold, twice:
/// once with the plain send path (proving it seals — the bug), and once through
/// `send_sealed_keepalive` (proving it keeps working — the fix).
#[tokio::test]
async fn the_freshness_ceiling_does_not_brick_a_channel() {
    let channel_id = E2EE_CHANNEL_ID_FLOOR + 50_107;
    let core = setup_owner_core(channel_id).await;
    let OwnerCore {
        owner_kp,
        owner_dev,
        server_id,
        owner_transport,
        mut owner_chain,
        key,
        owner_store,
        owner_hash,
        mut owner_group,
        ..
    } = core;

    let owner_actor = actor(&owner_kp, &owner_dev, &server_id);
    let seal = |content: &'static str| SealContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        content,
        reply_to: None,
        attachments: &[],
    };

    // 1. Spend the budget with the PLAIN send path until the fold seals the
    //    channel. This is the bug, observed rather than argued.
    let mut sent = 0u32;
    let sealed_at = loop {
        match send_sealed(
            &owner_transport,
            &owner_actor,
            &mut owner_chain,
            &seal("filling the freshness budget"),
            &mut owner_group,
            &SendEligibility::confirmed(),
        )
        .await
        {
            Ok(_) => {
                sent += 1;
                assert!(
                    sent < 600,
                    "the freshness ceiling never engaged after {sent} sends — \
                     if the ceiling moved, this test must move with it"
                );
            }
            Err(e) => {
                assert!(
                    e.is_freshness_ceiling_reached(),
                    "expected the ceiling to seal the channel, got {e}"
                );
                break sent;
            }
        }
    };
    assert!(
        sealed_at >= 400,
        "the ceiling engaged suspiciously early ({sealed_at} sends)"
    );

    // 2. The channel is now BRICKED for the plain path: it stays sealed.
    let still_sealed = send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &seal("still blocked"),
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .unwrap_err();
    assert!(still_sealed.is_freshness_ceiling_reached());

    // 3. The keep-alive path clears it: one rekey, then the message goes out.
    let rekey_ctx = RekeyContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };
    let drift_ctx = DriftDischargeContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };
    let outcome = send_sealed_keepalive(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &seal(OWNER_PLAINTEXT),
        &KeepaliveRepairs {
            rekey: &rekey_ctx,
            drift: &drift_ctx,
            dead: &[],
        },
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .expect("the keep-alive path must clear a ceiling seal");
    assert_eq!(
        outcome.action,
        KeepaliveAction::RekeyedThenSent,
        "the ceiling must have been cleared by a rekey, not by luck"
    );

    // 4. And the budget is genuinely reset — an ordinary send works again.
    send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &seal("after the rekey"),
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .expect("an accepted commit zeroes the freshness budget");
}

// ---------------------------------------------------------------------------
// Test 8 — a ban does not brick a channel either (sub-5b K3/K6)
// ---------------------------------------------------------------------------

/// The second bricking path. A ban turns the banned member's leaf into drift,
/// and drift SEALS the channel until a remaining member authors a remove-commit.
/// 5a built `discharge_drift` and shipped it dormant; nothing called it. So
/// banning someone stopped the channel accepting messages, immediately and
/// permanently.
///
/// A rekey is NOT the answer here and this test pins that too: the fold requires
/// a discharging commit's removes to intersect `pending_removals`, so the
/// keep-alive path must pick the right operation, not just "commit something".
#[tokio::test]
async fn a_ban_does_not_brick_a_channel() {
    let channel_id = E2EE_CHANNEL_ID_FLOOR + 50_108;
    let s = setup_owner_joiner(channel_id, true).await;
    let TwoClientSetup {
        core:
            OwnerCore {
                owner_kp,
                owner_dev,
                server_id,
                owner_transport,
                mut owner_chain,
                key,
                owner_store,
                owner_hash,
                mut owner_group,
                ..
            },
        joiner_kp,
        joiner_dev,
        ..
    } = s;

    let owner_actor = actor(&owner_kp, &owner_dev, &server_id);
    let seal = |content: &'static str| SealContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        content,
        reply_to: None,
        attachments: &[],
    };
    let rekey_ctx = RekeyContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };
    let drift_ctx = DriftDischargeContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };

    // Healthy to start with.
    send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &seal("before the ban"),
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .expect("a healthy channel accepts sealed content");

    // Ban the joiner: their confirmed leaf becomes drift and seals the channel.
    let ban = build_next_event(
        &owner_dev,
        &owner_kp,
        &server_id,
        &owner_chain,
        event_now_secs(),
        EventPayload::MemberBanned {
            member: joiner_kp.public_key(),
        },
    );
    owner_transport.submit_event(&ban).await.expect("ban accepted");
    owner_chain.advance(&ban);

    let sealed = send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &seal("blocked by drift"),
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .unwrap_err();
    assert!(
        sealed.is_sealed_pending_removals(),
        "a ban must seal the channel on drift, got {sealed}"
    );

    // The client's view of `pending_removals`: the owner is still live, the
    // banned joiner is not. `dead_leaves` derives it by subtraction.
    let live = vec![DeclaredMember {
        identity: owner_kp.public_key(),
        device: device_id(&owner_dev.public_key()),
    }];
    let dead = dead_leaves(&owner_group, &live).expect("derive dead leaves");
    assert_eq!(dead.len(), 1, "exactly the banned member's leaf is drift");
    assert_eq!(dead[0].identity, joiner_kp.public_key());
    assert_eq!(dead[0].device, device_id(&joiner_dev.public_key()));

    // The keep-alive path discharges it and the message goes out.
    let outcome = send_sealed_keepalive(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &seal(OWNER_PLAINTEXT),
        &KeepaliveRepairs {
            rekey: &rekey_ctx,
            drift: &drift_ctx,
            dead: &dead,
        },
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .expect("the keep-alive path must clear a drift seal");
    assert_eq!(
        outcome.action,
        KeepaliveAction::DischargedThenSent,
        "drift must be cleared by a REMOVE commit, not by a rekey"
    );

    // The channel stays usable afterwards.
    send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &seal("after the discharge"),
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .expect("discharging the drift un-seals the channel");
}


// ---------------------------------------------------------------------------
// Test 9 — two key refreshes at the same moment do not fork the channel
// ---------------------------------------------------------------------------

/// Apply, in order, every commit in the control plane that moves `group` on
/// from its current epoch — what the app's steward does.
async fn catch_up(
    t: &QuicE2eeTransport,
    store: &FarderMlsStore,
    group: &mut MlsChannelGroup,
    channel_id: u64,
) -> usize {
    use farder_e2ee_client::{
        fetch_mls_control_exhaustive, process_incoming_commit, DeclaredCommit,
        IncomingCommitOutcome,
    };
    let (events, _) = fetch_mls_control_exhaustive(t, channel_id, 0).await.unwrap();
    let mut applied = 0;
    for event in &events {
        if let EventPayload::MlsCommit {
            epoch,
            mls_message,
            adds,
            removes,
            post_tree_hash,
            ..
        } = &event.core.payload
        {
            if *epoch != group.epoch() {
                continue;
            }
            let declared = DeclaredCommit {
                epoch: *epoch,
                adds: adds.clone(),
                removes: removes.clone(),
                post_tree_hash: *post_tree_hash,
            };
            let members: Vec<DeclaredMember> = adds
                .iter()
                .map(|a| DeclaredMember {
                    identity: a.identity.clone(),
                    device: a.device.clone(),
                })
                .collect();
            let certs = build_cert_resolver(t, &members).await.unwrap();
            match process_incoming_commit(store, group, mls_message, &declared, &certs).unwrap() {
                IncomingCommitOutcome::Applied { .. } => applied += 1,
                other => panic!("commit at epoch {epoch} did not apply: {other:?}"),
            }
        }
    }
    applied
}

/// The bug the two-app suite found: right after the owner adds a friend, both
/// apps refresh their keys on their next send. Only one refresh can win an
/// epoch. The loser's refresh used to be merged locally BEFORE the server
/// answered, so the refused device sat on a private epoch nobody else had,
/// skipped the winner's commit as an "old repeat", and from then on no message
/// opened in either direction.
///
/// A refused refresh must leave the group exactly where it was, so the loser
/// simply applies the winner's commit and both sides keep talking.
#[tokio::test]
async fn two_key_refreshes_at_once_do_not_fork_the_channel() {
    let channel_id = E2EE_CHANNEL_ID_FLOOR + 50_109;
    let s = setup_owner_joiner(channel_id, true).await;
    let TwoClientSetup {
        core:
            OwnerCore {
                owner_kp,
                owner_dev,
                server_id,
                owner_transport,
                mut owner_chain,
                key,
                owner_store,
                owner_hash,
                mut owner_group,
                ..
            },
        joiner_kp,
        joiner_dev,
        joiner_transport,
        joiner_store,
        mut joiner_group,
        mut joiner_chain,
        ..
    } = s;
    let owner_actor = actor(&owner_kp, &owner_dev, &server_id);
    let joiner_actor = actor(&joiner_kp, &joiner_dev, &server_id);
    let start = owner_group.epoch();
    assert_eq!(joiner_group.epoch(), start, "both sides start in step");

    // 1. The joiner's refresh wins the epoch (its first commit: exempt).
    let joiner_hash = joiner_store.store_instance_hash();
    let jctx = RekeyContext {
        key: &key,
        generation: 0,
        store: &joiner_store,
        store_instance_hash: &joiner_hash,
    };
    rekey_channel(&joiner_transport, &joiner_actor, &mut joiner_chain, &jctx, &mut joiner_group)
        .await
        .expect("the joiner's refresh is accepted");
    assert_eq!(joiner_group.epoch(), start + 1);

    // 2. The owner's refresh, authored in the same epoch, loses.
    let octx = RekeyContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };
    let refused = rekey_channel(&owner_transport, &owner_actor, &mut owner_chain, &octx, &mut owner_group)
        .await
        .expect_err("only one commit can win an epoch");
    assert!(
        !refused.is_diverged(),
        "a refused refresh must not leave the group diverged, got {refused}"
    );
    assert_eq!(
        owner_group.epoch(),
        start,
        "a refused refresh must leave the owner's group where it was"
    );

    // 3. The owner applies the winner's commit and is back in step.
    assert_eq!(catch_up(&owner_transport, &owner_store, &mut owner_group, channel_id).await, 1);
    assert_eq!(owner_group.epoch(), joiner_group.epoch());

    // 4. Messages open both ways. Reload each group from its store first, as
    //    the app does on every command, so the refusal left nothing stale on
    //    disk either.
    let mut owner_group = MlsChannelGroup::load(
        &owner_store,
        &farder_mls::credential::DeviceSigner(&owner_dev),
        farder_e2ee_client::channel_group_id(&server_id, channel_id, 0).as_bytes(),
    )
    .unwrap()
    .expect("owner group persists");
    assert_eq!(owner_group.epoch(), joiner_group.epoch(), "the store agrees");

    let seal = |store, content| SealContext {
        key: &key,
        generation: 0,
        store,
        content,
        reply_to: None,
        attachments: &[],
    };
    send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &seal(&owner_store, OWNER_PLAINTEXT),
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .expect("the owner can send after catching up");
    let ct = fetch_ciphertext_by_author(&joiner_transport, channel_id, &owner_kp.public_key()).await;
    match receive_sealed(&joiner_store, &mut joiner_group, ct) {
        SealedOutcome::Decrypted(env) => assert_eq!(env.content, OWNER_PLAINTEXT),
        other => panic!("the joiner could not open the owner's message: {other:?}"),
    }

    send_sealed(
        &joiner_transport,
        &joiner_actor,
        &mut joiner_chain,
        &seal(&joiner_store, JOINER_PLAINTEXT),
        &mut joiner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .expect("the joiner can send");
    let ct = fetch_ciphertext_by_author(&owner_transport, channel_id, &joiner_kp.public_key()).await;
    match receive_sealed(&owner_store, &mut owner_group, ct) {
        SealedOutcome::Decrypted(env) => assert_eq!(env.content, JOINER_PLAINTEXT),
        other => panic!("the owner could not open the joiner's message: {other:?}"),
    }
}

/// The same race as `two_key_refreshes_at_once_do_not_fork_the_channel`, for an
/// ADD. The joiner's refresh wins the epoch; the owner, still authoring in the
/// old epoch, tries to add a third member and is refused. The add used to be
/// merged locally BEFORE the server answered (one epoch ahead, `is_diverged()`,
/// heavy recovery). It is now staged: a refusal leaves the owner's group
/// untouched, the owner catches up, and the retried add succeeds.
#[tokio::test]
async fn an_add_that_loses_the_epoch_race_leaves_the_group_unchanged() {
    let channel_id = E2EE_CHANNEL_ID_FLOOR + 50_110;
    let s = setup_owner_joiner(channel_id, true).await;
    let TwoClientSetup {
        core:
            OwnerCore {
                owner_kp,
                owner_dev,
                server_id,
                owner_transport,
                mut owner_chain,
                key,
                owner_store,
                owner_hash,
                mut owner_group,
                invite_code,
                addr,
                _endpoint,
                ..
            },
        joiner_kp,
        joiner_dev,
        joiner_transport,
        joiner_store,
        mut joiner_group,
        mut joiner_chain,
        ..
    } = s;
    let owner_actor = actor(&owner_kp, &owner_dev, &server_id);
    let joiner_actor = actor(&joiner_kp, &joiner_dev, &server_id);
    let start = owner_group.epoch();

    // A third member: mesh-joins the server and publishes a KeyPackage.
    let third_kp = Keypair::generate();
    let third_dev = Keypair::generate();
    let (third_transport, _third_conn) =
        connect_identity(&_endpoint, addr, &third_kp, Some(&invite_code), None).await;
    let now = event_now_secs();
    let third_da = Event::next(
        &third_dev,
        third_kp.public_key(),
        server_id.clone(),
        None,
        owner_chain.lamport,
        now,
        EventPayload::DeviceAuthorized {
            cert: DeviceCert::create(&third_kp, &third_dev.public_key(), now),
        },
    );
    submit_raw(&third_transport, &third_da).await;
    let invite_event_hash = match request(
        &third_transport,
        ServerRequest::ResolveInvite { code: invite_code.clone() },
    )
    .await
    {
        ServerResponse::InviteResolved { invite_event: Some(h) } => h,
        other => panic!("expected a resolved invite event, got {other:?}"),
    };
    let third_join = Event::next(
        &third_dev,
        third_kp.public_key(),
        server_id.clone(),
        Some(&third_da),
        third_da.core.lamport,
        now,
        EventPayload::MemberJoined {
            member: third_kp.public_key(),
            invite: invite_event_hash,
        },
    );
    submit_raw(&third_transport, &third_join).await;
    let mut third_chain = ChainState::default();
    third_chain.advance(&third_da);
    third_chain.advance(&third_join);
    let third_actor = actor(&third_kp, &third_dev, &server_id);
    let (third_store, third_hash) = create_joiner_store(&temp_dir("third"), &key).unwrap();
    publish_key_package(&third_transport, &third_actor, &mut third_chain, &third_store, &third_hash)
        .await
        .unwrap();
    let third_member = DeclaredMember {
        identity: third_kp.public_key(),
        device: device_id(&third_dev.public_key()),
    };

    // 1. The joiner's refresh wins the epoch.
    let jhash = joiner_store.store_instance_hash();
    let jctx = RekeyContext {
        key: &key,
        generation: 0,
        store: &joiner_store,
        store_instance_hash: &jhash,
    };
    rekey_channel(&joiner_transport, &joiner_actor, &mut joiner_chain, &jctx, &mut joiner_group)
        .await
        .expect("the joiner's refresh is accepted");
    assert_eq!(joiner_group.epoch(), start + 1);

    // 2. The owner's add, authored in the old epoch, is refused.
    let sctx = StewardContext {
        key: &key,
        generation: 0,
        store: &owner_store,
        store_instance_hash: &owner_hash,
    };
    let refused = add_member(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &sctx,
        &mut owner_group,
        &third_member,
    )
    .await
    .expect_err("an add authored in a lost epoch is refused");
    assert!(
        !refused.is_diverged(),
        "a refused add must not leave the group diverged, got {refused}"
    );
    assert_eq!(owner_group.epoch(), start, "the owner's group is unchanged");
    assert!(!owner_group.has_staged_own_commit(), "nothing is left staged");

    // 3. The owner catches up, then the add succeeds.
    assert_eq!(catch_up(&owner_transport, &owner_store, &mut owner_group, channel_id).await, 1);
    assert_eq!(owner_group.epoch(), joiner_group.epoch());
    add_member(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &sctx,
        &mut owner_group,
        &third_member,
    )
    .await
    .expect("the retried add is accepted");

    // 4. The third member joins; the joiner catches up; all three read each other.
    let welcomes = fetch_pending_welcomes(&third_transport, &third_actor, Some(channel_id), 0)
        .await
        .unwrap();
    assert_eq!(welcomes.len(), 1);
    let (mut third_group, info) = join_channel(&third_store, &welcomes[0].welcome).unwrap();
    confirm_leaf(
        &third_transport,
        &third_actor,
        &mut third_chain,
        &key,
        &third_hash,
        &welcomes[0],
        &info,
    )
    .await
    .unwrap();
    assert_eq!(catch_up(&joiner_transport, &joiner_store, &mut joiner_group, channel_id).await, 1);
    assert_eq!(owner_group.epoch(), joiner_group.epoch());
    assert_eq!(owner_group.epoch(), third_group.epoch());

    let seal = |store, content| SealContext {
        key: &key,
        generation: 0,
        store,
        content,
        reply_to: None,
        attachments: &[],
    };
    send_sealed(
        &owner_transport,
        &owner_actor,
        &mut owner_chain,
        &seal(&owner_store, OWNER_PLAINTEXT),
        &mut owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .expect("the owner sends");
    let ct = fetch_ciphertext_by_author(&joiner_transport, channel_id, &owner_kp.public_key()).await;
    match receive_sealed(&joiner_store, &mut joiner_group, ct.clone()) {
        SealedOutcome::Decrypted(env) => assert_eq!(env.content, OWNER_PLAINTEXT),
        other => panic!("the joiner could not open the owner's message: {other:?}"),
    }
    match receive_sealed(&third_store, &mut third_group, ct) {
        SealedOutcome::Decrypted(env) => assert_eq!(env.content, OWNER_PLAINTEXT),
        other => panic!("the third member could not open the owner's message: {other:?}"),
    }

    send_sealed(
        &joiner_transport,
        &joiner_actor,
        &mut joiner_chain,
        &seal(&joiner_store, JOINER_PLAINTEXT),
        &mut joiner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .expect("the joiner sends");
    let ct = fetch_ciphertext_by_author(&owner_transport, channel_id, &joiner_kp.public_key()).await;
    for (store, group) in [(&owner_store, &mut owner_group), (&third_store, &mut third_group)] {
        match receive_sealed(store, group, ct.clone()) {
            SealedOutcome::Decrypted(env) => assert_eq!(env.content, JOINER_PLAINTEXT),
            other => panic!("could not open the joiner's message: {other:?}"),
        }
    }
}

// ---------------------------------------------------------------------------
// An add whose answer is lost still delivers its Welcome
// ---------------------------------------------------------------------------

/// A transport that can drop the server's REPLY to one submit AFTER the server
/// accepted it: the event is on the log, the caller sees a transport error.
struct LossyTransport<'a> {
    inner: &'a QuicE2eeTransport,
    drop_next_reply: std::sync::atomic::AtomicBool,
}

impl E2eeTransport for LossyTransport<'_> {
    fn submit_event(
        &self,
        event: &Event,
    ) -> impl Future<Output = Result<EventAccepted, TransportError>> + Send {
        let event = event.clone();
        async move {
            let accepted = self.inner.submit_event(&event).await;
            if self.drop_next_reply.swap(false, Ordering::SeqCst) {
                accepted.expect("the server accepted the event whose reply we drop");
                return Err(TransportError::transport("reply lost after the server accepted"));
            }
            accepted
        }
    }
    fn fetch_welcomes(
        &self,
        channel_id: Option<u64>,
        since_accept_seq: u64,
    ) -> impl Future<Output = Result<Welcomes, TransportError>> + Send {
        self.inner.fetch_welcomes(channel_id, since_accept_seq)
    }
    fn fetch_mls_control(
        &self,
        channel_id: u64,
        since_accept_seq: u64,
    ) -> impl Future<Output = Result<MlsControl, TransportError>> + Send {
        self.inner.fetch_mls_control(channel_id, since_accept_seq)
    }
    fn fetch_key_packages(
        &self,
        member: &PublicKey,
        device: &str,
    ) -> impl Future<Output = Result<Vec<Vec<u8>>, TransportError>> + Send {
        self.inner.fetch_key_packages(member, device)
    }
    fn fetch_device_certs(
        &self,
        identity: &PublicKey,
    ) -> impl Future<Output = Result<Vec<Vec<u8>>, TransportError>> + Send {
        self.inner.fetch_device_certs(identity)
    }
    fn fetch_history_v2(
        &self,
        channel_id: u64,
        before_id: Option<u64>,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<MessageInfoV2>, TransportError>> + Send {
        self.inner.fetch_history_v2(channel_id, before_id, limit)
    }
}

/// The owner adds a joiner and the server accepts the commit, but the answer
/// never reaches the owner. The add stays staged and the Welcome comes back in
/// the error. The owner settles from the log, submits the kept Welcome, and the
/// joiner joins from it; both then read each other. Before the fix the Welcome
/// died with `add_member`'s stack frame, so the joiner never found one.
#[tokio::test]
async fn an_add_whose_answer_was_lost_still_delivers_its_welcome() {
    let channel_id = E2EE_CHANNEL_ID_FLOOR + 50_120;
    let mut core = setup_owner_core(channel_id).await;
    let PreparedJoiner {
        joiner_kp,
        joiner_dev,
        joiner_transport,
        joiner_conn: _joiner_conn,
        joiner_store,
        joiner_hash,
        mut joiner_chain,
    } = prepare_joiner(&core).await;
    let owner_actor = actor(&core.owner_kp, &core.owner_dev, &core.server_id);
    let joiner_actor = actor(&joiner_kp, &joiner_dev, &core.server_id);
    let me = device_id(&core.owner_dev.public_key());
    let member = DeclaredMember {
        identity: joiner_kp.public_key(),
        device: device_id(&joiner_dev.public_key()),
    };
    let ctx = StewardContext {
        key: &core.key,
        generation: 0,
        store: &core.owner_store,
        store_instance_hash: &core.owner_hash,
    };
    let start = core.owner_group.epoch();

    // 1. The add: the server takes the commit, the answer is lost.
    let lossy = LossyTransport {
        inner: &core.owner_transport,
        drop_next_reply: std::sync::atomic::AtomicBool::new(true),
    };
    let err = add_member(
        &lossy,
        &owner_actor,
        &mut core.owner_chain,
        &ctx,
        &mut core.owner_group,
        &member,
    )
    .await
    .expect_err("no answer");
    let farder_e2ee_client::E2eeError::AddAnswerLost { unsent, .. } = err else {
        panic!("expected AddAnswerLost, got {err}");
    };
    assert!(core.owner_group.has_staged_own_commit());
    assert_eq!(core.owner_group.epoch(), start);

    // The joiner finds NO Welcome yet: nothing was sent for an unsettled commit.
    let none = fetch_pending_welcomes(&joiner_transport, &joiner_actor, Some(channel_id), 0)
        .await
        .unwrap();
    assert!(none.is_empty(), "no Welcome before the commit is settled");

    // 2. The owner settles from the log: the commit is ours and accepted.
    let (events, _) =
        farder_e2ee_client::fetch_mls_control_exhaustive(&core.owner_transport, channel_id, 0)
            .await
            .unwrap();
    let (how, accepted) = farder_e2ee_client::settle_staged_refresh(
        &core.owner_store,
        &mut core.owner_group,
        &events,
        &me,
    )
    .unwrap();
    assert_eq!(how, farder_e2ee_client::StagedCommitSettled::WasAccepted);
    let commit = accepted.expect("the accepted commit");
    core.owner_chain.advance(commit);
    assert_eq!(core.owner_group.epoch(), start + 1);

    // 3. The kept Welcome goes out, once.
    farder_e2ee_client::submit_unsent_welcome(
        &core.owner_transport,
        &owner_actor,
        &mut core.owner_chain,
        &core.key,
        &unsent,
        commit,
    )
    .await
    .expect("the kept Welcome is accepted");

    // 4. The joiner joins from it and confirms; both read each other.
    let welcomes = fetch_pending_welcomes(&joiner_transport, &joiner_actor, Some(channel_id), 0)
        .await
        .unwrap();
    assert_eq!(welcomes.len(), 1, "the joiner finds exactly one Welcome");
    let (mut joiner_group, info) = join_channel(&joiner_store, &welcomes[0].welcome).unwrap();
    confirm_leaf(
        &joiner_transport,
        &joiner_actor,
        &mut joiner_chain,
        &core.key,
        &joiner_hash,
        &welcomes[0],
        &info,
    )
    .await
    .unwrap();
    assert_eq!(joiner_group.epoch(), core.owner_group.epoch());

    let seal = |store, content| SealContext {
        key: &core.key,
        generation: 0,
        store,
        content,
        reply_to: None,
        attachments: &[],
    };
    send_sealed(
        &core.owner_transport,
        &owner_actor,
        &mut core.owner_chain,
        &seal(&core.owner_store, OWNER_PLAINTEXT),
        &mut core.owner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .expect("the owner sends");
    let ct = fetch_ciphertext_by_author(&joiner_transport, channel_id, &core.owner_kp.public_key())
        .await;
    match receive_sealed(&joiner_store, &mut joiner_group, ct) {
        SealedOutcome::Decrypted(env) => assert_eq!(env.content, OWNER_PLAINTEXT),
        other => panic!("the joiner could not open the owner's message: {other:?}"),
    }
    send_sealed(
        &joiner_transport,
        &joiner_actor,
        &mut joiner_chain,
        &seal(&joiner_store, JOINER_PLAINTEXT),
        &mut joiner_group,
        &SendEligibility::confirmed(),
    )
    .await
    .expect("the joiner sends");
    let ct = fetch_ciphertext_by_author(&core.owner_transport, channel_id, &joiner_kp.public_key())
        .await;
    match receive_sealed(&core.owner_store, &mut core.owner_group, ct) {
        SealedOutcome::Decrypted(env) => assert_eq!(env.content, JOINER_PLAINTEXT),
        other => panic!("the owner could not open the joiner's message: {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Lost submit answer: the device's chain falls behind the server's (issue #12)
// ---------------------------------------------------------------------------

fn invite_payload(tag: &str) -> EventPayload {
    EventPayload::InviteCreated {
        code_hash: invite_code_hash(tag),
        max_uses: 1,
        expires_at: event_now_secs() + 3600,
        requires_approval: false,
    }
}

/// A transport that submits for real but answers `fetch_own_chain_head` with a
/// canned (forged) head, to prove a bad head is never adopted.
struct ForgedHeadTransport<'a> {
    real: &'a QuicE2eeTransport,
    head: Event,
}

impl E2eeTransport for ForgedHeadTransport<'_> {
    fn submit_event(&self, event: &Event) -> impl Future<Output = Result<EventAccepted, TransportError>> + Send {
        self.real.submit_event(event)
    }
    fn fetch_welcomes(&self, _c: Option<u64>, _s: u64) -> impl Future<Output = Result<Welcomes, TransportError>> + Send {
        async { Err(TransportError::transport("unused")) }
    }
    fn fetch_mls_control(&self, _c: u64, _s: u64) -> impl Future<Output = Result<MlsControl, TransportError>> + Send {
        async { Err(TransportError::transport("unused")) }
    }
    fn fetch_key_packages(&self, _m: &PublicKey, _d: &str) -> impl Future<Output = Result<Vec<Vec<u8>>, TransportError>> + Send {
        async { Err(TransportError::transport("unused")) }
    }
    fn fetch_device_certs(&self, _i: &PublicKey) -> impl Future<Output = Result<Vec<Vec<u8>>, TransportError>> + Send {
        async { Err(TransportError::transport("unused")) }
    }
    fn fetch_history_v2(&self, _c: u64, _b: Option<u64>, _l: u32) -> impl Future<Output = Result<Vec<MessageInfoV2>, TransportError>> + Send {
        async { Err(TransportError::transport("unused")) }
    }
    fn fetch_own_chain_head(&self, _d: &str) -> impl Future<Output = Result<Option<Event>, TransportError>> + Send {
        let head = self.head.clone();
        async move { Ok(Some(head)) }
    }
}

/// The owner submits an event the server ACCEPTS, but the answer is "lost": the
/// client-side chain advance is dropped. The next submit is refused with the
/// chain reason; the recovery adopts the server's head (verified) and the
/// re-signed event is accepted.
#[tokio::test]
async fn a_lost_submit_answer_is_recovered_by_adopting_the_own_chain_head() {
    let core = setup_owner_core(E2EE_CHANNEL_ID_FLOOR + 90).await;
    let actor = actor(&core.owner_kp, &core.owner_dev, &core.server_id);
    let mut chain = core.owner_chain.clone();

    // Accepted by the server; the client never sees the answer (no `advance`).
    let lost = build_next_event(&core.owner_dev, &core.owner_kp, &core.server_id, &chain, event_now_secs(), invite_payload("lost-1"));
    submit_raw(&core.owner_transport, &lost).await;
    let stale = chain.clone();

    // Without recovery the device is stuck: a plain submit is refused with the chain reason.
    let stuck = build_next_event(&core.owner_dev, &core.owner_kp, &core.server_id, &chain, event_now_secs(), invite_payload("stuck"));
    let err = core.owner_transport.submit_event(&stuck).await.unwrap_err();
    assert!(err.is_chain_refused(), "expected the chain refusal, got {err:?}");

    // With recovery: adopts the head and the re-signed event is accepted.
    let (sent, _accepted) = farder_e2ee_client::submit_with_chain_recovery(
        &core.owner_transport, &actor, &mut chain, event_now_secs(), invite_payload("after"),
    )
    .await
    .expect("recovery must adopt the head and resubmit");
    assert_eq!(sent.core.seq, lost.core.seq + 1);
    assert_eq!(sent.core.prev.as_deref(), Some(lost.hash().as_str()));
    assert_eq!(chain.next_seq, sent.core.seq + 1);
    assert!(chain.next_seq > stale.next_seq + 1);

    // The server now reports the new event as the head.
    let head = core.owner_transport.fetch_own_chain_head(&device_id(&core.owner_dev.public_key())).await.unwrap();
    assert_eq!(head.map(|e| e.hash()), Some(sent.hash()));
}

/// A head the server cannot honestly produce (signed by another key, or claiming
/// another device) is NOT adopted: the original chain refusal surfaces, and the
/// local chain is untouched.
#[tokio::test]
async fn a_forged_own_chain_head_is_not_adopted() {
    let core = setup_owner_core(E2EE_CHANNEL_ID_FLOOR + 91).await;
    let actor = actor(&core.owner_kp, &core.owner_dev, &core.server_id);
    let mut chain = core.owner_chain.clone();
    let lost = build_next_event(&core.owner_dev, &core.owner_kp, &core.server_id, &chain, event_now_secs(), invite_payload("lost-2"));
    submit_raw(&core.owner_transport, &lost).await;
    let before = chain.clone();

    let attacker = Keypair::generate();
    let other_dev = Keypair::generate();
    // (a) our author + device, but signed by another key.
    let mut core_a = lost.core.clone();
    core_a.seq += 5;
    let signed_by_other_key = Event::sign(core_a, &attacker);
    // (b) validly signed, but by/for a different device of ours.
    let mut core_b = lost.core.clone();
    core_b.seq += 5;
    core_b.device = device_id(&other_dev.public_key());
    let other_device = Event::sign(core_b, &other_dev);
    // (c) another identity's event.
    let mut core_c = lost.core.clone();
    core_c.seq += 5;
    core_c.author = attacker.public_key();
    let other_author = Event::sign(core_c, &core.owner_dev);

    for forged in [signed_by_other_key, other_device, other_author] {
        let t = ForgedHeadTransport { real: &core.owner_transport, head: forged };
        let err = farder_e2ee_client::submit_with_chain_recovery(
            &t, &actor, &mut chain, event_now_secs(), invite_payload("forged"),
        )
        .await
        .unwrap_err();
        assert!(err.is_chain_refused(), "the original error must surface, got {err:?}");
        assert_eq!(chain, before, "a forged head must not touch the local chain");
    }
}

// ---------------------------------------------------------------------------
// A lost answer on ONE event must not strand OTHER kinds of event (issue #16)
// ---------------------------------------------------------------------------

/// The answer to one event is lost (the server took it; the client never advanced).
/// Every later operation that signs on the chain — a KeyPackage publish and the
/// creation of a second E2EE channel, neither of which is `send_sealed` — must
/// still succeed through recovery. Without the recovery these fail with the chain
/// refusal and the device stays stuck.
#[tokio::test]
async fn a_lost_answer_does_not_strand_a_keypackage_publish_or_a_second_channel() {
    let core = setup_owner_core(E2EE_CHANNEL_ID_FLOOR + 92).await;
    let actor = actor(&core.owner_kp, &core.owner_dev, &core.server_id);
    let mut chain = core.owner_chain.clone();

    let lost = build_next_event(&core.owner_dev, &core.owner_kp, &core.server_id, &chain, event_now_secs(), invite_payload("lost-3"));
    submit_raw(&core.owner_transport, &lost).await;

    // KeyPackage publish through the stale chain.
    let published = publish_key_package(&core.owner_transport, &actor, &mut chain, &core.owner_store, &core.owner_hash)
        .await
        .expect("the publish must recover from the lost answer");
    assert!(chain.next_seq > lost.core.seq + 1);
    let head = core.owner_transport.fetch_own_chain_head(&device_id(&core.owner_dev.public_key())).await.unwrap().unwrap();
    assert_eq!(head.hash(), published.event_hash, "the publish landed at the server as our head");
    assert_eq!(head.core.prev.as_deref(), Some(lost.hash().as_str()));

    // A second lost answer, then a second E2EE channel through the stale chain.
    let lost2 = build_next_event(&core.owner_dev, &core.owner_kp, &core.server_id, &chain, event_now_secs(), invite_payload("lost-4"));
    submit_raw(&core.owner_transport, &lost2).await;
    let key2 = ChannelKey::new(core.server_id.clone(), E2EE_CHANNEL_ID_FLOOR + 93).unwrap();
    let spec2 = ChannelSpec { key: key2, name: "second".to_string(), kind: "text".to_string(), parent: None };
    let created = create_e2ee_channel(&core.owner_transport, &actor, &mut chain, &spec2, &temp_dir("second-channel"))
        .await
        .expect("channel creation must recover from the lost answer");
    let head = core.owner_transport.fetch_own_chain_head(&device_id(&core.owner_dev.public_key())).await.unwrap().unwrap();
    assert_eq!(head.hash(), created.event_hash);
    assert_eq!(head.core.prev.as_deref(), Some(lost2.hash().as_str()));
}

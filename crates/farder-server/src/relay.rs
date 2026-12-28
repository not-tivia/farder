//! Relay-mode server transport. Instead of binding a public listener, the
//! server dials a relay, registers under its id (its public key, which it proves to hold), and serves
//! each relay-bridged stream as a client session -- reusing the same auth /
//! main_loop / file-transfer code as direct mode. The server never learns a
//! client's real address (only its relay connection). Voice/datagrams ARE
//! served over the relay via UDP datagrams prefixed with the 4-byte routing
//! handle assigned by the relay (Phase 5b).

use crate::connection::{authenticate, cleanup_session, handle_auxiliary_stream, main_loop};
use crate::state::ServerState;
use crate::webhooks::WebhookAck;
use anyhow::{Context, Result};
use farder_crypto::{identity::Keypair, login::LoginTo};
use farder_protocol::{codec, messages::Message, server::RelayStreamRole};
use quinn::{Endpoint, RecvStream, SendStream};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

// 4-byte big-endian length-prefixed framing. MUST match connection.rs read_frame/write_frame
// AND the relay's read_message/write_message. (Confirm against connection.rs.)
async fn write_framed(send: &mut SendStream, data: &[u8]) -> Result<()> {
    send.write_all(&(data.len() as u32).to_be_bytes()).await?;
    send.write_all(data).await?;
    Ok(())
}
async fn read_framed(recv: &mut RecvStream) -> Result<Vec<u8>> {
    let mut len = [0u8; 4];
    recv.read_exact(&mut len).await?;
    let n = u32::from_be_bytes(len) as usize;
    anyhow::ensure!(n <= 16 * 1024 * 1024, "relay frame too large");
    let mut buf = vec![0u8; n];
    recv.read_exact(&mut buf).await?;
    Ok(buf)
}

/// QUIC client endpoint for the relay. `--relay` names no fingerprint, so any certificate is accepted; the registration proof
/// names the one that was shown, so a stranger in between has nothing to use at the real relay.
fn relay_client_endpoint() -> Result<Endpoint> {
    let mut cfg = farder_tls::client_config(None)?;
    let mut transport = quinn::TransportConfig::default();
    transport.keep_alive_interval(Some(std::time::Duration::from_secs(15)));
    transport.datagram_receive_buffer_size(Some(1 << 20));
    transport.datagram_send_buffer_size(1 << 20);
    cfg.transport_config(Arc::new(transport));
    let mut ep = Endpoint::client("0.0.0.0:0".parse()?)?;
    ep.set_default_client_config(cfg);
    Ok(ep)
}

/// Connect to the relay, register under `server_key`, and serve bridged streams.
/// Reconnects with capped backoff if the relay connection drops.
pub async fn serve_via_relay(state: Arc<ServerState>, relay_addr: SocketAddr, server_key: Arc<Keypair>) -> Result<()> {
    serve_via_relays_until(state, &[relay_addr], server_key, std::future::pending()).await
}

/// The same at every relay in the list, until `stop` resolves; then they are told, which ends every client's stream at once.
pub async fn serve_via_relays_until(state: Arc<ServerState>, relays: &[SocketAddr], server_key: Arc<Keypair>, stop: impl std::future::Future<Output = ()>) -> Result<()> {
    let endpoint = relay_client_endpoint()?;
    let _ = state.server_key.set(Arc::clone(&server_key));
    let own = *server_key.public_key().as_bytes();
    let mut all = tokio::task::JoinSet::new(); // dropped on return, which ends them
    for relay_addr in relays.iter().copied() {
        let (endpoint, server_key, at_own, at_old) = (endpoint.clone(), Arc::clone(&server_key), Arc::clone(&state), Arc::clone(&state));
        all.spawn(async move {
            tokio::select! {
                r = keep_serving(&endpoint, at_own, relay_addr, &server_key, own) => r,
                r = serve_taken_over(&endpoint, at_old, relay_addr, &server_key) => r,
            }
        });
    }
    tokio::select! {
        r = all.join_next() => r.context("no relay to serve at")??,
        _ = stop => {
            info!("stopping");
            crate::shutdown::goodbye(&endpoint).await;
            Ok(())
        }
    }
}

/// Once this machine is the host in the place of the first one: answer under that one's address too, so every invite link goes
/// on working. Its own address stays, for whoever came in by it.
async fn serve_taken_over(endpoint: &Endpoint, state: Arc<ServerState>, relay_addr: SocketAddr, server_key: &Keypair) -> Result<()> {
    let address = loop {
        let found = crate::address::taken_over(&state.db.lock().unwrap(), &state);
        match found {
            Ok(Some(a)) => break a,
            Ok(None) => {}
            Err(e) => warn!("the claim to the old address is not usable: {e:#}"),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    };
    *state.relay_server_id.lock().unwrap() = Some(hex::encode(address)); // new webhook addresses are made with it
    info!("this machine took over: answering under the server's old address too");
    keep_serving(endpoint, state, relay_addr, server_key, address).await
}

/// `address` = the relay id to answer under.
async fn keep_serving(endpoint: &Endpoint, state: Arc<ServerState>, relay_addr: SocketAddr, server_key: &Keypair, address: [u8; 32]) -> Result<()> {
    let mut backoff = Duration::from_millis(500);
    loop {
        let since = std::time::Instant::now();
        if let Err(e) = connect_and_serve(endpoint, relay_addr, server_key, address, &state).await {
            warn!("relay session ended: {}; reconnecting", e);
        }
        // A session that lasted was a good one: come back at once. (It only ever ends with an error, so waiting
        // longer after every end left a server that had been up for months half a minute away after each blip.)
        if since.elapsed() > Duration::from_secs(60) {
            backoff = Duration::from_millis(500);
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// Does the relay have to be shown the claim again? Not for the first one of a server nobody owned yet: it takes nothing from
/// anybody, so its people are not dropped for it. For every change after that, yes.
fn has_to_hear<C: PartialEq>(shown: &mut Option<C>, now: Option<C>) -> bool {
    if *shown == now { return false; }
    let first = shown.is_none();
    *shown = now;
    !first
}

/// How often the server looks whether its owner changed.
const CLAIM_CHECK: Duration = Duration::from_secs(if cfg!(debug_assertions) { 5 } else { 30 });

async fn connect_and_serve(endpoint: &Endpoint, relay_addr: SocketAddr, server_key: &Keypair, server_id: [u8; 32], state: &Arc<ServerState>) -> Result<()> {
    let conn = endpoint.connect(relay_addr, "farder-relay").context("connect relay")?.await.context("relay handshake")?;
    let (mut send, mut recv) = conn.open_bi().await?;
    let claim = crate::address::claim_for(&state.db.lock().unwrap(), state, server_key, &server_id)?;
    let relay = farder_tls::peer_fingerprint(&conn)?;
    write_framed(&mut send, &codec::encode(&Message::RelayRegister { server_id: server_id.to_vec() })?).await?;
    loop {
        match codec::decode(&read_framed(&mut recv).await?)? {
            Message::RelayChallenge { nonce } => {
                let proof = match claim.as_ref().map(|c| c.to_bytes()) {
                    Some(claim) => Message::RelayClaim { signature: farder_crypto::address_claim::sign_proof(server_key, &claim, &relay, &nonce), claim },
                    None => Message::RelayProof { signature: farder_crypto::login::sign_registration(server_key, &relay, &nonce) },
                };
                write_framed(&mut send, &codec::encode(&proof)?).await?;
            }
            Message::RelayNewerHost { claim } => {
                let told = crate::address::newer_host(&state.db.lock().unwrap(), state, &server_id, &claim);
                match told {
                    Ok(()) => anyhow::bail!("another machine is the host of this server now"),
                    Err(e) => anyhow::bail!("another machine has this server's address, and this one does not accept it: {e}"),
                }
            }
            Message::RelayRegistered => break, // at once from a relay that is older than proofs
            Message::RelayError { reason } => anyhow::bail!("the relay refused: {reason}"),
            other => anyhow::bail!("unexpected answer to the registration: {other:?}"),
        }
    }
    info!("registered with relay {}", relay_addr);

    {
        let dg_state = Arc::clone(state);
        let dg_conn = conn.clone();
        tokio::spawn(async move {
            let media_config = crate::media_stream::MediaConfig::default();
            #[allow(clippy::while_let_loop)]
            loop {
                match dg_conn.read_datagram().await {
                    Ok(dg) => {
                        if dg.len() < 4 { continue; }
                        let handle = u32::from_be_bytes([dg[0], dg[1], dg[2], dg[3]]);
                        let sender_pk = { dg_state.relay_voice_handles.read().await.get(&(dg_conn.stable_id(), handle)).copied() };
                        if let Some(pk) = sender_pk {
                            crate::connection::process_inbound_voice_frame(&dg_state, pk, dg.slice(4..), &media_config).await;
                        }
                    }
                    Err(_) => break, // relay connection closed
                }
            }
        });
    }

    let mut shown = claim;
    let mut look = tokio::time::interval(CLAIM_CHECK);
    loop {
        let (s, r) = tokio::select! {
            stream = conn.accept_bi() => stream?,
            _ = look.tick() => {
                // The owner changed: the relay has to hear it, or the old owner's word would still count there.
                let now = crate::address::claim_for(&state.db.lock().unwrap(), state, server_key, &server_id)?;
                if !has_to_hear(&mut shown, now) { continue; }
                conn.close(0u32.into(), b"new claim");
                anyhow::bail!("the owner changed, so registering again");
            }
        };
        let state = Arc::clone(state);
        let relay_conn = conn.clone();
        tokio::spawn(async move {
            if let Err(e) = serve_relay_stream(state, server_id, relay_conn, s, r).await {
                tracing::debug!("relay stream ended: {}", e);
            }
        });
    }
}

async fn serve_relay_stream(state: Arc<ServerState>, server_id: [u8; 32], relay_conn: quinn::Connection, send: SendStream, mut recv: RecvStream) -> Result<()> {
    // Phase 5b: every bridged stream is prefixed with the relay-assigned 4-byte
    // routing handle (authoritative). Read it before the RelayStreamRole.
    let mut hb = [0u8; 4];
    recv.read_exact(&mut hb).await?;
    let handle = u32::from_be_bytes(hb);
    let role: RelayStreamRole = codec::decode(&read_framed(&mut recv).await?)?;
    match role {
        // Handle 0 = RELAY-ORIGINATED stream (invite preview). Real client
        // streams always carry a relay-stamped handle >= 1 (the relay stamps
        // authoritatively; clients cannot forge the prefix). Preview streams
        // never authenticate, so 0 is rejected at the auth/voice-binding point
        // in run_relay_primary instead of here.
        RelayStreamRole::Primary => run_relay_primary(state, server_id, relay_conn, handle, send, recv).await,
        RelayStreamRole::Session { token } => {
            anyhow::ensure!(handle != 0, "relay sent reserved routing handle 0");
            // The routing handle is consumed above but unused for Session streams:
            // auxiliary streams are authenticated by their session token, not the handle.
            run_relay_aux(state, send, recv, token).await
        }
        RelayStreamRole::Webhook { token, body } => {
            run_relay_webhook(state, send, &token, &body).await
        }
    }
}

async fn run_relay_primary(state: Arc<ServerState>, server_id: [u8; 32], relay_conn: quinn::Connection, handle: u32, mut send: SendStream, mut recv: RecvStream) -> Result<()> {
    let outcome = authenticate(&state, LoginTo::Relayed(server_id), &mut send, &mut recv).await?;
    // A relay-originated (handle 0) stream must never carry an authenticated
    // session: previews bail inside authenticate(). If a (malicious) relay
    // stamps 0 on a real client's stream, undo everything authenticate
    // registered before dropping the connection — otherwise the ghost entry
    // inflates the online count and the session token never expires.
    if handle == 0 {
        cleanup_session(&state, &outcome.public_key, outcome.pk_bytes, &outcome.event_tx, &outcome.session_token).await;
        anyhow::bail!("reserved handle 0 cannot authenticate");
    }
    let pk_bytes = outcome.pk_bytes;
    // Phase 5b: bind this relayed member to its routing handle for voice.
    state.voice_connections.write().await.insert(pk_bytes, crate::state::VoiceSink::Relayed { relay: relay_conn.clone(), handle });
    state.relay_voice_handles.write().await.insert((relay_conn.stable_id(), handle), pk_bytes);

    let loop_result = main_loop(
        Arc::clone(&state), outcome.public_key.clone(), outcome.is_owner, &mut send, &mut recv, outcome.event_rx,
    ).await;

    crate::connection::forget_voice_sink(&state, &pk_bytes, &crate::state::VoiceSink::Relayed { relay: relay_conn.clone(), handle }).await;
    state.relay_voice_handles.write().await.remove(&(relay_conn.stable_id(), handle));
    cleanup_session(&state, &outcome.public_key, outcome.pk_bytes, &outcome.event_tx, &outcome.session_token).await;
    loop_result
}

async fn run_relay_aux(state: Arc<ServerState>, send: SendStream, recv: RecvStream, token: Vec<u8>) -> Result<()> {
    let token: [u8; 32] = token.as_slice().try_into().map_err(|_| anyhow::anyhow!("bad session token length"))?;
    let (member_key, is_owner) = state.lookup_session(&token).await.ok_or_else(|| anyhow::anyhow!("unknown or expired session token"))?;
    handle_auxiliary_stream(&state, &member_key, is_owner, send, recv).await
}

/// Handle a webhook delivery stream: validate + post the message, then write a
/// 2-byte big-endian HTTP-ish status code back over the stream and close it.
async fn run_relay_webhook(
    state: Arc<ServerState>,
    mut send: SendStream,
    token: &str,
    body: &[u8],
) -> Result<()> {
    let ack = crate::webhooks::deliver(&state, token, body).await;
    let code: u16 = match ack {
        WebhookAck::Ok => 204,
        WebhookAck::Unauthorized => 401,
        WebhookAck::BadRequest => 400,
        WebhookAck::TooLarge => 413,
    };
    let _ = write_framed(&mut send, &code.to_be_bytes()).await;
    let _ = send.finish();
    Ok(())
}

#[cfg(test)]
mod claim_tests {
    #[test]
    fn a_server_that_registered_without_an_owner_still_tells_the_relay_when_its_owner_changes() {
        let mut shown = None;
        let says: Vec<bool> = [None, Some("first owner"), Some("first owner"), Some("new owner"), Some("new owner")]
            .into_iter().map(|now| super::has_to_hear(&mut shown, now)).collect();
        assert_eq!(says, [false, false, false, true, false]);
    }
}

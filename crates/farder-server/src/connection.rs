use crate::{attachments, auth, events::EventTarget, handlers, invites, lines::LineId, members, permissions, state::ServerState};
use rusqlite::OptionalExtension;
use anyhow::{Context, Result};
use farder_crypto::{identity::PublicKey, login::LoginTo};
use farder_protocol::{codec, server::*};
use quinn::{RecvStream, SendStream};
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::{mpsc, Semaphore};
use tokio::time::Duration;
use tracing::{info, warn};

// ---------------------------------------------------------------------------
// Frame I/O
// ---------------------------------------------------------------------------

const MAX_FRAME_SIZE: u32 = 16 * 1024 * 1024; // 16 MB

/// Before the login nobody is known, so nobody gets to make the server hold 16 MB or wait for ever.
const MAX_PRELOGIN_FRAME: u32 = 16 * 1024;
const PRELOGIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn read_frame(recv: &mut RecvStream) -> Result<Vec<u8>> {
    read_frame_up_to(recv, MAX_FRAME_SIZE).await
}

async fn read_frame_up_to(recv: &mut RecvStream, max: u32) -> Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf)
        .await
        .context("failed to read frame length")?;
    let len = u32::from_be_bytes(len_buf);
    if len > max {
        anyhow::bail!("frame too large: {} bytes", len);
    }
    let mut payload = vec![0u8; len as usize];
    recv.read_exact(&mut payload)
        .await
        .context("failed to read frame payload")?;
    Ok(payload)
}

async fn write_frame(send: &mut SendStream, data: &[u8]) -> Result<()> {
    let len = data.len() as u32;
    send.write_all(&len.to_be_bytes())
        .await
        .context("failed to write frame length")?;
    send.write_all(data)
        .await
        .context("failed to write frame payload")?;
    Ok(())
}

async fn send_server_frame(send: &mut SendStream, frame: &ServerFrame) -> Result<()> {
    let data = codec::encode(frame).context("failed to encode server frame")?;
    write_frame(send, &data).await
}

/// Reads frames where the reading can be broken off at any moment and taken up again, as in the `select!` of `request_loop`.
/// [`read_frame`] must not be used there: what it has read of a frame is lost when something else comes first, and everything
/// after that is read from the wrong place. Until 2026-12-29 that ended the connection of people who asked for something at
/// the very moment an event went out to them.
#[derive(Default)]
struct FrameReader { got: Vec<u8> }

impl FrameReader {
    async fn next(&mut self, recv: &mut (impl tokio::io::AsyncRead + Unpin)) -> Result<Vec<u8>> {
        use tokio::io::AsyncReadExt;
        loop {
            if let Some(len) = self.got.first_chunk::<4>().map(|l| u32::from_be_bytes(*l)) {
                if len > MAX_FRAME_SIZE { anyhow::bail!("frame too large: {} bytes", len); }
                let end = 4 + len as usize;
                if self.got.len() >= end {
                    let rest = self.got.split_off(end);
                    let mut frame = std::mem::replace(&mut self.got, rest);
                    frame.drain(..4);
                    return Ok(frame);
                }
            }
            self.got.reserve(16 * 1024);
            // Nothing is taken from the stream when this is broken off.
            if recv.read_buf(&mut self.got).await.context("failed to read a frame")? == 0 { anyhow::bail!("the connection was closed"); }
        }
    }
}

// ---------------------------------------------------------------------------
// Upload stream handler
// ---------------------------------------------------------------------------

async fn handle_upload_stream(
    state: &Arc<ServerState>,
    member_key: &PublicKey,
    is_owner: bool,
    mut send: SendStream,
    mut recv: RecvStream,
    req: UploadRequest,
) -> Result<()> {
    // 1. Validate size
    if req.file_size > state.max_file_size {
        let resp = codec::encode(&UploadResponse::Error {
            reason: format!("file too large (max {} bytes)", state.max_file_size),
        })?;
        write_frame(&mut send, &resp).await?;
        return Ok(());
    }
    if req.file_name.is_empty() || req.file_name.len() > 255 {
        let resp = codec::encode(&UploadResponse::Error {
            reason: "invalid file name".to_string(),
        })?;
        write_frame(&mut send, &resp).await?;
        return Ok(());
    }

    // 2. Permission check — drop the guard before any await.
    let perm_ok = {
        let db = state.db.lock().unwrap();
        let perms = crate::handlers::resolve_member_perms_pub(&db, member_key, req.channel_id, is_owner)?;
        crate::permissions::has(perms, crate::permissions::SEND_MESSAGES)
    };
    if !perm_ok {
        let resp = codec::encode(&UploadResponse::Error {
            reason: "missing SEND_MESSAGES permission".to_string(),
        })?;
        write_frame(&mut send, &resp).await?;
        return Ok(());
    }

    // 2b. Rate limit — 10 uploads/min per user.
    let pk_bytes = *member_key.as_bytes();
    if !state.upload_limiter.allow(&pk_bytes) {
        let resp = codec::encode(&UploadResponse::Error {
            reason: "upload rate limit exceeded — please slow down".to_string(),
        })?;
        write_frame(&mut send, &resp).await?;
        return Ok(());
    }

    // 3. Check dedup — drop the guard before any await.
    let existing_id: Option<u64> = {
        let db = state.db.lock().unwrap();
        // Only for somebody who has the file already. To anybody else a fingerprint alone gives nothing: they send the bytes.
        match attachments::get_file_by_hash(&db, &req.hash)? {
            Some(f) if attachments::is_uploader(&db, &f, member_key)? => Some(f.id),
            Some(f) if attachments::can_open(&db, member_key, f.id)? => {
                attachments::add_uploader(&db, f.id, member_key)?;
                Some(f.id)
            }
            _ => None,
        }
    };
    if let Some(file_id) = existing_id {
        let resp = codec::encode(&UploadResponse::Complete { file_id })?;
        write_frame(&mut send, &resp).await?;
        return Ok(());
    }

    // 4. Send Ready
    let resp = codec::encode(&UploadResponse::Ready)?;
    write_frame(&mut send, &resp).await?;

    // 5. Stream bytes to a temp file, computing SHA-256 as we go.
    //    Wrap the entire read loop in a 5-minute timeout.
    let tmp_name = format!(".tmp_{}", rand::random::<u64>());
    let tmp_path = std::path::PathBuf::from(&state.storage_dir).join(&tmp_name);

    let read_result = tokio::time::timeout(
        Duration::from_secs(300),
        async {
            use tokio::io::AsyncWriteExt;
            let mut tmp_file = tokio::fs::File::create(&tmp_path)
                .await
                .context("failed to create temp file")?;
            let mut remaining = req.file_size;
            while remaining > 0 {
                let chunk_size = std::cmp::min(remaining as usize, 65536);
                let mut buf = vec![0u8; chunk_size];
                recv.read_exact(&mut buf[..chunk_size])
                    .await
                    .context("stream closed before all bytes received")?;
                tmp_file
                    .write_all(&buf[..chunk_size])
                    .await
                    .context("failed to write to temp file")?;
                remaining -= chunk_size as u64;
            }
            tmp_file.flush().await.context("failed to flush temp file")?;
            Ok::<(), anyhow::Error>(())
        },
    )
    .await;

    let read_result = match read_result {
        Ok(r) => r,
        Err(_elapsed) => {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            let resp = codec::encode(&UploadResponse::Error {
                reason: "upload timed out".to_string(),
            })?;
            write_frame(&mut send, &resp).await?;
            return Ok(());
        }
    };

    if let Err(e) = read_result {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        let resp = codec::encode(&UploadResponse::Error {
            reason: e.to_string(),
        })?;
        write_frame(&mut send, &resp).await?;
        return Ok(());
    }

    // 6. Atomically check-dedup + verify hash + move to content-addressed path + insert DB record.
    //    All done inside a single DB lock to guard against concurrent uploads of the same hash.
    let store_result: Result<u64> = {
        let db = state.db.lock().unwrap();
        attachments::store_or_reuse_from_temp_file(
            &db,
            &state.storage_dir,
            member_key,
            &req.file_name,
            &tmp_path,
            &req.hash,
            &req.mime_type,
            req.file_size,
            req.width,
            req.height,
            req.duration_secs,
        )
    };
    match store_result {
        Ok(file_id) => {
            let resp = codec::encode(&UploadResponse::Complete { file_id })?;
            write_frame(&mut send, &resp).await?;
        }
        Err(e) => {
            // temp file was already cleaned up by store_or_reuse_from_temp_file on error
            let _ = tokio::fs::remove_file(&tmp_path).await;
            let resp = codec::encode(&UploadResponse::Error {
                reason: e.to_string(),
            })?;
            write_frame(&mut send, &resp).await?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Download stream handler
// ---------------------------------------------------------------------------

async fn handle_download_stream(
    state: &Arc<ServerState>,
    member_key: &PublicKey,
    is_owner: bool,
    mut send: SendStream,
    req: DownloadRequest,
) -> Result<()> {
    // 1. Get file record
    let file = {
        let db = state.db.lock().unwrap();
        attachments::get_file(&db, req.file_id)?
    };
    let file = match file {
        Some(f) => f,
        None => {
            let resp = codec::encode(&DownloadResponse::Error {
                reason: "not available".to_string(),
            })?;
            write_frame(&mut send, &resp).await?;
            return Ok(());
        }
    };

    // Redacted blobs behave exactly like absent ones (uniform "not available").
    let is_redacted: bool = {
        let db = state.db.lock().unwrap();
        db.query_row(
            "SELECT redacted_by IS NOT NULL FROM files WHERE id = ?1",
            rusqlite::params![req.file_id as i64],
            |r| r.get::<_, bool>(0),
        ).optional()?.unwrap_or(false)
    };
    if is_redacted {
        let resp = codec::encode(&DownloadResponse::Error { reason: "not available".to_string() })?;
        write_frame(&mut send, &resp).await?;
        return Ok(());
    }

    // 2. Permission check: member needs VIEW_CHANNEL + READ_MESSAGES for at least one channel
    //    that this file is attached to via a message.
    let has_access = {
        let db = state.db.lock().unwrap();
        // An allowed replica keeps the WHOLE server (its database copy already holds every channel), so it
        // may fetch every file too: that is what lets a saved copy show attachments while the host is off.
        if is_owner || crate::members::is_replica(&db, member_key) {
            true
        } else {
            attachments::can_open(&db, member_key, req.file_id)?
        }
    };

    if !has_access {
        let resp = codec::encode(&DownloadResponse::Error {
            // Uniform with the "missing" case so a file_id / content hash can't be
            // used as an existence oracle (mesh design: existence-oracle gating).
            reason: "not available".to_string(),
        })?;
        write_frame(&mut send, &resp).await?;
        return Ok(());
    }

    // 3. Send metadata
    let resp = codec::encode(&DownloadResponse::Start {
        file_name: file.original_name.clone(),
        file_size: file.size,
        hash: file.hash.clone(),
        mime_type: file.mime_type.clone(),
    })?;
    write_frame(&mut send, &resp).await?;

    // 4. Stream file bytes
    let path = attachments::content_path(&state.storage_dir, &file.hash);
    let file_bytes = tokio::fs::read(&path).await?;
    send.write_all(&file_bytes).await?;
    send.finish()?;

    Ok(())
}

// ---------------------------------------------------------------------------
// URL fetch handler (async — runs outside DB lock)
// ---------------------------------------------------------------------------

async fn handle_fetch_url(
    state: &Arc<ServerState>,
    member: &PublicKey,
    is_owner: bool,
    url: &str,
    channel_id: u64,
) -> Result<u64, String> {
    // Permission + class check (one scoped lock, dropped before any await).
    {
        let db = state.db.lock().unwrap();
        let perms = handlers::resolve_member_perms_pub(&db, member, channel_id, is_owner)
            .map_err(|e| e.to_string())?;
        if !permissions::has(perms, permissions::SEND_MESSAGES) {
            return Err("missing SEND_MESSAGES permission".to_string());
        }
        if crate::newcomers::needed(&db, member, is_owner).map_err(|e| e.to_string())? {
            return Err(crate::newcomers::FIRST.to_string());
        }
        // Class gate BEFORE the outbound HTTP fetch: the blob the server
        // downloads and stores is server-visible by construction, and the
        // client's legacy auto-attach fallback would put it in the channel
        // (spec Coexistence row 6b). Refusing here also means an E2EE channel
        // cannot be used to make the server fetch a URL at all.
        // FAIL CLOSED: an unresolvable class refuses.
        if crate::channel_class::resolve(&db, channel_id).refuses_server_authored_content() {
            return Err(crate::channel_class::E2EE_REFUSED.to_string());
        }
    }

    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("invalid URL".to_string());
    }
    if url.len() > 2048 {
        return Err("URL too long".to_string());
    }

    // SSRF-guarded async HTTP fetch (no DB lock held). Follow redirects
    // ourselves (cap 4) and re-validate on EVERY hop that the host resolves to a
    // globally routable IP, so a member cannot make the server probe its own
    // host or private network (cloud-metadata 169.254.169.254, localhost, LAN)
    // directly or via a redirect / DNS trick. Mirrors the relay's embed fetcher.
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("http client error: {}", e))?;

    let mut current = url.to_string();
    let mut hops = 0;
    let response = loop {
        // Re-assert http(s)-only on EVERY hop (not just the initial url), so a
        // redirect can't switch to file://, gopher://, etc. Explicit > implicit
        // for a security boundary.
        if !current.starts_with("http://") && !current.starts_with("https://") {
            return Err("URL refused: only http(s) is allowed".to_string());
        }
        if !crate::ssrf::resolves_to_global(&current).await {
            return Err("URL refused: resolves to a private or non-routable address".to_string());
        }
        let resp = client
            .get(&current)
            .send()
            .await
            .map_err(|e| format!("fetch failed: {}", e))?;
        if resp.status().is_redirection() {
            hops += 1;
            if hops > 4 {
                return Err("fetch failed: too many redirects".to_string());
            }
            let loc = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "fetch failed: redirect without location".to_string())?;
            current = reqwest::Url::parse(&current)
                .map_err(|e| format!("invalid URL: {}", e))?
                .join(loc)
                .map_err(|e| format!("invalid redirect target: {}", e))?
                .to_string();
            continue;
        }
        break resp;
    };

    if !response.status().is_success() {
        return Err(format!("fetch failed: HTTP {}", response.status()));
    }

    let content_type = response.headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .split(';').next()
        .unwrap_or("application/octet-stream")
        .trim()
        .to_string();

    let file_name = current.rsplit('/').next()
        .unwrap_or("download")
        .split('?').next()
        .unwrap_or("download")
        .to_string();

    let data = response.bytes().await
        .map_err(|e| format!("failed to read response: {}", e))?;

    if data.len() > 10 * 1024 * 1024 {
        return Err("fetched file too large (max 10MB)".to_string());
    }

    let hash = attachments::compute_sha256(&data);

    // Now lock DB briefly to store
    let db = state.db.lock().unwrap();
    let file_id = attachments::store_or_reuse(
        &db,
        &state.storage_dir,
        member,
        &file_name,
        &data,
        &hash,
        &content_type,
        None, None, None,
    ).map_err(|e| e.to_string())?;

    Ok(file_id)
}

// ---------------------------------------------------------------------------
// Auxiliary stream dispatcher
// ---------------------------------------------------------------------------

pub(crate) async fn handle_auxiliary_stream(
    state: &Arc<ServerState>,
    member_key: &PublicKey,
    is_owner: bool,
    send: SendStream,
    mut recv: RecvStream,
) -> Result<()> {
    if let Some(reason) = handlers::content_block_reason(state, member_key) {
        anyhow::bail!("auxiliary stream denied: {}", reason);
    }
    // A temporary member has no uploads or downloads (default deny; docs/modules/sessions.md), and a
    // member of an ended session has nothing at all.
    if {
        let conn = state.db.lock().unwrap();
        crate::sessions::has_mark(&conn, member_key)
    } {
        anyhow::bail!("auxiliary stream denied: {}", crate::sessions::NOT_IN_SESSION);
    }
    let data = read_frame(&mut recv).await?;

    // Try UploadRequest first
    if let Ok(req) = codec::decode::<UploadRequest>(&data) {
        return handle_upload_stream(state, member_key, is_owner, send, recv, req).await;
    }

    // Try DownloadRequest
    if let Ok(req) = codec::decode::<DownloadRequest>(&data) {
        return handle_download_stream(state, member_key, is_owner, send, req).await;
    }

    anyhow::bail!("unknown auxiliary stream type");
}

// ---------------------------------------------------------------------------
// Authentication (shared by direct + relay paths)
// ---------------------------------------------------------------------------

/// Result of a successful authentication handshake on a (send, recv) pair.
pub(crate) struct AuthOutcome {
    pub public_key: PublicKey,
    /// This connection among theirs (`lines.rs`).
    pub line: LineId,
    pub is_owner: bool,
    pub session_token: [u8; 32],
    pub event_rx: tokio::sync::mpsc::Receiver<ServerEvent>,
}

/// Run the auth handshake (challenge → authenticate → register) over the given
/// control streams. On success, the client is registered in `state.clients`,
/// the session token is registered in the session registry, and `MemberJoined`
/// has been broadcast. `here` is this server as the client reached it: the
/// signature must name it. Does NOT touch `voice_connections` (direct-mode only).
pub(crate) async fn authenticate(
    state: &Arc<ServerState>,
    here: LoginTo,
    send: &mut SendStream,
    recv: &mut RecvStream,
) -> Result<AuthOutcome> {
    // Step 1: Send challenge
    let nonce = auth::generate_challenge();
    send_server_frame(send, &ServerFrame::Challenge { nonce }).await?;

    // Step 2: Receive authentication frame
    let client_frame: ClientFrame = {
        let data = tokio::time::timeout(PRELOGIN_TIMEOUT, read_frame_up_to(recv, MAX_PRELOGIN_FRAME)).await.context("no login in time")??;
        codec::decode(&data).context("failed to decode client frame")?
    };
    let (public_key, signed_challenge, invite_code, setup_token) = match client_frame {
        ClientFrame::Authenticate {
            public_key,
            signed_challenge,
            invite_code,
            setup_token,
        } => (public_key, signed_challenge, invite_code, setup_token),
        ClientFrame::GetInvitePreview { code } => {
            // Pre-auth, code-gated preview (relay fetch proxy phase one). The
            // connection is throwaway: answer one frame and bail out of auth.
            let valid_member_count = {
                let conn_db = state.db.lock().unwrap();
                match invites::validate_invite(&conn_db, &code)? {
                    Ok(_info) => Some(members::list_members(&conn_db)?.len() as u32),
                    Err(_reason) => None, // uniform: invalid/expired/exhausted all look the same
                }
            };
            match valid_member_count {
                Some(member_count) => {
                    let online_count = state.lines.read().unwrap().people() as u32;
                    send_server_frame(send, &ServerFrame::InvitePreview {
                        server_name: state.server_name(),
                        member_count,
                        online_count,
                    }).await?;
                }
                None => {
                    send_server_frame(send, &ServerFrame::InvitePreviewError {
                        reason: "invalid".to_string(),
                    }).await?;
                }
            }
            anyhow::bail!("served invite preview (throwaway connection, not an auth failure)");
        }
        ClientFrame::FetchAccountBackup { recovery_id, code } => {
            // Pre-auth: somebody who lost their account. Never from a read-only copy: it cannot count wrong codes.
            let opened = if state.is_read_only() { None } else {
                let conn_db = state.db.lock().unwrap();
                crate::account_backup::fetch(&conn_db, &recovery_id, &code.0, crate::account_backup::now_secs())
            };
            let frame = match opened {
                Some((member, blob, at)) => {
                    for (line, client) in state.clients.read().await.iter().filter(|(_, c)| &c.member == member.as_bytes()) {
                        if handlers::line_speaks_v2(state, line) { let _ = client.sender.try_send(ServerEvent::AccountBackupOpened { at }); }
                    }
                    ServerFrame::AccountBackup { blob: farder_protocol::server::Hidden(blob), at }
                }
                None => ServerFrame::AccountBackupRefused,
            };
            send_server_frame(send, &frame).await?;
            flush_refusal(send).await; // a lost answer would burn the code
            anyhow::bail!("answered an account backup request (throwaway connection, not an auth failure)");
        }
        ClientFrame::GetHostTerm => {
            // Pre-auth, for a host asking its copies whether it was replaced. The term is owner-signed
            // and meant to be relayed; the asker verifies it. Throwaway connection, like the preview.
            let term = {
                let conn_db = state.db.lock().unwrap();
                crate::promotion::stored_term(&conn_db)?
            };
            send_server_frame(send, &ServerFrame::HostTerm { term }).await?;
            flush_refusal(send).await;
            anyhow::bail!("served a hosting term (throwaway connection, not an auth failure)");
        }
        _ => {
            let _ = send_server_frame(
                send,
                &ServerFrame::AuthError {
                    reason: "expected Authenticate frame".to_string(),
                },
            )
            .await;
            flush_refusal(send).await;
            anyhow::bail!("expected Authenticate frame");
        }
    };

    // Step 3: Verify signature
    if let Err(e) = here.verify(&public_key, &nonce, &signed_challenge) {
        let reason = if public_key.verify(&nonce, &signed_challenge).is_ok() {
            "this app is older than the server: update Farder and try again".to_string()
        } else {
            format!("signature verification failed: {}", e)
        };
        let _ = send_server_frame(send, &ServerFrame::AuthError { reason: reason.clone() }).await;
        flush_refusal(send).await;
        anyhow::bail!("{}", reason);
    }

    // Step 4: Check existing vs new member
    let pk_bytes = *public_key.as_bytes();
    let mut setup_token_used = false;
    let mut auto_claimed = false;
    // Whether THIS handshake created the member row. `MemberJoined` is
    // broadcast on every connection (it doubles as "came online"), so it is not
    // a usable signal for "someone new is here" — this is.
    let mut is_new_member = false;
    let auth_result: Result<(), String> = {
        let conn_db = state.db.lock().unwrap();
        let existing = members::get_member(&conn_db, &public_key)?;
        if let Some(_member) = existing {
            // A temporary member showing an invite: a normal one makes them ordinary again.
            if let Some(code) = invite_code.as_deref() {
                auth::apply_invite_to_temporary_member(&conn_db, &public_key, code)?;
            }
            // The server speaks for its bots itself. Their keys are in every copy of the server, so they open nothing.
            if crate::bots::get_bot_secret(&conn_db, &public_key)?.is_some() {
                Err("this account is one of the server's own bots".to_string())
            } else {
                auth::authenticate_existing_member(&conn_db, &public_key)?
            }
        } else {
            is_new_member = true;
            if state.is_read_only() {
                // A saved copy cannot take on new people (the refusal is sent below like any other).
                Err(crate::handlers::READ_ONLY_COPY.to_string())
            } else if let Some(why) = crate::crowd::shut(&conn_db, crate::db::now())?.filter(|_| setup_token.is_none()) {
                Err(why)
            } else {
            let display_name = format!("vk_{}", hex::encode(&pk_bytes[..4]));
            let active_setup_token = *state.setup_token.lock().unwrap();
            match auth::authenticate_new_member(
                &conn_db,
                &public_key,
                &display_name,
                invite_code.as_deref(),
                setup_token.as_deref(),
                active_setup_token.as_ref(),
            )? {
                Ok(claimed) => {
                    auto_claimed = claimed;
                    if let Err(e) = crate::crowd::came_in(&conn_db, state.owner_now().as_ref(), crate::db::now()) { tracing::warn!("counting who joins failed: {e}"); }
                    if setup_token.is_some() {
                        drop(conn_db);
                        let mut st = state.setup_token.lock().unwrap();
                        if st.is_some() {
                            *st = None;
                            setup_token_used = true;
                        }
                        drop(st);
                    }
                    Ok(())
                }
                Err(reason) => Err(reason),
            }
            }
        }
    };

    // If the setup token was just consumed OR this is the first member (auto-claim),
    // set the owner.
    if (setup_token_used || auto_claimed) && auth_result.is_ok() {
        let mut owner = state.owner.write().await;
        *owner = Some(public_key.clone());
        // Nobody greets the one whose server it is (`helpers.rs`).
        state.db.lock().unwrap().execute("UPDATE members SET greeted = 1 WHERE public_key = ?1", [public_key.as_bytes().as_slice()])?;

        // Mesh Rung 1: a server's genesis fixes its identity + owner. Create it once,
        // when the owner is first established, then hold the derived LogState in memory.
        {
            let mut g_guard = state.genesis.lock().unwrap();
            if g_guard.is_none() {
                let genesis = farder_crypto::event_log::Genesis {
                    version: 1,
                    name: state.server_name(),
                    owner: public_key.clone(),
                    created_at: crate::db::now(),
                    nonce: rand::random::<[u8; 16]>(),
                };
                {
                    let conn = state.db.lock().unwrap();
                    crate::event_ingest::save_genesis(&conn, &genesis)?;
                }
                *state.log_state.lock().unwrap() =
                    Some(farder_crypto::event_log_state::LogState::from_genesis(&genesis));
                *g_guard = Some(genesis);
            }
        }
    }

    // Step 5: Send Authenticated or AuthError
    if let Err(reason) = &auth_result {
        let _ = send_server_frame(
            send,
            &ServerFrame::AuthError {
                reason: reason.clone(),
            },
        )
        .await;
        flush_refusal(send).await;
        anyhow::bail!("auth rejected: {}", reason);
    }

    let session_token = auth::generate_session_token();
    send_server_frame(
        send,
        &ServerFrame::Authenticated {
            session_token: session_token.to_vec(),
        },
    )
    .await?;

    info!("client authenticated: {}", public_key);

    // Step 8: Check is_owner (computed before registry inserts so the session
    // registry records the correct owner flag in a single insert).
    let is_owner = state.is_current_owner(&public_key).await;

    // Step 6: Register client in state.clients
    let (event_tx, event_rx) = mpsc::channel::<ServerEvent>(64);
    let line = crate::lines::new_id();
    let too_many = {
        let mut clients = state.clients.write().await;
        clients.insert(line, crate::state::Client { member: pk_bytes, sender: event_tx });
        let too_many = state.lines.write().unwrap().open(pk_bytes, line);
        too_many
    };
    close_lines(state, &too_many);
    // This device has said nothing yet: if the others are away, their person no longer is.
    let mood = crate::lines::mood_changed(state, &public_key);

    // A temporary member's broadcasts are filtered to their session (`sessions::may_see_broadcast`).
    {
        let conn_db = state.db.lock().unwrap();
        let scope = crate::sessions::member_session(&conn_db, &public_key).filter(|s| s.is_open()).map(|s| s.channel_id);
        let mut map = state.session_scope.write().unwrap();
        match scope {
            Some(ch) => { map.insert(pk_bytes, ch); }
            None => { map.remove(&pk_bytes); }
        }
    }

    // Register the session token once, with the correct is_owner flag.
    state.register_session(session_token, public_key.clone(), is_owner).await;

    // Step 7: Broadcast MemberJoined to all
    let display_name = {
        let conn_db = state.db.lock().unwrap();
        members::get_member(&conn_db, &public_key)?
            .map(|m| m.display_name)
            .unwrap_or_else(|| format!("vk_{}", hex::encode(&pk_bytes[..4])))
    };

    // Write the log rows. Scoped so the db lock is released before the async
    // broadcast below — holding a std Mutex across an await is how this file
    // has deadlocked itself before.
    {
        let conn_db = state.db.lock().unwrap();
        if is_new_member {
            // A MODERATION row, not an activity one: it is never pruned. "Who
            // let this account in, and on whose invite" is a question that can
            // be asked a year later, and it is usually asked precisely when the
            // account has turned out to be a problem.
            let via = if auto_claimed {
                "first_member"
            } else if setup_token_used {
                "setup_token"
            } else {
                "invite"
            };
            if let Err(e) = crate::audit::insert(
                &conn_db,
                &public_key,
                None,
                "member_joined",
                serde_json::json!({
                    "via": via,
                    "invite_code": invite_code.as_deref(),
                    "display_name": display_name.clone(),
                }),
            ) {
                tracing::warn!(error = %e, "could not record member_joined");
            }
        }
        if crate::audit::logging_enabled(&conn_db) {
            if let Err(e) = crate::audit::insert_activity(
                &conn_db,
                &public_key,
                "session_started",
                serde_json::json!({ "display_name": display_name.clone() }),
            ) {
                tracing::warn!(error = %e, "could not record session_started");
            }
        }
    }

    broadcast_event(
        state,
        EventTarget::All,
        ServerEvent::MemberJoined {
            public_key: public_key.clone(),
            display_name,
        },
    )
    .await;
    // On a server with a signed history somebody is a member only once that says so (`SubmitEvent`); its owner is one from the start.
    let greeting = if is_new_member && state.log_state.lock().unwrap().is_none() {
        let conn = state.db.lock().unwrap();
        crate::helpers::joined(&conn, crate::rules::Here { server: &state.server_name(), owner: state.owner_now().as_ref() }, &public_key).unwrap_or_else(|e| { tracing::warn!("greeting failed: {e}"); vec![] })
    } else { vec![] };
    for e in greeting { broadcast_event(state, e.target, e.event).await; }
    if let Some(event) = mood { broadcast_event(state, EventTarget::All, event).await; }

    Ok(AuthOutcome {
        public_key,
        line,
        is_owner,
        session_token,
        event_rx,
    })
}

// ---------------------------------------------------------------------------
// Session cleanup (shared by direct + relay paths)
// ---------------------------------------------------------------------------

/// A connection ended: takes away what belonged to this line (token, events, subscriptions, sound, version). With the last line of
/// its person they left, and everybody hears that. While another one is open (a second device, or they were back before the old line
/// was found dead) they are still here, and nothing of that line may be touched: taking its subscriptions away here once left people
/// connected but without a single new message, and shown as offline to everybody.
pub(crate) async fn cleanup_session(
    state: &Arc<ServerState>,
    public_key: &PublicKey,
    line: &LineId,
    session_token: &[u8; 32],
) {
    let pk_bytes = *public_key.as_bytes();
    state.remove_session(session_token).await;

    let (gone, in_call) = {
        let mut clients = state.clients.write().await;
        clients.remove(line);
        // The version goes with the connection that negotiated it: absent = v1 = fail closed.
        state.client_protocol.write().unwrap().remove(line);
        let left = state.lines.write().unwrap().close(&pk_bytes, line);
        left
    };
    state.voice_connections.write().await.remove(line);
    for subscribers in state.subscriptions.write().await.values_mut() {
        subscribers.remove(line);
    }
    let mood = if gone {
        state.presences.write().unwrap().remove(&pk_bytes);
        state.availabilities.write().unwrap().remove(&pk_bytes);
        None
    } else {
        crate::lines::mood_changed(state, public_key)
    };
    // Gone in the middle of a call (or while it rang), and it was with this device: the others must not wait for ever, nor go on
    // seeing them in a voice channel.
    let calls = if gone || in_call {
        let conn_db = state.db.lock().unwrap();
        crate::handlers::out_of_every_call(&conn_db, state, public_key).unwrap_or_else(|e| { warn!("leaving calls: {e}"); vec![] })
    } else { vec![] };
    for e in calls {
        broadcast_event(state, e.target, e.event).await;
    }
    {
        let conn_db = state.db.lock().unwrap();
        if crate::audit::logging_enabled(&conn_db) {
            if let Err(e) = crate::audit::insert_activity(
                &conn_db,
                public_key,
                "session_ended",
                serde_json::json!({}),
            ) {
                tracing::warn!(error = %e, "could not record session_ended");
            }
        }
    }
    if let Some(event) = mood { broadcast_event(state, EventTarget::All, event).await; }
    if !gone {
        return; // still here, for everybody else too
    }
    broadcast_event(
        state,
        EventTarget::All,
        ServerEvent::MemberPresenceUpdated {
            public_key: public_key.clone(),
            presence: None,
            availability: None,
        },
    )
    .await;
    broadcast_event(
        state,
        EventTarget::All,
        ServerEvent::MemberLeft {
            public_key: public_key.clone(),
        },
    )
    .await;
}

// ---------------------------------------------------------------------------
// Main handler (public)
// ---------------------------------------------------------------------------

/// After sending a refusal, let it REACH the person before the connection is torn down:
/// closing straight away can discard the unread reason (e.g. "this guest link has expired"),
/// leaving them with a generic "connection lost".
async fn flush_refusal(send: &mut quinn::SendStream) {
    let _ = send.finish();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), send.stopped()).await;
}

/// Serve one direct connection. `cert_fp` is the SHA-256 of the certificate this server shows.
pub async fn handle_connection(state: Arc<ServerState>, conn: quinn::Connection, cert_fp: farder_tls::Fingerprint) -> Result<()> {
    let (mut send, mut recv) = conn.open_bi().await?;

    let AuthOutcome {
        public_key,
        line,
        is_owner,
        session_token,
        event_rx,
    } = authenticate(&state, LoginTo::Direct(cert_fp), &mut send, &mut recv).await?;

    // Direct-only: register the connection for voice.
    {
        let mut voice_conns = state.voice_connections.write().await;
        voice_conns.insert(line, crate::state::VoiceSink::Direct(conn.clone()));
    }

    // Step 9: Spawn auxiliary stream acceptor
    let conn_clone = conn.clone();
    let state_clone = Arc::clone(&state);
    let member_clone = public_key.clone();
    let semaphore = Arc::new(Semaphore::new(10)); // max 10 concurrent uploads/downloads
    let stream_acceptor = tokio::spawn(async move {
        #[allow(clippy::while_let_loop)]
        loop {
            match conn_clone.accept_bi().await {
                Ok((s, r)) => {
                    let permit = match semaphore.clone().try_acquire_owned() {
                        Ok(p) => p,
                        Err(_) => {
                            // At capacity; drop this stream.
                            tracing::debug!("auxiliary stream rejected: at capacity");
                            continue;
                        }
                    };
                    let st = Arc::clone(&state_clone);
                    let mk = member_clone.clone();
                    tokio::spawn(async move {
                        let _permit = permit; // held until task completes
                        // Ownership may have changed since this connection opened.
                        let owner_now = st.is_current_owner(&mk).await;
                        if let Err(e) = handle_auxiliary_stream(&st, &mk, owner_now, s, r).await {
                            tracing::debug!("auxiliary stream error: {}", e);
                        }
                    });
                }
                Err(_) => break,
            }
        }
    });

    // Step 9b: Spawn per-connection QUIC datagram fanout loop.
    //
    // For each inbound datagram:
    //   1. Call on_frame_ingress — pure decision function (forward / drop).
    //   2. On Forward: look up each recipient's connection via SessionId →
    //      connection_pk (from media.channels) → quinn::Connection
    //      (from voice_connections), then send_datagram.
    //   3. On Drop: silently discard.
    let conn_for_dg = conn.clone();
    let state_for_dg = Arc::clone(&state);
    let media_config = crate::media_stream::MediaConfig::default();
    let datagram_task = tokio::spawn(async move {
        loop {
            match conn_for_dg.read_datagram().await {
                Ok(bytes) => {
                    process_inbound_voice_frame(&state_for_dg, line, bytes, &media_config).await;
                }
                Err(quinn::ConnectionError::ApplicationClosed { .. })
                | Err(quinn::ConnectionError::ConnectionClosed { .. })
                | Err(quinn::ConnectionError::LocallyClosed)
                | Err(quinn::ConnectionError::TimedOut) => break,
                Err(e) => {
                    tracing::debug!("[media] datagram read error: {}", e);
                    break;
                }
            }
        }
    });

    // Step 10: Enter main loop
    let loop_result = main_loop(
        Arc::clone(&state),
        line,
        public_key.clone(),
        is_owner,
        &mut send,
        &mut recv,
        event_rx,
    )
    .await;

    // Abort background tasks on disconnect
    stream_acceptor.abort();
    datagram_task.abort();

    // Step 11: Cleanup on disconnect.
    cleanup_session(&state, &public_key, &line, &session_token).await;

    // Close for real: the server ends a connection (an ended session's member) rather than leaving it to the app.
    conn.close(0u32.into(), b"closed by the server");

    if let Err(e) = loop_result {
        warn!("client {} disconnected with error: {}", public_key, e);
    } else {
        info!("client {} disconnected cleanly", public_key);
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Main loop (private)
// ---------------------------------------------------------------------------

pub(crate) async fn main_loop(
    state: Arc<ServerState>,
    line: LineId,
    member_key: PublicKey,
    is_owner_at_connect: bool,
    send: &mut SendStream,
    recv: &mut RecvStream,
    event_rx: mpsc::Receiver<ServerEvent>,
) -> Result<()> {
    // The server can close this connection (`close_connection`): register how, for as long as the loop runs.
    let (close_tx, close_rx) = mpsc::unbounded_channel::<()>();
    state.closers.lock().unwrap().insert(line, close_tx);
    let result = request_loop(Arc::clone(&state), line, member_key, is_owner_at_connect, send, recv, event_rx, close_rx).await;
    state.closers.lock().unwrap().remove(&line);
    result
}

/// Close the connections of people a handler queued in `pending_closes`, AFTER their events have been
/// broadcast (so `SessionEnded` is in their queue before they hear the connection close). All their devices.
pub(crate) fn close_queued_connections(state: &ServerState) {
    let queued: Vec<[u8; 32]> = std::mem::take(&mut *state.pending_closes.lock().unwrap());
    for pk in queued {
        let lines = state.lines.read().unwrap().of(&pk);
        close_lines(state, &lines);
    }
}

fn close_lines(state: &ServerState, lines: &[LineId]) {
    let closers = state.closers.lock().unwrap();
    for tx in lines.iter().filter_map(|l| closers.get(l)) { let _ = tx.send(()); }
}

#[allow(clippy::too_many_arguments)]
async fn request_loop(
    state: Arc<ServerState>,
    line: LineId,
    member_key: PublicKey,
    is_owner_at_connect: bool,
    send: &mut SendStream,
    recv: &mut RecvStream,
    mut event_rx: mpsc::Receiver<ServerEvent>,
    mut close_rx: mpsc::UnboundedReceiver<()>,
) -> Result<()> {
    let _ = is_owner_at_connect; // only the starting value: ownership is re-read for every request below
    let mut frames = FrameReader::default();
    loop {
        // Ownership can change while a connection is open (a recovery takeover). Reading it
        // once at connect would let a person who was the owner a minute ago keep owner powers
        // until they reconnect, so it is asked again for every message.
        let is_owner = state.is_current_owner(&member_key).await;
        tokio::select! {
            // Client request branch
            frame_result = frames.next(recv) => {
                let frame = match frame_result.and_then(|data| codec::decode(&data).context("failed to decode client frame")) {
                    Ok(f) => f,
                    Err(e) => {
                        return Err(e.context("failed to receive client frame"));
                    }
                };

                match frame {
                    ClientFrame::Request { id, body } => {
                        // The session gate (rules 1-3): an ended session's member is refused, a
                        // temporary member keeps to the allowlist. Applies to the requests below that
                        // never reach `handle_request` (Subscribe, FetchUrl, RunCommand) as well.
                        let session_channel = {
                            let conn = state.db.lock().unwrap();
                            crate::sessions::gate_request(&conn, &member_key, &body)
                        };
                        let session_channel = match session_channel {
                            Ok(c) => c,
                            Err(reason) => {
                                let response = ServerFrame::Response {
                                    request_id: id,
                                    body: ServerResponse::Error { reason },
                                };
                                send_server_frame(send, &response).await?;
                                continue;
                            }
                        };
                        match body {
                            ServerRequest::Subscribe { channel_ids } => {
                                // A temporary member may watch only their session's channel.
                                let channel_ids: Vec<u64> = match session_channel {
                                    Some(ch) => channel_ids.into_iter().filter(|c| *c == ch).collect(),
                                    None => channel_ids,
                                };
                                if let Some(reason) = handlers::content_block_reason(&state, &member_key) {
                                    let response = ServerFrame::Response {
                                        request_id: id,
                                        body: ServerResponse::Error { reason },
                                    };
                                    send_server_frame(send, &response).await?;
                                } else {
                                    // Subscribe is a PERMISSION BOUNDARY, not a bookkeeping
                                    // call: `channel_ids` is client-supplied and a modified
                                    // client can name any id.  `apply_subscribe` keeps only
                                    // the channels this caller can actually see and silently
                                    // drops the rest — silently so the response is never an
                                    // existence oracle, and so a legitimate client with a
                                    // stale channel list still gets its valid subscriptions.
                                    // See `crate::subscriptions` for the full invariant.
                                    crate::subscriptions::apply_subscribe(
                                        &state, &line, &member_key, is_owner, channel_ids,
                                    )
                                    .await;
                                    let response = ServerFrame::Response {
                                        request_id: id,
                                        body: ServerResponse::Ok,
                                    };
                                    send_server_frame(send, &response).await?;
                                }
                            }
                            ServerRequest::OwnLetter { sealed } => {
                                let body = pass_to_own_devices(&state, &line, &member_key, sealed).await;
                                send_server_frame(send, &ServerFrame::Response { request_id: id, body }).await?;
                            }
                            ServerRequest::FetchUrl { url, channel_id } => {
                                if let Some(reason) = handlers::content_block_reason(&state, &member_key) {
                                    let response = ServerFrame::Response {
                                        request_id: id,
                                        body: ServerResponse::Error { reason },
                                    };
                                    send_server_frame(send, &response).await?;
                                } else {
                                    // Handle URL fetch async — can't hold DB lock during HTTP request
                                    let result = handle_fetch_url(&state, &member_key, is_owner, &url, channel_id).await;
                                    match result {
                                        Ok(file_id) => {
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::UrlFetched { file_id },
                                            };
                                            send_server_frame(send, &response).await?;
                                        }
                                        Err(reason) => {
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Error { reason },
                                            };
                                            send_server_frame(send, &response).await?;
                                        }
                                    }
                                }
                            }
                            ServerRequest::RunCommand { trigger, channel_id, args } => {
                                // Same content gate as FetchUrl/SendMessage: a pending-approval or
                                // non-log member must not post bot messages via a command.
                                if let Some(reason) = handlers::content_block_reason(&state, &member_key) {
                                    let response = ServerFrame::Response {
                                        request_id: id,
                                        body: ServerResponse::Error { reason },
                                    };
                                    send_server_frame(send, &response).await?;
                                    continue;
                                }
                                // Per-user rate limit (5 runs / 10s). No DB lock held across await.
                                let caller_bytes = *member_key.as_bytes();
                                if !state.command_limiter.allow(&caller_bytes) {
                                    let response = ServerFrame::Response {
                                        request_id: id,
                                        body: ServerResponse::Error {
                                            reason: "slow down — too many commands".to_string(),
                                        },
                                    };
                                    send_server_frame(send, &response).await?;
                                    continue;
                                }
                                // Channel authorization: enforce SEND_MESSAGES, not-timed-out,
                                // and DM participation before any outbound work (mirrors
                                // handle_fetch_url + SendMessage).  Lock is released before the
                                // command lookup or any .await.
                                {
                                    let auth_err = {
                                        let conn = state.db.lock().unwrap();
                                        handlers::check_run_command_channel_auth(
                                            &conn, &member_key, is_owner, channel_id,
                                        )
                                    };
                                    match auth_err {
                                        Err(e) => {
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Error {
                                                    reason: format!("internal error: {e}"),
                                                },
                                            };
                                            send_server_frame(send, &response).await?;
                                            continue;
                                        }
                                        Ok(Some(reason)) => {
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Error { reason },
                                            };
                                            send_server_frame(send, &response).await?;
                                            continue;
                                        }
                                        Ok(None) => {}
                                    }
                                }

                                // Dice and games, which every server has (one of its own with the same name goes first).
                                let game = {
                                    let conn = state.db.lock().unwrap();
                                    let trigger = trigger.trim().to_lowercase();
                                    if matches!(crate::commands::find_by_trigger(&conn, &trigger), Ok(None)) && matches!(crate::games::command(&conn, &trigger), Ok(Some(_))) {
                                        Some(handlers::play(&conn, &state, &member_key, is_owner, channel_id, &trigger, &args))
                                    } else { None }
                                };
                                if let Some(done) = game {
                                    let done = done.unwrap_or_else(|e| handlers::HandleResult { response: ServerResponse::Error { reason: format!("internal error: {e}") }, events: vec![], orphaned_file_ids: vec![] });
                                    send_server_frame(send, &ServerFrame::Response { request_id: id, body: done.response }).await?;
                                    for e in done.events { broadcast_event(&state, e.target, e.event).await; }
                                    continue;
                                }

                                // Look up the command (lock scoped off any await).
                                let cmd = {
                                    let conn = state.db.lock().unwrap();
                                    crate::commands::find_by_trigger(&conn, &trigger.trim().to_lowercase())
                                };
                                let cmd = match cmd {
                                    Err(e) => {
                                        let response = ServerFrame::Response {
                                            request_id: id,
                                            body: ServerResponse::Error {
                                                reason: format!("internal error: {e}"),
                                            },
                                        };
                                        send_server_frame(send, &response).await?;
                                        continue;
                                    }
                                    Ok(None) => {
                                        let response = ServerFrame::Response {
                                            request_id: id,
                                            body: ServerResponse::Error {
                                                reason: format!("unknown command /{}", trigger.trim()),
                                            },
                                        };
                                        send_server_frame(send, &response).await?;
                                        continue;
                                    }
                                    Ok(Some(c)) => c,
                                };
                                // What a command posts carries what the person typed. A reminder is only for themselves.
                                let refused = if cmd.kind == "reminder" { Ok(None) } else { crate::word_filter::not_allowed(&state.db.lock().unwrap(), &member_key, is_owner, channel_id, &args) };
                                if let Some(reason) = refused.unwrap_or_else(|e| Some(format!("internal error: {e}"))) {
                                    let done = handlers::refused(&state.db.lock().unwrap(), &state, &member_key, is_owner, reason)?;
                                    send_server_frame(send, &ServerFrame::Response { request_id: id, body: done.response }).await?;
                                    for e in done.events { broadcast_event(&state, e.target, e.event).await; }
                                    continue;
                                }
                                let stopped = if cmd.kind == "reminder" { None } else { handlers::stopped_by_rule(&state.db.lock().unwrap(), &state, &member_key, channel_id, &args) };
                                if let Some(stopped) = stopped {
                                    send_server_frame(send, &ServerFrame::Response { request_id: id, body: stopped.response }).await?;
                                    for e in stopped.events { broadcast_event(&state, e.target, e.event).await; }
                                    continue;
                                }
                                // Interactive `poll` kind: parse (pure, no lock), then one
                                // scoped lock + transaction posting the card + poll row +
                                // widget cross-link atomically; broadcasts happen after the
                                // guard drops. The card is authored by the INVOKER (no
                                // override, no badge) — unlike text/api bot replies below.
                                if cmd.kind.as_str() == "poll" {
                                    let parsed = match crate::polls::parse_poll_args(&args) {
                                        Err(reason) => {
                                            // Parse failure → error to the invoker only; nothing posts.
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Error { reason },
                                            };
                                            send_server_frame(send, &response).await?;
                                            continue;
                                        }
                                        Ok(p) => p,
                                    };
                                    let created = {
                                        let mut conn = state.db.lock().unwrap();
                                        crate::polls::create_poll_card(
                                            &mut conn, channel_id, &member_key, &parsed, crate::db::now(),
                                        )
                                    }; // MutexGuard dropped here — before any .await
                                    match created {
                                        Err(e) => {
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Error {
                                                    reason: format!("internal error: {e}"),
                                                },
                                            };
                                            send_server_frame(send, &response).await?;
                                        }
                                        Ok((msg, info)) => {
                                            broadcast_event(
                                                &state,
                                                EventTarget::Subscribers(channel_id),
                                                ServerEvent::NewMessage { message: msg },
                                            ).await;
                                            // Pre-seed connected clients' reducers so the widget
                                            // mounts with state (no GetPoll round-trip).
                                            broadcast_event(
                                                &state,
                                                EventTarget::Subscribers(channel_id),
                                                ServerEvent::PollUpdated { poll: info },
                                            ).await;
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Ok,
                                            };
                                            send_server_frame(send, &response).await?;
                                        }
                                    }
                                    continue;
                                }
                                // Interactive `giveaway` kind: MANAGE_SERVER gate at dispatch
                                // (server-side — any client-side gating is cosmetic), pure
                                // parse, then one scoped lock + transaction posting the card +
                                // giveaway row + widget cross-link. Card authored by the
                                // INVOKER (no override, no badge); broadcasts after the guard
                                // drops.
                                if cmd.kind.as_str() == "giveaway" {
                                    let server_perms = {
                                        let conn = state.db.lock().unwrap();
                                        handlers::resolve_member_server_perms(&conn, &member_key, is_owner)
                                    }; // MutexGuard dropped here
                                    match server_perms {
                                        Err(e) => {
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Error {
                                                    reason: format!("internal error: {e}"),
                                                },
                                            };
                                            send_server_frame(send, &response).await?;
                                            continue;
                                        }
                                        Ok(perms)
                                            if !permissions::has(perms, permissions::MANAGE_SERVER) =>
                                        {
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Error {
                                                    reason: "giveaways can only be started by moderators (missing MANAGE_SERVER)".to_string(),
                                                },
                                            };
                                            send_server_frame(send, &response).await?;
                                            continue;
                                        }
                                        Ok(_) => {}
                                    }
                                    let (duration_secs, prize, kind) =
                                        match crate::giveaways::parse_giveaway(&args) {
                                            Err(reason) => {
                                                // Parse failure → error to the invoker only; nothing posts.
                                                let response = ServerFrame::Response {
                                                    request_id: id,
                                                    body: ServerResponse::Error { reason },
                                                };
                                                send_server_frame(send, &response).await?;
                                                continue;
                                            }
                                            Ok(p) => p,
                                        };
                                    let created = {
                                        let mut conn = state.db.lock().unwrap();
                                        crate::giveaways::create_giveaway_card(
                                            &mut conn,
                                            channel_id,
                                            &member_key,
                                            &prize,
                                            duration_secs,
                                            &kind,
                                            crate::db::now(),
                                        )
                                    }; // MutexGuard dropped here — before any .await
                                    match created {
                                        Ok(Err(reason)) => {
                                            send_server_frame(send, &ServerFrame::Response { request_id: id, body: ServerResponse::Error { reason } }).await?;
                                        }
                                        Err(e) => {
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Error {
                                                    reason: format!("internal error: {e}"),
                                                },
                                            };
                                            send_server_frame(send, &response).await?;
                                        }
                                        Ok(Ok((msg, info))) => {
                                            broadcast_event(
                                                &state,
                                                EventTarget::Subscribers(channel_id),
                                                ServerEvent::NewMessage { message: msg },
                                            ).await;
                                            // Pre-seed connected clients' reducers so the widget
                                            // mounts with state (no GetGiveaway round-trip).
                                            broadcast_event(
                                                &state,
                                                EventTarget::Subscribers(channel_id),
                                                ServerEvent::GiveawayUpdated { giveaway: info },
                                            ).await;
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Ok,
                                            };
                                            send_server_frame(send, &response).await?;
                                        }
                                    }
                                    continue;
                                }
                                // Interactive `event` kind: pure parse (no lock),
                                // then one scoped lock + transaction posting the
                                // card + channel_events row + widget cross-link
                                // atomically; broadcasts happen after the guard
                                // drops. The card is authored by the INVOKER (no
                                // override, no badge). NO MANAGE_SERVER gate —
                                // events are social; the creation permission is
                                // exactly the RunCommand gates above
                                // (content_block_reason → command_limiter →
                                // check_run_command_channel_auth = not-timed-out +
                                // SEND_MESSAGES + DM participation/is_blocked).
                                if cmd.kind.as_str() == "event" {
                                    let parsed = match crate::channel_events::parse_event_args(&args) {
                                        Err(reason) => {
                                            // Parse failure → error to the invoker only; nothing posts.
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Error { reason },
                                            };
                                            send_server_frame(send, &response).await?;
                                            continue;
                                        }
                                        Ok(p) => p,
                                    };
                                    let now = crate::db::now();
                                    // Resolve the start time BEFORE taking the lock so a
                                    // bounds violation is a plain user-facing Error rather
                                    // than an "internal error:" (create_event_card resolves
                                    // it again from the same `now`).
                                    if let Err(reason) =
                                        crate::channel_events::resolve_start(&parsed.when, now)
                                    {
                                        let response = ServerFrame::Response {
                                            request_id: id,
                                            body: ServerResponse::Error { reason },
                                        };
                                        send_server_frame(send, &response).await?;
                                        continue;
                                    }
                                    let created = {
                                        let mut conn = state.db.lock().unwrap();
                                        crate::channel_events::create_event_card(
                                            &mut conn, channel_id, &member_key, &parsed, now,
                                        )
                                    }; // MutexGuard dropped here — before any .await
                                    match created {
                                        Err(e) => {
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Error {
                                                    reason: format!("internal error: {e}"),
                                                },
                                            };
                                            send_server_frame(send, &response).await?;
                                        }
                                        Ok((msg, info)) => {
                                            broadcast_event(
                                                &state,
                                                EventTarget::Subscribers(channel_id),
                                                ServerEvent::NewMessage { message: msg },
                                            ).await;
                                            // Pre-seed connected clients' reducers so the widget
                                            // mounts with state (no GetEvent round-trip).
                                            broadcast_event(
                                                &state,
                                                EventTarget::Subscribers(channel_id),
                                                ServerEvent::EventUpdated { event: info },
                                            ).await;
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Ok,
                                            };
                                            send_server_frame(send, &response).await?;
                                        }
                                    }
                                    continue;
                                }
                                // Interactive `reminder` kind: PRIVATE — nothing is
                                // posted in the channel, no broadcast, no message row.
                                // Every gate above has already run unchanged
                                // (content_block_reason → command_limiter →
                                // check_run_command_channel_auth), so a timed-out,
                                // blocked, non-SEND_MESSAGES or non-log member cannot
                                // set one. The owner is the authenticated connection
                                // key; the only reply is an invoker-only Notice.
                                if cmd.kind.as_str() == "reminder" {
                                    let parsed = match crate::reminders::parse_reminder_args(&args) {
                                        Err(reason) => {
                                            let response = ServerFrame::Response {
                                                request_id: id,
                                                body: ServerResponse::Error { reason },
                                            };
                                            send_server_frame(send, &response).await?;
                                            continue;
                                        }
                                        Ok(p) => p,
                                    };
                                    let now = crate::db::now();
                                    let created = {
                                        let conn = state.db.lock().unwrap();
                                        match crate::reminders::count_pending(&conn, &member_key) {
                                            Err(e) => Err(format!("internal error: {e}")),
                                            Ok(n) if n >= crate::reminders::MAX_PENDING_PER_USER => {
                                                Err("you already have 20 reminders pending — cancel one first".to_string())
                                            }
                                            Ok(_) => crate::reminders::create(
                                                &conn,
                                                &member_key,
                                                channel_id as i64,
                                                &parsed.text,
                                                (now + parsed.delay_secs) as i64,
                                                now as i64,
                                            )
                                            .map_err(|e| format!("internal error: {e}")),
                                        }
                                    }; // MutexGuard dropped here — before any .await
                                    let response = match created {
                                        Err(reason) => ServerFrame::Response {
                                            request_id: id,
                                            body: ServerResponse::Error { reason },
                                        },
                                        Ok(_) => ServerFrame::Response {
                                            request_id: id,
                                            body: ServerResponse::Notice {
                                                text: format!(
                                                    "⏰ Reminder set for {} — I'll DM you.",
                                                    crate::reminders::humanize_delay(
                                                        parsed.delay_secs
                                                    )
                                                ),
                                            },
                                        },
                                    };
                                    send_server_frame(send, &response).await?;
                                    continue;
                                }
                                // Build the message content. For `api` commands this involves
                                // an async HTTP fetch — no DB lock is held here.
                                let content: Option<String> = match cmd.kind.as_str() {
                                    "text" => Some(cmd.body_text.clone().unwrap_or_default()),
                                    "api" => {
                                        let url = crate::commands::build_command_url(
                                            cmd.url_template.as_deref().unwrap_or(""),
                                            &args,
                                        );
                                        match crate::bots::fetch_json(&url).await {
                                            Err(_) => None,
                                            Ok(json) => {
                                                match crate::bots::extract_dot_path(
                                                    &json,
                                                    cmd.value_path.as_deref().unwrap_or(""),
                                                ) {
                                                    Some(v) => Some(crate::commands::format_response(
                                                        cmd.response_template.as_deref(),
                                                        &args,
                                                        v,
                                                        cmd.unit.as_deref(),
                                                    )),
                                                    None => None,
                                                }
                                            }
                                        }
                                    }
                                    _ => {
                                        let response = ServerFrame::Response {
                                            request_id: id,
                                            body: ServerResponse::Error {
                                                reason: "command misconfigured".to_string(),
                                            },
                                        };
                                        send_server_frame(send, &response).await?;
                                        continue;
                                    }
                                };
                                let content = match content {
                                    Some(c) => c,
                                    None => {
                                        let response = ServerFrame::Response {
                                            request_id: id,
                                            body: ServerResponse::Error {
                                                reason: format!("couldn't run /{}", cmd.trigger),
                                            },
                                        };
                                        send_server_frame(send, &response).await?;
                                        continue;
                                    }
                                };
                                // Insert the message authored by the command's bot key.
                                // Lock scoped off the broadcast await.
                                let message = {
                                    let conn = state.db.lock().unwrap();
                                    let mid = crate::messages::insert_message_with_author_name(
                                        &conn,
                                        channel_id,
                                        &cmd.public_key,
                                        &content,
                                        None,
                                        Some(&cmd.name),
                                        Some("BOT"),
                                    );
                                    mid.and_then(|mid| crate::messages::get_message(&conn, mid, &cmd.public_key))
                                };
                                match message {
                                    Err(e) => {
                                        let response = ServerFrame::Response {
                                            request_id: id,
                                            body: ServerResponse::Error {
                                                reason: format!("internal error: {e}"),
                                            },
                                        };
                                        send_server_frame(send, &response).await?;
                                        continue;
                                    }
                                    Ok(Some(msg)) => {
                                        // Broadcast to channel subscribers (no DB lock held).
                                        broadcast_event(
                                            &state,
                                            EventTarget::Subscribers(channel_id),
                                            ServerEvent::NewMessage { message: msg },
                                        ).await;
                                        let response = ServerFrame::Response {
                                            request_id: id,
                                            body: ServerResponse::Ok,
                                        };
                                        send_server_frame(send, &response).await?;
                                    }
                                    Ok(None) => {
                                        let response = ServerFrame::Response {
                                            request_id: id,
                                            body: ServerResponse::Error {
                                                reason: "command response message vanished after insert".to_string(),
                                            },
                                        };
                                        send_server_frame(send, &response).await?;
                                        continue;
                                    }
                                }
                            }
                            request => {
                                // NOTE: RunCommand is intercepted in the arm above and MUST stay
                                // there.  Routing it through handle_request would hit the
                                // unreachable stub in commands.rs and bypass the channel-authz
                                // block added here.

                                // Rate-limit AddReaction before dispatching to handler
                                if matches!(request, ServerRequest::AddReaction { .. }) {
                                    let pk_bytes = *member_key.as_bytes();
                                    if !state.reaction_limiter.allow(&pk_bytes) {
                                        let response = ServerFrame::Response {
                                            request_id: id,
                                            body: ServerResponse::Error {
                                                reason: "reaction rate limit exceeded — please slow down".to_string(),
                                            },
                                        };
                                        send_server_frame(send, &response).await?;
                                        continue;
                                    }
                                }

                                // Lock db, call handler, drop lock before await
                                let mut resolves = None;
                                let handle_result = {
                                    let conn = state.db.lock().unwrap();
                                    // Only the first answer to a report is news.
                                    if let ServerRequest::ResolveReport { id, .. } = &request {
                                        resolves = crate::reports::get(&conn, *id).ok().flatten().filter(|r| r.outcome.is_none() && r.reporter != member_key).map(|r| r.id);
                                    }
                                    handlers::handle_request_on(&line, &conn, &member_key, is_owner, request, &state.storage_dir, &state)
                                };

                                match handle_result {
                                    Err(e) => {
                                        let response = ServerFrame::Response {
                                            request_id: id,
                                            body: ServerResponse::Error {
                                                reason: format!("internal error: {}", e),
                                            },
                                        };
                                        send_server_frame(send, &response).await?;
                                    }
                                    Ok(mut result) => {
                                        // Patch server name + owner pubkey into BOTH ServerInfo
                                        // shapes. The handler cannot fill these itself (the name
                                        // lives on the connection state, the owner behind an async
                                        // lock), so it leaves them blank and relies on this site —
                                        // which means a new *Info variant that is not listed here
                                        // silently ships a blank server name and no owner key.
                                        match result.response {
                                            ServerResponse::ServerInfo {
                                                ref mut name,
                                                ref mut owner_public_key,
                                                ..
                                            }
                                            | ServerResponse::ServerInfoV2 {
                                                ref mut name,
                                                ref mut owner_public_key,
                                                ..
                                            } => {
                                                *name = state.server_name();
                                                *owner_public_key = state.current_owner().await;
                                            }
                                            _ => {}
                                        }

                                        // Whoever just lost the right to be there, talk or share is cut off now, not at their next call.
                                        if result.events.iter().any(|b| handlers::changes_voice_powers(&b.event)) {
                                            let owner = state.current_owner().await;
                                            let closed = {
                                                let conn = state.db.lock().unwrap();
                                                handlers::put_out_refused(&conn, &state, owner.as_ref()).and_then(|mut out| {
                                                    out.extend(handlers::close_refused_tracks(&conn, &state, owner.as_ref())?);
                                                    Ok(out)
                                                })
                                            };
                                            match closed {
                                                Ok(events) => result.events.extend(events),
                                                Err(e) => tracing::error!("could not check who may still talk and share: {e}"),
                                            }
                                        }

                                        let went_well = matches!(result.response, ServerResponse::Ok);
                                        let response = ServerFrame::Response {
                                            request_id: id,
                                            body: result.response,
                                        };
                                        send_server_frame(send, &response).await?;

                                        if let Some(report) = resolves.filter(|_| went_well) {
                                            let answer = crate::reports::answer(&state.db.lock().unwrap(), report);
                                            let told = match answer {
                                                Ok(Some((who, text))) => crate::bots::send_system_dm(&state, &who, &text).await,
                                                other => other.map(|_| ()),
                                            };
                                            if let Err(e) = told { tracing::warn!("the reporter was not told: {e:#}"); }
                                        }

                                        // Broadcast events
                                        for broadcast in result.events {
                                            broadcast_event(&state, broadcast.target, broadcast.event).await;
                                        }
                                        // Then close the connections the handler asked to close (a session ended).
                                        close_queued_connections(&state);

                                        // Clean up orphaned files from disk
                                        for fid in &result.orphaned_file_ids {
                                            let db = state.db.lock().unwrap();
                                            let _ = attachments::cleanup_orphaned_file(&db, &state.storage_dir, *fid);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {
                        // Unexpected frame type during main loop
                        let response = ServerFrame::Response {
                            request_id: 0,
                            body: ServerResponse::Error {
                                reason: "unexpected frame type".to_string(),
                            },
                        };
                        send_server_frame(send, &response).await?;
                    }
                }
            }

            // The server closes this connection: hand over what is already queued (the
            // `SessionEnded` event), let it arrive, and stop.
            _ = close_rx.recv() => {
                while let Ok(ev) = event_rx.try_recv() {
                    send_server_frame(send, &ServerFrame::Event(ev)).await?;
                }
                flush_refusal(send).await;
                return Ok(());
            }

            // Event branch
            event = event_rx.recv() => {
                match event {
                    Some(ev) => {
                        send_server_frame(send, &ServerFrame::Event(ev)).await?;
                    }
                    None => {
                        // Channel closed
                        return Ok(());
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Broadcasting (public)
// ---------------------------------------------------------------------------

/// A sealed letter from one device of an account to its others. It is passed on and forgotten: not stored, not logged, and nobody else hears of it.
async fn pass_to_own_devices(state: &ServerState, from: &LineId, member: &PublicKey, sealed: Vec<u8>) -> ServerResponse {
    if sealed.len() > farder_protocol::server::MAX_OWN_LETTER { return ServerResponse::Error { reason: "too long".into() }; }
    if !state.letter_limiter.allow(member.as_bytes()) { return ServerResponse::Error { reason: "slow down".into() }; }
    let event = ServerEvent::OwnLetter { sealed };
    let clients = state.clients.read().await;
    let devices = clients.iter().filter(|(line, c)| *line != from && &c.member == member.as_bytes() && may_receive(state, line, &event))
        .filter(|(_, c)| c.sender.try_send(event.clone()).is_ok()).count();
    ServerResponse::OwnLetterPassed { devices: devices as u32 }
}

/// May this connection be handed this event?
///
/// **The M2 invariant.** `rmp_serde` decodes an enum by variant NAME, and an
/// unknown name fails the decode of the WHOLE frame. Sending one v2-only event
/// to a v1 client therefore does not degrade — it breaks that client's stream,
/// including in the plaintext channels it is entitled to. So the filter sits on
/// the send, not on the client.
///
/// Fail closed: a connection with no recorded version is v1, and a v1 client
/// gets exactly the events it got before this rung existed.
pub(crate) fn may_receive(state: &ServerState, line: &LineId, event: &ServerEvent) -> bool {
    let needed = farder_protocol::server::event_min_version(event);
    needed <= 1 || version_of(state, line) >= needed
}

fn version_of(state: &ServerState, line: &LineId) -> u32 {
    state.client_protocol.read().unwrap().get(line).copied().unwrap_or(1)
}

/// A temporary member is handed an event meant for everyone only when it is about their own session.
fn session_allows(state: &ServerState, pk: &[u8; 32], event: &ServerEvent) -> bool {
    match state.session_scope.read().unwrap().get(pk) {
        Some(channel) => crate::sessions::may_see_broadcast(event, *channel),
        None => true,
    }
}

pub async fn broadcast_event(state: &ServerState, target: EventTarget, event: ServerEvent) {
    let also = {
        let conn = state.db.lock().unwrap();
        crate::forums::also(&conn, &event).unwrap_or_else(|e| { tracing::warn!("forums: {e}"); Default::default() })
    };
    send_event(state, target, event).await;
    for b in also.events { send_event(state, b.target, b.event).await; }
    if let Some((forum, message, mut people)) = also.answer {
        // Whoever is subscribed to the forum may read it; somebody who wrote there once may not any more.
        {
            let clients = state.clients.read().await;
            let subs = state.subscriptions.read().await;
            let watching: HashSet<[u8; 32]> = subs.get(&forum).into_iter().flatten().filter_map(|l| clients.get(l).map(|c| c.member)).collect();
            people.retain(|p| watching.contains(p.as_bytes()));
        }
        if !people.is_empty() { send_event(state, EventTarget::Members(people), ServerEvent::PostAnswered { channel_id: forum, message }).await; }
    }
}

async fn send_event(state: &ServerState, target: EventTarget, event: ServerEvent) {
    // Subscription revocation choke point. Filtering at Subscribe time only
    // covers admission; a member who subscribed legitimately and LATER lost
    // access (kick, ban, role change, permission overwrite, channel delete,
    // mesh log removal) would keep receiving until they re-subscribed. Every
    // event announcing such a change passes through here, whoever emitted it,
    // so re-validating the subscription set here covers the request handlers,
    // the mesh event-log ingest path and bots with no per-call-site hook.
    // Cheap: a discriminant test on the hot path, DB work only on the rare
    // control-plane events. See `crate::subscriptions`.
    if crate::subscriptions::event_changes_access(&event) {
        crate::subscriptions::revalidate(state).await;
    }
    match target {
        EventTarget::All => {
            let clients = state.clients.read().await;
            for (line, client) in clients.iter() {
                if !may_receive(state, line, &event) || !session_allows(state, &client.member, &event) {
                    continue;
                }
                let _ = client.sender.try_send(event.clone());
            }
        }
        EventTarget::Subscribers(channel_id) => {
            // `clients` first, as everywhere (`subscriptions::revalidate`).
            let clients = state.clients.read().await;
            let subs = state.subscriptions.read().await;
            for line in subs.get(&channel_id).into_iter().flatten() {
                if !may_receive(state, line, &event) {
                    continue;
                }
                if let Some(client) = clients.get(line) {
                    let _ = client.sender.try_send(event.clone());
                }
            }
        }
        EventTarget::Members(pks) => {
            let clients = state.clients.read().await;
            for (line, client) in clients.iter() {
                if pks.iter().any(|pk| pk.as_bytes() == &client.member) && may_receive(state, line, &event) {
                    let _ = client.sender.try_send(event.clone());
                }
            }
        }
        EventTarget::PermissionHolders(perm_bit) => {
            let clients = state.clients.read().await;
            let owner_pk = state.current_owner().await;
            let conn = state.db.lock().unwrap();
            for (line, client) in clients.iter() {
                let pk = farder_crypto::identity::PublicKey::from_bytes(client.member);
                let is_owner = owner_pk
                    .as_ref()
                    .map(|o| o.as_bytes() == pk.as_bytes())
                    .unwrap_or(false);
                if let Ok(perms) =
                    crate::handlers::resolve_member_server_perms(&conn, &pk, is_owner)
                {
                    if crate::permissions::has(perms, perm_bit)
                        && may_receive(state, line, &event)
                        && session_allows(state, &client.member, &event)
                    {
                        let _ = client.sender.try_send(event.clone());
                    }
                }
            }
        }
        // Media-stream targets — dispatching implemented in MST-10.
        EventTarget::MediaStreamJoin { .. } => {}
        EventTarget::MediaStreamLeave { .. } => {}
        EventTarget::MediaTrackEnabled { .. } => {}
        EventTarget::MediaTrackDisabled { .. } => {}
        EventTarget::MediaSetDeafen { .. } => {}
    }
}

/// Process one inbound voice frame: find its channel, run the ingress decision,
/// and fan it out to each recipient's VoiceSink. Shared by the direct
/// per-connection datagram loop and the relay-mode datagram loop. `sending_line`
/// is the line it came over (the direct connection's, or the one bound to the relay
/// source handle).
pub(crate) async fn process_inbound_voice_frame(
    state: &Arc<ServerState>,
    sending_line: LineId,
    bytes: bytes::Bytes,
    media_config: &crate::media_stream::MediaConfig,
) {
    let now_ms = {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
    };
    let raw: &[u8] = &bytes;
    let channel_id_opt: Option<u64> = match farder_protocol::media_datagram::OuterHeader::parse(raw) {
        Ok((header, _payload)) => {
            let channels = state.media.channels.read().unwrap();
            channels
                .iter()
                .find(|(_ch, st)| st.sessions.contains_key(&header.session_id))
                .map(|(ch, _)| *ch)
        }
        Err(_) => None,
    };
    let channel_id = match channel_id_opt {
        Some(c) => c,
        None => { tracing::trace!("[media] datagram dropped: session not found"); return; }
    };
    let decision = {
        let mut channels = state.media.channels.write().unwrap();
        if let Some(stream_state) = channels.get_mut(&channel_id) {
            crate::media_stream::on_frame_ingress(stream_state, media_config, &sending_line, raw, now_ms)
        } else {
            crate::media_stream::IngressDecision::Drop(crate::media_stream::DropReason::UnknownSession)
        }
    };
    match decision {
        crate::media_stream::IngressDecision::Forward { recipients } => {
            let kind = farder_protocol::media_datagram::OuterHeader::parse(raw).ok().map(|(h, _)| h.track_kind);
            let is_camera = kind == Some(farder_protocol::server::TrackKind::Camera);
            let is_picture = is_camera || kind == Some(farder_protocol::server::TrackKind::Video);
            let voice_conns = state.voice_connections.read().await;
            let channels = state.media.channels.read().unwrap();
            if let Some(stream_state) = channels.get(&channel_id) {
                for sid in recipients {
                    if let Some(session) = stream_state.sessions.get(&sid) {
                        // Pictures an older app cannot show only cost it bandwidth.
                        if is_camera && version_of(state, &session.connection_pk) < farder_protocol::server::MIN_VERSION_FOR_CAMERA {
                            continue;
                        }
                        if let Some(sink) = voice_conns.get(&session.connection_pk) {
                            // Voices are not to wait behind pictures. The next whole one puts the viewer right again.
                            if is_picture && sink.is_behind() { continue; }
                            let _ = sink.send_datagram(bytes.clone());
                        }
                    }
                }
            }
        }
        crate::media_stream::IngressDecision::Drop(_reason) => {
            tracing::trace!("[media] datagram dropped: {:?}", _reason);
        }
    }
}

#[cfg(test)]
mod class_gate_tests {
    use super::*;

    /// `FetchUrl` makes the SERVER download a URL and store the blob — in the
    /// clear, on the host's disk — and the shipped client falls back to
    /// attaching it (spec Coexistence row 6b). Refused for an E2EE channel
    /// BEFORE the outbound request, so a sealed channel cannot even be used as
    /// a fetch trigger.
    ///
    /// The URL here is unroutable on purpose: if the gate ever regressed, the
    /// test would fail on a network error rather than silently pass.
    #[tokio::test]
    async fn fetch_url_is_refused_in_an_e2ee_channel() {
        let state = std::sync::Arc::new(crate::state::ServerState::new_for_test().unwrap());
        let member = farder_crypto::identity::Keypair::generate().public_key();
        let (sealed, plain) = {
            let conn = state.db.lock().unwrap();
            let everyone = crate::members::create_role(
                &conn,
                "@everyone",
                crate::permissions::DEFAULT_EVERYONE,
                None,
                0,
                true,
                false,
            )
            .unwrap();
            crate::members::register_member(&conn, &member, "M").unwrap();
            crate::members::assign_role(&conn, &member, everyone).unwrap();
            let sealed = crate::channels::create_channel(
                &conn, "sealed", farder_protocol::server::ChannelType::Text, None, 0,
            )
            .unwrap();
            let plain = crate::channels::create_channel(
                &conn, "general", farder_protocol::server::ChannelType::Text, None, 0,
            )
            .unwrap();
            crate::channel_class::set_class(
                &conn,
                sealed,
                farder_crypto::event_log::ChannelClass::E2ee,
            )
            .unwrap();
            (sealed, plain)
        };

        let e = handle_fetch_url(&state, &member, false, "http://192.0.2.1/x.png", sealed)
            .await
            .expect_err("a sealed channel must refuse");
        assert_eq!(e, crate::channel_class::E2EE_REFUSED);

        // Fail closed: a channel that does not exist answers like one the member may not
        // see, so the refusal is not an existence oracle.
        {
            let conn = state.db.lock().unwrap();
            let everyone: i64 = conn.query_row("SELECT id FROM roles WHERE name = '@everyone'", [], |r| r.get(0)).unwrap();
            crate::channels::set_channel_override(&conn, plain, everyone as u64, 0, crate::permissions::VIEW_CHANNEL | crate::permissions::SEND_MESSAGES).unwrap();
        }
        let e = handle_fetch_url(&state, &member, false, "http://192.0.2.1/x.png", plain).await.expect_err("nor into a hidden one");
        crate::channels::set_channel_override(&state.db.lock().unwrap(), plain, 1, 0, 0).unwrap();
        let e2 = handle_fetch_url(&state, &member, false, "http://192.0.2.1/x.png", 999_999)
            .await
            .expect_err("an unresolvable channel must refuse too");
        assert_eq!(e2, e);

        // No file record was created for either attempt.
        {
            let conn = state.db.lock().unwrap();
            let files: i64 = conn
                .query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))
                .unwrap();
            assert_eq!(files, 0, "a refused fetch stores no blob");
        }

        // Control: the SAME call in a plaintext channel gets PAST the class gate
        // and reaches the next check (the scheme validation immediately after
        // it), proving the gate is class-driven — and that it sits BEFORE the
        // outbound fetch, since the sealed case never got this far.
        let plain_err = handle_fetch_url(&state, &member, false, "ftp://example.com/x.png", plain)
            .await
            .expect_err("scheme check, i.e. past the class gate");
        assert_eq!(
            plain_err, "invalid URL",
            "a plaintext channel must fall through to the NEXT check, not be class-refused"
        );
    }
}

#[cfg(test)]
mod voice_relay_tests {
    use super::*;

    fn outer_audio_dgram(session: &[u8; 16], ciphertext: &[u8]) -> bytes::Bytes {
        use farder_protocol::media_datagram::OuterHeader;
        use farder_protocol::server::TrackKind;
        let mut v = Vec::new();
        OuterHeader {
            track_kind: TrackKind::Audio,
            session_id: *session,
            frame_id: 0,
            frag_index: 0,
            frag_count: 1,
        }
        .write_to(&mut v);
        v.extend_from_slice(ciphertext);
        bytes::Bytes::from(v)
    }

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

    /// A device of `pk`, as `authenticate` leaves it.
    async fn device(state: &ServerState, pk: &PublicKey, id: LineId, version: u32) -> tokio::sync::mpsc::Receiver<ServerEvent> {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        state.clients.write().await.insert(id, crate::state::Client { member: *pk.as_bytes(), sender: tx });
        state.lines.write().unwrap().open(*pk.as_bytes(), id);
        state.client_protocol.write().unwrap().insert(id, version);
        rx
    }

    /// What the server hands on is what it was given, and only to the other devices of that person which know it.
    #[tokio::test]
    async fn a_letter_to_own_devices_goes_to_those_and_nobody_else() {
        let state = ServerState::new_for_test().unwrap();
        let (me, other) = (farder_crypto::identity::Keypair::generate().public_key(), farder_crypto::identity::Keypair::generate().public_key());
        let new = farder_protocol::server::MIN_VERSION_FOR_OWN_LETTERS;
        let mut phone = device(&state, &me, [1; 32], new).await;
        let mut pc = device(&state, &me, [2; 32], new).await;
        let mut old_pc = device(&state, &me, [3; 32], new - 1).await;
        let mut stranger = device(&state, &other, [4; 32], new).await;
        let went = |r: ServerResponse| match r { ServerResponse::OwnLetterPassed { devices } => Some(devices), _ => None };
        assert_eq!(went(pass_to_own_devices(&state, &[1; 32], &me, vec![7; 50]).await), Some(1));
        assert!(matches!(pc.try_recv(), Ok(ServerEvent::OwnLetter { sealed }) if sealed == vec![7; 50]));
        for (who, rx) in [("itself", &mut phone), ("an old app", &mut old_pc), ("somebody else", &mut stranger)] { assert!(rx.try_recv().is_err(), "{who}"); }
        assert_eq!(went(pass_to_own_devices(&state, &[4; 32], &other, vec![7]).await), Some(0), "nobody there");
        assert_eq!(went(pass_to_own_devices(&state, &[1; 32], &me, vec![7; farder_protocol::server::MAX_OWN_LETTER + 1]).await), None, "too long");
        let mut refused = false;
        for _ in 0..40 { refused |= went(pass_to_own_devices(&state, &[1; 32], &me, vec![7]).await).is_none(); }
        assert!(refused, "not without end");
    }

    /// Found by the Windows self-test (2026-12-26): a line that dropped was noticed only after the person was back on a
    /// new one, and clearing up after the old one left them connected without messages and without sound.
    #[tokio::test]
    async fn the_end_of_an_old_connection_takes_nothing_from_the_new_one() {
        use crate::state::VoiceSink;
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let pk = PublicKey::from_bytes([0xaa; 32]);
        let (old, new, token) = ([1; 32], [2; 32], [7u8; 32]);
        let (relay, _keep) = loopback_pair().await;
        let mut seen = device(&state, &PublicKey::from_bytes([0xbb; 32]), [3; 32], 1).await;
        let _old_rx = device(&state, &pk, old, 1).await;
        let _new_rx = device(&state, &pk, new, 1).await;
        for (line, handle) in [(old, 1), (new, 2)] {
            state.subscriptions.write().await.entry(5).or_default().insert(line);
            state.voice_connections.write().await.insert(line, VoiceSink::Relayed { relay: relay.clone(), handle });
        }
        // Only now the server notices that the old one is dead.
        cleanup_session(&state, &pk, &old, &token).await;
        assert_eq!(state.subscriptions.read().await[&5], HashSet::from([new]), "messages still arrive, on the new one");
        assert_eq!(state.voice_connections.read().await.keys().collect::<Vec<_>>(), [&new]);
        assert!(state.lines.read().unwrap().is_online(pk.as_bytes()));
        assert!(seen.try_recv().is_err(), "nobody is told that they left");

        cleanup_session(&state, &pk, &new, &token).await;
        assert!(state.subscriptions.read().await.get(&5).is_none_or(|s| s.is_empty()) && state.voice_connections.read().await.is_empty());
        assert!(!state.lines.read().unwrap().is_online(pk.as_bytes()));
        let left = std::iter::from_fn(|| seen.try_recv().ok()).filter(|e| matches!(e, ServerEvent::MemberLeft { .. })).count();
        assert_eq!(left, 1, "now they did, once");
    }

    #[tokio::test]
    async fn every_device_of_somebody_gets_what_it_watches_and_can_read() {
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let pk = PublicKey::from_bytes([0xaa; 32]);
        let (pc, phone) = ([1; 32], [2; 32]);
        // A computer with an old app and a phone with a new one.
        let mut on_pc = device(&state, &pk, pc, 1).await;
        let mut on_phone = device(&state, &pk, phone, SERVER_PROTOCOL_VERSION).await;
        state.subscriptions.write().await.insert(5, HashSet::from([pc, phone]));
        state.subscriptions.write().await.insert(6, HashSet::from([phone]));
        let typing = |channel_id| ServerEvent::ChannelDeleted { channel_id };
        let count = |rx: &mut tokio::sync::mpsc::Receiver<ServerEvent>| std::iter::from_fn(|| rx.try_recv().ok()).count();
        send_event(&state, EventTarget::Members(vec![pk.clone()]), typing(1)).await;
        send_event(&state, EventTarget::All, ServerEvent::MemberLeft { public_key: PublicKey::from_bytes([9; 32]) }).await;
        assert_eq!((count(&mut on_pc), count(&mut on_phone)), (2, 2));
        // (`revalidate` ran above and dropped what a stranger to the database may not see.)
        state.subscriptions.write().await.insert(5, HashSet::from([pc, phone]));
        state.subscriptions.write().await.insert(6, HashSet::from([phone]));
        let quiet = ServerEvent::StreamCallEnded { channel_id: 1 };
        send_event(&state, EventTarget::Subscribers(5), quiet.clone()).await;
        send_event(&state, EventTarget::Subscribers(6), quiet).await;
        assert_eq!((count(&mut on_pc), count(&mut on_phone)), (1, 2));
        let new = ServerEvent::AccountBackupOpened { at: 1 };
        assert!(event_min_version(&new) > 1);
        send_event(&state, EventTarget::Members(vec![pk]), new).await;
        assert_eq!((count(&mut on_pc), count(&mut on_phone)), (0, 1), "the old app is not handed what it cannot read; the new one is");
    }

    #[tokio::test]
    async fn closing_somebody_closes_every_device() {
        let state = Arc::new(ServerState::new_for_test().unwrap());
        let pk = PublicKey::from_bytes([0xaa; 32]);
        let mut ends = Vec::new();
        for id in [[1; 32], [2; 32]] {
            let _ = device(&state, &pk, id, 1).await;
            let (tx, rx) = mpsc::unbounded_channel();
            state.closers.lock().unwrap().insert(id, tx);
            ends.push(rx);
        }
        state.pending_closes.lock().unwrap().push(*pk.as_bytes());
        close_queued_connections(&state);
        assert!(ends.iter_mut().all(|rx| rx.try_recv().is_ok()));
    }

    #[tokio::test]
    async fn relayed_fanout_tags_recipient_handle() {
        use crate::state::{ServerState, VoiceSink};
        use crate::media_stream::{ServerSession, MediaConfig, StreamState};
        use farder_protocol::server::TrackKind;
        use std::collections::{HashMap, HashSet};
        use std::sync::Arc;

        let state = Arc::new(ServerState::new_for_test().unwrap());
        let config = MediaConfig::default();

        // One shared "relay" connection. relay_tx_side = the server's relay conn;
        // relay_rx = the relay's view (we read what the server emits).
        let (relay_tx_side, relay_rx) = loopback_pair().await;

        let alice_pk = farder_crypto::identity::PublicKey::from_bytes([0xaa; 32]);
        let bob_pk = farder_crypto::identity::PublicKey::from_bytes([0xbb; 32]);
        let alice_conn = [0xaa; 32];
        let bob_conn = [0xbb; 32];
        let alice_session = [1u8; 16];
        let bob_session = [2u8; 16];
        let (h_alice, h_bob) = (10u32, 20u32);

        {
            let mut channels = state.media.channels.write().unwrap();
            let st = channels.entry(99).or_insert_with(StreamState::new);
            for (sid, conn_pk, pk, name) in [
                (alice_session, alice_conn, alice_pk.clone(), "alice"),
                (bob_session, bob_conn, bob_pk.clone(), "bob"),
            ] {
                let mut tracks = HashSet::new();
                tracks.insert(TrackKind::Audio);
                st.sessions.insert(sid, ServerSession {
                    connection_pk: conn_pk, channel_id: 99, public_key: pk,
                    display_name: name.into(), active_tracks: tracks,
                    buckets: HashMap::new(), last_audio_frame_ms: None, last_video_frame_ms: None,
                    last_screen_audio_frame_ms: None,
                });
            }
        }
        {
            let mut vc = state.voice_connections.write().await;
            vc.insert(alice_conn, VoiceSink::Relayed { relay: relay_tx_side.clone(), handle: h_alice });
            vc.insert(bob_conn, VoiceSink::Relayed { relay: relay_tx_side.clone(), handle: h_bob });
        }

        let frame = outer_audio_dgram(&alice_session, b"opaque-ct");
        process_inbound_voice_frame(&state, alice_conn, frame.clone(), &config).await;

        let got = tokio::time::timeout(std::time::Duration::from_secs(5), relay_rx.read_datagram())
            .await.expect("no datagram emitted").unwrap();
        let mut expected = h_bob.to_be_bytes().to_vec();
        expected.extend_from_slice(&frame);
        assert_eq!(got.as_ref(), expected.as_slice(), "fan-out must tag the RECIPIENT (bob) handle");

        let second = tokio::time::timeout(std::time::Duration::from_millis(300), relay_rx.read_datagram()).await;
        assert!(second.is_err(), "only one recipient (bob); sender must not be echoed");
    }
}

#[cfg(test)]
mod frame_reader_tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn frames_come_out_whole_however_they_arrive_and_whenever_reading_is_broken_off() {
        let (mut far, mut near) = tokio::io::duplex(1 << 16);
        let (mut frames, frame) = (FrameReader::default(), |b: &[u8]| [&(b.len() as u32).to_be_bytes()[..], b].concat());
        // Two and a half at once: both whole ones without another read.
        far.write_all(&[frame(b"one"), frame(b""), frame(b"three")[..6].to_vec()].concat()).await.unwrap();
        assert_eq!(frames.next(&mut near).await.unwrap(), b"one");
        assert_eq!(frames.next(&mut near).await.unwrap(), b"");
        for _ in 0..3 { assert!(tokio::time::timeout(std::time::Duration::from_millis(5), frames.next(&mut near)).await.is_err()); }
        far.write_all(&frame(b"three")[6..]).await.unwrap();
        assert_eq!(frames.next(&mut near).await.unwrap(), b"three");
        // Too long: refused by its length, before any of it is there.
        far.write_all(&(MAX_FRAME_SIZE + 1).to_be_bytes()).await.unwrap();
        assert!(frames.next(&mut near).await.unwrap_err().to_string().contains("too large"));
        drop(far);
        assert!(FrameReader::default().next(&mut near).await.is_err());
    }
}

#[cfg(test)]
mod protocol_version_tests {
    use super::*;
    use farder_crypto::identity::Keypair;
    use farder_protocol::server::{
        event_requires_v2, ChannelInfoV2, MessageInfoV2, MIN_CLIENT_VERSION_FOR_E2EE,
    };

    fn v1_event() -> ServerEvent {
        ServerEvent::MessageDeleted { message_id: 1, channel_id: 2 }
    }

    fn v2_events() -> Vec<ServerEvent> {
        let msg = MessageInfoV2 {
            base: farder_protocol::server::MessageInfo {
                id: 1,
                channel_id: 2,
                author: Keypair::generate().public_key(),
                content: String::new(),
                timestamp: 0,
                edited_at: None,
                reply_to: None,
                pinned: false,
                attachments: vec![],
                reactions: vec![],
                thread_id: None,
                thread_message_count: None,
                author_name_override: None,
                author_badge: None,
                widget: None,
                garble: None,
                event_hash: None,
            },
            is_e2ee: true,
            sealed: Some(vec![9, 9, 9]),
            event_hash: Some("deadbeef".to_string()),
        };
        vec![
            ServerEvent::SealedMessage { channel_id: 2, message: msg.clone() },
            ServerEvent::SealedMessageEdited { channel_id: 2, message: msg },
            ServerEvent::MessageTombstoned { channel_id: 2, message_id: 1 },
            ServerEvent::MlsControlEvent {
                channel_id: Some(2),
                event_hash: "abc".to_string(),
                payload_type: "MlsCommit".to_string(),
            },
            ServerEvent::ChannelCreatedV2 {
                channel: ChannelInfoV2 {
                    base: farder_protocol::server::ChannelInfo {
                        id: 2,
                        name: "sealed".to_string(),
                        channel_type: farder_protocol::server::ChannelType::Text,
                        category_id: None,
                        position: 0,
                        topic: None,
                        nsfw: false,
                        slow_mode_secs: 0,
                        retention_secs: None,
                        thread_parent_message_id: None,
                    },
                    class: farder_crypto::event_log::ChannelClass::E2ee,
                },
            },
        ]
    }

    /// THE M2 INVARIANT, at the send. A v1 connection is handed no v2-only frame,
    /// because a frame it cannot decode fails its WHOLE stream — including the
    /// plaintext channels it is entitled to.
    ///
    /// Un-negotiated is tested first because that is the default every shipped
    /// client is in today: absence of a version must read as v1, not as "unknown,
    /// probably fine".
    #[test]
    fn a_v1_connection_is_never_handed_a_v2_only_event() {
        let state = ServerState::new_for_test().unwrap();
        let pk = Keypair::generate().public_key();
        let key = *pk.as_bytes();

        // 1. Un-negotiated ⇒ v1 ⇒ every v2-only event is withheld...
        for ev in v2_events() {
            assert!(
                event_requires_v2(&ev),
                "{ev:?} must be classified v2-only or the filter cannot see it"
            );
            assert!(
                !may_receive(&state, &key, &ev),
                "an un-negotiated connection was handed {ev:?}"
            );
        }
        // ...while everything it received before still flows.
        assert!(may_receive(&state, &key, &v1_event()));

        // 2. An explicitly OLD client is equally withheld.
        state.client_protocol.write().unwrap().insert(key, 1);
        for ev in v2_events() {
            assert!(!may_receive(&state, &key, &ev), "a v1 client was handed {ev:?}");
        }

        // 3. Only after negotiating does it receive them.
        state
            .client_protocol
            .write()
            .unwrap()
            .insert(key, MIN_CLIENT_VERSION_FOR_E2EE);
        for ev in v2_events() {
            assert!(may_receive(&state, &key, &ev), "a v2 client was denied {ev:?}");
        }

        // 4. And a DIFFERENT connection is unaffected by that negotiation — the
        //    version is per-connection, not global.
        let other = *Keypair::generate().public_key().as_bytes();
        for ev in v2_events() {
            assert!(!may_receive(&state, &other, &ev), "version leaked across connections");
        }
    }

    /// The same for a camera: an app of version 2 does not know that kind of track.
    #[test]
    fn a_version_2_connection_is_never_told_of_a_camera() {
        use farder_protocol::server::{TrackKind, MIN_VERSION_FOR_CAMERA};
        let state = ServerState::new_for_test().unwrap();
        let sender = Keypair::generate().public_key();
        let key = *Keypair::generate().public_key().as_bytes();
        let about = |kind| vec![
            ServerEvent::TrackEnabled { channel_id: 1, session_id: [1; 16], kind },
            ServerEvent::TrackDisabled { channel_id: 1, session_id: [1; 16], kind },
            ServerEvent::TrackActivityChanged { channel_id: 1, session_id: [1; 16], kind, active: true },
            ServerEvent::StreamKeyOffer { channel_id: 1, sender: sender.clone(), session_id: [1; 16], kind, wrapped_key: vec![] },
        ];
        for (version, camera) in [(1, false), (2, false), (MIN_VERSION_FOR_CAMERA, true)] {
            state.client_protocol.write().unwrap().insert(key, version);
            for ev in about(TrackKind::Camera) { assert_eq!(may_receive(&state, &key, &ev), camera, "version {version}: {ev:?}"); }
            for ev in about(TrackKind::Video) { assert!(may_receive(&state, &key, &ev)); }
        }
    }

    #[test]
    fn a_version_3_connection_is_never_told_of_a_group() {
        use farder_protocol::server::{GroupEntry, MIN_VERSION_FOR_GROUPS};
        let db = crate::db::open_in_memory().unwrap();
        let id = crate::channels::create_channel(&db, "g", farder_protocol::server::ChannelType::Dm, None, 0).unwrap();
        let channel = crate::channels::get_channel(&db, id).unwrap().unwrap();
        let state = ServerState::new_for_test().unwrap();
        let owner = Keypair::generate().public_key();
        let key = *Keypair::generate().public_key().as_bytes();
        let about = [
            ServerEvent::GroupGone { channel_id: 1 },
            ServerEvent::GroupChanged { group: GroupEntry { channel, name: "g".into(), owner, members: vec![], last_message: None } },
        ];
        for (version, told) in [(1, false), (2, false), (3, false), (MIN_VERSION_FOR_GROUPS, true)] {
            state.client_protocol.write().unwrap().insert(key, version);
            for ev in &about { assert_eq!(may_receive(&state, &key, ev), told, "version {version}: {ev:?}"); }
        }
    }

    /// Fail closed in the other direction too: a version we do not recognise is
    /// only ever trusted for what it explicitly claims. A client claiming a
    /// FUTURE version still satisfies the floor (it can decode v2 by definition),
    /// but a claim BELOW the floor never does, whatever the number.
    #[test]
    fn an_unknown_client_version_is_judged_only_against_the_floor() {
        let state = ServerState::new_for_test().unwrap();
        let key = *Keypair::generate().public_key().as_bytes();
        let ev = v2_events().remove(0);

        state.client_protocol.write().unwrap().insert(key, 0);
        assert!(!may_receive(&state, &key, &ev), "version 0 must not clear the floor");

        state.client_protocol.write().unwrap().insert(key, u32::MAX);
        assert!(may_receive(&state, &key, &ev), "a newer client can decode v2");
    }
}

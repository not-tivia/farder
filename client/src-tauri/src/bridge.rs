use crate::state::{AppState, ServerConnection};
use anyhow::{Context, Result};
use farder_protocol::{
    codec,
    server::{ClientFrame, ServerEvent, ServerFrame, ServerRequest, ServerResponse},
};
use quinn::RecvStream;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tokio::task::JoinHandle;

/// Send a request to the server identified by `server_id` and await the response.
pub async fn send_request(state: &AppState, server_id: &str, request: ServerRequest) -> Result<ServerResponse> {
    let conn = state.get_server(server_id).map_err(|e| anyhow::anyhow!("{}", e))?;
    // Fencing (promotion): never write to a host that has been replaced, or the history would fork.
    if !request.is_read_only() {
        let message = matches!(&request, ServerRequest::SubmitEvent { .. }) && conn.moved_to.lock().unwrap().is_none();
        if let Some(why) = conn.only_reads().filter(|_| !message) { anyhow::bail!(why); }
    }
    // What was written while the host was off goes first (`outbox.rs`).
    if let ServerRequest::SubmitEvent { event } = request { return Box::pin(crate::outbox::submit(state, &conn, server_id, event)).await; }
    send_on(&conn, server_id, request).await
}

/// One request over this connection, as it is: no check whether this machine should get it. For `outbox.rs` and `copies.rs`.
pub(crate) async fn send_on(conn: &ServerConnection, server_id: &str, request: ServerRequest) -> Result<ServerResponse> {
    let id = conn.next_id();
    let (tx, rx) = tokio::sync::oneshot::channel();
    conn.pending_requests.lock().unwrap().insert(id, tx);

    let frame = ClientFrame::Request { id, body: request };
    let data = codec::encode(&frame)?;
    {
        let mut send = conn.send_stream.lock().await;
        // A failed write means the connection is gone (the server is off, or the network dropped). Say that in
        // words a person can act on; the raw "failed to write request frame" reached the screen as-is.
        crate::connection::write_frame(&mut send, &data).await.map_err(|e| {
            eprintln!("[bridge] request to {server_id} not sent: {e:#}");
            anyhow::anyhow!("{NOT_CONNECTED}")
        })?;
    }

    // Never wait forever. A server that restarted or vanished used to leave this waiting
    // for an answer that could not come, and the chat box stayed disabled until the app was
    // restarted. A request that outlives REQUEST_TIMEOUT gives up with a clear error, and
    // the waiting slot is freed.
    match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
        Ok(answer) => answer.context("the connection to the server was lost before it answered"),
        Err(_) => {
            conn.pending_requests.lock().unwrap().remove(&id);
            Err(anyhow::anyhow!("the server did not answer within {} seconds", REQUEST_TIMEOUT.as_secs()))
        }
    }
}

/// What a request says when the connection to its server is gone. The app keeps reconnecting by itself
/// (`server:disconnected` -> AppShell), so the person only needs to know to wait or check the server.
pub const NOT_CONNECTED: &str = "Not connected to this server right now (it may be off, or the connection dropped). Farder keeps trying to reconnect; try again in a moment.";

/// How long a request may wait for the server's answer. Generous (some requests make the
/// server fetch a web page for you), but finite.
pub const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Spawn the background task that reads `ServerFrame`s and dispatches them.
///
/// - `Response` frames are routed to the matching pending oneshot sender.
/// - `Event` frames are emitted as Tauri frontend events (with `server_id`).
/// - On connection error the `server:disconnected` event is emitted.
pub fn spawn_event_reader(
    app: AppHandle,
    server_id: String,
    conn: Arc<ServerConnection>,
    mut recv: RecvStream,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match crate::connection::recv_server_frame(&mut recv).await {
                Err(_) => {
                    // The connection is gone: every request still waiting for an answer
                    // would wait forever. Dropping their senders makes each fail at once.
                    conn.pending_requests.lock().unwrap().clear();
                    let _ = app.emit("server:disconnected", serde_json::json!({ "server_id": &server_id }));
                    break;
                }
                Ok(frame) => match frame {
                    ServerFrame::Response { request_id, body } => {
                        if let Some(tx) = conn.pending_requests.lock().unwrap().remove(&request_id) {
                            let _ = tx.send(body);
                        }
                    }
                    ServerFrame::Event(event) => dispatch_event(&app, &server_id, event),
                    _ => {}
                },
            }
        }
    })
}

/// The ordered voice-event queue (see `dispatch_event`): one consumer task per app, made on first use.
static VOICE_QUEUE: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<ServerEvent>> = std::sync::OnceLock::new();

fn voice_queue(app: &AppHandle) -> Option<&'static tokio::sync::mpsc::UnboundedSender<ServerEvent>> {
    if let Some(q) = VOICE_QUEUE.get() {
        return Some(q);
    }
    let ctrl = app.try_state::<Arc<crate::voice::VoiceController>>()?.inner().clone();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ServerEvent>();
    if VOICE_QUEUE.set(tx).is_ok() {
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                handle_voice_event(&ctrl, ev).await;
            }
        });
    }
    VOICE_QUEUE.get()
}

async fn handle_voice_event(ctrl: &Arc<crate::voice::VoiceController>, ev: ServerEvent) {
    match ev {
        ServerEvent::StreamKeyOffer { session_id, sender, kind, wrapped_key, .. } =>
            ctrl.on_stream_key_offer(session_id, kind, sender, wrapped_key).await,
        // TrackEnabled names only the session; the controller starts it now or once that session's key arrives.
        ServerEvent::TrackEnabled { session_id, kind, .. } => ctrl.on_track_enabled(session_id, kind).await,
        ServerEvent::TrackDisabled { session_id, kind, .. } => ctrl.on_peer_track_disabled(session_id, kind).await,
        ServerEvent::StreamLeft { session_id, .. } => ctrl.on_peer_stream_left(session_id).await,
        // TrackActivityChanged is left alone: no server sends it, and who talks is heard (VoiceController::notice_talking).
        ServerEvent::StreamStateChanged { session_id, muted, deafened, .. } => ctrl.on_peer_stream_state(session_id, muted, deafened).await,
        ServerEvent::StreamJoined { session_id, muted, deafened, .. } => ctrl.on_peer_stream_joined(session_id, muted, deafened).await,
        _ => ctrl.on_powers_changed().await,
    }
}

/// Emit a Tauri frontend event for the given `ServerEvent`, including `server_id`.
fn dispatch_event(app: &AppHandle, server_id: &str, event: ServerEvent) {
    let sid = server_id;
    if matches!(event, ServerEvent::PermissionsChanged | ServerEvent::RoleUpdated { .. } | ServerEvent::RoleDeleted { .. }
        | ServerEvent::ChannelUpdated { .. } | ServerEvent::MemberTimeoutChanged { until_ms: None, .. }) {
        if let Some(q) = voice_queue(app) { let _ = q.send(event.clone()); }
    }
    let _ = match event {
        ServerEvent::NewMessage { message } =>
            app.emit("server:new_message", serde_json::json!({ "server_id": sid, "message": message })),
        ServerEvent::MessageEdited { message_id, channel_id, new_content, edited_at } =>
            app.emit("server:message_edited", serde_json::json!({ "server_id": sid, "message_id": message_id, "channel_id": channel_id, "new_content": new_content, "edited_at": edited_at })),
        ServerEvent::MessageDeleted { message_id, channel_id } =>
            app.emit("server:message_deleted", serde_json::json!({ "server_id": sid, "message_id": message_id, "channel_id": channel_id })),
        ServerEvent::MessageRestored { message } =>
            app.emit("server:message_restored", serde_json::json!({ "server_id": sid, "message": message })),
        // Pin state changes were broadcast by the server and dropped on the
        // floor here: neither event reached the frontend, so a pin from another
        // client was invisible until a refetch.
        ServerEvent::MessagePinned { message_id, channel_id } =>
            app.emit("server:message_pinned", serde_json::json!({ "server_id": sid, "message_id": message_id, "channel_id": channel_id })),
        ServerEvent::MessageUnpinned { message_id, channel_id } =>
            app.emit("server:message_unpinned", serde_json::json!({ "server_id": sid, "message_id": message_id, "channel_id": channel_id })),
        ServerEvent::ReactionAdded { message_id, channel_id, emoji, public_key, file_id } =>
            app.emit("server:reaction_added", serde_json::json!({ "server_id": sid, "message_id": message_id, "channel_id": channel_id, "emoji": emoji, "public_key": public_key.to_string(), "file_id": file_id })),
        ServerEvent::ReactionRemoved { message_id, channel_id, emoji, public_key, file_id } =>
            app.emit("server:reaction_removed", serde_json::json!({ "server_id": sid, "message_id": message_id, "channel_id": channel_id, "emoji": emoji, "public_key": public_key.to_string(), "file_id": file_id })),
        ServerEvent::MemberJoined { public_key, display_name } =>
            app.emit("server:member_joined", serde_json::json!({ "server_id": sid, "public_key": public_key.to_string(), "display_name": display_name })),
        ServerEvent::MemberLeft { public_key } => {
            crate::copies::forget_door(sid, &public_key);
            app.emit("server:member_left", serde_json::json!({ "server_id": sid, "public_key": public_key.to_string() }))
        }
        // The member's data deletion was EXECUTED. The raw key bytes ride along
        // beside the string form because the compliant-client purge
        // (`history_purge_author`) matches on the blind index over those bytes,
        // and asking the frontend to hex-decode a display string to get them
        // back would be a decode nobody would notice getting wrong.
        ServerEvent::MemberDataDeleted { public_key } =>
            app.emit("server:member_data_deleted", serde_json::json!({
                "server_id": sid,
                "public_key": public_key.to_string(),
                "public_key_bytes": public_key.as_bytes().to_vec(),
            })),
        // A garble rule or consent changed: a bare pointer, the frontend re-asks.
        ServerEvent::GarbleChanged { target } =>
            app.emit("server:garble_changed", serde_json::json!({ "server_id": sid, "target": target.to_string() })),
        ServerEvent::MemberBanned { public_key, reason } => {
            crate::copies::forget_door(sid, &public_key);
            app.emit("server:member_banned", serde_json::json!({ "server_id": sid, "public_key": public_key.to_string(), "reason": reason }))
        }
        ServerEvent::MemberUnbanned { public_key } =>
            app.emit("server:member_unbanned", serde_json::json!({ "server_id": sid, "public_key": public_key.to_string() })),
        ServerEvent::MemberTimeoutChanged { public_key, until_ms, reason } =>
            app.emit("server:member_timeout_changed", serde_json::json!({ "server_id": sid, "public_key": public_key.to_string(), "until_ms": until_ms, "reason": reason })),
        ServerEvent::MemberProfileUpdated { public_key, profile_hash } =>
            app.emit("server:member_profile_updated", serde_json::json!({ "server_id": sid, "public_key": public_key.to_string(), "profile_hash": profile_hash })),
        ServerEvent::MemberPresenceUpdated { public_key, presence, availability } =>
            app.emit("server:member_presence_updated", serde_json::json!({ "server_id": sid, "public_key": public_key.to_string(), "presence": presence, "availability": availability })),
        ServerEvent::YouWereKicked =>
            app.emit("server:you_were_kicked", serde_json::json!({ "server_id": sid })),
        ServerEvent::YouWereBanned { reason } =>
            app.emit("server:you_were_banned", serde_json::json!({ "server_id": sid, "reason": reason })),
        ServerEvent::AuditEventCreated { event } =>
            app.emit("server:audit_event_created", serde_json::json!({ "server_id": sid, "event": event })),
        ServerEvent::ChannelCreated { channel } =>
            app.emit("server:channel_created", serde_json::json!({ "server_id": sid, "channel": channel })),
        ServerEvent::ChannelUpdated { channel } =>
            app.emit("server:channel_updated", serde_json::json!({ "server_id": sid, "channel": channel })),
        ServerEvent::ChannelDeleted { channel_id } =>
            app.emit("server:channel_deleted", serde_json::json!({ "server_id": sid, "channel_id": channel_id })),
        ServerEvent::TypingStarted { channel_id, public_key } =>
            app.emit("server:typing", serde_json::json!({ "server_id": sid, "channel_id": channel_id, "public_key": public_key.to_string() })),
        ServerEvent::CategoryCreated { category } =>
            app.emit("server:category_created", serde_json::json!({ "server_id": sid, "category": category })),
        ServerEvent::CategoryUpdated { category } =>
            app.emit("server:category_updated", serde_json::json!({ "server_id": sid, "category": category })),
        ServerEvent::CategoryDeleted { category_id } =>
            app.emit("server:category_deleted", serde_json::json!({ "server_id": sid, "category_id": category_id })),
        ServerEvent::CopyAsked { member } =>
            app.emit("server:copy_asked", serde_json::json!({ "server_id": sid, "member": member.to_string() })),
        ServerEvent::CopyAnswered { allowed } => {
            crate::copies::answered(app, sid, allowed);
            if allowed {
                use tauri::Manager;
                crate::copies::settle_door_soon(Arc::clone(&app.state::<Arc<crate::state::AppState>>()), sid.to_string());
            }
            app.emit("server:copy_answered", serde_json::json!({ "server_id": sid, "allowed": allowed }))
        }
        ServerEvent::CopyDoors { doors } => {
            use tauri::Manager;
            crate::copies::doors_changed(app, &app.state::<Arc<crate::state::AppState>>(), sid, &doors);
            Ok(())
        }
        ServerEvent::CallLetter { channel_id, from, sealed } => {
            use tauri::Manager;
            crate::direct_call::on_letter(&app.state::<Arc<crate::state::AppState>>(), sid, channel_id, from, sealed);
            Ok(())
        }
        ServerEvent::OwnLetter { sealed } => {
            use tauri::Manager;
            crate::own_letters::on_letter(app, &app.state::<Arc<crate::state::AppState>>(), sealed);
            Ok(())
        }
        // The app asks for the list again: it then also knows what this event does not carry.
        ServerEvent::GroupChanged { .. } | ServerEvent::GroupGone { .. } =>
            app.emit("server:groups_changed", serde_json::json!({ "server_id": sid })),
        ServerEvent::DmCreated { channel, participant } =>
            app.emit("server:dm_created", serde_json::json!({ "server_id": sid, "channel": channel, "participant": participant })),
        ServerEvent::RoleCreated { role } =>
            app.emit("server:role_created", serde_json::json!({ "server_id": sid, "role": role })),
        ServerEvent::RoleDeleted { role_id } =>
            app.emit("server:role_deleted", serde_json::json!({ "server_id": sid, "role_id": role_id })),
        ServerEvent::RoleUpdated { role } =>
            app.emit("server:role_updated", serde_json::json!({ "server_id": sid, "role": role })),
        // Voice events go to the voice engine ONE AT A TIME, in the order the server sent them. Each used to get its
        // own task, so "here is my key" and "my audio started" could be handled in either order, and a
        // TrackEnabled handled first was dropped: a person in a call often heard nobody.
        ev @ (ServerEvent::StreamKeyOffer { .. }
        | ServerEvent::TrackEnabled { .. }
        | ServerEvent::TrackDisabled { .. }
        | ServerEvent::StreamLeft { .. }
        | ServerEvent::TrackActivityChanged { .. }
        | ServerEvent::StreamStateChanged { .. }
        | ServerEvent::StreamJoined { .. }) => {
            if let Some(q) = voice_queue(app) {
                let _ = q.send(ev);
            }
            Ok(())
        }
        // Voice-channel presence (roster). Emit so the frontend's
        // server:voice_joined / server:voice_left listeners keep the
        // participant list live as peers join and leave. public_key is sent as
        // its to_string() form ("vk_<hex>") to match the getVoiceState snapshot.
        ServerEvent::MediaJoined { channel_id, public_key, display_name } =>
            app.emit("server:voice_joined", serde_json::json!({ "server_id": sid, "channel_id": channel_id, "public_key": public_key.to_string(), "display_name": display_name })),
        ServerEvent::MediaLeft { channel_id, public_key } =>
            app.emit("server:voice_left", serde_json::json!({ "server_id": sid, "channel_id": channel_id, "public_key": public_key.to_string() })),
        ServerEvent::AttachmentRedacted { content_hash, by_moderator } =>
            app.emit("server:attachment_redacted", serde_json::json!({ "server_id": sid, "content_hash": content_hash, "by_moderator": by_moderator })),
        // A private call: hooks/useCalls.ts rings, answers and ends it.
        ServerEvent::StreamCallIncoming { channel_id, caller, caller_name } =>
            app.emit("server:call_incoming", serde_json::json!({ "server_id": sid, "channel_id": channel_id, "caller": caller.to_string(), "caller_name": caller_name })),
        ServerEvent::StreamCallEnded { channel_id } =>
            app.emit("server:call_ended", serde_json::json!({ "server_id": sid, "channel_id": channel_id })),
        ServerEvent::MembershipChanged { public_key } => {
            // It may be us who were let in: from now on the server takes our picture too. It compares first, so this is cheap.
            let (state, server) = (Arc::clone(app.state::<Arc<AppState>>().inner()), sid.to_string());
            let us = state.signing_key_bytes.lock().ok().and_then(|k| *k).is_some_and(|k| farder_crypto::identity::Keypair::from_signing_key_bytes(&k).public_key() == public_key);
            if us {
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = crate::profile_sync::push_profile_on_connect(&state, &server).await { eprintln!("[profile-sync] after a change of membership at {server}: {e}"); }
                    if let Err(e) = crate::profile_sync::sync_about(&state, &server).await { eprintln!("[profile-sync] about me, at {server}: {e}"); }
                });
            }
            app.emit("server:membership_changed", serde_json::json!({ "server_id": sid, "public_key": public_key.to_string() }))
        }
        ServerEvent::PermissionsChanged =>
            app.emit("server:permissions_changed", serde_json::json!({ "server_id": sid })),
        // Widget events: the info structs serialize via plain serde (PublicKey
        // `creator` as `{ bytes }`, same shape as MessageInfo.author); the
        // giveaway's optional `winner` is mapped to its "vk_<hex>" string form
        // by commands::giveaway_json, shared with the get_giveaway command.
        // Only which channel: the reports themselves are read with `list_reports`.
        ServerEvent::AccountBackupOpened { at } =>
            app.emit("server:account_backup_opened", serde_json::json!({ "server_id": sid, "at": at })),
        ServerEvent::ReportCreated { report } =>
            app.emit("server:report_created", serde_json::json!({ "server_id": sid, "channel_id": report.channel_id })),
        ServerEvent::PollUpdated { poll } =>
            app.emit("server:poll_updated", serde_json::json!({ "server_id": sid, "poll": poll })),
        ServerEvent::PollMoreUpdated { more } =>
            app.emit("server:poll_more_updated", serde_json::json!({ "server_id": sid, "more": more })),
        ServerEvent::ForumChanged { channel_id, on } =>
            app.emit("server:forum_changed", serde_json::json!({ "server_id": sid, "channel_id": channel_id, "on": on })),
        ServerEvent::PostChanged { channel_id, thread_id, closed } =>
            app.emit("server:post_changed", serde_json::json!({ "server_id": sid, "channel_id": channel_id, "thread_id": thread_id, "closed": closed })),
        ServerEvent::PostAnswered { channel_id, message } =>
            app.emit("server:post_answered", serde_json::json!({ "server_id": sid, "channel_id": channel_id, "message": message })),
        ServerEvent::CardUpdated { card } =>
            app.emit("server:card_updated", serde_json::json!({ "server_id": sid, "card": card })),
        ServerEvent::GiveawayUpdated { giveaway } =>
            app.emit("server:giveaway_updated", serde_json::json!({ "server_id": sid, "giveaway": crate::commands::giveaway_json(&giveaway) })),
        // EventInfo needs no remapping: it has no optional PublicKey, so plain
        // serde already gives the frontend shape (`creator` as `{ bytes }`).
        // The per-viewer `my_rsvp` is deliberately absent — it rides only in
        // the get_event response.
        ServerEvent::EventUpdated { event } =>
            app.emit("server:event_updated", serde_json::json!({ "server_id": sid, "event": event })),
        // Rung-2 (v2-only) events. Same wire rule as the v2-only requests:
        // only delivered to a connection that negotiated E2EE, so a v1 client
        // never receives these. `channel_id` on MlsControlEvent is `Option`
        // and serializes as JSON null for server-scoped events.
        ServerEvent::SealedMessage { channel_id, message } =>
            app.emit("server:sealed_message", serde_json::json!({ "server_id": sid, "channel_id": channel_id, "message": message })),
        ServerEvent::SealedMessageEdited { channel_id, message } =>
            app.emit("server:sealed_message_edited", serde_json::json!({ "server_id": sid, "channel_id": channel_id, "message": message })),
        ServerEvent::MessageTombstoned { channel_id, message_id } =>
            app.emit("server:message_tombstoned", serde_json::json!({ "server_id": sid, "channel_id": channel_id, "message_id": message_id })),
        ServerEvent::MlsControlEvent { channel_id, event_hash, payload_type } =>
            app.emit("server:mls_control_event", serde_json::json!({ "server_id": sid, "channel_id": channel_id, "event_hash": event_hash, "payload_type": payload_type })),
        ServerEvent::ChannelCreatedV2 { channel } =>
            app.emit("server:channel_created_v2", serde_json::json!({ "server_id": sid, "channel": channel })),
        // Temporary sessions (docs/modules/sessions.md): a session was made or changed, or ended.
        ServerEvent::SessionUpdated { session } =>
            app.emit("server:session_updated", serde_json::json!({ "server_id": sid, "session": session })),
        ServerEvent::SessionEnded { session_id } =>
            app.emit("server:session_ended", serde_json::json!({ "server_id": sid, "session_id": session_id })),
        _ => Ok(()),
    };
}

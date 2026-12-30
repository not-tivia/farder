//! Builds the per-server effective signed profile and pushes it to servers.
//!
//! Effective profile = (per-server avatar override ?? global avatar.png),
//! global status, current display name — signed fresh per push. A hash of the
//! last successfully pushed profile is tracked per server in
//! `pushed_profiles.json` so reconnects don't re-upload unchanged profiles.

use std::path::PathBuf;
use std::sync::Arc;

use farder_crypto::identity::Keypair;
use farder_crypto::profile::{profile_hash_hex, SignedProfile};
use farder_protocol::server::{ServerRequest, ServerResponse};

use crate::commands::farder_data_dir;
use crate::state::AppState;

fn overrides_dir() -> PathBuf {
    let d = farder_data_dir().join("profile_overrides");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn safe_server_name(server_id: &str) -> String {
    server_id.replace([':', '.', '/'], "_")
}

pub(crate) fn override_path(server_id: &str) -> PathBuf {
    overrides_dir().join(format!("{}.img", safe_server_name(server_id)))
}

/// Override avatar if set for this server, else the global avatar, else none.
pub(crate) fn effective_avatar_bytes(server_id: &str) -> Option<Vec<u8>> {
    if let Ok(bytes) = std::fs::read(override_path(server_id)) {
        return Some(bytes);
    }
    std::fs::read(farder_data_dir().join("avatar.png")).ok()
}

fn read_profile_field(field: &str) -> Option<String> {
    let data = std::fs::read_to_string(farder_data_dir().join("profile.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&data).ok()?;
    v[field].as_str().map(|s| s.to_string())
}

pub(crate) fn build_signed_profile(keypair: &Keypair, server_id: &str) -> SignedProfile {
    let display_name = read_profile_field("display_name").unwrap_or_else(|| "Anonymous".to_string());
    let status = read_profile_field("status").filter(|s| !s.is_empty());
    // The effect is an ID of something the CLIENT ships, never an asset — see
    // `ProfileData::effect`. Carried in the signed profile so it is yours: a
    // server can drop it, but it cannot put one on you.
    let effect = read_profile_field("effect").filter(|s| !s.is_empty());
    SignedProfile::create_with_effect(
        keypair,
        display_name,
        effective_avatar_bytes(server_id),
        status,
        effect,
    )
}

// --- last-pushed-hash tracking ---------------------------------------------

fn pushed_map_path() -> PathBuf {
    farder_data_dir().join("pushed_profiles.json")
}

fn read_pushed_map() -> serde_json::Map<String, serde_json::Value> {
    std::fs::read_to_string(pushed_map_path())
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn pushed_hash(server_id: &str) -> Option<String> {
    read_pushed_map().get(server_id)?.as_str().map(|s| s.to_string())
}

fn record_pushed(server_id: &str, hash: &str) {
    let mut map = read_pushed_map();
    map.insert(server_id.to_string(), serde_json::json!(hash));
    let _ = std::fs::write(pushed_map_path(), serde_json::Value::Object(map).to_string());
}

// --- avatar validation ------------------------------------------------------

/// Client-side pre-check mirroring the server's avatar rules: accepted format
/// (PNG/JPEG/GIF/WebP by magic bytes) and <= 2 MB. A bad avatar would otherwise
/// poison every future profile push (server rejects the whole signed blob).
pub(crate) fn validate_avatar_bytes(data: &[u8]) -> Result<(), String> {
    if data.len() > 2 * 1024 * 1024 {
        return Err(format!(
            "image too large ({:.1} MB; max 2 MB)",
            data.len() as f64 / (1024.0 * 1024.0)
        ));
    }
    let ok = data.starts_with(&[0x89, 0x50, 0x4E, 0x47])
        || data.starts_with(&[0xFF, 0xD8, 0xFF])
        || data.starts_with(b"GIF8")
        || (data.len() > 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP");
    if !ok {
        return Err("unsupported image format (only PNG, JPEG, GIF, WebP are allowed)".to_string());
    }
    Ok(())
}

// --- pushing ----------------------------------------------------------------

// Servers whose connection DROPPED while we pushed. A pre-profile-sync server
// cannot decode UpdateProfile and closes the WHOLE connection; the connect-time
// push then re-fires after every automatic reconnect, locking the app into an
// infinite disconnect/reconnect loop. After one transport-level push failure we
// stop auto-pushing to that server for the rest of the session (app restart,
// or a server upgrade + restart, clears it).
static SUPPRESSED_PUSH: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::OnceLock::new();

fn suppressed() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    SUPPRESSED_PUSH.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

fn is_push_suppressed(server_id: &str) -> bool {
    suppressed().lock().map(|s| s.contains(server_id)).unwrap_or(false)
}

fn suppress_push(server_id: &str) {
    if let Ok(mut s) = suppressed().lock() {
        s.insert(server_id.to_string());
    }
}

/// Did we end this connection ourselves (left the server, or connected to it again)?
fn we_ended(line: &Option<Arc<crate::state::ServerConnection>>) -> bool {
    line.as_ref().is_none_or(|c| matches!(c.connection.close_reason(), Some(quinn::ConnectionError::LocallyClosed)))
}

/// `ours`: `we_ended` it, which says nothing about how old that server is.
fn transport_failure(ours: bool, server_id: &str, e: &str) -> String {
    if ours { return format!("not sent to {server_id}: that connection was ended"); }
    suppress_push(server_id);
    format!(
        "profile push to {} dropped the connection ({}); the server may be running an older \
         Farder version — profile sync to it is paused until the app restarts",
        server_id, e
    )
}

/// Push the effective profile to one connected server if it changed since the
/// last successful push. No-op when the identity is locked.
pub(crate) async fn push_profile(state: &AppState, server_id: &str) -> Result<(), String> {
    if is_push_suppressed(server_id) {
        return Err(format!(
            "profile sync to {} is paused this session (an earlier push dropped the connection — \
             the server may need an update)",
            server_id
        ));
    }
    let line = state.get_server(server_id).ok();
    let keypair = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        match lock.as_ref() {
            Some(bytes) => Keypair::from_signing_key_bytes(bytes),
            None => return Ok(()), // locked — nothing to push yet
        }
    };
    let bytes = build_signed_profile(&keypair, server_id).to_bytes();
    let hash = profile_hash_hex(&bytes);
    if pushed_hash(server_id).as_deref() == Some(hash.as_str()) {
        return Ok(());
    }
    match crate::bridge::send_request(state, server_id, ServerRequest::UpdateProfile { profile: bytes }).await {
        Ok(ServerResponse::Ok) => {
            record_pushed(server_id, &hash);
            Ok(())
        }
        Ok(ServerResponse::Error { reason }) => Err(reason),
        Ok(other) => Err(format!("unexpected response: {:?}", other)),
        Err(e) => Err(transport_failure(we_ended(&line), server_id, &e.to_string())),
    }
}

/// Push to every connected server (each gets its own effective profile, so
/// per-server overrides are respected automatically).
pub(crate) async fn push_profile_everywhere(state: &Arc<AppState>) {
    let ids: Vec<String> = state.servers.lock().unwrap().keys().cloned().collect();
    for id in ids {
        if let Err(e) = push_profile(state, &id).await {
            eprintln!("[profile-sync] push to {} failed: {}", id, e);
        }
    }
}

pub(crate) fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// What this device has about me: text, colour, and when it was written. One from before it was sent anywhere has no time: 1, older than any.
fn own_about() -> Option<(String, String, u64)> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(farder_data_dir().join("profile.json")).ok()?).ok()?;
    let field = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let (text, colour, at) = (field("bio"), Some(field("banner_color")).filter(|c| farder_crypto::about::is_colour(c)).unwrap_or_default(), v["about_at"].as_u64());
    if at.is_none() && text.is_empty() && colour.is_empty() { return None; }
    Some((text.chars().take(farder_crypto::about::MOST_TEXT).collect(), colour, at.unwrap_or(1)))
}

/// What I say about myself is the same everywhere: the newest wins. Sent if this device has the newer one, taken over if the server has.
pub(crate) async fn sync_about(state: &AppState, server_id: &str) -> Result<(), String> {
    use farder_crypto::about::SignedAbout;
    if state.get_server(server_id)?.server_version.load(std::sync::atomic::Ordering::Relaxed) < farder_protocol::server::MIN_VERSION_FOR_ABOUT { return Ok(()); }
    let Some(key) = *state.signing_key_bytes.lock().map_err(|e| e.to_string())? else { return Ok(()) };
    let me = Keypair::from_signing_key_bytes(&key);
    let theirs = match crate::bridge::send_request(state, server_id, ServerRequest::GetAbout { member_key: me.public_key() }).await.map_err(|e| e.to_string())? {
        ServerResponse::About { about, .. } => about.and_then(|b| SignedAbout::read(&b, &me.public_key()).ok()),
        ServerResponse::Error { reason } => return Err(reason),
        other => return Err(format!("unexpected response: {other:?}")),
    };
    // Read after the answer: it may have been changed while we asked.
    let mine = own_about();
    let (our_time, their_time) = (mine.as_ref().map_or(0, |m| m.2), theirs.as_ref().map_or(0, |t| t.at));
    if their_time > our_time {
        let t = theirs.expect("it has a time");
        return crate::commands::set_profile_fields(&[("bio", t.text.into()), ("banner_color", t.colour.into()), ("about_at", t.at.into())]);
    }
    let Some((text, colour, at)) = mine.filter(|_| our_time > their_time) else { return Ok(()) };
    let about = SignedAbout::new(&me, text, colour, at).to_bytes();
    match crate::bridge::send_request(state, server_id, ServerRequest::SetAbout { about }).await.map_err(|e| e.to_string())? {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {other:?}")),
    }
}

pub(crate) async fn sync_about_everywhere(state: &Arc<AppState>) {
    let ids: Vec<String> = state.servers.lock().unwrap().keys().cloned().collect();
    for id in ids {
        if let Err(e) = sync_about(state, &id).await { eprintln!("[profile-sync] about me, at {id}: {e}"); }
    }
}

/// Connect-time push: consult the SERVER's stored hash for our own key (ground
/// truth) rather than trusting the local pushed-map — a server whose DB was
/// wiped would otherwise never receive our profile again. Falls back to the
/// plain push when the roster can't be fetched.
pub(crate) async fn push_profile_on_connect(state: &AppState, server_id: &str) -> Result<(), String> {
    if is_push_suppressed(server_id) {
        return Ok(()); // earlier push dropped the connection; stay quiet on reconnects
    }
    let line = state.get_server(server_id).ok();
    let keypair = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        match lock.as_ref() {
            Some(bytes) => Keypair::from_signing_key_bytes(bytes),
            None => return Ok(()),
        }
    };
    let bytes = build_signed_profile(&keypair, server_id).to_bytes();
    let hash = profile_hash_hex(&bytes);

    let server_side_hash: Option<Option<String>> =
        match crate::bridge::send_request(state, server_id, ServerRequest::GetMembers).await {
            Ok(ServerResponse::Members { members }) => Some(
                members
                    .iter()
                    .find(|m| m.public_key == keypair.public_key())
                    .and_then(|m| m.profile_hash.clone()),
            ),
            // We are no member (yet). While we wait to be let in, the server takes our name for those who decide; the rest goes out
            // when we are in (`MembershipChanged` in bridge.rs), so this does not count as sent.
            Ok(ServerResponse::Error { .. }) => {
                return match crate::bridge::send_request(state, server_id, ServerRequest::UpdateProfile { profile: bytes }).await {
                    Ok(ServerResponse::Error { reason }) => Err(reason),
                    Ok(_) => Ok(()),
                    Err(e) => Err(transport_failure(we_ended(&line), server_id, &e.to_string())),
                };
            }
            _ => None, // roster unavailable -> fall back to pushed-map behaviour
        };

    match server_side_hash {
        Some(sh) if sh.as_deref() == Some(hash.as_str()) => {
            record_pushed(server_id, &hash); // server already current; remember it
            Ok(())
        }
        Some(_) => {
            // Server is missing/stale on our profile: push unconditionally.
            match crate::bridge::send_request(state, server_id, ServerRequest::UpdateProfile { profile: bytes }).await {
                Ok(ServerResponse::Ok) => {
                    record_pushed(server_id, &hash);
                    Ok(())
                }
                Ok(ServerResponse::Error { reason }) => Err(reason),
                Ok(other) => Err(format!("unexpected response: {:?}", other)),
                Err(e) => Err(transport_failure(we_ended(&line), server_id, &e.to_string())),
            }
        }
        None => push_profile(state, server_id).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_push_suppressed_after_transport_failure() {
        // Not suppressed initially.
        assert!(!is_push_suppressed("srv-old"));

        // A transport-level failure marks the server and returns the message.
        // One we ended ourselves says nothing about the server.
        assert!(!transport_failure(true, "srv-old", "connection lost").contains("older"));
        assert!(!is_push_suppressed("srv-old"));
        let msg = transport_failure(false, "srv-old", "connection lost");
        assert!(msg.contains("older"));
        assert!(is_push_suppressed("srv-old"));

        // push_profile refuses immediately (before touching identity/files);
        // push_profile_on_connect goes quiet so reconnects don't re-trigger.
        let state = AppState {
            signing_key_bytes: std::sync::Mutex::new(None),
            servers: std::sync::Mutex::new(std::collections::HashMap::new()),
            device_chain_lock: tokio::sync::Mutex::new(()), direct_line: Default::default(),
        };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let err = push_profile(&state, "srv-old").await.unwrap_err();
            assert!(err.contains("paused"));
            assert!(push_profile_on_connect(&state, "srv-old").await.is_ok());
        });

        // Other servers are unaffected.
        assert!(!is_push_suppressed("srv-fine"));
    }

    // One combined test: FARDER_DATA is process-global, so parallel tests would
    // race if split. Everything filesystem-dependent lives here.
    #[test]
    fn test_override_resolution_and_pushed_map() {
        let _env = crate::test_env::lock();
        let tmp = std::env::temp_dir().join(format!("farder-profile-sync-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        unsafe { std::env::set_var("FARDER_DATA", &tmp); }

        // No avatars at all -> None.
        assert!(effective_avatar_bytes("srv-a").is_none());

        // Global only -> global for every server.
        std::fs::write(tmp.join("avatar.png"), [1u8, 2, 3]).unwrap();
        assert_eq!(effective_avatar_bytes("srv-a").as_deref(), Some(&[1u8, 2, 3][..]));
        assert_eq!(effective_avatar_bytes("srv-b").as_deref(), Some(&[1u8, 2, 3][..]));

        // Override on srv-a wins there, global elsewhere.
        std::fs::write(override_path("srv-a"), [9u8]).unwrap();
        assert_eq!(effective_avatar_bytes("srv-a").as_deref(), Some(&[9u8][..]));
        assert_eq!(effective_avatar_bytes("srv-b").as_deref(), Some(&[1u8, 2, 3][..]));

        // Signed profile picks up display name + status + per-server avatar.
        std::fs::write(
            tmp.join("profile.json"),
            r#"{"display_name":"Tester","status":"hi there"}"#,
        ).unwrap();
        let kp = Keypair::generate();
        let p = build_signed_profile(&kp, "srv-a");
        assert!(p.verify().is_ok());
        assert_eq!(p.display_name(), "Tester");
        assert_eq!(p.data.status.as_deref(), Some("hi there"));
        assert_eq!(p.data.avatar.as_deref(), Some(&[9u8][..]));

        // Pushed-map roundtrip.
        assert!(pushed_hash("srv-a").is_none());
        record_pushed("srv-a", "abc123");
        assert_eq!(pushed_hash("srv-a").as_deref(), Some("abc123"));
        record_pushed("srv-a", "def456");
        assert_eq!(pushed_hash("srv-a").as_deref(), Some("def456"));

        unsafe { std::env::remove_var("FARDER_DATA"); }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_push_profile_is_noop_when_locked() {
        let state = crate::state::AppState { signing_key_bytes: std::sync::Mutex::new(None), servers: std::sync::Mutex::new(std::collections::HashMap::new()), device_chain_lock: tokio::sync::Mutex::new(()), direct_line: Default::default() };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            assert!(push_profile(&state, "srv-x").await.is_ok());
        });
    }
}

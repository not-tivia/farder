use crate::bridge;
use crate::connection::connect_and_authenticate;
use crate::connection::connect_via_relay;
use crate::state::{AppState, ServerConnection};
use crate::tls::make_client_endpoint;
use farder_crypto::identity::Keypair;
use farder_protocol::server::{
    BotAlertInfo, CategoryInfo, ChannelInfo, ChannelInfoV2, CommandInfo, EventInfo, GiveawayInfo,
    MemberInfo, MessageInfo, MessageInfoV2, PollInfo, ReminderInfo, RoleInfo, ServerRequest,
    ServerResponse, WebhookInfo, SERVER_PROTOCOL_VERSION,
};
use std::collections::HashMap;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, State};

// ---------------------------------------------------------------------------
// Profile helpers
// ---------------------------------------------------------------------------

/// The open account's data folder. What belongs to the computer, not the person, goes in `shared_data_dir`.
pub(crate) fn farder_data_dir() -> std::path::PathBuf {
    let dir = crate::accounts::current_dir(shared_data_dir());
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// The data folder of all accounts together (it is also the first account's own).
pub(crate) fn shared_data_dir() -> std::path::PathBuf {
    let dir = if let Ok(custom) = std::env::var("FARDER_DATA") {
        std::path::PathBuf::from(custom)
    } else {
        dirs::home_dir()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
            .join(".farder")
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn profile_path() -> std::path::PathBuf {
    farder_data_dir().join("profile.json")
}

fn settings_path() -> std::path::PathBuf {
    farder_data_dir().join("settings.json")
}

// ---------------------------------------------------------------------------
// IPC return types
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
pub struct ConnectResult {
    pub server_name: String,
    pub member_count: u32,
    pub channels: Vec<ChannelInfo>,
    pub categories: Vec<CategoryInfo>,
    pub roles: Vec<RoleInfo>,
    pub owner_public_key: Option<farder_crypto::identity::PublicKey>,
    pub relayed: bool,
    pub server_id: Option<String>,
    /// Set when the host did not answer and this is a backup address (a read-only saved copy).
    #[serde(default)]
    pub on_fallback: Option<String>,
}

#[derive(serde::Serialize)]
pub struct SendMessageResult {
    pub id: u64,
    pub timestamp: u64,
}

/// The v2 server-info surface (`GetServerInfoV2`): `ConnectResult`'s shape
/// minus the connection-only `relayed` flag, with the class-carrying channel
/// list. Field names mirror `ConnectResult` so the frontend can reuse the same
/// consumption path once it threads `class` through (T3).
#[derive(serde::Serialize)]
pub struct ServerInfoV2Result {
    pub server_name: String,
    pub member_count: u32,
    pub channels: Vec<ChannelInfoV2>,
    pub categories: Vec<CategoryInfo>,
    pub roles: Vec<RoleInfo>,
    pub owner_public_key: Option<farder_crypto::identity::PublicKey>,
    pub server_id: Option<String>,
}

// ---------------------------------------------------------------------------
// Identity commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_public_key(state: State<'_, Arc<AppState>>) -> Option<String> {
    let lock = state.signing_key_bytes.lock().ok()?;
    lock.as_ref().map(|bytes| {
        Keypair::from_signing_key_bytes(bytes).public_key().to_string()
    })
}

// ---------------------------------------------------------------------------
// Display name commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn set_display_name(state: State<'_, Arc<AppState>>, name: String) -> Result<(), String> {
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() {
        return Err("display name cannot be empty".to_string());
    }
    if trimmed.chars().count() > 128 {
        return Err("display name too long (max 128 characters)".to_string());
    }
    let path = profile_path();
    let mut data: serde_json::Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    data["display_name"] = serde_json::json!(trimmed);
    std::fs::write(&path, data.to_string()).map_err(|e| e.to_string())?;
    // Propagate to every connected server so member lists + message authorship
    // show the new name (mirrors set_profile_status). Without this the name only
    // lived locally and servers kept the auto-assigned "vk_…" → "Anonymous".
    let state_arc = Arc::clone(state.inner());
    tokio::spawn(async move { crate::profile_sync::push_profile_everywhere(&state_arc).await; });
    Ok(())
}

#[tauri::command]
pub fn get_display_name() -> Option<String> {
    let path = profile_path();
    let data = std::fs::read_to_string(&path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&data).ok()?;
    v["display_name"].as_str().map(|s| s.to_string())
}

/// A change of my card. Its time is later than that of the change before, also within the same second: the servers keep the newest only.
fn set_about_fields(fields: &[(&str, serde_json::Value)]) -> Result<(), String> {
    let before = std::fs::read_to_string(profile_path()).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|v| v["about_at"].as_u64()).unwrap_or(0);
    set_profile_fields(&[fields, &[("about_at", crate::profile_sync::now().max(before + 1).into())]].concat())
}

/// One field of `profile.json`, the others as they are.
pub(crate) fn set_profile_fields(fields: &[(&str, serde_json::Value)]) -> Result<(), String> {
    let path = profile_path();
    let mut data: serde_json::Value = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| serde_json::json!({}));
    for (k, v) in fields { data[*k] = v.clone(); }
    std::fs::write(&path, data.to_string()).map_err(|e| e.to_string())
}

/// What I say about myself, on every server I am in (`profile_sync::sync_about`).
#[tauri::command]
pub async fn set_bio(state: State<'_, Arc<AppState>>, bio: String) -> Result<(), String> {
    let most = farder_crypto::about::MOST_TEXT;
    if bio.chars().count() > most { return Err(format!("too long (max {most} characters)")); }
    set_about_fields(&[("bio", serde_json::json!(bio))])?;
    let state = Arc::clone(state.inner());
    tokio::spawn(async move { crate::profile_sync::sync_about_everywhere(&state).await; });
    Ok(())
}

#[tauri::command]
pub fn get_bio() -> Option<String> {
    let path = profile_path();
    let data = std::fs::read_to_string(&path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&data).ok()?;
    v["bio"].as_str().map(|s| s.to_string())
}

/// The colour of my profile card ("#rrggbb"), on every server I am in.
#[tauri::command]
pub async fn set_profile_color(state: State<'_, Arc<AppState>>, color: String) -> Result<(), String> {
    if !farder_crypto::about::is_colour(&color) { return Err("that is no colour".into()); }
    set_about_fields(&[("banner_color", serde_json::json!(color))])?;
    let state = Arc::clone(state.inner());
    tokio::spawn(async move { crate::profile_sync::sync_about_everywhere(&state).await; });
    Ok(())
}

/// How to speak of me ("they/them"), on my card on every server I am in.
#[tauri::command]
pub async fn set_pronouns(state: State<'_, Arc<AppState>>, pronouns: String) -> Result<(), String> {
    let (pronouns, most) = (pronouns.trim().to_string(), farder_crypto::about::MOST_PRONOUNS);
    if pronouns.chars().count() > most || pronouns.chars().any(char::is_control) { return Err(format!("too long (max {most} characters)")); }
    set_about_fields(&[("pronouns", serde_json::json!(pronouns))])?;
    let state = Arc::clone(state.inner());
    tokio::spawn(async move { crate::profile_sync::sync_about_everywhere(&state).await; });
    Ok(())
}

#[tauri::command]
pub fn get_pronouns() -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(profile_path()).ok()?).ok()?;
    v["pronouns"].as_str().filter(|s| !s.is_empty()).map(Into::into)
}

/// The picture of my card, made from any picture; without a path it goes away. Answers with it as a data address.
#[tauri::command]
pub async fn set_banner(state: State<'_, Arc<AppState>>, file_path: Option<String>) -> Result<Option<String>, String> {
    let at = crate::profile_sync::banner_path();
    let shown = match file_path {
        Some(p) => {
            let made = tokio::task::spawn_blocking(move || crate::profile_sync::as_banner(&std::fs::read(p).map_err(|e| e.to_string())?)).await.map_err(|e| e.to_string())??;
            std::fs::write(&at, &made).map_err(|e| e.to_string())?;
            Some(image_data_url(&made))
        }
        None => { if at.exists() { std::fs::remove_file(&at).map_err(|e| e.to_string())?; } None }
    };
    set_about_fields(&[])?;
    let state = Arc::clone(state.inner());
    tokio::spawn(async move { crate::profile_sync::sync_about_everywhere(&state).await; });
    Ok(shown)
}

#[tauri::command]
pub fn get_banner() -> Option<String> { std::fs::read(crate::profile_sync::banner_path()).ok().map(|b| image_data_url(&b)) }

/// The bundled profile-effect id this identity has chosen, if any.
///
/// An id like `"bats"`, not an asset: the client draws it from what it shipped
/// with, so opening someone's profile fetches nothing from anywhere. That is
/// what keeps a profile from being a way to make your client download a
/// stranger's file — or to learn your IP by watching for the request.
#[tauri::command]
pub async fn set_profile_effect(state: State<'_, Arc<AppState>>, effect: Option<String>) -> Result<(), String> {
    set_profile_fields(&[("effect", serde_json::json!(effect.unwrap_or_default()))])?;
    let state = Arc::clone(state.inner());
    tokio::spawn(async move { crate::profile_sync::push_profile_everywhere(&state).await; });
    Ok(())
}

/// What a member says about themselves: only what they signed, empty if there is nothing.
#[derive(serde::Serialize, Default)]
pub struct AboutView {
    pub text: String,
    /// "#rrggbb" or empty.
    pub colour: String,
    pub pronouns: String,
    /// A data address.
    pub banner: Option<String>,
    /// The first private message between them and me on this server (Unix seconds).
    pub writing_since: Option<u64>,
}

#[tauri::command]
pub async fn get_about(state: State<'_, Arc<AppState>>, server_id: String, public_key: String) -> Result<AboutView, String> {
    // An older server: nothing to say, which is no error.
    if needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_ABOUT).is_err() { return Ok(Default::default()); }
    let who = parse_public_key(&public_key)?;
    match bridge::send_request(&state, &server_id, ServerRequest::GetAbout { member_key: who.clone() }).await.map_err(|e| e.to_string())? {
        ServerResponse::About { about, writing_since } => {
            let Some(a) = about.and_then(|b| farder_crypto::about::SignedAbout::read(&b, &who).ok()) else { return Ok(AboutView { writing_since, ..Default::default() }) };
            Ok(AboutView { text: a.text, colour: a.colour, pronouns: a.pronouns, banner: (!a.banner.is_empty()).then(|| image_data_url(&a.banner)), writing_since })
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {other:?}")),
    }
}

#[tauri::command]
pub fn get_profile_effect() -> Option<String> {
    let path = profile_path();
    let data = std::fs::read_to_string(&path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&data).ok()?;
    v["effect"].as_str().filter(|s| !s.is_empty()).map(|s| s.to_string())
}

#[tauri::command]
pub fn get_profile_color() -> Option<String> {
    let path = profile_path();
    let data = std::fs::read_to_string(&path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&data).ok()?;
    v["banner_color"].as_str().map(|s| s.to_string())
}

// ---------------------------------------------------------------------------
// Avatar commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn set_avatar(state: State<'_, Arc<AppState>>, file_path: String) -> Result<String, String> {
    let data = std::fs::read(&file_path).map_err(|e| e.to_string())?;
    crate::profile_sync::validate_avatar_bytes(&data)?;
    let avatar_path = farder_data_dir().join("avatar.png");
    std::fs::write(&avatar_path, &data).map_err(|e| e.to_string())?;
    let state_arc = Arc::clone(state.inner());
    tokio::spawn(async move { crate::profile_sync::push_profile_everywhere(&state_arc).await; });
    Ok(image_data_url(&data))
}

#[tauri::command]
pub fn get_avatar() -> Option<String> {
    let avatar_path = farder_data_dir().join("avatar.png");
    if !avatar_path.exists() {
        return None;
    }
    let data = std::fs::read(&avatar_path).ok()?;
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
    Some(format!("data:image/png;base64,{}", b64))
}

// ---------------------------------------------------------------------------
// Server avatar commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn set_server_avatar(server_id: String, file_path: String) -> Result<String, String> {
    let data = std::fs::read(&file_path).map_err(|e| e.to_string())?;
    let dir = farder_data_dir().join("server_avatars");
    let _ = std::fs::create_dir_all(&dir);
    let safe_name = server_id.replace([':', '.', '/'], "_");
    let avatar_path = dir.join(format!("{}.png", safe_name));
    std::fs::write(&avatar_path, &data).map_err(|e| e.to_string())?;

    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
    Ok(format!("data:image/png;base64,{}", b64))
}

#[tauri::command]
pub fn get_server_avatar(server_id: String) -> Option<String> {
    let safe_name = server_id.replace([':', '.', '/'], "_");
    let avatar_path = farder_data_dir()
        .join("server_avatars")
        .join(format!("{}.png", safe_name));
    if !avatar_path.exists() {
        return None;
    }
    let data = std::fs::read(&avatar_path).ok()?;
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
    Some(format!("data:image/png;base64,{}", b64))
}

/// Build a data: URL for raw image bytes, sniffing the mime from magic bytes.
pub(crate) fn image_data_url(data: &[u8]) -> String {
    let mime = if data.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        "image/png"
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if data.starts_with(b"GIF8") {
        "image/gif"
    } else if data.len() > 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "application/octet-stream"
    };
    use base64::Engine;
    format!("data:{};base64,{}", mime, base64::engine::general_purpose::STANDARD.encode(data))
}

#[tauri::command]
pub fn get_profile_status() -> Option<String> {
    let data = std::fs::read_to_string(profile_path()).ok()?;
    let v: serde_json::Value = serde_json::from_str(&data).ok()?;
    v["status"].as_str().map(|s| s.to_string())
}

#[tauri::command]
pub async fn set_profile_status(
    state: State<'_, Arc<AppState>>,
    status: Option<String>,
) -> Result<(), String> {
    let trimmed = status.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if let Some(s) = &trimmed {
        if s.chars().count() > 128 {
            return Err("status too long (max 128 characters)".to_string());
        }
    }
    let path = profile_path();
    let mut data: serde_json::Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    match &trimmed {
        Some(s) => data["status"] = serde_json::json!(s),
        None => data["status"] = serde_json::Value::Null,
    }
    std::fs::write(&path, data.to_string()).map_err(|e| e.to_string())?;
    let state_arc = Arc::clone(state.inner());
    tokio::spawn(async move { crate::profile_sync::push_profile_everywhere(&state_arc).await; });
    Ok(())
}

#[tauri::command]
pub async fn set_server_avatar_override(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    file_path: String,
) -> Result<String, String> {
    let data = std::fs::read(&file_path).map_err(|e| e.to_string())?;
    crate::profile_sync::validate_avatar_bytes(&data)?;
    std::fs::write(crate::profile_sync::override_path(&server_id), &data).map_err(|e| e.to_string())?;
    crate::profile_sync::push_profile(&state, &server_id).await
        .map_err(|e| format!("saved locally, but couldn't sync to this server: {}", e))?;
    Ok(image_data_url(&data))
}

#[tauri::command]
pub async fn clear_server_avatar_override(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<(), String> {
    let _ = std::fs::remove_file(crate::profile_sync::override_path(&server_id));
    crate::profile_sync::push_profile(&state, &server_id).await
        .map_err(|e| format!("saved locally, but couldn't sync to this server: {}", e))?;
    Ok(())
}

#[tauri::command]
pub fn get_server_avatar_override(server_id: String) -> Option<String> {
    let data = std::fs::read(crate::profile_sync::override_path(&server_id)).ok()?;
    Some(image_data_url(&data))
}

#[derive(serde::Serialize)]
pub struct MemberProfileView {
    pub avatar_data_url: Option<String>,
    pub status: Option<String>,
    /// Bundled effect id from the SIGNED profile, so it is the member's own
    /// choice and not something the server can attach to them.
    pub effect: Option<String>,
}

/// Resolve a member's profile by its hash: disk cache first, otherwise fetch
/// from the server and verify (signature, key match, hash match) before caching.
/// LAZY ONLY — never call at module load (PIN-lock; see eb1511d lesson).
#[tauri::command]
pub async fn get_member_profile(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    public_key: String,
    profile_hash: Option<String>,
) -> Result<Option<MemberProfileView>, String> {
    use farder_crypto::profile::{profile_hash_hex, SignedProfile};

    let Some(hash) = profile_hash else { return Ok(None) };
    // The hash is used as a filename — accept only 64 hex chars.
    if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(None);
    }
    // Normalize to lowercase: hex::encode produces lowercase, so uppercase
    // input would always miss the cache and mismatch the hash check.
    let hash = hash.to_lowercase();

    // Parse the public key once up front so both paths share the same value.
    let pk = parse_public_key(&public_key)?;

    let cache_dir = farder_data_dir().join("profile_cache");
    let _ = std::fs::create_dir_all(&cache_dir);
    let cache_path = cache_dir.join(&hash);

    // Try to load a verified SignedProfile from the on-disk cache.
    // Cache is keyed by hash alone and the hash comes from the server's member
    // list — re-check the key binding so a lying server can't repoint one
    // member's hash at another's cached profile.
    fn load_verified(
        bytes: &[u8],
        pk: &farder_crypto::identity::PublicKey,
    ) -> Option<SignedProfile> {
        let signed = SignedProfile::from_bytes(bytes).ok()?;
        signed.verify().ok()?;
        if signed.data.public_key != *pk {
            return None;
        }
        Some(signed)
    }

    // Try the cache first; any failure (missing, corrupt, tampered, wrong key)
    // resolves to None and we fall through to one shared network fetch.
    let cached: Option<SignedProfile> = match std::fs::read(&cache_path) {
        Ok(cached_bytes) => {
            let verified = load_verified(&cached_bytes, &pk);
            if verified.is_none() {
                // Corrupt, tampered, or wrong-key cache entry — self-heal.
                let _ = std::fs::remove_file(&cache_path);
            }
            verified
        }
        Err(_) => None,
    };

    let signed: SignedProfile = match cached {
        Some(s) => s,
        None => {
            let response = bridge::send_request(
                &state, &server_id,
                ServerRequest::GetMemberProfile { member_key: pk.clone() },
            ).await.map_err(|e| e.to_string())?;
            let bytes = match response {
                ServerResponse::MemberProfile { profile: Some(b), .. } => b,
                ServerResponse::MemberProfile { profile: None, .. } => return Ok(None),
                ServerResponse::Error { reason } => return Err(reason),
                other => return Err(format!("unexpected response: {:?}", other)),
            };
            let signed = SignedProfile::from_bytes(&bytes).map_err(|e| e.to_string())?;
            signed.verify().map_err(|_| "profile signature invalid".to_string())?;
            if signed.data.public_key != pk {
                return Err("profile public key mismatch".to_string());
            }
            if profile_hash_hex(&bytes) != hash {
                return Err("profile hash mismatch".to_string());
            }
            let _ = std::fs::write(&cache_path, &bytes);
            signed
        }
    };

    Ok(Some(MemberProfileView {
        avatar_data_url: signed.data.avatar.as_deref().map(image_data_url),
        status: signed.data.status,
        effect: signed.data.effect,
    }))
}

// ---------------------------------------------------------------------------
// Invite preview command
// ---------------------------------------------------------------------------

#[derive(Clone, serde::Serialize)]
pub struct InvitePreviewResult {
    /// "ok" | "invalid" | "unavailable" | "none" (none = link carries no
    /// previewable invite code, e.g. setup-token or bare-address links).
    pub status: String,
    pub server_name: Option<String>,
    pub member_count: Option<u32>,
    pub online_count: Option<u32>,
}

/// Session-scoped preview cache: link → (when, result). 60s TTL mirrors the
/// relay-side cache; previews are point-in-time data.
static PREVIEW_CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, InvitePreviewResult)>>> =
    std::sync::OnceLock::new();

fn preview_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, InvitePreviewResult)>> {
    PREVIEW_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

async fn fetch_preview_via_relay(
    relays: Vec<(std::net::SocketAddr, Vec<u8>)>,
    target: farder_protocol::messages::PreviewTarget,
    code: String,
) -> Result<farder_protocol::messages::PreviewOutcome, String> {
    use farder_protocol::messages::Message;
    let (_endpoint, conn) = crate::default_relay::connect_any(relays).await?;
    let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
    let msg = farder_protocol::codec::encode(&Message::ProxyInvitePreview { target, code })
        .map_err(|e| e.to_string())?;
    crate::connection::write_frame(&mut send, &msg)
        .await
        .map_err(|e| e.to_string())?;
    let reply_bytes = crate::connection::read_frame(&mut recv)
        .await
        .map_err(|e| e.to_string())?;
    let reply: Message = farder_protocol::codec::decode(&reply_bytes).map_err(|e| e.to_string())?;
    conn.close(0u32.into(), b"preview done");
    // endpoint is dropped here, which is fine — the connection is already closed
    match reply {
        Message::ProxyInvitePreviewResult { outcome } => Ok(outcome),
        other => Err(format!("unexpected relay reply: {:?}", other)),
    }
}

/// Fetch an invite preview through a relay (the link's own relay for relayed
/// invites; the default Farder relay for direct invites). Throwaway connection;
/// never touches session connections. LAZY ONLY (PIN-lock rule) — needs no
/// identity at all: previews are anonymous.
#[tauri::command]
pub async fn get_invite_preview(link: String) -> Result<InvitePreviewResult, String> {
    use farder_protocol::messages::{PreviewOutcome, PreviewTarget};

    let none_result = InvitePreviewResult {
        status: "none".into(),
        server_name: None,
        member_count: None,
        online_count: None,
    };

    // Cache first.
    {
        let cache = preview_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, hit)) = cache.get(&link) {
            if at.elapsed() < std::time::Duration::from_secs(60) {
                return Ok(hit.clone());
            }
        }
    }

    // Web-wrapped invites (https://<WEB_INVITE_HOST>/join/<b64>) — the form create_invite
    // hands out — carry the real deep link inside; unwrap before parsing.
    let effective: String =
        crate::connection::unwrap_web_invite(&link).unwrap_or_else(|| link.clone());

    // Work out (relay endpoint, target, code) from the link form.
    let (relays, target, code) =
        if let Some(t) = crate::connection::parse_relay_target(&effective) {
            if t.invite_token.is_empty() {
                return Ok(none_result);
            }
            (
                farder_protocol::default_relay::with_spares(t.relay_addr, &t.cert_fp),
                PreviewTarget::Registered { server_id: t.server_id.clone() },
                t.invite_token.clone(),
            )
        } else if let Some((addr, code)) = crate::connection::parse_direct_invite(&effective) {
            (farder_protocol::default_relay::relays(), PreviewTarget::Direct { addr }, code)
        } else {
            return Ok(none_result);
        };

    // 8s client-side budget (the relay's own budget is 5s).
    let outcome = match tokio::time::timeout(
        std::time::Duration::from_secs(8),
        fetch_preview_via_relay(relays, target, code),
    )
    .await
    {
        Ok(Ok(o)) => o,
        Ok(Err(_)) | Err(_) => PreviewOutcome::Unavailable,
    };

    let result = match outcome {
        PreviewOutcome::Preview { server_name, member_count, online_count } => InvitePreviewResult {
            status: "ok".into(),
            server_name: Some(server_name.chars().take(80).collect()),
            member_count: Some(member_count),
            online_count: Some(online_count),
        },
        PreviewOutcome::Invalid => InvitePreviewResult {
            status: "invalid".into(),
            server_name: None,
            member_count: None,
            online_count: None,
        },
        PreviewOutcome::Unavailable => InvitePreviewResult {
            status: "unavailable".into(),
            server_name: None,
            member_count: None,
            online_count: None,
        },
    };

    preview_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(link, (std::time::Instant::now(), result.clone()));
    Ok(result)
}

// ---------------------------------------------------------------------------
// Link embed command
// ---------------------------------------------------------------------------

/// Session-scoped embed cache: url → (when, result). 5-minute TTL; relay
/// caches embeds for 1h so a client cache of 5m is conservative and correct.
static LINK_EMBED_CACHE: std::sync::OnceLock<
    std::sync::Mutex<
        std::collections::HashMap<String, (std::time::Instant, farder_protocol::messages::EmbedOutcome)>,
    >,
> = std::sync::OnceLock::new();

fn link_embed_cache(
) -> &'static std::sync::Mutex<
    std::collections::HashMap<String, (std::time::Instant, farder_protocol::messages::EmbedOutcome)>,
> {
    LINK_EMBED_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Resolve a rich embed for an external URL through the default relay. Throwaway
/// connection; never touches session connections. LAZY ONLY (PIN-lock rule):
/// needs no identity — embeds are anonymous.
#[tauri::command]
pub async fn get_link_embed(url: String) -> Result<farder_protocol::messages::EmbedOutcome, String> {
    use farder_protocol::messages::Message;

    // 5-minute client cache (embeds are stable; relay caches 1h).
    {
        let cache = link_embed_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, hit)) = cache.get(&url) {
            if at.elapsed() < std::time::Duration::from_secs(300) {
                return Ok(hit.clone());
            }
        }
    }

    let (_endpoint, conn) = crate::default_relay::connect_default().await?;
    let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
    let msg = farder_protocol::codec::encode(&Message::ProxyLinkEmbed { url: url.clone() })
        .map_err(|e| e.to_string())?;
    crate::connection::write_frame(&mut send, &msg)
        .await
        .map_err(|e| e.to_string())?;
    let reply_bytes = crate::connection::read_frame(&mut recv)
        .await
        .map_err(|e| e.to_string())?;
    let reply: Message = farder_protocol::codec::decode(&reply_bytes).map_err(|e| e.to_string())?;
    conn.close(0u32.into(), b"embed done");

    let outcome = match reply {
        Message::ProxyLinkEmbedResult { outcome } => outcome,
        other => return Err(format!("unexpected relay reply: {:?}", other)),
    };
    {
        let mut cache = link_embed_cache().lock().unwrap_or_else(|e| e.into_inner());
        cache.insert(url, (std::time::Instant::now(), outcome.clone()));
    }
    Ok(outcome)
}

// ---------------------------------------------------------------------------
// Media proxy command
// ---------------------------------------------------------------------------

const MAX_PROXIED_MEDIA: usize = 25 * 1024 * 1024;

#[derive(serde::Serialize)]
pub struct ProxiedMedia {
    pub content_type: String,
    pub data_base64: String,
}

/// Pull a media asset (thumbnail or direct video) through the default relay and
/// return it base64-encoded for the webview to wrap in a Blob URL. The webview
/// never fetches the CDN directly (IP-leak protection).
#[tauri::command]
pub async fn get_proxied_media(url: String) -> Result<ProxiedMedia, String> {
    use farder_protocol::messages::Message;
    use base64::Engine;

    let (_endpoint, conn) = crate::default_relay::connect_default().await?;
    let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
    let msg = farder_protocol::codec::encode(&Message::ProxyMedia { url }).map_err(|e| e.to_string())?;
    crate::connection::write_frame(&mut send, &msg).await.map_err(|e| e.to_string())?;

    // First frame: header or unavailable.
    let hdr_bytes = crate::connection::read_frame(&mut recv).await.map_err(|e| e.to_string())?;
    let hdr: Message = farder_protocol::codec::decode(&hdr_bytes).map_err(|e| e.to_string())?;
    let (content_type, total_len) = match hdr {
        Message::ProxyMediaHeader { content_type, total_len } => (content_type, total_len),
        Message::ProxyMediaUnavailable => { conn.close(0u32.into(), b"done"); return Err("media unavailable".into()); }
        other => { conn.close(0u32.into(), b"done"); return Err(format!("unexpected: {:?}", other)); }
    };
    // Then the raw length-framed bytes (4-byte BE length + raw bytes).
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf).await.map_err(|e| e.to_string())?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_PROXIED_MEDIA {
        conn.close(0u32.into(), b"media too large");
        return Err("media too large".into());
    }
    if len as u64 != total_len { conn.close(0u32.into(), b"done"); return Err("length mismatch".into()); }
    let mut data = vec![0u8; len];
    recv.read_exact(&mut data).await.map_err(|e| e.to_string())?;
    conn.close(0u32.into(), b"media done");

    Ok(ProxiedMedia {
        content_type,
        data_base64: base64::engine::general_purpose::STANDARD.encode(&data),
    })
}

// ---------------------------------------------------------------------------
// Settings commands
// ---------------------------------------------------------------------------

fn read_settings() -> serde_json::Map<String, serde_json::Value> {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn write_settings(map: serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
    let value = serde_json::Value::Object(map);
    let pretty = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
    std::fs::write(settings_path(), pretty).map_err(|e| e.to_string())
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(crate) fn settings_get(key: &str) -> Option<serde_json::Value> {
    read_settings().get(key).cloned()
}

pub(crate) fn settings_set(key: &str, value: serde_json::Value) -> Result<(), String> {
    let mut map = read_settings();
    map.insert(key.to_string(), value);
    write_settings(map)
}

#[tauri::command]
pub fn save_last_server(address: String) -> Result<(), String> {
    settings_set("address", serde_json::Value::String(address))
}

#[tauri::command]
pub fn get_last_server() -> Option<String> {
    settings_get("address").and_then(|v| v.as_str().map(|s| s.to_string()))
}

// ---------------------------------------------------------------------------
// Voice settings (mic mode, PTT key, per-peer volumes)
// ---------------------------------------------------------------------------

pub(crate) fn read_voice_mode() -> String {
    settings_get("voice_mode")
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| "OpenMic".to_string())
}

pub(crate) fn read_peer_volumes() -> std::collections::HashMap<String, f32> {
    settings_get("peer_volumes")
        .and_then(|v| serde_json::from_value::<std::collections::HashMap<String, f32>>(v).ok())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Data-saver embed setting
// ---------------------------------------------------------------------------

pub(crate) fn read_data_saver_embeds() -> bool {
    settings_get("data_saver_embeds")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

#[tauri::command]
pub fn get_data_saver_embeds() -> bool {
    read_data_saver_embeds()
}

#[tauri::command]
pub fn set_data_saver_embeds(enabled: bool) -> Result<(), String> {
    settings_set("data_saver_embeds", serde_json::json!(enabled))
}

// ---------------------------------------------------------------------------
// Presence settings
// ---------------------------------------------------------------------------

pub(crate) fn read_presence_enabled() -> bool {
    settings_get("presence_enabled").and_then(|v| v.as_bool()).unwrap_or(false)
}

pub(crate) fn read_presence_music() -> bool {
    settings_get("presence_music").and_then(|v| v.as_bool()).unwrap_or(false)
}

#[tauri::command]
pub fn get_presence_enabled() -> bool {
    read_presence_enabled()
}

#[tauri::command]
pub fn set_presence_enabled(enabled: bool) -> Result<(), String> {
    let r = settings_set("presence_enabled", serde_json::json!(enabled));
    crate::presence::PRESENCE_WAKE.notify_one(); // un-park (or let it clear and re-park)
    r
}

/// Online, away or busy, as others see this person now (`presence/availability.rs`).
#[tauri::command]
pub fn get_my_status() -> &'static str {
    crate::presence::availability::shown()
}

#[tauri::command]
pub fn set_my_status(app: tauri::AppHandle, status: String) -> Result<(), String> {
    crate::presence::availability::choose(&status)?;
    // Farder's own windows at once; the servers follow (`presence::run`).
    let _ = tauri::Emitter::emit(&app, "my-status", crate::presence::availability::shown());
    Ok(())
}

/// Away by itself after ten minutes without mouse or keyboard. Off unless switched on: it tells others when you are not there.
#[tauri::command]
pub fn get_auto_away() -> bool {
    crate::presence::availability::read_auto_away()
}

/// Can this computer say how long nobody touched it? (Some Linux desktops do not.)
#[tauri::command]
pub async fn auto_away_works() -> bool {
    crate::presence::availability::idle_known()
}

#[tauri::command]
pub fn set_auto_away(enabled: bool) -> Result<(), String> {
    let r = settings_set("auto_away", serde_json::json!(enabled));
    crate::presence::PRESENCE_WAKE.notify_one();
    r
}

#[tauri::command]
pub fn get_presence_music() -> bool {
    read_presence_music()
}

#[tauri::command]
pub fn set_presence_music(enabled: bool) -> Result<(), String> {
    let r = settings_set("presence_music", serde_json::json!(enabled));
    crate::presence::PRESENCE_WAKE.notify_one();
    r
}

/// How the window behaves when closed / started, as the settings screen sees it.
#[derive(serde::Serialize)]
pub struct WindowBehavior {
    /// Closing the window keeps Farder running in the tray (default on).
    pub close_to_tray: bool,
    /// Start in the tray instead of showing the window (default off).
    pub start_minimized: bool,
    /// Start when I sign in to Windows. Read from Windows itself, never cached.
    pub autostart: bool,
    /// Why the sign-in option cannot be used here, if it cannot.
    pub autostart_unavailable: Option<String>,
    /// Whether the system tray exists (without it, closing quits).
    pub tray_available: bool,
}

#[tauri::command]
pub fn get_window_behavior() -> WindowBehavior {
    WindowBehavior {
        close_to_tray: crate::window_behavior::close_to_tray_setting(),
        start_minimized: crate::window_behavior::start_minimized_setting(),
        autostart: crate::autostart::is_enabled(),
        autostart_unavailable: crate::autostart::unavailable_reason().map(str::to_string),
        tray_available: crate::window_behavior::tray_available(),
    }
}

#[tauri::command]
pub fn set_window_behavior(close_to_tray: bool, start_minimized: bool) -> Result<(), String> {
    settings_set("close_to_tray", serde_json::json!(close_to_tray))?;
    settings_set("start_minimized", serde_json::json!(start_minimized))
}

/// Turn "start when I sign in to Windows" on or off (an entry in the user's own
/// `Run` key; installed builds only). Returns the state Windows now reports.
#[tauri::command]
pub fn set_autostart(enabled: bool) -> Result<bool, String> {
    crate::autostart::set_enabled(enabled)?;
    Ok(crate::autostart::is_enabled())
}

/// The universal volume control, as the settings screen sees it.
#[derive(serde::Serialize)]
pub struct AudioLimits {
    /// Master volume, 0.0 (silent) to 1.5 (150%); 1.0 = unchanged.
    pub master: f32,
    /// Loudness ceiling in dB (-40 to -3); 0 = no ceiling.
    pub max_db: f32,
    /// The limit is on, but a window plays without it: why, in plain words.
    pub problem: Option<String>,
}

/// Apply the saved volume + ceiling to the audio path. Called at startup.
pub(crate) fn apply_saved_audio_limits() {
    let master = settings_get("audio_master_volume").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
    let max_db = settings_get("audio_max_db").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    crate::audio_limit::set(master, max_db);
}

#[tauri::command]
pub fn get_audio_limits() -> AudioLimits {
    let (master, max_db) = crate::audio_limit::current_settings();
    AudioLimits { master, max_db, problem: crate::site_sound::problem() }
}

/// Set the master volume and the loudness ceiling (`max_db` 0 = off). Both are
/// clamped to safe ranges, applied to the running audio immediately, and saved.
#[tauri::command]
pub fn set_audio_limits(master: f32, max_db: f32) -> Result<AudioLimits, String> {
    let master = crate::audio_limit::clamp_master(master);
    let max_db = crate::audio_limit::clamp_ceiling_db(max_db);
    crate::audio_limit::set(master, max_db);
    settings_set("audio_master_volume", serde_json::json!(master))?;
    settings_set("audio_max_db", serde_json::json!(max_db))?;
    Ok(AudioLimits { master, max_db, problem: crate::site_sound::problem() })
}

#[tauri::command]
pub fn get_voice_mode() -> String {
    read_voice_mode()
}

/// Only the two known values; anything else is Open Mic.
fn normal_voice_mode(mode: &str) -> &'static str {
    if mode == "PushToTalk" { "PushToTalk" } else { "OpenMic" }
}

#[tauri::command]
pub async fn set_voice_mode(voice: State<'_, Arc<crate::voice::VoiceController>>, mode: String) -> Result<(), String> {
    let normalized = normal_voice_mode(&mode);
    settings_set("voice_mode", serde_json::Value::String(normalized.to_string()))?;
    voice.set_mode(if normalized == "PushToTalk" { crate::voice::VoiceMode::PushToTalk } else { crate::voice::VoiceMode::OpenMic }).await;
    Ok(())
}

/// The keys for talking, muting and deafening. `everywhere`: they also work while another program is in front.
#[derive(serde::Serialize)]
pub struct VoiceKeys {
    #[serde(flatten)]
    keys: crate::voice::keys::Keys,
    everywhere: bool,
}

const VOICE_KEYS: [(&str, &str); 3] = [("talk", "ptt_key"), ("mute", "mute_key"), ("deafen", "deafen_key")];

fn read_voice_keys() -> crate::voice::keys::Keys {
    let one = |k: &str| settings_get(k).and_then(|v| v.as_str().map(str::to_string)).filter(|b| crate::voice::keys::valid(b));
    crate::voice::keys::Keys { talk: one("ptt_key").or_else(|| Some("Backquote".into())), mute: one("mute_key"), deafen: one("deafen_key") }
}

#[tauri::command]
pub fn get_voice_keys() -> VoiceKeys {
    VoiceKeys { keys: read_voice_keys(), everywhere: crate::voice::keys::everywhere() }
}

/// `key: None` takes a key away; push-to-talk goes back to its first one.
#[tauri::command]
pub fn set_voice_key(app: tauri::AppHandle, which: String, key: Option<String>) -> Result<(), String> {
    let (_, setting) = VOICE_KEYS.iter().find(|k| k.0 == which).ok_or("unknown key")?;
    if let Some(k) = &key {
        if !crate::voice::keys::valid(k) { return Err("Farder cannot use that key. Try another one.".into()); }
        let now = read_voice_keys();
        for (name, used, words) in [("talk", &now.talk, "talking"), ("mute", &now.mute, "muting"), ("deafen", &now.deafen, "deafening")] {
            if name != which && used.as_ref() == Some(k) { return Err(format!("That key is already used for {words}.")); }
        }
    }
    settings_set(setting, key.map_or(serde_json::Value::Null, serde_json::Value::String))?;
    crate::voice::keys::set(read_voice_keys());
    let _ = tauri::Emitter::emit(&app, "voice-keys-changed", ());
    Ok(())
}

/// The talk button in Farder is held down or let go.
#[tauri::command]
pub fn voice_hold_talk(window: tauri::WebviewWindow, on: bool) {
    crate::voice::keys::hold_button(window.label(), on);
}

/// The cursor of this window is in a text box (or no longer): letters are then letters, not the talk key.
#[tauri::command]
pub fn voice_typing(window: tauri::WebviewWindow, on: bool) {
    crate::voice::keys::typing(window.label(), on);
}

#[tauri::command]
pub fn get_peer_volumes() -> std::collections::HashMap<String, f32> {
    read_peer_volumes()
}

/// Clamp + persist one peer's volume into the `peer_volumes` settings map.
pub(crate) fn persist_peer_volume(pubkey_hex: &str, volume: f32) -> Result<(), String> {
    let mut map = read_peer_volumes();
    map.insert(pubkey_hex.to_string(), volume.clamp(0.0, 2.0));
    let value = serde_json::to_value(map).map_err(|e| e.to_string())?;
    settings_set("peer_volumes", value)
}

/// Mic sensitivity (0-100, higher = more sensitive). Default 85.
pub(crate) fn read_voice_sensitivity() -> u32 {
    settings_get("voice_sensitivity")
        .and_then(|v| v.as_u64())
        .map(|n| n.min(100) as u32)
        .unwrap_or(85)
}

#[tauri::command]
pub fn get_voice_sensitivity() -> u32 {
    read_voice_sensitivity()
}

#[tauri::command]
pub async fn set_voice_sensitivity(
    voice: State<'_, Arc<crate::voice::VoiceController>>,
    value: u32,
) -> Result<(), String> {
    let clamped = value.min(100);
    settings_set("voice_sensitivity", serde_json::Value::from(clamped))?;
    // Applies live to the active call's send task.
    voice.set_speak_threshold(crate::voice::sensitivity_to_threshold(clamped));
    Ok(())
}

/// How the microphone and the others' sound are cleaned (`voice/apm.rs`). What is missing or damaged in the file is the default.
pub(crate) fn read_sound_cleaning() -> crate::voice::apm::Cleaning {
    settings_get("sound_cleaning").and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

#[tauri::command]
pub fn get_sound_cleaning() -> crate::voice::apm::Cleaning {
    read_sound_cleaning()
}

/// Applies at once, also in a call.
#[tauri::command]
pub fn set_sound_cleaning(cleaning: crate::voice::apm::Cleaning) -> Result<(), String> {
    settings_set("sound_cleaning", serde_json::to_value(cleaning).map_err(|e| e.to_string())?)?;
    crate::voice::apm::set(cleaning);
    Ok(())
}

/// Turns a finished recording into what the others in a call would hear.
fn clean_wav(path: &str) -> Result<(), String> {
    let mut wav = hound::WavReader::open(path).map_err(|e| format!("open wav: {e}"))?;
    let (channels, rate) = (wav.spec().channels.max(1) as usize, wav.spec().sample_rate);
    let all: Vec<f32> = wav.samples::<i16>().filter_map(|s| s.ok()).map(|s| s as f32 / 32768.0).collect();
    drop(wav);
    let mono: Vec<f32> = all.chunks_exact(channels).map(|f| f.iter().sum::<f32>() / channels as f32).collect();
    let engine = crate::opus_codec::OPUS_SAMPLE_RATE;
    let mut pcm = Vec::new();
    if rate == engine { pcm = mono } else { crate::audio_cpal::LinearResampler::new(rate, engine).process(&mono, &mut pcm) }
    let by_key = read_voice_mode() == "PushToTalk";
    let threshold = crate::voice::sensitivity_to_threshold(read_voice_sensitivity());
    crate::voice::apm::clean_recording(&mut pcm, read_sound_cleaning(), by_key, threshold);
    let spec = hound::WavSpec { channels: 1, sample_rate: engine, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut out = hound::WavWriter::create(path, spec).map_err(|e| format!("create wav: {e}"))?;
    for s in pcm { out.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).map_err(|e| e.to_string())?; }
    out.finalize().map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Audio device settings
// ---------------------------------------------------------------------------

/// Read the saved input device name (None = system default).
pub(crate) fn read_input_device() -> Option<String> {
    settings_get("input_device")
        .and_then(|v| v.as_str().map(|s| s.to_string()))
}

/// Read the saved output device name (None = system default).
pub(crate) fn read_output_device() -> Option<String> {
    settings_get("output_device")
        .and_then(|v| v.as_str().map(|s| s.to_string()))
}

#[derive(serde::Serialize)]
pub struct AudioDeviceInfo {
    pub name: String,
    pub is_default: bool,
}

/// Enumerate available audio input devices via cpal. Returns the system
/// default marked with `is_default: true`. Each `name` can be passed to
/// `set_input_device` to persist the selection.
#[tauri::command]
pub fn list_input_devices() -> Result<Vec<AudioDeviceInfo>, String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    let default_name = host.default_input_device().and_then(|d| d.name().ok());
    let devices = host.input_devices().map_err(|e| format!("input_devices: {e}"))?;
    let mut out = Vec::new();
    for (i, dev) in devices.enumerate() {
        let name = dev.name().unwrap_or_else(|_| format!("device-{i}"));
        let is_default = default_name.as_deref() == Some(name.as_str());
        out.push(AudioDeviceInfo { name, is_default });
    }
    Ok(out)
}

/// Enumerate available audio output devices via cpal. Returns the system
/// default marked with `is_default: true`. Each `name` can be passed to
/// `set_output_device` to persist the selection.
#[tauri::command]
pub fn list_output_devices() -> Result<Vec<AudioDeviceInfo>, String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    let default_name = host.default_output_device().and_then(|d| d.name().ok());
    let devices = host.output_devices().map_err(|e| format!("output_devices: {e}"))?;
    let mut out = Vec::new();
    for (i, dev) in devices.enumerate() {
        let name = dev.name().unwrap_or_else(|_| format!("device-{i}"));
        let is_default = default_name.as_deref() == Some(name.as_str());
        out.push(AudioDeviceInfo { name, is_default });
    }
    Ok(out)
}

#[tauri::command]
pub fn get_input_device() -> Option<String> {
    read_input_device()
}

#[tauri::command]
pub fn set_input_device(name: Option<String>) -> Result<(), String> {
    match name {
        Some(n) => settings_set("input_device", serde_json::Value::String(n)),
        None => {
            let mut map = read_settings();
            map.remove("input_device");
            write_settings(map)
        }
    }
}

#[tauri::command]
pub fn get_output_device() -> Option<String> {
    read_output_device()
}

#[tauri::command]
pub fn set_output_device(name: Option<String>) -> Result<(), String> {
    match name {
        Some(n) => settings_set("output_device", serde_json::Value::String(n)),
        None => {
            let mut map = read_settings();
            map.remove("output_device");
            write_settings(map)
        }
    }
}

// ---------------------------------------------------------------------------
// Saved servers list
// ---------------------------------------------------------------------------

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct LocalServerConfig {
    pub data_dir: String,
    pub template: String,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct ServerEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub local: Option<LocalServerConfig>,
    /// Backup addresses to try, in order, when the host does not answer (a replica serving a saved
    /// read-only copy). Kept on this device only.
    #[serde(default)]
    pub fallbacks: Vec<String>,
    /// The highest hosting term this device has seen for this server (hex of the signed
    /// `HostTerm`), verified against the owner. Its addresses are tried first, and a host holding a
    /// LOWER term is only read from (see `ServerConnection::moved_to`). Kept on this device only.
    #[serde(default)]
    pub host_term: Option<String>,
    /// "Keep a copy of this server on my computer" (`copies.rs`).
    #[serde(default)]
    pub keep_copy: bool,
    /// It was switched off without a connection: the server is told at the next one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub copy_leave_to_return: bool,
    /// "Let the others use it while the host is off" (`copies.rs`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub copy_open: bool,
    /// What the host said last: whose copies can be read while it is off, and who the owner is (`copies::remember`).
    #[serde(default)]
    pub friends: crate::copies::Friends,
}

pub(crate) fn server_entry(address: &str) -> Option<ServerEntry> {
    load_server_entries().into_iter().find(|e| e.id == address)
}

/// Held from reading the list to writing it: several servers connect at once, and each has something to note.
static ENTRIES: Mutex<()> = Mutex::new(());

pub(crate) fn change_server_entry(address: &str, change: impl FnOnce(&mut ServerEntry)) -> Result<(), String> {
    let _one = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = load_server_entries();
    change(entries.iter_mut().find(|e| e.id == address).ok_or("unknown server")?);
    std::fs::write(servers_list_path(), serde_json::to_string(&entries).unwrap()).map_err(|e| e.to_string())
}

/// The verified hosting term this device holds for a saved server, if any.
fn entry_host_term(address: &str) -> Option<farder_crypto::host_term::HostTerm> {
    let hex_term = load_server_entries().into_iter().find(|e| e.id == address)?.host_term?;
    farder_crypto::host_term::HostTerm::from_bytes(&hex::decode(hex_term).ok()?).ok()
}

/// Remember `term` for a saved server (callers only pass a verified, higher term).
fn save_entry_host_term(address: &str, term: &farder_crypto::host_term::HostTerm) {
    let _one = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = load_server_entries();
    if let Some(e) = entries.iter_mut().find(|e| e.id == address) {
        e.host_term = Some(hex::encode(term.to_bytes()));
        if let Ok(json) = serde_json::to_string_pretty(&entries) {
            let _ = std::fs::write(servers_list_path(), json);
        }
    }
}

/// A term the app may trust: signed by the server's owner and naming this server.
fn verified_term(
    term: Option<farder_crypto::host_term::HostTerm>,
    owner: Option<&farder_crypto::identity::PublicKey>,
    log_server_id: Option<&str>,
) -> Option<farder_crypto::host_term::HostTerm> {
    let t = term?;
    let owner = owner?;
    if t.verify(owner).is_err() { return None; }
    if log_server_id.is_some_and(|sid| sid != t.server_id) { return None; }
    Some(t)
}

fn servers_list_path() -> std::path::PathBuf {
    farder_data_dir().join("servers.json")
}

/// Whether the open account hosts a server on this computer.
pub(crate) fn hosts_servers_here() -> bool {
    load_server_entries().iter().any(|e| e.local.is_some())
}

fn load_server_entries() -> Vec<ServerEntry> {
    std::fs::read_to_string(servers_list_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_server_entry(address: &str, name: &str) {
    save_server_entry_with_config(address, name, None);
}

fn save_server_entry_with_config(address: &str, name: &str, local: Option<LocalServerConfig>) {
    let _one = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = load_server_entries();
    if !entries.iter().any(|e| e.id == address) {
        entries.push(ServerEntry { id: address.to_string(), name: name.to_string(), local, fallbacks: Vec::new(), host_term: None, keep_copy: false, copy_leave_to_return: false, copy_open: false, friends: Default::default() });
        let _ = std::fs::write(servers_list_path(), serde_json::to_string(&entries).unwrap());
    }
}

fn remove_server_entry(address: &str) {
    let _one = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = load_server_entries();
    entries.retain(|e| e.id != address);
    let _ = std::fs::write(servers_list_path(), serde_json::to_string(&entries).unwrap());
}

#[tauri::command]
pub fn get_saved_servers() -> Vec<ServerEntry> {
    load_server_entries()
}

// ---------------------------------------------------------------------------
// Server commands
// ---------------------------------------------------------------------------

/// Negotiate the protocol version on a freshly-connected server (D3).
///
/// This is PER-CONNECTION state the server clears on disconnect, so it must run
/// on every connect and reconnect — never just the first. An older sidecar
/// cannot decode `NegotiateProtocol` (unknown rmp_serde variant name breaks the
/// whole frame) and will either answer `Error` or drop the connection; either
/// way we log a `[protocol]` line and keep going rather than hard-fail. The v1
/// surfaces still work, and any v2 command will then surface the server's own
/// `UPGRADE_REQUIRED` refusal.
async fn negotiate_protocol(state: &AppState, server_id: &str) {
    let negotiated = bridge::send_request(
        state,
        server_id,
        ServerRequest::NegotiateProtocol { client_version: SERVER_PROTOCOL_VERSION },
    )
    .await;
    match negotiated {
        Ok(ServerResponse::ProtocolVersion { server_version, min_client_version_for_e2ee }) => {
            if let Some(c) = state.servers.lock().unwrap().get(server_id) { c.server_version.store(server_version, std::sync::atomic::Ordering::Relaxed); }
            if let Err(e) = crate::profile_sync::sync_about(state, server_id).await { eprintln!("[profile-sync] about me, at {server_id}: {e}"); }
            eprintln!(
                "[protocol] {}: negotiated client={} server={} min_client_for_e2ee={}",
                server_id, SERVER_PROTOCOL_VERSION, server_version, min_client_version_for_e2ee
            );
        }
        Ok(other) => eprintln!(
            "[protocol] {}: NegotiateProtocol returned {:?}; treating as v1",
            server_id, other
        ),
        Err(e) => eprintln!(
            "[protocol] {}: negotiate failed: {}; treating as v1",
            server_id, e
        ),
    }
}

/// Connect to a Farder server, authenticate, and return initial server info.
#[tauri::command]
pub async fn connect_server(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    address: String,
    invite_code: Option<String>,
    setup_token: Option<String>,
) -> Result<ConnectResult, String> {
    // Reconstruct keypair from stored bytes.
    let keypair = {
        let lock = state
            .signing_key_bytes
            .lock()
            .map_err(|e| e.to_string())?;
        match lock.as_ref() {
            Some(bytes) => Keypair::from_signing_key_bytes(bytes),
            None => return Err("no identity keypair set — unlock your identity first".to_string()),
        }
    };

    // Try the host first; if it does not answer, try this device's backup addresses in order (a replica
    // serving a read-only saved copy). The invite code / setup token only make sense for the host itself.
    let fallbacks: Vec<String> = load_server_entries().into_iter().find(|e| e.id == address).map(|e| e.fallbacks).unwrap_or_default();
    // Promotion: if the owner moved this server to another machine, that machine is tried FIRST.
    let known_term = entry_host_term(&address);
    // Except for a server on a relay: its own link already leads to the newest host, and that host never gets to see where
    // this person is.
    let relay_only = crate::connection::parse_relay_target(&address).is_some();
    let term_hosts: Vec<String> = known_term.as_ref().filter(|_| !relay_only).map(|t| t.addresses.iter().filter(|a| **a != address).cloned().collect()).unwrap_or_default();
    let own_copy = crate::copies::exists(&address) && invite_code.is_none() && setup_token.is_none();
    // Then the copies of other members (`copies.rs`).
    let friends = if invite_code.is_none() && setup_token.is_none() { server_entry(&address).map(|e| e.friends).unwrap_or_default() } else { Default::default() };
    let patience = if fallbacks.is_empty() && term_hosts.is_empty() && !own_copy && friends.doors.is_empty() { None } else { Some(std::time::Duration::from_secs(5)) };
    let mut on_fallback: Option<String> = None;
    let mut better = Vec::new(); // copies everybody prefers to the one we end up at, off for now
    let mut reached: Option<_> = None;
    for th in &term_hosts {
        if let Ok(t) = connect_one(th, &keypair, None, None, patience).await {
            reached = Some(t);
            break;
        }
    }
    let (endpoint, conn, send, recv, session_token, relayed) = match reached {
        Some(t) => t,
        None => match connect_one(&address, &keypair, invite_code.clone(), setup_token.clone(), patience).await {
            Ok(t) => t,
            Err(primary_err) => {
                let mut found = None;
                for fb in &fallbacks {
                    if let Ok(t) = connect_one(fb, &keypair, None, None, patience).await {
                        on_fallback = Some(fb.clone());
                        found = Some(t);
                        break;
                    }
                }
                // The same order for everybody, so that people meet in one place. This person's own copy has its place in it if
                // the others may use it; else it comes last.
                let me = keypair.public_key().to_string();
                let mut places = friends.addresses(&address);
                if own_copy && !places.iter().any(|p| p.0 == me) { places.push((me.clone(), String::new())); }
                for (holder, at) in places {
                    if found.is_some() { break; }
                    if holder != me {
                        if let Ok(t) = connect_one(&at, &keypair, None, None, patience).await {
                            on_fallback = Some(format!("{}{holder}", crate::copies::FRIEND));
                            found = Some(t);
                        } else { better.push(at); }
                    } else if own_copy {
                        match connect_saved_copy(&address, &keypair).await {
                            Ok(t) => { on_fallback = Some(OWN_COPY.to_string()); found = Some(t); }
                            Err(e) => eprintln!("[copies] {address}: {e}"),
                        }
                    }
                }
                match found {
                    Some(t) => t,
                    None => return Err(primary_err),
                }
            }
        },
    };

    let media_dispatcher = std::sync::Arc::new(crate::voice::MediaInboundDispatcher::default());
    // Voice datagrams flow over BOTH direct and relayed connections: the relay
    // strips the routing handle before delivering, so the client sees raw frames
    // identical to direct mode (Phase 5b-client).
    {
        let dispatcher_for_loop = media_dispatcher.clone();
        let conn_for_loop = conn.clone();
        tokio::spawn(async move {
            loop {
                match conn_for_loop.read_datagram().await {
                    Ok(bytes) => dispatcher_for_loop.dispatch(bytes).await,
                    Err(quinn::ConnectionError::ApplicationClosed { .. })
                    | Err(quinn::ConnectionError::ConnectionClosed { .. })
                    | Err(quinn::ConnectionError::LocallyClosed)
                    | Err(quinn::ConnectionError::TimedOut) => break,
                    Err(_) => break,
                }
            }
        });
    }

    let server_conn = Arc::new(ServerConnection {
        endpoint,
        connection: conn,
        send_stream: tokio::sync::Mutex::new(send),
        next_request_id: AtomicU32::new(1),
        pending_requests: Mutex::new(HashMap::new()),
        event_reader_handle: Mutex::new(None),
        server_name: Mutex::new(String::new()),
        media_dispatcher,
        session_token,
        relayed,
        on_fallback: Mutex::new(on_fallback.clone()),
        moved_to: Mutex::new(None),
        server_version: AtomicU32::new(1),
        outbox_sent: Default::default(),
    });

    let handle = bridge::spawn_event_reader(app.clone(), address.clone(), Arc::clone(&server_conn), recv);
    *server_conn.event_reader_handle.lock().unwrap() = Some(handle);

    {
        let before = state.servers.lock().unwrap().insert(address.clone(), Arc::clone(&server_conn));
        if let Some(old) = before { old.end(b"replaced"); }
    }

    if on_fallback.as_deref() != Some(OWN_COPY) { crate::copies::close_saved(&address); }

    // Fetch initial server info.
    let response = bridge::send_request(&state, &address, ServerRequest::GetServerInfo)
        .await
        .map_err(|e| e.to_string())?;

    match response {
        ServerResponse::ServerInfo { name, member_count, channels, categories, roles, owner_public_key, server_id } => {
            // Another member's computer has to be the same server, owner and all: what it says next is measured by them.
            let friends_copy = on_fallback.as_ref().is_some_and(|f| f.starts_with(crate::copies::FRIEND));
            if friends_copy && !friends.same_server(owner_public_key.as_ref(), server_id.as_deref()) {
                state.servers.lock().unwrap().remove(&address);
                server_conn.connection.close(0u32.into(), b"another server");
                return Err("the host does not answer, and the copy of a member that did is of another server".into());
            }
            let copy = friends_copy || on_fallback.as_deref() == Some(OWN_COPY);
            *server_conn.server_name.lock().unwrap() = name.clone();
            // Save to persistent server list
            save_server_entry(&address, &name);
            crate::account_backup::note_server_id(&address, server_id.as_deref());
            // Sync our signed profile to this server in the background.
            {
                let state_arc: Arc<AppState> = Arc::clone(state.inner());
                let sid = address.clone();
                tokio::spawn(async move {
                    if let Err(e) = crate::profile_sync::push_profile_on_connect(&state_arc, &sid).await {
                        eprintln!("[profile-sync] push after connect to {} failed: {}", sid, e);
                    }
                });
            }
            // Negotiate v2 BEFORE returning: the frontend's next call (T3) is
            // `get_server_info_v2`, which the server refuses with
            // `UPGRADE_REQUIRED` unless this connection has already negotiated.
            negotiate_protocol(&state, &address).await;
            // This server does not know yet whether this person is away or busy.
            crate::presence::PRESENCE_WAKE.notify_one();

            // Promotion fencing: what term does the machine we reached hold, against the highest
            // this device has seen? Equal (and > 0): it is the current host, writable, even if it
            // was reached at a backup address. Lower: it is a replaced host; only read from it.
            let reported = match bridge::send_request(&state, &address, ServerRequest::GetHostTerm).await {
                Ok(ServerResponse::HostTerm { term }) => verified_term(term, owner_public_key.as_ref(), server_id.as_deref()),
                _ => None,
            };
            let reported_n = reported.as_ref().map_or(0, |t| t.term);
            if reported_n > known_term.as_ref().map_or(0, |t| t.term) {
                if let Some(t) = &reported { save_entry_host_term(&address, t); }
            }
            let best = if reported_n >= known_term.as_ref().map_or(0, |t| t.term) { reported.clone() } else { known_term.clone() };
            let best_n = best.as_ref().map_or(0, |t| t.term);
            // WHO is this machine? A replaced host that learned the newer term reports the same term
            // number, so the number alone cannot say "this is the host": the term names the host's key.
            let here_key: Option<[u8; 32]> = match bridge::send_request(&state, &address, ServerRequest::GetPromotionInfo).await {
                Ok(ServerResponse::PromotionInfo { host_key, .. }) => hex::decode(host_key).ok().and_then(|b| b.try_into().ok()),
                _ => None, // a server from before promotion existed: fall back to the term numbers
            };
            let is_term_host = match (&best, here_key) {
                (Some(t), Some(k)) => t.host_key == k,
                _ => reported_n == best_n,
            };
            if best_n > 0 && is_term_host {
                on_fallback = None; // the promoted host: writable, no "saved copy" banner
                *server_conn.on_fallback.lock().unwrap() = None;
            } else if best_n > 0 && !copy {
                let to = best.as_ref().map(|t| t.addresses.join(", ")).unwrap_or_default();
                *server_conn.moved_to.lock().unwrap() = Some(if to.is_empty() { "a new host".into() } else { to });
                // Tell the replaced host (#29) if it does not know yet: it verifies the term and goes
                // read-only for EVERYONE, including apps that never saw the move. Best effort; this app
                // fences itself anyway.
                if let Some(t) = best.clone().filter(|_| reported_n < best_n) {
                    let st = Arc::clone(state.inner());
                    let addr = address.clone();
                    tokio::spawn(async move {
                        match bridge::send_request(&st, &addr, ServerRequest::NotifyHostTerm { term: t }).await {
                            Ok(ServerResponse::Ok) => eprintln!("[promotion] told the replaced host at {addr} about the newer term"),
                            other => eprintln!("[promotion] the replaced host at {addr} did not take the newer term: {other:?}"),
                        }
                    });
                }
            }

            // This computer was the host and another one took over: the server here has nothing to do any more. Its folder stays.
            if let (Some(t), true, Some(local)) = (&best, best_n > 0 && is_term_host && relay_only, server_entry(&address).and_then(|e| e.local)) {
                let folder = std::path::PathBuf::from(&local.data_dir);
                let own = [crate::server_manager::server_id(&local.data_dir).ok(), farder_crypto::server_key::old_id(&folder)];
                // The machine that answered only gives the hint. The server here has to have accepted it itself.
                let accepted = !own.contains(&Some(t.host_key)) && tokio::task::spawn_blocking(move || crate::server_manager::check_copy(&folder.join("server.db"))).await
                    .ok().and_then(|r| r.ok()).and_then(|r| replaced_by(&r, &own)).is_some();
                if accepted {
                    eprintln!("[promotion] another computer is the host of {address} now; the server in {} stops", local.data_dir);
                    let _ = crate::server_manager::stop_server_in(&tauri::Manager::state::<crate::server_manager::ServerProcesses>(&app), &local.data_dir);
                    let _ = change_server_entry(&address, |e| e.local = None);
                }
            }
            let stale = server_conn.moved_to.lock().unwrap().is_some();
            if on_fallback.is_some() || stale {
                // Probe the PREFERRED machine: the current term's host if there is one, else the
                // original address. Never the replaced host, so the app is not pulled back to it.
                let prefer: Vec<String> = match &best {
                    Some(t) if t.term > 0 && !relay_only => t.addresses.clone(),
                    _ => vec![address.clone()],
                };
                spawn_host_probe(
                    prefer,
                    better,
                    Arc::clone(&server_conn),
                    Keypair::from_signing_key_bytes(keypair.signing_key_bytes()),
                    TermWatch { state: Arc::clone(state.inner()), address: address.clone(), owner: owner_public_key.clone(), log_server_id: server_id.clone(), known: best_n },
                );
            } else if server_entry(&address).is_some_and(|e| e.copy_leave_to_return) {
                crate::copies::return_leave(&state, &address).await;
            } else if server_entry(&address).is_some_and(|e| e.keep_copy && e.local.is_none()) {
                crate::copies::start_keeping(app.clone(), Arc::clone(state.inner()), address.clone(), Arc::clone(&server_conn));
            }
            if on_fallback.is_none() && !stale {
                crate::copies::remember(&address, owner_public_key.as_ref(), server_id.as_deref());
                crate::copies::settle_door_soon(Arc::clone(state.inner()), address.clone());
            }
            if let Some(log) = server_id.clone() { crate::outbox::after_connect(app.clone(), Arc::clone(state.inner()), address.clone(), log); }
            // Settings that were already open show what this connection can do.
            crate::copies::changed(&app, &address);

            Ok(ConnectResult { server_name: name, member_count, channels, categories, roles, owner_public_key, relayed, server_id, on_fallback })
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// The host a server's own database names, when that is not the machine it runs on.
fn replaced_by(report: &crate::server_manager::CopyReport, own: &[Option<[u8; 32]>]) -> Option<[u8; 32]> {
    let term = farder_crypto::host_term::HostTerm::from_bytes(&hex::decode(report.term.as_ref()?).ok()?).ok()?;
    (!own.contains(&Some(term.host_key))).then_some(term.host_key)
}

/// The route shown while this computer's own copy is open (`get_connection_route`).
pub(crate) const OWN_COPY: &str = "this computer";

type Connected = (quinn::Endpoint, quinn::Connection, quinn::SendStream, quinn::RecvStream, Vec<u8>, bool);

/// Open the copy kept on this computer (`copies.rs`) and connect to it. It needs a moment to start.
async fn connect_saved_copy(address: &str, keypair: &Keypair) -> Result<Connected, String> {
    let at = crate::copies::open_saved(address)?;
    let mut last = String::new();
    for _ in 0..20 {
        match connect_one(&at, keypair, None, None, Some(std::time::Duration::from_millis(1000))).await {
            Ok(t) => return Ok(t),
            Err(e) => last = e,
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    crate::copies::close_saved(address);
    Err(last)
}

/// One connection attempt to `address` (a relay link or host:port), optionally giving up after `patience`.
async fn connect_one(
    address: &str,
    keypair: &Keypair,
    invite_code: Option<String>,
    setup_token: Option<String>,
    patience: Option<std::time::Duration>,
) -> Result<(quinn::Endpoint, quinn::Connection, quinn::SendStream, quinn::RecvStream, Vec<u8>, bool), String> {
    let attempt = async {
        if let Some(target) = crate::connection::parse_relay_target(address) {
            let (endpoint, conn, send, recv, token) = crate::connection::connect_via_any_relay(&target, keypair, setup_token).await.map_err(|e| e.to_string())?;
            Ok::<_, String>((endpoint, conn, send, recv, token, true))
        } else {
            let addr: std::net::SocketAddr = address.parse().map_err(|e: std::net::AddrParseError| e.to_string())?;
            let endpoint = make_client_endpoint().map_err(|e| e.to_string())?;
            let (conn, send, recv, token) = connect_and_authenticate(endpoint.clone(), addr, keypair, invite_code, setup_token)
                .await.map_err(|e| e.to_string())?;
            Ok((endpoint, conn, send, recv, token, false))
        }
    };
    // Each further relay it may have to ask takes its time too.
    let spares = crate::connection::parse_relay_target(address).map_or(0, |t| t.everywhere().len() as u32 - 1);
    match patience.map(|d| d + crate::default_relay::TRY_NEXT * spares) {
        Some(d) => tokio::time::timeout(d, attempt).await.map_err(|_| format!("{address} did not answer in {} seconds", d.as_secs()))?,
        None => attempt.await,
    }
}

/// A request over a connection of its own, not the app's live one.
async fn ask_once(send: &mut quinn::SendStream, recv: &mut quinn::RecvStream, id: u32, body: ServerRequest) -> Result<ServerResponse, String> {
    let data = farder_protocol::codec::encode(&farder_protocol::server::ClientFrame::Request { id, body }).map_err(|e| e.to_string())?;
    crate::connection::write_frame(send, &data).await.map_err(|e| e.to_string())?;
    loop {
        let bytes = tokio::time::timeout(std::time::Duration::from_secs(15), crate::connection::read_frame(recv))
            .await.map_err(|_| "the copy did not answer".to_string())?.map_err(|e| e.to_string())?;
        match farder_protocol::codec::decode::<farder_protocol::server::ServerFrame>(&bytes).map_err(|e| e.to_string())? {
            farder_protocol::server::ServerFrame::Response { request_id, body } if request_id == id => return Ok(body),
            _ => continue, // events and other frames
        }
    }
}

/// While connected to a backup copy (or to a replaced host), keep asking the preferred machine (every
/// 20 s): the original host, or the host of the newest hosting term. When one answers, close this
/// connection: the app's normal reconnect then tries the preferred machines first.
/// `better`: copies that come before this one for everybody; when one is there, that is where the others are.
fn spawn_host_probe(prefer: Vec<String>, better: Vec<String>, conn: Arc<ServerConnection>, keypair: Keypair, watch: TermWatch) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(20)).await;
            if conn.connection.close_reason().is_some() { return; }
            // The machine we are on may itself have been promoted meanwhile (the owner made this copy
            // the host). Then reconnect: the new term's host is tried first and is writable.
            if let Ok(ServerResponse::HostTerm { term }) = bridge::send_request(&watch.state, &watch.address, ServerRequest::GetHostTerm).await {
                if let Some(t) = verified_term(term, watch.owner.as_ref(), watch.log_server_id.as_deref()) {
                    if t.term > watch.known {
                        save_entry_host_term(&watch.address, &t);
                        conn.connection.close(0u32.into(), b"this copy became the host");
                        return;
                    }
                }
            }
            for address in &prefer {
                if let Ok((_e, probe, mut s, mut r, _t, _rel)) = connect_one(address, &keypair, None, None, Some(std::time::Duration::from_secs(5))).await {
                    // Who answered? A host that was replaced only reads: nothing to go back to. (An older server cannot say.)
                    let who = ask_once(&mut s, &mut r, 1, ServerRequest::GetPromotionInfo).await;
                    probe.close(0u32.into(), b"probe");
                    if matches!(who, Ok(ServerResponse::PromotionInfo { read_only: true, .. })) { continue; }
                    conn.connection.close(0u32.into(), b"the host is back");
                    return;
                }
            }
            for address in &better {
                if let Ok((_e, probe, ..)) = connect_one(address, &keypair, None, None, Some(std::time::Duration::from_secs(5))).await {
                    probe.close(0u32.into(), b"probe");
                    conn.connection.close(0u32.into(), b"the others are at another copy");
                    return;
                }
            }
        }
    });
}

/// Owner only: allow (or stop allowing) a member to keep a full copy of this server. A replica sees
/// EVERYTHING the host sees (all channels, invite codes). Returns who is a replica afterwards.
#[tauri::command]
pub async fn set_replica(state: State<'_, Arc<AppState>>, server_id: String, member: String, enabled: bool) -> Result<Vec<String>, String> {
    let member = parse_public_key(&member)?;
    match bridge::send_request(&state, &server_id, ServerRequest::SetReplica { member, enabled }).await.map_err(|e| e.to_string())? {
        ServerResponse::Replicas { members, .. } => Ok(members.iter().map(|m| m.to_string()).collect()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

#[derive(serde::Serialize)]
pub struct Replicas {
    /// May keep a full copy.
    pub members: Vec<String>,
    /// Ask to, and wait for the owner's answer (`set_replica`).
    pub asking: Vec<String>,
}

/// Owner only: which members are allowed to keep a full copy, and who asks to.
#[tauri::command]
pub async fn list_replicas(state: State<'_, Arc<AppState>>, server_id: String) -> Result<Replicas, String> {
    let keys = |l: Vec<farder_crypto::identity::PublicKey>| l.iter().map(|m| m.to_string()).collect();
    match bridge::send_request(&state, &server_id, ServerRequest::ListReplicas).await.map_err(|e| e.to_string())? {
        ServerResponse::Replicas { members, asking } => Ok(Replicas { members: keys(members), asking: keys(asking) }),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Backup addresses for a saved server (this device only).
#[tauri::command]
pub fn get_fallback_addresses(address: String) -> Vec<String> {
    load_server_entries().into_iter().find(|e| e.id == address).map(|e| e.fallbacks).unwrap_or_default()
}

/// Set the backup addresses for a saved server (host:port, one per entry; at most 4). They are tried in
/// order when the host does not answer.
#[tauri::command]
pub fn set_fallback_addresses(address: String, addresses: Vec<String>) -> Result<(), String> {
    let mut clean = Vec::new();
    for a in addresses {
        let a = a.trim().to_string();
        if a.is_empty() { continue; }
        if crate::connection::parse_relay_target(&a).is_none() {
            a.parse::<std::net::SocketAddr>().map_err(|_| format!("\"{a}\" is not an address like 192.168.1.20:4435, nor a farder:// link"))?;
        }
        if a == address { continue; }
        if !clean.contains(&a) { clean.push(a); }
    }
    if clean.len() > 4 { return Err("at most 4 backup addresses".to_string()); }
    let _one = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = load_server_entries();
    let Some(e) = entries.iter_mut().find(|e| e.id == address) else { return Err("unknown server".to_string()) };
    e.fallbacks = clean;
    std::fs::write(servers_list_path(), serde_json::to_string(&entries).unwrap()).map_err(|e| e.to_string())
}

/// What the host probe needs to notice that the machine it is on was promoted meanwhile.
struct TermWatch {
    state: Arc<AppState>,
    address: String,
    owner: Option<farder_crypto::identity::PublicKey>,
    log_server_id: Option<String>,
    known: u64,
}

/// `Some(where it moved)` when this app is connected to a host the owner has REPLACED (a lower
/// hosting term than one this device has seen): the app only reads from it. `None` otherwise.
#[tauri::command]
pub fn get_moved_host(state: State<'_, Arc<AppState>>, server_id: String) -> Option<String> {
    state.servers.lock().unwrap().get(&server_id).and_then(|c| c.moved_to.lock().unwrap().clone())
}

/// Owner only: make the read-only copy at `copy_address` the host of this server (promotion).
/// Connects to the copy, asks it for its host key and log head (`GetPromotionInfo`), signs a hosting
/// term one higher than any this device or the copy knows, sends `PromoteToHost`, and remembers the
/// term. Then closes this server's current connection so the app reconnects, the new host first.
#[tauri::command]
pub async fn promote_copy(state: State<'_, Arc<AppState>>, server_id: String, copy_address: String) -> Result<String, String> {
    let keypair = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        match lock.as_ref() {
            Some(bytes) => Keypair::from_signing_key_bytes(bytes),
            None => return Err("unlock your identity first".to_string()),
        }
    };
    // This server's log id, from the live connection.
    let log_server_id = match bridge::send_request(&state, &server_id, ServerRequest::GetServerInfo).await.map_err(|e| e.to_string())? {
        ServerResponse::ServerInfo { server_id: Some(sid), owner_public_key, .. } => {
            if owner_public_key.as_ref() != Some(&keypair.public_key()) {
                return Err("only the owner can make a copy the host".to_string());
            }
            sid
        }
        ServerResponse::ServerInfo { server_id: None, .. } => return Err("this server has no signed history, so it cannot be moved".to_string()),
        other => return Err(format!("unexpected response: {other:?}")),
    };
    let copy_link = crate::connection::parse_relay_target(&copy_address).is_some();
    if crate::connection::parse_relay_target(&server_id).is_some() && !copy_link {
        return Err("this server is reached through a relay, so the copy has to be too: start it with --relay".into());
    }
    let next = promote_at(&keypair, &server_id, &copy_address, log_server_id, vec![copy_address.clone()]).await?;
    // Reconnect through the normal path: the new host is tried first and is writable.
    if let Some(c) = state.servers.lock().unwrap().get(&server_id) {
        c.connection.close(0u32.into(), b"the server moved to a new host");
    }
    Ok(format!("{copy_address} is now the host (term {next})"))
}

/// Make the read-only copy that answers at `copy_address` the host of `server_id`, with `keypair` (the owner's), and remember
/// the term. `addresses` = where others find it. Returns the term's number.
async fn promote_at(keypair: &Keypair, server_id: &str, copy_address: &str, log_server_id: String, addresses: Vec<String>) -> Result<u64, String> {
    let (_endpoint, conn, mut send, mut recv, _token, _relayed) = connect_one(copy_address, keypair, None, None, Some(std::time::Duration::from_secs(8)))
        .await
        .map_err(|e| format!("could not reach the copy at {copy_address}: {e}"))?;
    let info = ask_once(&mut send, &mut recv, 1, ServerRequest::GetPromotionInfo).await?;
    let ServerResponse::PromotionInfo { host_key, head_event, term: copy_term, read_only, address } = info else {
        return Err(format!("that machine did not answer like a Farder copy: {info:?}"));
    };
    if !read_only {
        conn.close(0u32.into(), b"done");
        return Err("that machine is not a read-only copy (it is already a writable host)".to_string());
    }
    if crate::connection::parse_relay_target(server_id).is_some_and(|t| hex::encode(t.server_id) != address) {
        conn.close(0u32.into(), b"done");
        return Err("this copy cannot take over the server's invite links: it was made before the server could pass them on. Nothing was changed.".into());
    }
    let key: [u8; 32] = hex::decode(&host_key).ok().and_then(|b| b.try_into().ok())
        .ok_or_else(|| "the copy did not report a valid host key".to_string())?;
    let next = entry_host_term(server_id).map_or(0, |t| t.term).max(copy_term) + 1;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let term = farder_crypto::host_term::HostTerm::sign(keypair, log_server_id, next, key, addresses, head_event, now);
    let answer = ask_once(&mut send, &mut recv, 2, ServerRequest::PromoteToHost { term: term.clone() }).await?;
    conn.close(0u32.into(), b"done");
    match answer {
        ServerResponse::Ok => {}
        ServerResponse::Error { reason } => return Err(reason),
        other => return Err(format!("unexpected response: {other:?}")),
    }
    save_entry_host_term(server_id, &term);
    Ok(next)
}

/// Owner only, while the host of a relayed server is off and this computer's own copy is open: this computer becomes the
/// host. Everybody's links go on working (`farder_crypto::address_claim`).
#[tauri::command]
pub async fn run_server_here(state: State<'_, Arc<AppState>>, procs: State<'_, crate::server_manager::ServerProcesses>, server_id: String) -> Result<(), String> {
    use crate::server_manager as sm;
    let keypair = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        Keypair::from_signing_key_bytes(lock.as_ref().ok_or("unlock your identity first")?)
    };
    let target = crate::connection::parse_relay_target(&server_id).ok_or("only a server on a relay can move to another computer with its links")?;
    if get_connection_route(state.clone(), server_id.clone()).as_deref() != Some(OWN_COPY) {
        return Err("the host is reachable, or no copy on this computer is open".into());
    }
    let (name, history) = match bridge::send_request(&state, &server_id, ServerRequest::GetServerInfo).await.map_err(|e| e.to_string())? {
        ServerResponse::ServerInfo { name, server_id: Some(history), owner_public_key, .. } if owner_public_key.as_ref() == Some(&keypair.public_key()) => (name, history),
        ServerResponse::ServerInfo { .. } => return Err("only the owner can move the server".into()),
        other => return Err(format!("unexpected response: {other:?}")),
    };
    let from = crate::copies::folder(&server_id);
    let to = sm::server_data_dir(&name)?;
    let data_dir = to.to_string_lossy().to_string();
    let result = async {
        std::fs::copy(from.join("latest.db"), to.join("server.db")).map_err(|e| format!("could not copy the server (is the disk full?): {e}"))?;
        let own = sm::server_id(&data_dir)?;
        let link = crate::connection::build_relay_link(&crate::connection::RelayTarget { server_id: own.to_vec(), ..target.clone() }, "");
        let here = sm::serve_read_only(&to.join("server.db"), &to.join("files"), &to, &[], None)?;
        // It needs a moment to start.
        let mut tries = 0;
        loop {
            match connect_one(&here.address(), &keypair, None, None, Some(std::time::Duration::from_secs(2))).await {
                Ok(t) => { t.1.close(0u32.into(), b""); break; }
                Err(e) if tries >= 10 => return Err(format!("the copy did not start: {e}")),
                Err(_) => { tries += 1; tokio::time::sleep(std::time::Duration::from_millis(300)).await; }
            }
        }
        promote_at(&keypair, &server_id, &here.address(), history, vec![link]).await
    }.await; // the read-only server ends here: it was only needed for this
    if let Err(e) = result {
        // Nothing was promoted, so the folder made above holds nothing new.
        let _ = std::fs::remove_dir_all(&to);
        return Err(e);
    }
    let _moving = crate::copies::move_out(&server_id);
    let (files, there) = (from.join("files"), to.join("files"));
    if files.exists() {
        let _ = std::fs::remove_dir(&there); // the read-only server may have made an empty one
        if let Err(e) = when_released(|| std::fs::rename(&files, &there)).await { eprintln!("[promotion] the attachments stay in {}: {e}", from.display()); }
    }
    let template = "blank".to_string();
    change_server_entry(&server_id, |e| { e.keep_copy = false; e.local = Some(LocalServerConfig { data_dir: data_dir.clone(), template: template.clone() }); })?;
    let (info, child) = sm::spawn_server_with_data_dir(&name, &template, &data_dir, Some(target.relay_addrs()), None)?;
    procs.register(info, child);
    if !files.exists() {
        if let Err(e) = when_released(|| std::fs::remove_dir_all(&from)).await { eprintln!("[promotion] the old copy stays in {}: {e}", from.display()); }
    }
    if let Some(c) = state.servers.lock().unwrap().get(&server_id) {
        c.connection.close(0u32.into(), b"this computer is the host now");
    }
    Ok(())
}

/// Windows keeps the files of a program that just ended locked for a moment: try for up to 3 seconds.
async fn when_released(f: impl Fn() -> std::io::Result<()>) -> std::io::Result<()> {
    for _ in 0..15 {
        if f().is_ok() { return Ok(()); }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    f()
}

/// `Some(address)` when this server is currently reached through a backup address (a read-only saved
/// copy), `None` when through the host or not connected.
#[tauri::command]
pub fn get_connection_route(state: State<'_, Arc<AppState>>, server_id: String) -> Option<String> {
    state.servers.lock().unwrap().get(&server_id).and_then(|c| c.on_fallback.lock().unwrap().clone())
}

/// Disconnect from a specific server and remove it from the map.
#[tauri::command]
pub async fn disconnect_server(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<(), String> {
    let conn = {
        let mut servers = state.servers.lock().unwrap();
        servers.remove(&server_id)
    };
    if let Some(c) = conn {
        c.end(b"left");
    }
    remove_server_entry(&server_id);
    crate::account_backup::forget_server_id(&server_id);
    Ok(())
}

/// List all currently connected servers.
#[tauri::command]
pub fn list_servers(state: State<'_, Arc<AppState>>) -> Vec<ServerEntry> {
    let servers = state.servers.lock().unwrap();
    servers.iter().map(|(addr, conn)| ServerEntry {
        id: addr.clone(),
        name: conn.server_name.lock().unwrap().clone(),
        local: None,
        fallbacks: Vec::new(),
        host_term: None,
        keep_copy: false,
        copy_leave_to_return: false,
        copy_open: false,
        friends: Default::default(),
    }).collect()
}

/// Re-fetch server info for a connected server.
#[tauri::command]
pub async fn get_server_info(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<ConnectResult, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::GetServerInfo)
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::ServerInfo { name, member_count, channels, categories, roles, owner_public_key, server_id } => {
            Ok(ConnectResult { server_name: name, member_count, channels, categories, roles, owner_public_key, relayed: false, server_id, on_fallback: None })
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Re-fetch server info with per-channel classes (the v2 surface).
///
/// Mirrors [`get_server_info`] but sends `GetServerInfoV2`, so the returned
/// channel list carries each channel's [`ChannelInfoV2::class`]. Requires the
/// connection to have negotiated v2 (done automatically in `connect_server`
/// and `create_local_server`); before negotiation the server refuses with
/// `UPGRADE_REQUIRED`.
#[tauri::command]
pub async fn get_server_info_v2(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<ServerInfoV2Result, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::GetServerInfoV2)
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::ServerInfoV2 { name, member_count, channels, categories, roles, owner_public_key, server_id } => {
            Ok(ServerInfoV2Result { server_name: name, member_count, channels, categories, roles, owner_public_key, server_id })
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Send a chat message to a channel.
#[tauri::command]
pub async fn send_message(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
    content: String,
    reply_to: Option<u64>,
    attachment_ids: Vec<u64>,
) -> Result<SendMessageResult, String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::SendMessage {
            channel_id,
            content,
            reply_to,
            attachment_ids,
        },
    )
    .await
    .map_err(|e| e.to_string())?;

    match response {
        ServerResponse::MessageSent { id, timestamp } => Ok(SendMessageResult { id, timestamp }),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Fetch message history for a channel.
#[tauri::command]
pub async fn fetch_history(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
    before_id: Option<u64>,
    limit: Option<u32>,
) -> Result<Vec<MessageInfo>, String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::FetchHistory {
            channel_id,
            before_id,
            limit: limit.unwrap_or(50),
        },
    )
    .await
    .map_err(|e| e.to_string())?;

    match response {
        ServerResponse::History { messages } => Ok(messages),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Fetch message history for a channel, carrying sealed rows (the v2 surface).
///
/// Mirrors [`fetch_history`] but sends `FetchHistoryV2` and returns
/// [`MessageInfoV2`] rows (base message + `is_e2ee`/`sealed`/`event_hash`).
/// Requires the connection to have negotiated v2 (done automatically in
/// `connect_server` and `create_local_server`).
#[tauri::command]
pub async fn fetch_history_v2(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
    before_id: Option<u64>,
    limit: Option<u32>,
) -> Result<Vec<MessageInfoV2>, String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::FetchHistoryV2 {
            channel_id,
            before_id,
            limit: limit.unwrap_or(50),
        },
    )
    .await
    .map_err(|e| e.to_string())?;

    match response {
        ServerResponse::HistoryV2 { messages } => Ok(messages),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Subscribe to events for the given channel IDs.
#[tauri::command]
pub async fn subscribe_channels(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_ids: Vec<u64>,
) -> Result<(), String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::Subscribe { channel_ids })
        .await
        .map_err(|e| e.to_string())?;

    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Get all server members.
#[tauri::command]
pub async fn get_members(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<Vec<MemberInfo>, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::GetMembers)
        .await
        .map_err(|e| e.to_string())?;

    match response {
        ServerResponse::Members { members } => Ok(members),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Voice-channel presence (server roster). Distinct from the audio pipeline
// (`voice_join` etc.): these update who the server lists as present in a voice
// channel and broadcast MediaJoined/MediaLeft to all members. The frontend
// calls join_voice + get_voice_state alongside the audio engine on join.
// ---------------------------------------------------------------------------

/// Register presence in a voice channel's server-side roster.
#[tauri::command]
pub async fn join_voice(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::JoinChannelMedia { channel_id },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Remove presence from a voice channel's server-side roster.
#[tauri::command]
pub async fn leave_voice(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::LeaveChannelMedia { channel_id },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Fetch the current voice-channel roster (who is present).
#[tauri::command]
pub async fn get_voice_state(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
) -> Result<Vec<farder_protocol::server::VoiceMember>, String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::GetMediaState { channel_id },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::MediaStateResp { participants } => Ok(participants),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Add a reaction to a message.
#[tauri::command]
pub async fn add_reaction(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    message_id: u64,
    emoji: String,
    file_id: Option<u64>,
) -> Result<(), String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::AddReaction { message_id, emoji, file_id })
        .await
        .map_err(|e| e.to_string())?;

    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Remove a reaction from a message.
#[tauri::command]
pub async fn remove_reaction(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    message_id: u64,
    emoji: String,
    file_id: Option<u64>,
) -> Result<(), String> {
    let response =
        bridge::send_request(&state, &server_id, ServerRequest::RemoveReaction { message_id, emoji, file_id })
            .await
            .map_err(|e| e.to_string())?;

    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Create a thread from a message.
#[tauri::command]
pub async fn create_thread(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    message_id: u64,
    name: Option<String>,
) -> Result<(), String> {
    let response =
        bridge::send_request(&state, &server_id, ServerRequest::CreateThread { message_id, name })
            .await
            .map_err(|e| e.to_string())?;

    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// File upload commands
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadOutcome {
    pub file_id: u64,
    pub content_hash: String,
    pub declared_type: String,
    pub size: u64,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentCapInput {
    pub content_hash: String,
    pub declared_type: String,
    pub size: u64,
}

/// Open a native file picker dialog and return the selected file path.
#[tauri::command]
pub async fn pick_file() -> Result<Option<String>, String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let path = tauri::async_runtime::spawn_blocking(|| {
            rfd::FileDialog::new().pick_file()
        })
        .await
        .map_err(|e| e.to_string())?;
        Ok(path.map(|p| p.to_string_lossy().to_string()))
    }
    // Phones: the system file picker is a Tauri plugin that is not wired in yet.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    Err("choosing a file is not available on this platform yet".to_string())
}

/// A picture somebody chose or dropped for one of Farder's icons, as a `data:` address. Only pictures, and only small files.
#[tauri::command]
pub async fn read_icon_picture(path: String) -> Result<String, String> {
    const MOST: u64 = 10 * 1024 * 1024;
    let size = tokio::fs::metadata(&path).await.map_err(|_| "This file cannot be read.".to_string())?.len();
    if size > MOST {
        return Err("This picture is too big. Choose one below 10 MB.".to_string());
    }
    let data = tokio::fs::read(&path).await.map_err(|_| "This file cannot be read.".to_string())?;
    let url = image_data_url(&data);
    if !url.starts_with("data:image/") {
        return Err("This is not a picture Farder can use. Try a PNG, JPG, WEBP or GIF.".to_string());
    }
    Ok(url)
}

/// Upload a file via a new QUIC bi-stream and return the upload outcome (file_id + cap fields).
#[tauri::command]
pub async fn upload_file(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
    file_path: String,
) -> Result<UploadOutcome, String> {
    upload_file_internal_with_channel(&state, &server_id, channel_id, &file_path).await
}

/// Internal helper: upload a file to a server without a specific channel (channel_id = 0).
/// Used by book.rs to cache uploaded images per-server without going through the Tauri command layer.
pub(crate) async fn upload_file_internal(
    state: &AppState,
    server_id: &str,
    file_path: &str,
) -> Result<u64, String> {
    upload_file_internal_with_channel(state, server_id, 0, file_path)
        .await
        .map(|o| o.file_id)
}

/// Write the RelayStreamRole::Session marker on a file-transfer stream when the
/// connection is relayed (the server demuxes relay file streams by this token).
/// A no-op for direct connections.
pub(crate) async fn write_relay_session_marker(
    send: &mut quinn::SendStream,
    conn: &crate::state::ServerConnection,
) -> Result<(), String> {
    if conn.relayed {
        let role = farder_protocol::server::RelayStreamRole::Session {
            token: conn.session_token.clone(),
        };
        crate::connection::write_frame(
            send,
            &farder_protocol::codec::encode(&role).map_err(|e| e.to_string())?,
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Core upload logic shared by the Tauri command and the internal helper.
async fn upload_file_internal_with_channel(
    state: &AppState,
    server_id: &str,
    channel_id: u64,
    file_path: &str,
) -> Result<UploadOutcome, String> {
    // Read file from disk
    let data = std::fs::read(file_path).map_err(|e| e.to_string())?;
    let file_name = std::path::Path::new(file_path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());

    // One table, shared with the sealed path: a second copy drifts, and this one
    // already had (it matched the extension case-sensitively, so `PHOTO.PNG`
    // uploaded as octet-stream).
    let mime_type = mime_for_extension(&file_name);

    upload_bytes_with_channel(state, server_id, channel_id, data, file_name, mime_type).await
}

/// The network half of an upload, shared by the plaintext path above and the
/// SEALED path (sub-6 W1). Split out so a sealed upload streams the exact same
/// way — the server sees an upload it cannot tell apart, which is the point.
///
/// `data` is whatever gets stored: the file for a plaintext channel, the
/// ciphertext for a sealed one. The hash is computed over `data`, so for a
/// sealed upload it hashes the CIPHERTEXT, exactly as the cap must.
pub(crate) async fn upload_bytes_with_channel(
    state: &AppState,
    server_id: &str,
    channel_id: u64,
    data: Vec<u8>,
    file_name: String,
    mime_type: String,
) -> Result<UploadOutcome, String> {
    use sha2::{Digest, Sha256};

    if let Some(why) = state.get_server(server_id)?.only_reads() { return Err(why); }
    let hash = format!("{:x}", Sha256::digest(&data));

    // Open a new bi-stream on the existing connection
    let conn = state.get_server(server_id).map_err(|e| e.to_string())?;
    let quic_conn = conn.connection.clone();
    let (mut send, mut recv) = quic_conn.open_bi().await.map_err(|e| e.to_string())?;

    // Relayed connections demux file streams by a Session role marker.
    write_relay_session_marker(&mut send, &conn).await?;

    // Capture size before moving data into the request.
    let size = data.len() as u64;

    // Send UploadRequest
    let req = farder_protocol::server::UploadRequest {
        channel_id,
        file_name,
        file_size: size,
        hash: hash.clone(),
        mime_type: mime_type.clone(),
        width: None,
        height: None,
        duration_secs: None,
    };
    let req_bytes = farder_protocol::codec::encode(&req).map_err(|e| e.to_string())?;
    crate::connection::write_frame(&mut send, &req_bytes)
        .await
        .map_err(|e| e.to_string())?;

    // Read response
    let resp_bytes = crate::connection::read_frame(&mut recv)
        .await
        .map_err(|e| e.to_string())?;
    let resp: farder_protocol::server::UploadResponse =
        farder_protocol::codec::decode(&resp_bytes).map_err(|e| e.to_string())?;

    match resp {
        farder_protocol::server::UploadResponse::Ready => {
            // Send file bytes
            send.write_all(&data).await.map_err(|e| e.to_string())?;
            send.finish().map_err(|e| e.to_string())?;

            // Read Complete response
            let resp2_bytes = crate::connection::read_frame(&mut recv)
                .await
                .map_err(|e| e.to_string())?;
            let resp2: farder_protocol::server::UploadResponse =
                farder_protocol::codec::decode(&resp2_bytes).map_err(|e| e.to_string())?;
            match resp2 {
                farder_protocol::server::UploadResponse::Complete { file_id } => Ok(UploadOutcome {
                    file_id,
                    content_hash: hash.clone(),
                    declared_type: mime_type.clone(),
                    size,
                }),
                farder_protocol::server::UploadResponse::Error { reason } => Err(reason),
                _ => Err("unexpected upload response".to_string()),
            }
        }
        farder_protocol::server::UploadResponse::Complete { file_id } => Ok(UploadOutcome {
            file_id,
            content_hash: hash.clone(),
            declared_type: mime_type.clone(),
            size,
        }), // dedup
        farder_protocol::server::UploadResponse::Error { reason } => Err(reason),
    }
}

// ---------------------------------------------------------------------------
// File download commands
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
pub struct DownloadResult {
    pub data_url: Option<String>,
    pub file_name: String,
    pub mime_type: String,
    pub saved_path: Option<String>,
}

/// Download a file by file_id. Returns a base64 data URL for images, or saves to disk for other types.
#[tauri::command]
pub async fn download_file(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    file_id: u64,
) -> Result<DownloadResult, String> {
    download_file_internal(&state, &server_id, file_id).await
}

/// Fetch one file's raw bytes. For a sealed attachment these are the
/// CIPHERTEXT — the server's `file_name`/`mime_type` describe the blob and are
/// deliberately uninformative, so the sealed path ignores them entirely and uses
/// the real values from inside the message ciphertext instead.
pub(crate) async fn download_bytes_internal(
    state: &AppState,
    server_id: &str,
    file_id: u64,
) -> Result<Vec<u8>, String> {
    match download_file_raw(state, server_id, file_id).await? {
        (data, _name, _mime) => Ok(data),
    }
}

pub(crate) async fn download_file_internal(
    state: &AppState,
    server_id: &str,
    file_id: u64,
) -> Result<DownloadResult, String> {
    let (data, file_name, mime_type) = download_file_raw(state, server_id, file_id).await?;

    // Images and audio render inline in the chat, so return their bytes as a
    // base64 data URL; everything else saves to disk.
    let inline = mime_type.starts_with("image/") || mime_type.starts_with("audio/");
    if inline {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
        let data_url = format!("data:{};base64,{}", mime_type, b64);
        Ok(DownloadResult { data_url: Some(data_url), file_name, mime_type, saved_path: None })
    } else {
        let save_path = crate::downloads::save(&file_name, &data)?;
        Ok(DownloadResult { data_url: None, file_name, mime_type, saved_path: Some(save_path.to_string_lossy().to_string()) })
    }
}

async fn download_file_raw(
    state: &AppState,
    server_id: &str,
    file_id: u64,
) -> Result<(Vec<u8>, String, String), String> {
    let conn = state.get_server(server_id).map_err(|e| e.to_string())?;
    let quic_conn = conn.connection.clone();
    let (mut send, mut recv) = quic_conn.open_bi().await.map_err(|e| e.to_string())?;

    // Relayed connections demux file streams by a Session role marker.
    write_relay_session_marker(&mut send, &conn).await?;

    // Send DownloadRequest
    let req = farder_protocol::server::DownloadRequest { file_id };
    let req_bytes = farder_protocol::codec::encode(&req).map_err(|e| e.to_string())?;
    crate::connection::write_frame(&mut send, &req_bytes).await.map_err(|e| e.to_string())?;

    // Read response
    let resp_bytes = crate::connection::read_frame(&mut recv).await.map_err(|e| e.to_string())?;
    let resp: farder_protocol::server::DownloadResponse =
        farder_protocol::codec::decode(&resp_bytes).map_err(|e| e.to_string())?;

    match resp {
        farder_protocol::server::DownloadResponse::Start { file_name, file_size, hash: _, mime_type } => {
            // Read all bytes
            let mut data = Vec::with_capacity(file_size as usize);
            let mut remaining = file_size;
            while remaining > 0 {
                let mut buf = vec![0u8; std::cmp::min(remaining as usize, 65536)];
                match recv.read(&mut buf).await {
                    Ok(Some(n)) if n > 0 => {
                        data.extend_from_slice(&buf[..n]);
                        remaining -= n as u64;
                    }
                    _ => break,
                }
            }

            Ok((data, file_name, mime_type))
        }
        farder_protocol::server::DownloadResponse::Error { reason } => Err(reason),
    }
}

// ---------------------------------------------------------------------------
// URL fetch proxy command
// ---------------------------------------------------------------------------

/// Ask the server to fetch a URL and store it as an attachment, returning the file_id.
#[tauri::command]
pub async fn fetch_url(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    url: String,
    channel_id: u64,
) -> Result<u64, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::FetchUrl { url, channel_id })
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::UrlFetched { file_id } => Ok(file_id),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Admin commands
// ---------------------------------------------------------------------------

fn needs_version(state: &AppState, server_id: &str, version: u32) -> Result<(), String> {
    if state.get_server(server_id)?.server_version.load(std::sync::atomic::Ordering::Relaxed) < version {
        return Err("this server is older than the app and has to be updated first".into());
    }
    Ok(())
}

/// What to search for besides words. `since` and `until` are seconds.
#[derive(serde::Deserialize)]
pub struct SearchFilterArg {
    author: Option<String>,
    since: Option<u64>,
    until: Option<u64>,
    #[serde(default)]
    files: bool,
}

/// Search messages by full-text query.
#[tauri::command]
pub async fn search_messages(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    query: String,
    channel_id: Option<u64>,
    limit: Option<u32>,
    filter: Option<SearchFilterArg>,
) -> Result<Vec<MessageInfo>, String> {
    let limit = limit.unwrap_or(20);
    let request = match filter {
        None => ServerRequest::Search { query, channel_id, limit },
        Some(f) => {
            needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_SEARCH_FILTERS)?;
            let author = f.author.as_deref().map(parse_public_key).transpose()?;
            ServerRequest::SearchFor { query, channel_id, limit, filter: farder_protocol::server::SearchFilter { author, since: f.since, until: f.until, files: f.files } }
        }
    };
    let response = bridge::send_request(&state, &server_id, request)
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::SearchResults { messages } => Ok(messages),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// Create a new channel on the server.
#[tauri::command]
pub async fn create_channel(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    name: String,
    channel_type: String,
    category_id: Option<u64>,
) -> Result<(), String> {
    use farder_protocol::server::ChannelType;
    let ch_type = match channel_type.as_str() {
        "Announcement" => ChannelType::Announcement,
        "Voice" => ChannelType::Voice,
        _ => ChannelType::Text,
    };
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::CreateChannel { name, channel_type: ch_type, category_id, position: None },
    )
    .await
    .map_err(|e| e.to_string())?;

    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Create a new category on the server.
#[tauri::command]
pub async fn create_category(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    name: String,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::CreateCategory { name, position: None },
    )
    .await
    .map_err(|e| e.to_string())?;

    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Deleted channels that can still come back. Empty from a server that keeps none for this.
#[tauri::command]
pub async fn get_deleted_channels(state: State<'_, Arc<AppState>>, server_id: String) -> Result<Vec<farder_protocol::server::DeletedChannel>, String> {
    if needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_TRASH).is_err() { return Ok(vec![]); }
    match bridge::send_request(&state, &server_id, ServerRequest::GetDeletedChannels).await.map_err(|e| e.to_string())? {
        ServerResponse::DeletedChannels { channels } => Ok(channels),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {other:?}")),
    }
}

/// Bring a deleted channel back, or (`erase`) have it erased now.
#[tauri::command]
pub async fn settle_deleted_channel(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64, erase: bool) -> Result<(), String> {
    needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_TRASH)?;
    let ask = if erase { ServerRequest::EraseChannel { channel_id } } else { ServerRequest::RestoreChannel { channel_id } };
    match bridge::send_request(&state, &server_id, ask).await.map_err(|e| e.to_string())? {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {other:?}")),
    }
}

/// Delete a channel on the server.
#[tauri::command]
pub async fn delete_channel(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::DeleteChannel { channel_id },
    ).await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Delete a category on the server.
#[tauri::command]
pub async fn delete_category(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    category_id: u64,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::DeleteCategory { category_id },
    ).await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Update channel settings.
#[tauri::command]
pub async fn update_channel(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
    name: Option<String>,
    topic: Option<String>,
    nsfw: Option<bool>,
    slow_mode_secs: Option<u32>,
    category_id: Option<u64>,
    set_category: Option<bool>,
    position: Option<u32>,
) -> Result<(), String> {
    // Convert flat params to Option<Option<u64>>:
    // set_category=true + category_id=Some(x) → Some(Some(x)) (move to category)
    // set_category=true + category_id=None → Some(None) (uncategorize)
    // set_category=None/false → None (don't change)
    let cat = if set_category.unwrap_or(false) {
        Some(category_id)
    } else {
        None
    };
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::UpdateChannel {
            channel_id,
            name,
            topic,
            nsfw,
            slow_mode_secs,
            retention_secs: None,
            category_id: cat,
            position,
        },
    ).await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// Update category settings.
#[tauri::command]
pub async fn update_category(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    category_id: u64,
    name: Option<String>,
    position: Option<u32>,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::UpdateCategory {
            category_id,
            name,
            position,
        },
    ).await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

fn needs_safety(state: &Arc<AppState>, server_id: &str) -> Result<(), String> {
    let version = state.get_server(server_id)?.server_version.load(std::sync::atomic::Ordering::Relaxed);
    if version < farder_protocol::server::MIN_VERSION_FOR_SAFETY { return Err("this server is older than the app and has to be updated first".into()); }
    Ok(())
}

/// Take a message out of sight without deleting it, or put it back.
#[tauri::command]
pub async fn set_message_hidden(state: State<'_, Arc<AppState>>, server_id: String, message_id: u64, hidden: bool) -> Result<(), String> {
    needs_safety(&state, &server_id)?;
    match bridge::send_request(&state, &server_id, ServerRequest::SetMessageHidden { message_id, hidden }).await.map_err(|e| e.to_string())? {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {other:?}")),
    }
}

/// What moderators hid on this server, newest first.
#[tauri::command]
pub async fn list_hidden_messages(state: State<'_, Arc<AppState>>, server_id: String) -> Result<Vec<farder_protocol::server::HiddenMessage>, String> {
    needs_safety(&state, &server_id)?;
    match bridge::send_request(&state, &server_id, ServerRequest::ListHiddenMessages).await.map_err(|e| e.to_string())? {
        ServerResponse::HiddenMessages { messages } => Ok(messages),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {other:?}")),
    }
}

async fn word_filter(state: &Arc<AppState>, server_id: &str, request: ServerRequest) -> Result<farder_protocol::server::WordFilter, String> {
    needs_safety(state, server_id)?;
    match bridge::send_request(state, server_id, request).await.map_err(|e| e.to_string())? {
        ServerResponse::WordFilter { filter } => Ok(filter),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {other:?}")),
    }
}

/// What this server does not let its members write.
#[tauri::command]
pub async fn get_word_filter(state: State<'_, Arc<AppState>>, server_id: String) -> Result<farder_protocol::server::WordFilter, String> {
    word_filter(&state, &server_id, ServerRequest::GetWordFilter).await
}

/// Replaces it; answers with how it is stored.
#[tauri::command]
pub async fn set_word_filter(state: State<'_, Arc<AppState>>, server_id: String, filter: farder_protocol::server::WordFilter) -> Result<farder_protocol::server::WordFilter, String> {
    word_filter(&state, &server_id, ServerRequest::SetWordFilter { filter }).await
}

async fn helpers_request(state: &Arc<AppState>, server_id: &str, request: ServerRequest) -> Result<ServerResponse, String> {
    needs_version(state, server_id, farder_protocol::server::MIN_VERSION_FOR_HELPERS)?;
    match bridge::send_request(state, server_id, request).await.map_err(|e| e.to_string())? {
        ServerResponse::Error { reason } => Err(reason),
        other => Ok(other),
    }
}

/// What the server does by itself, as set in Server Settings.
#[tauri::command]
pub async fn get_helpers(state: State<'_, Arc<AppState>>, server_id: String) -> Result<farder_protocol::server::Helpers, String> {
    match helpers_request(&state, &server_id, ServerRequest::GetHelpers).await? { ServerResponse::Helpers { helpers } => Ok(helpers), other => Err(format!("unexpected: {other:?}")) }
}

/// Changes one helper; answers with all of them as they are stored.
#[tauri::command]
pub async fn set_helper(state: State<'_, Arc<AppState>>, server_id: String, change: farder_protocol::server::HelperChange) -> Result<farder_protocol::server::Helpers, String> {
    if matches!(change, farder_protocol::server::HelperChange::Crowd { .. } | farder_protocol::server::HelperChange::Door { .. }) { needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_CROWD)?; }
    if matches!(change, farder_protocol::server::HelperChange::Levels(_) | farder_protocol::server::HelperChange::LevelsStartOver) { needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_LEVELS)?; }
    if matches!(change, farder_protocol::server::HelperChange::Check(_)) { needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_CHECK)?; }
    if matches!(change, farder_protocol::server::HelperChange::Games { .. }) { needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_GAMES)?; }
    if matches!(change, farder_protocol::server::HelperChange::Counting { .. }) { needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_COUNTING)?; }
    if matches!(change, farder_protocol::server::HelperChange::Misuse { .. }) { needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_MISUSE)?; }
    if matches!(change, farder_protocol::server::HelperChange::MessageLog { .. }) { needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_PLANS)?; }
    match helpers_request(&state, &server_id, ServerRequest::SetHelper { change }).await? { ServerResponse::Helpers { helpers } => Ok(helpers), other => Err(format!("unexpected: {other:?}")) }
}

async fn check_request(state: &Arc<AppState>, server_id: &str, request: ServerRequest) -> Result<farder_protocol::server::CheckInfo, String> {
    match helpers_request(state, server_id, request).await? { ServerResponse::Check { check } => Ok(check), other => Err(format!("unexpected: {other:?}")) }
}

/// Whether I have to pass a check on this server before I can write. A server that is too old for it asks nothing.
#[tauri::command]
pub async fn get_check(state: State<'_, Arc<AppState>>, server_id: String) -> Result<farder_protocol::server::CheckInfo, String> {
    if needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_CHECK).is_err() { return Ok(Default::default()); }
    check_request(&state, &server_id, ServerRequest::GetCheck).await
}

/// My answer to it.
#[tauri::command]
pub async fn pass_check(state: State<'_, Arc<AppState>>, server_id: String, answer: String) -> Result<farder_protocol::server::CheckInfo, String> {
    check_request(&state, &server_id, ServerRequest::PassCheck { answer }).await
}

/// The list of levels and the place of one person (`"vk_..."`; None: oneself). As if they were off on a server that is too old for them.
#[tauri::command]
pub async fn get_levels(state: State<'_, Arc<AppState>>, server_id: String, about: Option<String>) -> Result<farder_protocol::server::Levels, String> {
    if needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_LEVELS).is_err() { return Ok(Default::default()); }
    let about = about.map(|a| parse_public_key(&a)).transpose()?;
    match helpers_request(&state, &server_id, ServerRequest::GetLevels { about }).await? { ServerResponse::Levels { levels } => Ok(levels), other => Err(format!("unexpected: {other:?}")) }
}

/// How busy a server was in the last `days` days, by the caller's own days. Needs MANAGE_SERVER.
#[tauri::command]
pub async fn get_statistics(state: State<'_, Arc<AppState>>, server_id: String, days: u32, ahead: i32) -> Result<farder_protocol::server::Statistics, String> {
    needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_STATISTICS)?;
    match helpers_request(&state, &server_id, ServerRequest::GetStatistics { days, ahead }).await? { ServerResponse::Statistics { statistics } => Ok(statistics), other => Err(format!("unexpected: {other:?}")) }
}

/// I do not want to be counted (what was counted is erased), or I do again.
#[tauri::command]
pub async fn hide_my_level(state: State<'_, Arc<AppState>>, server_id: String, hidden: bool) -> Result<(), String> {
    needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_LEVELS)?;
    helpers_request(&state, &server_id, ServerRequest::HideMyLevel { hidden }).await.map(|_| ())
}

/// What a server asks of somebody who waits to be let in, and what we have answered (empty: nothing yet).
#[tauri::command]
pub async fn get_join_questions(state: State<'_, Arc<AppState>>, server_id: String) -> Result<serde_json::Value, String> {
    match helpers_request(&state, &server_id, ServerRequest::GetJoinQuestions).await? {
        ServerResponse::JoinQuestions { ask, answered } => Ok(serde_json::json!({ "text": ask.text, "questions": ask.questions, "answered": answered })),
        other => Err(format!("unexpected: {other:?}")),
    }
}

/// Our answers, one for each question.
#[tauri::command]
pub async fn answer_join_questions(state: State<'_, Arc<AppState>>, server_id: String, answers: Vec<String>) -> Result<(), String> {
    match helpers_request(&state, &server_id, ServerRequest::AnswerJoinQuestions { answers }).await? { ServerResponse::Ok => Ok(()), other => Err(format!("unexpected: {other:?}")) }
}

/// What the people who wait have answered.
#[tauri::command]
pub async fn get_join_answers(state: State<'_, Arc<AppState>>, server_id: String) -> Result<Vec<farder_protocol::server::JoinAnswer>, String> {
    match helpers_request(&state, &server_id, ServerRequest::GetJoinAnswers).await? { ServerResponse::JoinAnswers { people } => Ok(people), other => Err(format!("unexpected: {other:?}")) }
}

/// A card as the app sees it: what everybody sees, and what is only for this person.
#[derive(serde::Serialize)]
pub struct CardAnswer { card: farder_protocol::server::CardInfo, mine: Vec<u64>, said: Option<String>, go_to: Option<u64> }

async fn card_request(state: &Arc<AppState>, server_id: &str, request: ServerRequest) -> Result<CardAnswer, String> {
    match helpers_request(state, server_id, request).await? {
        ServerResponse::Card { card, mine, said, go_to } => Ok(CardAnswer { card, mine, said, go_to }),
        other => Err(format!("unexpected: {other:?}")),
    }
}

/// A card with buttons that the server posted.
#[tauri::command]
pub async fn get_card(state: State<'_, Arc<AppState>>, server_id: String, card_id: i64) -> Result<CardAnswer, String> {
    card_request(&state, &server_id, ServerRequest::GetCard { card_id }).await
}

/// Presses one of its buttons.
#[tauri::command]
pub async fn press_card(state: State<'_, Arc<AppState>>, server_id: String, card_id: i64, button: u64, answers: Vec<String>) -> Result<CardAnswer, String> {
    card_request(&state, &server_id, ServerRequest::PressCard { card_id, button, answers }).await
}

/// Posts a card that members press buttons on: a menu of roles, a suggestion box, a ticket desk. With `card_id` it changes a menu.
#[tauri::command]
pub async fn post_card(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64, card: farder_protocol::server::NewCard, card_id: Option<i64>) -> Result<CardAnswer, String> {
    card_request(&state, &server_id, ServerRequest::PostCard { channel_id, card, card_id }).await
}

async fn plans_request(state: &Arc<AppState>, server_id: &str, request: ServerRequest) -> Result<ServerResponse, String> {
    needs_version(state, server_id, farder_protocol::server::MIN_VERSION_FOR_PLANS)?;
    helpers_request(state, server_id, request).await
}

async fn plans(state: &Arc<AppState>, server_id: &str, request: ServerRequest) -> Result<Vec<farder_protocol::server::PlanInfo>, String> {
    match plans_request(state, server_id, request).await? { ServerResponse::Plans { plans } => Ok(plans), other => Err(format!("unexpected: {other:?}")) }
}

/// Something the server does at each of `times` (seconds).
#[tauri::command]
pub async fn make_plan(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64, what: farder_protocol::server::PlanWhat, every: farder_protocol::server::Every, times: Vec<u64>) -> Result<Vec<farder_protocol::server::PlanInfo>, String> {
    plans(&state, &server_id, ServerRequest::MakePlan { channel_id, what, every, times }).await
}

/// What repeats: our own, and what we may stop as somebody who manages the server.
#[tauri::command]
pub async fn list_plans(state: State<'_, Arc<AppState>>, server_id: String) -> Result<Vec<farder_protocol::server::PlanInfo>, String> {
    plans(&state, &server_id, ServerRequest::ListPlans).await
}

#[tauri::command]
pub async fn stop_plan(state: State<'_, Arc<AppState>>, server_id: String, id: i64) -> Result<Vec<farder_protocol::server::PlanInfo>, String> {
    plans(&state, &server_id, ServerRequest::StopPlan { id }).await
}

#[derive(serde::Serialize)]
pub struct Follows { follows: Vec<farder_protocol::server::FollowInfo>, twitch_ready: bool }

async fn follows(state: &Arc<AppState>, server_id: &str, request: ServerRequest) -> Result<Follows, String> {
    needs_version(state, server_id, farder_protocol::server::MIN_VERSION_FOR_FOLLOWS)?;
    match helpers_request(state, server_id, request).await? { ServerResponse::Follows { follows, twitch_ready } => Ok(Follows { follows, twitch_ready }), other => Err(format!("unexpected: {other:?}")) }
}

async fn forum_request(state: &Arc<AppState>, server_id: &str, request: ServerRequest) -> Result<ServerResponse, String> {
    needs_version(state, server_id, farder_protocol::server::MIN_VERSION_FOR_FORUMS)?;
    helpers_request(state, server_id, request).await
}

/// Which channels are forums. A server from before there were any has none.
#[tauri::command]
pub async fn list_forums(state: State<'_, Arc<AppState>>, server_id: String) -> Result<Vec<u64>, String> {
    if needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_FORUMS).is_err() { return Ok(Vec::new()); }
    match forum_request(&state, &server_id, ServerRequest::ListForums).await? { ServerResponse::Forums { channels } => Ok(channels), other => Err(format!("unexpected: {other:?}")) }
}

#[tauri::command]
pub async fn create_forum(state: State<'_, Arc<AppState>>, server_id: String, name: String, category_id: Option<u64>) -> Result<(), String> {
    forum_request(&state, &server_id, ServerRequest::CreateForum { name, category_id }).await.map(|_| ())
}

/// Makes a forum of a text channel, or an ordinary channel again.
#[tauri::command]
pub async fn set_forum(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64, on: bool) -> Result<(), String> {
    forum_request(&state, &server_id, ServerRequest::SetForum { channel_id, on }).await.map(|_| ())
}

/// The posts of a forum: pinned ones first, then where somebody wrote last, or the newest.
#[tauri::command]
pub async fn list_posts(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64, newest: bool, skip: u32, limit: u32, label: Option<i64>) -> Result<Vec<farder_protocol::server::PostInfo>, String> {
    match forum_request(&state, &server_id, ServerRequest::ListPosts { channel_id, newest, skip, limit, label }).await? { ServerResponse::Posts { posts } => Ok(posts), other => Err(format!("unexpected: {other:?}")) }
}

/// Ends a post, or opens it again. `thread_id`: where its answers are.
#[tauri::command]
pub async fn set_post_closed(state: State<'_, Arc<AppState>>, server_id: String, thread_id: u64, closed: bool) -> Result<(), String> {
    forum_request(&state, &server_id, ServerRequest::SetPostClosed { thread_id, closed }).await.map(|_| ())
}

/// The labels of a forum and who may start posts. A server from before there were any has none, and everybody may.
#[tauri::command]
pub async fn get_forum(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64) -> Result<farder_protocol::server::ForumInfo, String> {
    if needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_POST_LABELS).is_err() { return Ok(Default::default()); }
    match forum_request(&state, &server_id, ServerRequest::GetForum { channel_id }).await? { ServerResponse::Forum { forum } => Ok(forum), other => Err(format!("unexpected: {other:?}")) }
}

/// One post as the list shows it. None on a server from before there were labels, and when it is gone.
#[tauri::command]
pub async fn get_post(state: State<'_, Arc<AppState>>, server_id: String, thread_id: u64) -> Result<Option<farder_protocol::server::PostInfo>, String> {
    if needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_POST_LABELS).is_err() { return Ok(None); }
    match forum_request(&state, &server_id, ServerRequest::GetPost { thread_id }).await? { ServerResponse::Posts { posts } => Ok(posts.into_iter().next()), other => Err(format!("unexpected: {other:?}")) }
}

/// A label with id 0 is new; one that is left out goes, from the posts too.
#[tauri::command]
pub async fn change_forum(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64, forum: farder_protocol::server::ForumInfo) -> Result<farder_protocol::server::ForumInfo, String> {
    needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_POST_LABELS)?;
    match forum_request(&state, &server_id, ServerRequest::ChangeForum { channel_id, forum }).await? { ServerResponse::Forum { forum } => Ok(forum), other => Err(format!("unexpected: {other:?}")) }
}

#[tauri::command]
pub async fn label_post(state: State<'_, Arc<AppState>>, server_id: String, message_id: u64, labels: Vec<i64>) -> Result<(), String> {
    needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_POST_LABELS)?;
    forum_request(&state, &server_id, ServerRequest::LabelPost { message_id, labels }).await.map(|_| ())
}

/// Hear of new answers in a post, or not. `thread_id`: where its answers are.
#[tauri::command]
pub async fn follow_post(state: State<'_, Arc<AppState>>, server_id: String, thread_id: u64, on: bool) -> Result<(), String> {
    needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_POST_LABELS)?;
    forum_request(&state, &server_id, ServerRequest::FollowPost { thread_id, on }).await.map(|_| ())
}

async fn setup_request(state: &Arc<AppState>, server_id: &str, request: ServerRequest) -> Result<ServerResponse, String> {
    needs_version(state, server_id, farder_protocol::server::MIN_VERSION_FOR_SETUP)?;
    helpers_request(state, server_id, request).await
}

/// The roles, channels and rights of a server we own, as text.
#[tauri::command]
pub async fn get_setup(state: State<'_, Arc<AppState>>, server_id: String) -> Result<String, String> {
    match setup_request(&state, &server_id, ServerRequest::GetSetup).await? { ServerResponse::Setup { setup } => Ok(setup), other => Err(format!("unexpected: {other:?}")) }
}

/// The same into a file the person picks. `false`: they changed their mind.
#[tauri::command]
pub async fn save_setup(state: State<'_, Arc<AppState>>, server_id: String) -> Result<bool, String> {
    let ServerResponse::Setup { setup } = setup_request(&state, &server_id, ServerRequest::GetSetup).await? else { return Err("unexpected answer".into()) };
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let path = tauri::async_runtime::spawn_blocking(|| rfd::FileDialog::new().set_file_name("server-setup.json").add_filter("Server setup", &["json"]).save_file()).await.map_err(|e| e.to_string())?;
        let Some(path) = path else { return Ok(false) };
        std::fs::write(&path, setup).map_err(|e| e.to_string())?;
        Ok(true)
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    { let _ = setup; Err("saving a file is not available on this device yet".into()) }
}

/// Adds what a setup has and the server has not. `look`: only say what would happen.
#[tauri::command]
pub async fn add_setup(state: State<'_, Arc<AppState>>, server_id: String, setup: String, everybody: bool, look: bool) -> Result<farder_protocol::server::AddedSetup, String> {
    match setup_request(&state, &server_id, ServerRequest::AddSetup { setup, everybody, look }).await? { ServerResponse::SetupAdded { added } => Ok(added), other => Err(format!("unexpected: {other:?}")) }
}

async fn rules(state: &Arc<AppState>, server_id: &str, request: ServerRequest) -> Result<Vec<farder_protocol::server::RuleInfo>, String> {
    needs_version(state, server_id, farder_protocol::server::MIN_VERSION_FOR_RULES)?;
    match helpers_request(state, server_id, request).await? { ServerResponse::Rules { rules } => Ok(rules), other => Err(format!("unexpected: {other:?}")) }
}

/// The rules of a server: when this happens, do that. Each of these four answers with how they are now.
#[tauri::command]
pub async fn list_rules(state: State<'_, Arc<AppState>>, server_id: String) -> Result<Vec<farder_protocol::server::RuleInfo>, String> { rules(&state, &server_id, ServerRequest::ListRules).await }

/// Makes a rule, or (`id`) puts this one in its place.
#[tauri::command]
pub async fn save_rule(state: State<'_, Arc<AppState>>, server_id: String, id: Option<i64>, rule: farder_protocol::server::Rule) -> Result<Vec<farder_protocol::server::RuleInfo>, String> { rules(&state, &server_id, ServerRequest::SaveRule { id, rule }).await }

#[tauri::command]
pub async fn switch_rule(state: State<'_, Arc<AppState>>, server_id: String, id: i64, on: bool) -> Result<Vec<farder_protocol::server::RuleInfo>, String> { rules(&state, &server_id, ServerRequest::SwitchRule { id, on }).await }

#[tauri::command]
pub async fn remove_rule(state: State<'_, Arc<AppState>>, server_id: String, id: i64) -> Result<Vec<farder_protocol::server::RuleInfo>, String> { rules(&state, &server_id, ServerRequest::RemoveRule { id }).await }

/// Which channels of YouTube and Twitch the server watches.
#[tauri::command]
pub async fn list_follows(state: State<'_, Arc<AppState>>, server_id: String) -> Result<Follows, String> { follows(&state, &server_id, ServerRequest::ListFollows).await }

#[tauri::command]
pub async fn add_follow(state: State<'_, Arc<AppState>>, server_id: String, follow: farder_protocol::server::NewFollow) -> Result<Follows, String> { follows(&state, &server_id, ServerRequest::AddFollow { follow }).await }

#[tauri::command]
pub async fn remove_follow(state: State<'_, Arc<AppState>>, server_id: String, id: i64) -> Result<Follows, String> { follows(&state, &server_id, ServerRequest::RemoveFollow { id }).await }

/// The server's own key for Twitch. Two empty ones take it away.
#[tauri::command]
pub async fn set_twitch_key(state: State<'_, Arc<AppState>>, server_id: String, client_id: String, secret: String) -> Result<Follows, String> {
    follows(&state, &server_id, ServerRequest::SetTwitchKey { client_id, secret: farder_protocol::server::Secret(secret) }).await
}

#[derive(serde::Serialize)]
pub struct MessageLogPage { days: u32, entries: Vec<farder_protocol::server::LoggedMessage> }

/// Edited and deleted messages, for moderators.
#[tauri::command]
pub async fn get_message_log(state: State<'_, Arc<AppState>>, server_id: String, before: Option<i64>) -> Result<MessageLogPage, String> {
    match plans_request(&state, &server_id, ServerRequest::GetMessageLog { before }).await? { ServerResponse::MessageLog { days, entries } => Ok(MessageLogPage { days, entries }), other => Err(format!("unexpected: {other:?}")) }
}

/// For how many days this server keeps edited and deleted messages. 0: it does not, or is too old to.
#[tauri::command]
pub async fn get_kept_days(state: State<'_, Arc<AppState>>, server_id: String) -> Result<u32, String> {
    if needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_PLANS).is_err() { return Ok(0); }
    match plans_request(&state, &server_id, ServerRequest::GetKept).await? { ServerResponse::Kept { message_log_days } => Ok(message_log_days), other => Err(format!("unexpected: {other:?}")) }
}

/// The tickets we are in.
#[tauri::command]
pub async fn list_tickets(state: State<'_, Arc<AppState>>, server_id: String) -> Result<Vec<farder_protocol::server::TicketInfo>, String> {
    match helpers_request(&state, &server_id, ServerRequest::ListTickets).await? { ServerResponse::Tickets { tickets } => Ok(tickets), other => Err(format!("unexpected: {other:?}")) }
}

/// Closes a ticket, or opens it again.
#[tauri::command]
pub async fn set_ticket(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64, open: bool) -> Result<(), String> {
    match helpers_request(&state, &server_id, ServerRequest::SetTicket { channel_id, open }).await? { ServerResponse::Ok => Ok(()), other => Err(format!("unexpected: {other:?}")) }
}

/// What each role may or may not do in a channel, apart from the server's own rules.
#[tauri::command]
pub async fn get_channel_overrides(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64) -> Result<Vec<farder_protocol::server::OverrideInfo>, String> {
    if state.get_server(&server_id)?.server_version.load(std::sync::atomic::Ordering::Relaxed) < farder_protocol::server::MIN_VERSION_FOR_CHANNEL_RULES {
        return Err("this server is older than the app and has to be updated first".into());
    }
    match bridge::send_request(&state, &server_id, ServerRequest::GetChannelOverrides { channel_id }).await.map_err(|e| e.to_string())? {
        ServerResponse::ChannelOverrides { overrides } => Ok(overrides),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {other:?}")),
    }
}

/// Set per-role permission override for a channel.
#[tauri::command]
pub async fn set_channel_override(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
    role_id: u64,
    allow: u64,
    deny: u64,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::SetChannelOverride { channel_id, role_id, allow, deny },
    ).await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Account deletion commands
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
pub struct DeletionStatusResult {
    pub pending: bool,
    pub requested_at: Option<u64>,
    pub expires_at: Option<u64>,
}

#[tauri::command]
pub async fn request_deletion(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<(), String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::RequestDeletion)
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn cancel_deletion(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<(), String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::CancelDeletion)
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn get_deletion_status(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<DeletionStatusResult, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::GetDeletionStatus)
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::DeletionStatusResp { status } => Ok(DeletionStatusResult {
            pending: status.pending,
            requested_at: status.requested_at,
            expires_at: status.expires_at,
        }),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Favorites commands
// ---------------------------------------------------------------------------

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct FavoriteEntry {
    pub id: String,
    pub file_name: String,
    pub mime_type: String,
    pub data_url: String,
    pub source_server: String,
    pub original_url: Option<String>,
    pub favorited_at: u64,
}

fn favorites_dir() -> std::path::PathBuf {
    let dir = farder_data_dir().join("favorites");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn favorites_index_path() -> std::path::PathBuf {
    farder_data_dir().join("favorites.json")
}

fn load_favorites_index() -> Vec<FavoriteEntry> {
    let path = favorites_index_path();
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_favorites_index(entries: &[FavoriteEntry]) -> Result<(), String> {
    let path = favorites_index_path();
    let json = serde_json::to_string_pretty(entries).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn add_favorite(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    file_id: u64,
    original_url: Option<String>,
) -> Result<FavoriteEntry, String> {
    use sha2::Digest;

    let conn = state.get_server(&server_id).map_err(|e| e.to_string())?;
    let quic_conn = conn.connection.clone();
    let (mut send, mut recv) = quic_conn.open_bi().await.map_err(|e| e.to_string())?;

    // Relayed connections demux file streams by a Session role marker.
    write_relay_session_marker(&mut send, &conn).await?;

    let req = farder_protocol::server::DownloadRequest { file_id };
    let req_bytes = farder_protocol::codec::encode(&req).map_err(|e| e.to_string())?;
    crate::connection::write_frame(&mut send, &req_bytes).await.map_err(|e| e.to_string())?;

    let resp_bytes = crate::connection::read_frame(&mut recv).await.map_err(|e| e.to_string())?;
    let resp: farder_protocol::server::DownloadResponse =
        farder_protocol::codec::decode(&resp_bytes).map_err(|e| e.to_string())?;

    match resp {
        farder_protocol::server::DownloadResponse::Start { file_name, file_size, mime_type, .. } => {
            let mut data = Vec::with_capacity(file_size as usize);
            let mut remaining = file_size;
            while remaining > 0 {
                let mut buf = vec![0u8; std::cmp::min(remaining as usize, 65536)];
                match recv.read(&mut buf).await {
                    Ok(Some(n)) if n > 0 => {
                        data.extend_from_slice(&buf[..n]);
                        remaining -= n as u64;
                    }
                    _ => break,
                }
            }

            use base64::Engine;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
            let data_url = format!("data:{};base64,{}", mime_type, b64);

            let id = format!("{:x}", sha2::Sha256::digest(&data));
            let img_path = favorites_dir().join(&id);
            std::fs::write(&img_path, &data).map_err(|e| e.to_string())?;

            let server_name = conn.server_name.lock().unwrap().clone();
            let source_server = if server_name.is_empty() { server_id } else { server_name };

            let entry = FavoriteEntry {
                id: id.clone(),
                file_name,
                mime_type,
                data_url,
                source_server,
                original_url,
                favorited_at: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs(),
            };

            let mut entries = load_favorites_index();
            if !entries.iter().any(|e| e.id == id) {
                entries.push(entry.clone());
                save_favorites_index(&entries)?;
            }

            Ok(entry)
        }
        farder_protocol::server::DownloadResponse::Error { reason } => Err(reason),
    }
}

#[tauri::command]
pub fn list_favorites() -> Result<Vec<FavoriteEntry>, String> {
    Ok(load_favorites_index())
}

#[tauri::command]
pub fn remove_favorite(id: String) -> Result<(), String> {
    let mut entries = load_favorites_index();
    entries.retain(|e| e.id != id);
    save_favorites_index(&entries)?;
    let img_path = favorites_dir().join(&id);
    let _ = std::fs::remove_file(img_path);
    Ok(())
}

// ---------------------------------------------------------------------------
// Typing indicator command
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn send_typing(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64) -> Result<(), String> {
    let _ = bridge::send_request(&state, &server_id, ServerRequest::Typing { channel_id })
        .await;
    Ok(()) // Fire and forget — don't care about errors
}

// ---------------------------------------------------------------------------
// DM commands
// ---------------------------------------------------------------------------

pub(crate) fn parse_public_key(key_str: &str) -> Result<farder_crypto::identity::PublicKey, String> {
    let hex_str = key_str.strip_prefix("vk_").unwrap_or(key_str);
    let bytes = hex::decode(hex_str).map_err(|e| e.to_string())?;
    let arr: [u8; 32] = bytes.try_into().map_err(|_| "invalid key length".to_string())?;
    Ok(farder_crypto::identity::PublicKey::from_bytes(arr))
}

#[tauri::command]
pub async fn open_dm(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    target_key: String,
) -> Result<serde_json::Value, String> {
    let pk = parse_public_key(&target_key)?;
    let response = bridge::send_request(&state, &server_id, ServerRequest::OpenDm { target_key: pk })
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::DmOpened { channel, participant } => {
            Ok(serde_json::json!({ "channel": channel, "participant": participant }))
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn list_dms(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<Vec<serde_json::Value>, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::ListDms)
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::DmList { dms } => {
            Ok(dms.into_iter().map(|d| serde_json::to_value(d).unwrap()).collect())
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

// --- group chats (docs/modules/group-chats.md) ---

fn own_keys(state: &AppState) -> Result<([u8; 32], farder_crypto::identity::PublicKey), String> {
    let sk = state.signing_key_bytes.lock().map_err(|e| e.to_string())?.ok_or("no identity — unlock your identity first")?;
    Ok((sk, Keypair::from_signing_key_bytes(&sk).public_key()))
}

/// Whether the server knows group chats. An older one drops the connection that asks with an unknown name.
fn knows_groups(state: &AppState, server_id: &str) -> bool {
    state.servers.lock().unwrap().get(server_id)
        .is_some_and(|c| c.server_version.load(std::sync::atomic::Ordering::Relaxed) >= farder_protocol::server::MIN_VERSION_FOR_GROUPS)
}
const TOO_OLD_FOR_GROUPS: &str = "This server is too old for group chats. It needs an update.";

/// The same shape as a direct message, with `group` instead of `participant`.
fn group_json(g: farder_protocol::server::GroupEntry, me: &farder_crypto::identity::PublicKey) -> serde_json::Value {
    serde_json::json!({
        "channel": g.channel, "participant": null, "last_message": g.last_message,
        "group": { "name": g.name, "owner": g.owner.to_string(), "me": me.to_string(), "members": g.members },
    })
}

#[tauri::command]
pub async fn list_groups(state: State<'_, Arc<AppState>>, server_id: String) -> Result<Vec<serde_json::Value>, String> {
    if !knows_groups(&state, &server_id) {
        return Ok(Vec::new());
    }
    let (_, me) = own_keys(&state)?;
    match bridge::send_request(&state, &server_id, ServerRequest::ListGroups).await.map_err(|e| e.to_string())? {
        ServerResponse::Groups { groups } => Ok(groups.into_iter().map(|g| group_json(g, &me)).collect()),
        // A temporary member has none.
        ServerResponse::Error { .. } => Ok(Vec::new()),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn create_group(state: State<'_, Arc<AppState>>, server_id: String, name: String, members: Vec<String>) -> Result<serde_json::Value, String> {
    if !knows_groups(&state, &server_id) {
        return Err(TOO_OLD_FOR_GROUPS.into());
    }
    let (_, me) = own_keys(&state)?;
    let members = members.iter().map(|k| parse_public_key(k)).collect::<Result<_, _>>()?;
    match bridge::send_request(&state, &server_id, ServerRequest::CreateGroup { name, members }).await.map_err(|e| e.to_string())? {
        ServerResponse::Groups { groups } => groups.into_iter().next().map(|g| group_json(g, &me)).ok_or_else(|| "the server sent no group".into()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// `{"name": ..}`, `{"add": key}` or `{"remove": key}` (your own key: leave).
#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupChangeInput {
    Name(String),
    Add(String),
    Remove(String),
}

#[tauri::command]
pub async fn change_group(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64, change: GroupChangeInput) -> Result<(), String> {
    use farder_protocol::server::GroupChange;
    if !knows_groups(&state, &server_id) {
        return Err(TOO_OLD_FOR_GROUPS.into());
    }
    let change = match change {
        GroupChangeInput::Name(n) => GroupChange::Name(n),
        GroupChangeInput::Add(k) => GroupChange::Add(parse_public_key(&k)?),
        GroupChangeInput::Remove(k) => GroupChange::Remove(parse_public_key(&k)?),
    };
    match bridge::send_request(&state, &server_id, ServerRequest::ChangeGroup { channel_id, change }).await.map_err(|e| e.to_string())? {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// Locks a message for each member of the group.
#[tauri::command]
pub fn group_encrypt(state: State<'_, Arc<AppState>>, channel_id: u64, members: Vec<String>, plaintext: String) -> Result<String, String> {
    let (sk, me) = own_keys(&state)?;
    let mut keys = vec![*me.as_bytes()];
    for m in &members {
        let k = *parse_public_key(m)?.as_bytes();
        if !keys.contains(&k) { keys.push(k); }
    }
    farder_crypto::group_message::seal(&sk, channel_id, &keys, &plaintext).map_err(|e| e.to_string())
}

/// Opens a message of a group. An error when it was not written for this person, or not by `author`.
#[tauri::command]
pub fn group_decrypt(state: State<'_, Arc<AppState>>, channel_id: u64, author: String, sealed: String) -> Result<String, String> {
    let (sk, me) = own_keys(&state)?;
    farder_crypto::group_message::open(&sk, me.as_bytes(), channel_id, parse_public_key(&author)?.as_bytes(), &sealed).map_err(|e| e.to_string())
}

/// One entry of the caller's block list, for the UI.
///
/// `public_key` is the string form the unblock command takes back, so the list
/// and the undo speak the same language.
#[derive(serde::Serialize)]
pub struct BlockedUserInfo {
    pub public_key: String,
    pub display_name: Option<String>,
    pub blocked_at: u64,
}

/// Who this identity has blocked on this server (newest first).
///
/// Blocking existed in two places in the UI with nothing to undo it and nothing
/// to show what had been done — a one-way door. This is the list side of that.
#[tauri::command]
pub async fn list_blocked(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<Vec<BlockedUserInfo>, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::ListBlocked)
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::BlockedList { blocked } => Ok(blocked
            .into_iter()
            .map(|b| BlockedUserInfo {
                public_key: b.public_key.to_string(),
                display_name: b.display_name,
                blocked_at: b.blocked_at,
            })
            .collect()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn block_user(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    target_key: String,
) -> Result<(), String> {
    let pk = parse_public_key(&target_key)?;
    let response = bridge::send_request(&state, &server_id, ServerRequest::BlockUser { target_key: pk })
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn unblock_user(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    target_key: String,
) -> Result<(), String> {
    let pk = parse_public_key(&target_key)?;
    let response = bridge::send_request(&state, &server_id, ServerRequest::UnblockUser { target_key: pk })
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Invite commands
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
pub struct InviteResult {
    pub code: String,
    pub link: String,
    pub deep_link: String,
}

/// Record an invite code as a signed `InviteCreated` event in the server's history (mesh servers), so
/// a joiner can cite it in their `MemberJoined`. The first action on a server also authorizes this
/// device. Serialized against the other writers of this device's chain.
async fn record_invite_in_log(
    state: &State<'_, Arc<AppState>>,
    server_id: &str,
    log_sid: &str,
    code: &str,
    max_uses: u32,
    expires_at: u64,
    requires_approval: bool,
) -> Result<(), String> {
    let _chain_guard = state.device_chain_lock.lock().await;
    let identity = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        let bytes = lock.ok_or_else(|| "identity is locked".to_string())?;
        Keypair::from_signing_key_bytes(&bytes)
    };
    let device = crate::device::load_or_create_device_keypair(identity.signing_key_bytes())?;
    let mut ds = crate::device::DeviceState::load(log_sid)?
        .unwrap_or_else(|| crate::device::DeviceState::fresh(&device));
    // First action on this server authorizes the device (mirrors submit_event).
    if !ds.authorized {
        let cert = crate::device::device_cert(&identity, &device);
        let da = event_build_next(&device, &identity, log_sid, ds.last_event_hash.clone(), ds.next_seq, ds.lamport,
            farder_crypto::event_log::EventPayload::DeviceAuthorized { cert });
        event_send_submit(state, server_id, &da).await?;
        ds.next_seq = da.core.seq + 1;
        ds.last_event_hash = Some(da.hash());
        ds.lamport = da.core.lamport;
        ds.authorized = true;
        ds.save(log_sid)?;
    }
    let inv = event_build_next(&device, &identity, log_sid, ds.last_event_hash.clone(), ds.next_seq, ds.lamport,
        farder_crypto::event_log::EventPayload::InviteCreated {
            code_hash: farder_crypto::event_log::invite_code_hash(code),
            max_uses,
            expires_at,
            requires_approval,
        });
    event_send_submit(state, server_id, &inv).await?;
    ds.next_seq = inv.core.seq + 1;
    ds.last_event_hash = Some(inv.hash());
    ds.lamport = inv.core.lamport;
    ds.save(log_sid)?;
    Ok(())
}

#[derive(serde::Serialize)]
pub struct GuestInviteResult {
    pub code: String,
    /// `https://<site>/<route name>/t#<code>`: what the guest opens in a browser.
    pub link: String,
}

/// Whether guest links (browser joins) are turned on for this server.
#[tauri::command]
pub async fn get_guest_links(state: State<'_, Arc<AppState>>, server_id: String) -> Result<bool, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::GetGuestLinks).await.map_err(|e| e.to_string())? {
        ServerResponse::GuestLinks { enabled } => Ok(enabled),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Owner only: turn guest links on or off (off by default).
#[tauri::command]
pub async fn set_guest_links(state: State<'_, Arc<AppState>>, server_id: String, enabled: bool) -> Result<bool, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::SetGuestLinks { enabled }).await.map_err(|e| e.to_string())? {
        ServerResponse::GuestLinks { enabled } => Ok(enabled),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Make a temporary guest link: a short-lived invite that lets someone chat from a browser with no
/// install. `route_name` is the name the server's host gave the gateway (`--route name=...`);
/// it becomes part of the link. On a server with a signed history the invite is also recorded there.
#[tauri::command]
pub async fn create_guest_invite(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: Option<String>,
    route_name: String,
    expires_in_secs: Option<u64>,
    max_uses: Option<u32>,
) -> Result<GuestInviteResult, String> {
    let route = route_name.trim().to_string();
    if route.is_empty() || !route.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("the web name may only use letters, numbers, - and _".to_string());
    }
    let response = bridge::send_request(&state, &server_id, ServerRequest::CreateGuestInvite { max_uses, expires_in_secs })
        .await.map_err(|e| e.to_string())?;
    let code = match response {
        ServerResponse::InviteCreated { code } => code,
        ServerResponse::Error { reason } => return Err(reason),
        other => return Err(format!("unexpected response: {:?}", other)),
    };
    if let Some(log_sid) = log_server_id {
        // Mirror the server's own clamp (default a day, at most a week).
        let secs = expires_in_secs.unwrap_or(24 * 3600).clamp(60, 7 * 24 * 3600);
        record_invite_in_log(&state, &server_id, &log_sid, &code,
            max_uses.filter(|n| *n > 0).unwrap_or(u32::MAX), event_now_secs() + secs, false).await?;
    }
    Ok(GuestInviteResult { link: format!("https://{}/{}/t#{}", crate::connection::WEB_INVITE_HOST, route, code), code })
}

#[tauri::command]
pub async fn create_invite(
    state: State<'_, Arc<AppState>>,
    server_id: String,             // connection key (address) — routes the request
    log_server_id: Option<String>, // genesis hash when log-mode; None for legacy
    max_uses: Option<u32>,
    requires_approval: Option<bool>,
) -> Result<InviteResult, String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::CreateInvite { max_uses, expires_in_secs: None, target_channel: None },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::InviteCreated { code } => {
            let (link, deep_link) = invite_links_for(&server_id, &code);

            // Mesh server: also record the invite as a signed InviteCreated event
            // in the log, so a joiner can cite it in their MemberJoined.
            // Instant invite for now (requires_approval = false; approval is sub-project 3).
            if let Some(log_sid) = log_server_id {
                record_invite_in_log(
                    &state, &server_id, &log_sid, &code,
                    max_uses.filter(|n| *n > 0).unwrap_or(u32::MAX),
                    event_now_secs() + 30 * 24 * 60 * 60,
                    requires_approval.unwrap_or(false),
                ).await?;
            }

            Ok(InviteResult { code, link, deep_link })
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// The name a server has on the Farder web gateway without anybody setting it up: a server on the default relay is
/// reached there under its relay id. `None` for any other server (its host has to put it on a gateway, under a name).
#[tauri::command]
pub fn get_auto_web_name(server_id: String) -> Option<String> {
    let target = crate::connection::parse_relay_target(&server_id)?;
    let (addr, fp) = crate::default_relay::default_relay()?;
    (addr == target.relay_addr && fp == target.cert_fp && target.server_id.len() == 32).then(|| hex::encode(&target.server_id))
}

/// The two forms of an invite for `code` on the server at `server_id`: the web link people paste
/// (`https://farder.xyz/join/...`) and the `farder://` deep link. Shared by normal invites and sessions.
fn invite_links_for(server_id: &str, code: &str) -> (String, String) {
            use base64::Engine;
            let (encoded, deep_link) =
                if let Some(target) = crate::connection::parse_relay_target(server_id) {
                    // Servers on the compiled-in default relay get the compact
                    // form (drops the embedded addr + 64-char fingerprint).
                    let on_default = crate::default_relay::default_relay()
                        .map(|(addr, fp)| addr == target.relay_addr && fp == target.cert_fp)
                        .unwrap_or(false);
                    let deep_link = if on_default {
                        crate::connection::build_compact_relay_link(&target.server_id, code)
                    } else {
                        crate::connection::build_relay_link(&target, code)
                    };
                    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .encode(deep_link.as_bytes());
                    (encoded, deep_link)
                } else {
                    let plain = format!("{}/{}", server_id, code);
                    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .encode(plain.as_bytes());
                    let deep_link = format!("farder://{}/{}", server_id, code);
                    (encoded, deep_link)
                };
            let link = crate::connection::build_web_invite(&encoded);
            (link, deep_link)
}

// ---------------------------------------------------------------------------
// Temporary sessions (docs/specs/2026-11-28-temporary-sessions-design.md, docs/modules/sessions.md)
// ---------------------------------------------------------------------------

/// A new session: what the server made, plus its invite in both link forms.
#[derive(serde::Serialize)]
pub struct SessionCreatedResult {
    pub session: farder_protocol::server::SessionInfo,
    pub code: String,
    pub link: String,
    pub deep_link: String,
}

fn parse_end_mode(mode: &str) -> Result<farder_protocol::server::SessionEndMode, String> {
    use farder_protocol::server::SessionEndMode as M;
    match mode {
        "empty" => Ok(M::Empty),
        "manual" => Ok(M::Manual),
        "timed" => Ok(M::Timed),
        other => Err(format!("unknown way for a session to end: {other}")),
    }
}

/// Start a session: the server makes a voice channel and an invite; on a server with a signed history the
/// invite is also recorded there (as for normal invites), so the people who join can cite it.
#[tauri::command]
pub async fn create_session(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: Option<String>,
    name: String,
    end_mode: String,
    duration_secs: Option<u64>,
    allow_sharing: bool,
    max_uses: Option<u32>,
) -> Result<SessionCreatedResult, String> {
    let mode = parse_end_mode(&end_mode)?;
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::CreateSession { name, end_mode: mode, duration_secs, allow_sharing, max_uses },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::SessionCreated { session, code } => {
            let (link, deep_link) = invite_links_for(&server_id, &code);
            if let Some(log_sid) = log_server_id {
                let uses = if allow_sharing { u32::MAX } else { max_uses.filter(|n| *n > 0).unwrap_or(5) };
                record_invite_in_log(&state, &server_id, &log_sid, &code, uses, event_now_secs() + 7 * 24 * 60 * 60, false).await?;
            }
            Ok(SessionCreatedResult { session, code, link, deep_link })
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// A session as the app shows it: what the server sent, plus its link when the server gave this person the code.
#[derive(serde::Serialize)]
pub struct SessionView {
    #[serde(flatten)]
    pub session: farder_protocol::server::SessionInfo,
    pub link: Option<String>,
}

/// The open sessions this member can see (their own one, for a temporary member). `link` is set when the
/// server handed over the code: to the creator and the owner, and to everyone when friends may bring friends.
#[tauri::command]
pub async fn list_sessions(state: State<'_, Arc<AppState>>, server_id: String) -> Result<Vec<SessionView>, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::ListSessions).await.map_err(|e| e.to_string())? {
        ServerResponse::Sessions { sessions } => Ok(sessions.into_iter().map(|s| {
            let link = s.invite_code.as_deref().map(|c| invite_links_for(&server_id, c).0);
            SessionView { session: s, link }
        }).collect()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Add 10 minutes to a timed session (anyone in it, its creator, or the owner).
#[tauri::command]
pub async fn extend_session(state: State<'_, Arc<AppState>>, server_id: String, session_id: u64) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::ExtendSession { session_id }).await.map_err(|e| e.to_string())? {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// End a session now (its creator or the owner): its channel goes and its temporary members are signed out.
#[tauri::command]
pub async fn end_session(state: State<'_, Arc<AppState>>, server_id: String, session_id: u64) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::EndSession { session_id }).await.map_err(|e| e.to_string())? {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Make a temporary member an ordinary member (the session's creator or the owner).
#[tauri::command]
pub async fn keep_session_member(state: State<'_, Arc<AppState>>, server_id: String, member_key: String) -> Result<(), String> {
    let member = parse_public_key(&member_key)?;
    match bridge::send_request(&state, &server_id, ServerRequest::KeepSessionMember { member }).await.map_err(|e| e.to_string())? {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Message edit / delete commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn edit_message(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    message_id: u64,
    new_content: String,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::EditMessage { message_id, new_content },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// Pin a message (MANAGE_MESSAGES, enforced server-side).
///
/// Pinning has been fully implemented on the server since it shipped — the
/// permission check, the `messages.pinned` column, the `MessagePinned`
/// broadcast — and completely unreachable: no command, no bridge wrapper, no
/// UI. This is the client half.
#[tauri::command]
pub async fn pin_message(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    message_id: u64,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::PinMessage { message_id },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// Unpin a message (MANAGE_MESSAGES, enforced server-side).
#[tauri::command]
pub async fn unpin_message(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    message_id: u64,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::UnpinMessage { message_id },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn delete_message(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    message_id: u64,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::DeleteMessage { message_id },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Role management commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn create_role(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    name: String,
    permissions: u64,
    color: Option<String>,
) -> Result<(), String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::CreateRole {
        name,
        permissions,
        color,
        position: None,
        hoist: None,
    }).await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// A second role like this one, with what is set for it in single channels.
#[tauri::command]
pub async fn copy_role(state: State<'_, Arc<AppState>>, server_id: String, role_id: u64) -> Result<(), String> {
    needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_SEARCH_FILTERS)?;
    match bridge::send_request(&state, &server_id, ServerRequest::CopyRole { role_id }).await.map_err(|e| e.to_string())? {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {other:?}")),
    }
}

#[tauri::command]
pub async fn delete_role(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    role_id: u64,
) -> Result<(), String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::DeleteRole { role_id })
        .await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn add_bot(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    coin_id: String,
    label: String,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::AddBot { coin_id, label })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

#[tauri::command]
pub async fn add_custom_bot(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    name: String,
    source_url: String,
    value_path: String,
    unit: Option<String>,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::AddCustomBot { name, source_url, value_path, unit })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

#[tauri::command]
pub async fn remove_bot(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    bot_public_key: String,
) -> Result<(), String> {
    let pk = parse_public_key(&bot_public_key)?;
    match bridge::send_request(&state, &server_id, ServerRequest::RemoveBot { bot_public_key: pk })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

#[tauri::command]
pub async fn get_bot_poll_interval(state: State<'_, Arc<AppState>>, server_id: String) -> Result<u64, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::GetBotPollInterval).await.map_err(|e| e.to_string())? {
        ServerResponse::BotPollInterval { secs } => Ok(secs),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

#[tauri::command]
pub async fn set_bot_poll_interval(state: State<'_, Arc<AppState>>, server_id: String, secs: u64) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::SetBotPollInterval { secs }).await.map_err(|e| e.to_string())? {
        ServerResponse::Ok => Ok(()),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Bot alert commands (owner-gated on server; subscribe/list are any-member)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn add_bot_alert(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    bot_public_key: String,
    metric: String,
    comparator: String,
    threshold: f64,
) -> Result<(), String> {
    let pk = parse_public_key(&bot_public_key)?;
    match bridge::send_request(
        &state,
        &server_id,
        ServerRequest::AddBotAlert { bot_public_key: pk, metric, comparator, threshold },
    )
    .await
    .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

#[tauri::command]
pub async fn remove_bot_alert(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    alert_id: i64,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::RemoveBotAlert { alert_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

#[tauri::command]
pub async fn list_bot_alerts(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    bot_public_key: String,
) -> Result<Vec<BotAlertInfo>, String> {
    let pk = parse_public_key(&bot_public_key)?;
    match bridge::send_request(
        &state,
        &server_id,
        ServerRequest::ListBotAlerts { bot_public_key: pk },
    )
    .await
    .map_err(|e| e.to_string())?
    {
        ServerResponse::BotAlerts { alerts } => Ok(alerts),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

#[tauri::command]
pub async fn subscribe_bot(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    bot_public_key: String,
) -> Result<(), String> {
    let pk = parse_public_key(&bot_public_key)?;
    match bridge::send_request(
        &state,
        &server_id,
        ServerRequest::SubscribeBot { bot_public_key: pk },
    )
    .await
    .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

#[tauri::command]
pub async fn unsubscribe_bot(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    bot_public_key: String,
) -> Result<(), String> {
    let pk = parse_public_key(&bot_public_key)?;
    match bridge::send_request(
        &state,
        &server_id,
        ServerRequest::UnsubscribeBot { bot_public_key: pk },
    )
    .await
    .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

#[tauri::command]
pub async fn list_my_subscriptions(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<Vec<String>, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::ListMySubscriptions)
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::MySubscriptions { bot_public_keys } => {
            Ok(bot_public_keys.iter().map(|pk| pk.to_string()).collect())
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Webhook management commands (MANAGE_SERVER gated on server)
// ---------------------------------------------------------------------------

/// IPC return type for create_webhook / regenerate_webhook_token.
/// Includes the relay server_id_hex so the client can build the ingest URL.
/// Shown once; the token is never retrievable after this response.
#[derive(serde::Serialize)]
pub struct WebhookTokenResult {
    pub id: i64,
    pub token: String,
    pub server_id_hex: Option<String>,
}

/// The base URL an external service POSTs this build's incoming webhooks to
/// (`http://<default-relay-ip>:8080`), or `None` when the build has no default
/// relay. The full ingest URL is `<base>/webhook/<server_id_hex>/<token>`.
#[tauri::command]
pub fn relay_webhook_base() -> Option<String> {
    crate::default_relay::default_relay_webhook_base()
}

/// Create an incoming webhook for a channel. Returns id, token, and
/// server_id_hex (relay server hex id for URL building; None on direct servers).
#[tauri::command]
pub async fn create_webhook(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
    name: String,
) -> Result<WebhookTokenResult, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::CreateWebhook { channel_id, name })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::WebhookToken { id, token, server_id_hex } => Ok(WebhookTokenResult { id, token, server_id_hex }),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// List all webhooks for a channel (no tokens returned).
#[tauri::command]
pub async fn list_webhooks(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
) -> Result<Vec<WebhookInfo>, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::ListWebhooks { channel_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Webhooks { webhooks } => Ok(webhooks),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Delete a webhook by id.
#[tauri::command]
pub async fn delete_webhook(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    id: i64,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::DeleteWebhook { id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Rotate the secret token for a webhook. Returns id, new_token, and
/// server_id_hex for URL building. Token shown once; never retrievable.
#[tauri::command]
pub async fn regenerate_webhook_token(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    id: i64,
) -> Result<WebhookTokenResult, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::RegenerateWebhookToken { id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::WebhookToken { id, token, server_id_hex } => Ok(WebhookTokenResult { id, token, server_id_hex }),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Slash command management (MANAGE_SERVER gated for add/delete; all members
// can list and run).
// ---------------------------------------------------------------------------

/// List all slash commands registered on this server.
#[tauri::command]
pub async fn list_commands(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<Vec<CommandInfo>, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::ListCommands {})
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Commands { commands } => Ok(commands),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Register a new slash command. `kind` is "text" or "api"; the remaining
/// fields are kind-specific and optional.
#[tauri::command]
pub async fn add_command(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    name: String,
    trigger: String,
    description: String,
    kind: String,
    body_text: Option<String>,
    url_template: Option<String>,
    value_path: Option<String>,
    response_template: Option<String>,
    unit: Option<String>,
) -> Result<(), String> {
    match bridge::send_request(
        &state,
        &server_id,
        ServerRequest::AddCommand {
            name,
            trigger,
            description,
            kind,
            body_text,
            url_template,
            value_path,
            response_template,
            unit,
        },
    )
    .await
    .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Delete a slash command by id (MANAGE_SERVER gated).
#[tauri::command]
pub async fn delete_command(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    id: i64,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::DeleteCommand { id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Invoke a slash command. On success the server broadcasts the bot response
/// to the channel; returns Ok. On failure (unknown trigger, rate-limit, etc.)
/// returns Err so the invoker can display the reason without posting to the channel.
///
/// Returns `Some(text)` when the server answered with `Notice` — an
/// invoker-only confirmation that posts NOTHING to the channel (the `/remind`
/// kind); `None` for the ordinary post-to-channel kinds. Callers that don't
/// care simply discard the value.
#[tauri::command]
pub async fn run_command(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    trigger: String,
    channel_id: u64,
    args: String,
) -> Result<Option<String>, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::RunCommand { trigger, channel_id, args })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(None),
        ServerResponse::Notice { text } => Ok(Some(text)),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

#[tauri::command]
pub async fn update_role(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    role_id: u64,
    name: Option<String>,
    permissions: Option<u64>,
    color: Option<String>,
    position: Option<u32>,
    hoist: Option<bool>,
) -> Result<(), String> {
    let response = bridge::send_request(&state, &server_id,
        ServerRequest::UpdateRole { role_id, name, permissions, color, position, hoist })
        .await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn assign_role(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    member_key: String,
    role_id: u64,
) -> Result<(), String> {
    let pk = parse_public_key(&member_key)?;
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::AssignRole { member_key: pk, role_id },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn remove_role(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    member_key: String,
    role_id: u64,
) -> Result<(), String> {
    let pk = parse_public_key(&member_key)?;
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::RemoveRole { member_key: pk, role_id },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// Stops being a member. The caller takes the server off the list afterwards (`disconnect_server`).
#[tauri::command]
pub async fn leave_server(state: State<'_, Arc<AppState>>, server_id: String, log_server_id: Option<String>) -> Result<(), String> {
    let me = { let key = state.signing_key_bytes.lock().map_err(|e| e.to_string())?; Keypair::from_signing_key_bytes(&key.ok_or("identity is locked")?).public_key() };
    let signed = log_server_id.is_some();
    if let Some(log) = log_server_id {
        moderate_member(&state, &server_id, &log, farder_crypto::event_log::EventPayload::MemberRemoved { member: me }).await?;
    }
    // An older server only has the signed history to go by.
    if needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_HELPERS).is_err() { return Ok(()); }
    match bridge::send_request(&state, &server_id, ServerRequest::LeaveServer).await.map_err(|e| e.to_string())? {
        ServerResponse::Ok => Ok(()),
        // They are out: that is signed. A server keeps the entry of somebody in a timeout, so coming back does not end it.
        ServerResponse::Error { .. } if signed => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {other:?}")),
    }
}

#[tauri::command]
pub async fn kick_member(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    member_key: String,
    log_server_id: Option<String>,
) -> Result<(), String> {
    let pk = parse_public_key(&member_key)?;
    let response = bridge::send_request(&state, &server_id, ServerRequest::KickMember { member_key: pk.clone() })
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => {
            if let Some(log_sid) = log_server_id {
                moderate_member(
                    &state,
                    &server_id,
                    &log_sid,
                    farder_crypto::event_log::EventPayload::MemberRemoved { member: pk },
                )
                .await?;
            }
            Ok(())
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// One report as the moderator queue shows it.
#[derive(serde::Serialize)]
pub struct ReportInfoDto {
    pub id: u64,
    pub reporter: String,
    pub reporter_name: Option<String>,
    pub channel_id: u64,
    pub message_id: u64,
    pub event_hash: Option<String>,
    pub author: Option<String>,
    pub author_name: Option<String>,
    pub reason: String,
    pub evidence: Option<String>,
    pub created_at: u64,
    pub outcome: Option<String>,
    pub resolved_by: Option<String>,
}

/// Report a message to the server's moderators.
///
/// `evidence` is the reporter's OWN decrypted copy and is sent only when they
/// asked for it to be. In an encrypted channel it is the only way a moderator
/// can see what they are being asked about — the server cannot read the message
/// — so attaching it is the reporter choosing to hand that text to whoever runs
/// the server. Omitting it still files a valid report.
#[tauri::command]
pub async fn report_message(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
    message_id: u64,
    event_hash: Option<String>,
    reason: String,
    evidence: Option<String>,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::ReportMessage { channel_id, message_id, event_hash, reason, evidence },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// The moderator queue, newest first. MANAGE_MESSAGES, enforced server-side.
#[tauri::command]
pub async fn list_reports(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    before_id: Option<u64>,
    limit: Option<u32>,
) -> Result<Vec<ReportInfoDto>, String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::ListReports { before_id, limit: limit.unwrap_or(50) },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::ReportList { reports } => Ok(reports
            .into_iter()
            .map(|r| ReportInfoDto {
                id: r.id,
                reporter: r.reporter.to_string(),
                reporter_name: r.reporter_name,
                channel_id: r.channel_id,
                message_id: r.message_id,
                event_hash: r.event_hash,
                author: r.author.map(|a| a.to_string()),
                author_name: r.author_name,
                reason: r.reason,
                evidence: r.evidence,
                created_at: r.created_at,
                outcome: r.outcome,
                resolved_by: r.resolved_by.map(|a| a.to_string()),
            })
            .collect()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// Record how a report was handled. The row is kept, not deleted: a moderation
/// log that cannot show "we looked and did nothing" is not a log.
#[tauri::command]
pub async fn resolve_report(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    id: u64,
    outcome: String,
) -> Result<(), String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::ResolveReport { id, outcome })
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn ban_member(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    member_key: String,
    log_server_id: Option<String>,
    reason: Option<String>,
) -> Result<(), String> {
    let pk = parse_public_key(&member_key)?;
    let response = bridge::send_request(&state, &server_id, ServerRequest::BanMember { member_key: pk.clone(), reason })
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => {
            if let Some(log_sid) = log_server_id {
                moderate_member(
                    &state,
                    &server_id,
                    &log_sid,
                    farder_crypto::event_log::EventPayload::MemberBanned { member: pk },
                )
                .await?;
            }
            Ok(())
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn unban_member(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    member_key: String,
    log_server_id: Option<String>,
) -> Result<(), String> {
    let pk = parse_public_key(&member_key)?;
    let response = bridge::send_request(&state, &server_id, ServerRequest::UnbanMember { member_key: pk.clone() })
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => {
            if let Some(log_sid) = log_server_id {
                moderate_member(
                    &state,
                    &server_id,
                    &log_sid,
                    farder_crypto::event_log::EventPayload::MemberUnbanned { member: pk },
                )
                .await?;
            }
            Ok(())
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn list_banned(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<Vec<farder_protocol::server::BannedMember>, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::ListBanned)
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::BannedMembers { entries } => Ok(entries),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn timeout_member(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    member_key: String,
    until_ms: u64,
    reason: Option<String>,
) -> Result<(), String> {
    let pk = parse_public_key(&member_key)?;
    let response = bridge::send_request(&state, &server_id, ServerRequest::TimeoutMember { member_key: pk, until_ms, reason })
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn remove_timeout(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    member_key: String,
) -> Result<(), String> {
    let pk = parse_public_key(&member_key)?;
    let response = bridge::send_request(&state, &server_id, ServerRequest::RemoveTimeout { member_key: pk })
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn list_audit_events(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    before_id: Option<u64>,
    limit: u32,
) -> Result<Vec<farder_protocol::server::AuditEvent>, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::ListAuditEvents { before_id, limit })
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::AuditEventsList { events } => Ok(events),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// The activity half of the audit log: joins, leaves, voice.
///
/// A separate command from `list_audit_events` because it is a separate list on
/// the server — activity rows are written by ordinary use and would bury the
/// moderation log if the two shared a page.
#[tauri::command]
pub async fn list_activity_events(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    before_id: Option<u64>,
    limit: u32,
) -> Result<Vec<farder_protocol::server::AuditEvent>, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::ListActivityEvents { before_id, limit })
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::AuditEventsList { events } => Ok(events),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[derive(serde::Serialize)]
pub struct ActivityLogSettings {
    pub enabled: bool,
    pub retention_days: u32,
}

#[tauri::command]
pub async fn get_activity_logging(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<ActivityLogSettings, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::GetActivityLogging)
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::ActivityLogging { enabled, retention_days } => {
            Ok(ActivityLogSettings { enabled, retention_days })
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn set_activity_logging(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    enabled: bool,
    retention_days: u32,
) -> Result<(), String> {
    let response = bridge::send_request(
        &state,
        &server_id,
        ServerRequest::SetActivityLogging { enabled, retention_days },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Voice message helper
// ---------------------------------------------------------------------------

/// Decode base64 audio data and write it to a temp file; returns the file path.
#[tauri::command]
pub fn save_temp_audio(data: String) -> Result<String, String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(&data).map_err(|e| e.to_string())?;
    let tmp_dir = std::env::temp_dir();
    let filename = format!("farder_voice_{}.webm", std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_millis());
    let path = tmp_dir.join(&filename);
    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().to_string())
}

// Global recording state
static RECORDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
// The live recording's (session id, wav path). The id rides WITH the path so
// stop_recording can check-and-take atomically under one lock — a stale stop
// must never be able to pass an entry check, sleep, and then steal a NEWER
// session's path (the race the voice recorder hit under StrictMode).
static RECORDING_PATH: Mutex<Option<(u64, String)>> = Mutex::new(None);
// Monotonic id of the CURRENT recording session. `stop_recording(Some(id))`
// only stops a matching session, so a stale stop (e.g. from React StrictMode's
// dev double-mount, or any late async cleanup) is a harmless no-op instead of
// killing a newer recording it doesn't own.
static RECORDING_SESSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Start recording audio from the saved input device (or system default).
/// Writes WAV to a temp file. Returns the new recording's session id; pass it
/// to `stop_recording` so only the owner can stop this recording.
#[tauri::command]
pub async fn start_recording() -> Result<u64, String> {
    use std::sync::atomic::Ordering;
    // compare_exchange closes the check-then-store race between two
    // concurrent starts (both seeing false, both storing true).
    if RECORDING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("already recording".to_string());
    }
    let session = RECORDING_SESSION.fetch_add(1, Ordering::SeqCst) + 1;

    let tmp_dir = std::env::temp_dir();
    let filename = format!("farder_voice_{}.wav", std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_millis());
    let path = tmp_dir.join(&filename);
    let path_str = path.to_string_lossy().to_string();
    if let Ok(mut g) = RECORDING_PATH.lock() {
        *g = Some((session, path_str.clone()));
    }

    // Read the saved input device name before moving into spawn_blocking.
    let saved_input_device = read_input_device();

    // The cpal stream must be created, used, and dropped on one thread, so all
    // setup happens inside spawn_blocking. Report the setup result back over a
    // oneshot so a failure (no device, bad config, file create, stream build)
    // surfaces to the caller instead of silently panicking a detached worker.
    let (setup_tx, setup_rx) = tokio::sync::oneshot::channel::<Result<(), String>>();

    tauri::async_runtime::spawn_blocking(move || {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

        type RecWriter = hound::WavWriter<std::io::BufWriter<std::fs::File>>;
        let built = (|| -> Result<(cpal::Stream, Arc<Mutex<Option<RecWriter>>>), String> {
            let host = cpal::default_host();
            // Use the saved input device by name, or fall back to the system default.
            let device = match saved_input_device.as_deref() {
                None => host
                    .default_input_device()
                    .ok_or_else(|| "no input device available".to_string())?,
                Some(name) => host
                    .input_devices()
                    .map_err(|e| format!("input_devices: {e}"))?
                    .find(|d| d.name().map(|n| n == name).unwrap_or(false))
                    .or_else(|| host.default_input_device())
                    .ok_or_else(|| "no input device available".to_string())?,
            };
            let config = device
                .default_input_config()
                .map_err(|e| format!("input config: {e}"))?;
            let spec = hound::WavSpec {
                channels: config.channels(),
                sample_rate: config.sample_rate().0,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let writer = Arc::new(Mutex::new(Some(
                hound::WavWriter::create(&path, spec).map_err(|e| format!("create wav: {e}"))?,
            )));
            let stream = match config.sample_format() {
                cpal::SampleFormat::F32 => {
                    let wc = Arc::clone(&writer);
                    device.build_input_stream(
                        &config.into(),
                        move |data: &[f32], _: &cpal::InputCallbackInfo| {
                            if let Ok(mut guard) = wc.lock() {
                                if let Some(w) = guard.as_mut() {
                                    for &sample in data {
                                        let _ = w.write_sample((sample * 32767.0) as i16);
                                    }
                                }
                            }
                        },
                        |err| eprintln!("recording error: {err}"),
                        None,
                    ).map_err(|e| format!("build input stream: {e}"))?
                }
                cpal::SampleFormat::I16 => {
                    let wc = Arc::clone(&writer);
                    device.build_input_stream(
                        &config.into(),
                        move |data: &[i16], _: &cpal::InputCallbackInfo| {
                            if let Ok(mut guard) = wc.lock() {
                                if let Some(w) = guard.as_mut() {
                                    for &sample in data {
                                        let _ = w.write_sample(sample);
                                    }
                                }
                            }
                        },
                        |err| eprintln!("recording error: {err}"),
                        None,
                    ).map_err(|e| format!("build input stream: {e}"))?
                }
                other => return Err(format!("unsupported sample format: {other:?}")),
            };
            stream.play().map_err(|e| format!("stream.play: {e}"))?;
            Ok((stream, writer))
        })();

        match built {
            Ok((stream, writer)) => {
                let _ = setup_tx.send(Ok(()));
                while RECORDING.load(std::sync::atomic::Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                drop(stream);
                if let Ok(mut guard) = writer.lock() {
                    if let Some(w) = guard.take() {
                        let _ = w.finalize();
                    }
                }
            }
            Err(e) => {
                RECORDING.store(false, std::sync::atomic::Ordering::SeqCst);
                let _ = setup_tx.send(Err(e));
            }
        }
    });

    match setup_rx.await {
        Ok(Ok(())) => Ok(session),
        Ok(Err(e)) => {
            // cpal setup failed inside spawn_blocking; flag was already reset
            // there (Err arm at line ~1904), but reset path/flag here too for
            // belt-and-suspenders clarity.
            RECORDING.store(false, Ordering::SeqCst);
            if let Ok(mut g) = RECORDING_PATH.lock() { *g = None; }
            Err(e)
        }
        Err(_) => {
            // The spawn_blocking thread panicked or was dropped before sending
            // the setup result — flag was never reset in that thread. Reset it
            // here so subsequent start_recording calls are not permanently wedged.
            RECORDING.store(false, Ordering::SeqCst);
            if let Ok(mut g) = RECORDING_PATH.lock() { *g = None; }
            Err("recording thread ended before it started".to_string())
        }
    }
}

/// Stop recording and return the path to the WAV file.
/// `session`: pass the id returned by `start_recording` to stop ONLY that
/// recording (a mismatched id errors without touching the live one). `None`
/// stops whatever is recording (used to recover a wedged/orphaned recording).
/// `as_heard`: clean it up first the way a call does (the microphone test).
#[tauri::command]
pub async fn stop_recording(session: Option<u64>, as_heard: Option<bool>) -> Result<String, String> {
    use std::sync::atomic::Ordering;
    // Atomically validate the session AND claim the path under one lock. The
    // earlier version checked the session, slept 500ms, THEN took the path —
    // letting a stale stop pass the check while its target was still current,
    // sleep through a newer session starting, and steal the newer path.
    let path = {
        let mut g = RECORDING_PATH
            .lock()
            .map_err(|_| "recording state poisoned".to_string())?;
        match g.as_ref() {
            None => return Err("no recording in progress".to_string()),
            Some((owner, _)) => {
                if let Some(s) = session {
                    if s != *owner {
                        return Err("stale recording session".to_string());
                    }
                }
                let (_, p) = g.take().expect("checked Some above");
                p
            }
        }
    };
    // We own the live recording: signal the cpal thread to stop, then give it a
    // moment to finalize the WAV. Async sleep so we don't block a worker thread.
    RECORDING.store(false, Ordering::SeqCst);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    if !std::path::Path::new(&path).exists() {
        return Err("recording failed — no audio file was written".to_string());
    }
    if as_heard == Some(true) {
        let p = path.clone();
        tauri::async_runtime::spawn_blocking(move || clean_wav(&p)).await.map_err(|e| e.to_string())??;
    }
    Ok(path)
}

/// Play a WAV file on the saved output device (or system default). Reads the entire file and
/// feeds samples through a cpal output stream, then drops the stream when done.
/// Used by the "Test mic" flow to play back a just-recorded WAV.
#[tauri::command]
pub async fn play_audio_file(path: String) -> Result<(), String> {
    // Read the saved output device name before moving into spawn_blocking.
    let saved_output_device = read_output_device();
    tauri::async_runtime::spawn_blocking(move || {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

        // Open and decode the WAV file.
        let mut reader = hound::WavReader::open(&path)
            .map_err(|e| format!("open wav: {e}"))?;
        let spec = reader.spec();
        let sample_rate = spec.sample_rate;
        let channels = spec.channels as usize;

        // Decode all samples to f32.
        let samples_f32: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
            (hound::SampleFormat::Int, 16) => reader
                .samples::<i16>()
                .filter_map(|s| s.ok())
                .map(|s| s as f32 / 32768.0)
                .collect(),
            (hound::SampleFormat::Int, 32) => reader
                .samples::<i32>()
                .filter_map(|s| s.ok())
                .map(|s| s as f32 / 2147483648.0)
                .collect(),
            (hound::SampleFormat::Float, _) => reader
                .samples::<f32>()
                .filter_map(|s| s.ok())
                .collect(),
            (fmt, bits) => {
                return Err(format!("unsupported WAV format: {fmt:?} {bits}bit"));
            }
        };

        if samples_f32.is_empty() {
            return Ok(());
        }

        let host = cpal::default_host();
        // Use the saved output device by name, or fall back to the system default.
        let device = match saved_output_device.as_deref() {
            None => host
                .default_output_device()
                .ok_or_else(|| "no output device available".to_string())?,
            Some(name) => host
                .output_devices()
                .map_err(|e| format!("output_devices: {e}"))?
                .find(|d| d.name().map(|n| n == name).unwrap_or(false))
                .or_else(|| host.default_output_device())
                .ok_or_else(|| "no output device available".to_string())?,
        };
        let config = device
            .default_output_config()
            .map_err(|e| format!("output config: {e}"))?;
        let dev_rate = config.sample_rate().0;
        let dev_channels = config.channels() as usize;

        // Resample from WAV rate to device rate if they differ.
        let resampled: Vec<f32> = if dev_rate != sample_rate {
            // Simple linear interpolation resampler (same approach as audio_cpal.rs).
            let ratio = sample_rate as f64 / dev_rate as f64;
            let out_len = (samples_f32.len() as f64 / channels as f64 / ratio) as usize * channels;
            let mut out = Vec::with_capacity(out_len);
            // Resample per channel then interleave.
            for ch in 0..channels {
                let channel_samples: Vec<f32> = samples_f32
                    .iter()
                    .skip(ch)
                    .step_by(channels)
                    .copied()
                    .collect();
                let out_frames = (channel_samples.len() as f64 / ratio) as usize;
                let mut ch_out: Vec<f32> = Vec::with_capacity(out_frames);
                let mut pos: f64 = 0.0;
                while (pos + 1.0) < channel_samples.len() as f64 {
                    let lo = pos.floor() as usize;
                    let hi = lo + 1;
                    let frac = (pos - lo as f64) as f32;
                    let a = channel_samples[lo];
                    let b = if hi < channel_samples.len() { channel_samples[hi] } else { a };
                    ch_out.push(a + (b - a) * frac);
                    pos += ratio;
                }
                // Interleave: we need all channels at the same frame count.
                if out.is_empty() {
                    out.resize(ch_out.len() * channels, 0.0);
                }
                for (i, s) in ch_out.iter().enumerate() {
                    if ch + i * channels < out.len() {
                        out[ch + i * channels] = *s;
                    }
                }
            }
            out
        } else {
            samples_f32.clone()
        };

        // Upmix or downmix to device channel count.
        // WAV channels -> device channels by repeating or dropping.
        let final_samples: Vec<f32> = if dev_channels == channels {
            resampled
        } else {
            // Per-frame: take the WAV frame and replicate mono to all dev channels,
            // or downmix multi-ch WAV to the device's channel count.
            let wav_frames = resampled.len() / channels.max(1);
            let mut out = Vec::with_capacity(wav_frames * dev_channels);
            for frame in 0..wav_frames {
                let start = frame * channels;
                for dc in 0..dev_channels {
                    let src = if channels == 1 {
                        resampled[start]
                    } else {
                        // Average to mono then broadcast, or map channel by channel.
                        let wch = dc.min(channels - 1);
                        resampled[start + wch]
                    };
                    out.push(src);
                }
            }
            out
        };

        // Shared cursor into the final sample buffer.
        let samples_arc = std::sync::Arc::new(final_samples);
        let cursor = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let done_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

        let samples_cb = std::sync::Arc::clone(&samples_arc);
        let cursor_cb = std::sync::Arc::clone(&cursor);
        let done_cb = std::sync::Arc::clone(&done_flag);

        let build_and_play = |fmt: cpal::SampleFormat| -> Result<cpal::Stream, String> {
            match fmt {
                cpal::SampleFormat::F32 => {
                    let s = std::sync::Arc::clone(&samples_cb);
                    let c = std::sync::Arc::clone(&cursor_cb);
                    let d = std::sync::Arc::clone(&done_cb);
                    device.build_output_stream(
                        &config.clone().into(),
                        move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                            let mut pos = c.lock().unwrap();
                            let total = s.len();
                            for o in out.iter_mut() {
                                if *pos < total {
                                    *o = s[*pos];
                                    *pos += 1;
                                } else {
                                    *o = 0.0;
                                    d.store(true, std::sync::atomic::Ordering::SeqCst);
                                }
                            }
                        },
                        |err| eprintln!("[play_audio_file] cpal error: {err}"),
                        None,
                    ).map_err(|e| format!("build_output_stream: {e}"))
                }
                cpal::SampleFormat::I16 => {
                    let s = std::sync::Arc::clone(&samples_cb);
                    let c = std::sync::Arc::clone(&cursor_cb);
                    let d = std::sync::Arc::clone(&done_cb);
                    device.build_output_stream(
                        &config.clone().into(),
                        move |out: &mut [i16], _: &cpal::OutputCallbackInfo| {
                            let mut pos = c.lock().unwrap();
                            let total = s.len();
                            for o in out.iter_mut() {
                                if *pos < total {
                                    *o = (s[*pos] * 32767.0) as i16;
                                    *pos += 1;
                                } else {
                                    *o = 0;
                                    d.store(true, std::sync::atomic::Ordering::SeqCst);
                                }
                            }
                        },
                        |err| eprintln!("[play_audio_file] cpal error: {err}"),
                        None,
                    ).map_err(|e| format!("build_output_stream: {e}"))
                }
                cpal::SampleFormat::I32 => {
                    let s = std::sync::Arc::clone(&samples_cb);
                    let c = std::sync::Arc::clone(&cursor_cb);
                    let d = std::sync::Arc::clone(&done_cb);
                    device.build_output_stream(
                        &config.clone().into(),
                        move |out: &mut [i32], _: &cpal::OutputCallbackInfo| {
                            let mut pos = c.lock().unwrap();
                            let total = s.len();
                            for o in out.iter_mut() {
                                if *pos < total {
                                    *o = (s[*pos] * 2147483647.0) as i32;
                                    *pos += 1;
                                } else {
                                    *o = 0;
                                    d.store(true, std::sync::atomic::Ordering::SeqCst);
                                }
                            }
                        },
                        |err| eprintln!("[play_audio_file] cpal error: {err}"),
                        None,
                    ).map_err(|e| format!("build_output_stream: {e}"))
                }
                other => Err(format!("unsupported output sample format: {other:?}")),
            }
        };

        let stream = build_and_play(config.sample_format())?;
        stream.play().map_err(|e| format!("stream.play: {e}"))?;

        // Poll until playback finishes (all samples consumed) or we time out
        // (~10 seconds max to avoid a hang if the done flag is never set).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if done_flag.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            {
                let pos = cursor.lock().unwrap();
                if *pos >= samples_arc.len() {
                    break;
                }
            }
            if std::time::Instant::now() > deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // Small tail so the last buffer can drain through the device.
        std::thread::sleep(std::time::Duration::from_millis(200));
        drop(stream);
        Ok(())
    })
    .await
    .map_err(|e| format!("spawn_blocking: {e}"))?
}

// ---------------------------------------------------------------------------
// Desktop notification command
// ---------------------------------------------------------------------------

/// Show a desktop notification using notify-send (Linux) or equivalent.
/// Falls back silently on unsupported platforms or when notify-send is absent.
// async on purpose (also `save_notification_prefs`, `set_edge_strip`, `chat_open`):
// these can BUILD a window, and on Windows a window built inside a plain
// synchronous command can hang and stay blank. Found by the two-client self-test.
#[tauri::command]
pub async fn show_notification(
    app: tauri::AppHandle,
    title: String,
    body: String,
    media_url: Option<String>,
    reply: Option<crate::notify_popup::ReplyTarget>,
) -> Result<(), String> {
    deliver_notification(&app, title, body, media_url, reply, None)
}

/// Show one notification the way the person chose. Also used for Discord's and others' (`web_chats/mod.rs`).
pub(crate) fn deliver_notification(
    app: &tauri::AppHandle,
    title: String,
    body: String,
    media_url: Option<String>,
    reply: Option<crate::notify_popup::ReplyTarget>,
    web: Option<crate::notify_popup::WebTarget>,
) -> Result<(), String> {
    // "off": no pop-ups of any kind. Nothing is built, spawned or sent.
    // Busy: the same, for every app Farder shows. Unread marks still count.
    let style = notification_popup_style();
    if style == "off" || crate::presence::availability::busy() {
        return Ok(());
    }
    // A game fills the screen the pop-up would cover: nothing, or (in `push`) one small card.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if crate::popup_place::desktop::now(app) == crate::popup_place::InGame::Nothing {
        return Ok(());
    }
    // Default: Farder's own skinned pop-up window (drawn locally, themed, never
    // copied into the OS notification history). `popupStyle: "system"` in the
    // notification prefs opts back into the OS toast below.
    if style != "system" {
        match crate::notify_popup::push(app, title.clone(), body.clone(), media_url, reply, web) {
            Ok(()) => return Ok(()),
            Err(e) => eprintln!("[notify] pop-up window unavailable, using the OS toast: {e}"),
        }
    }
    if let Some(mut c) = toast_command(&title, &body) {
        let _ = c.spawn();
    }
    Ok(())
}

/// The program that shows a system notification. Title and body are always handed over as DATA (environment or
/// arguments), never made part of the script text.
fn toast_command(title: &str, body: &str) -> Option<std::process::Command> {
    let plain = |s: &str| s.replace('\0', "");
    let (title, body) = (plain(title), plain(body));
    #[cfg(target_os = "linux")]
    {
        let mut c = std::process::Command::new("notify-send");
        c.arg("--").arg(title).arg(body);
        Some(c)
    }
    #[cfg(target_os = "windows")]
    {
        const SCRIPT: &str = "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
             $template = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
             $template.SelectSingleNode('//text[@id=1]').InnerText = $env:FARDER_TOAST_TITLE; \
             $template.SelectSingleNode('//text[@id=2]').InnerText = $env:FARDER_TOAST_BODY; \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Farder').Show([Windows.UI.Notifications.ToastNotification]::new($template));";
        let short = |s: String| s.chars().take(1000).collect::<String>();
        let mut c = std::process::Command::new("powershell");
        c.args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", SCRIPT])
            .env("FARDER_TOAST_TITLE", short(title))
            .env("FARDER_TOAST_BODY", short(body));
        Some(c)
    }
    #[cfg(target_os = "macos")]
    {
        let mut c = std::process::Command::new("osascript");
        c.args(["-e", "on run argv", "-e", "display notification (item 2 of argv) with title (item 1 of argv)", "-e", "end run", "--"])
            .arg(title).arg(body);
        Some(c)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    { let _ = (title, body); None }
}

/// What a pop-up may say (`popupContent`): "full", "sender" or "hidden".
pub(crate) fn notification_popup_content() -> String {
    std::fs::read_to_string(farder_data_dir().join("notifications.json")).ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("popupContent").and_then(|c| c.as_str()).map(str::to_string))
        .unwrap_or_else(|| "full".to_string())
}

#[cfg(test)]
mod toast_tests {
    #[test]
    fn text_is_never_part_of_the_script() {
        let evil = "\u{2019}); Start-Process calc; (\u{2018}' \" \\ $(x)";
        let c = super::toast_command(evil, evil).expect("a desktop");
        #[cfg(target_os = "linux")]
        assert_eq!(c.get_args().collect::<Vec<_>>(), ["--", evil, evil]);
        #[cfg(target_os = "windows")]
        assert!(c.get_args().all(|a| !a.to_string_lossy().contains("calc")));
        let _ = c;
    }
}

// ---------------------------------------------------------------------------
// Notification preferences commands
// ---------------------------------------------------------------------------

/// `"skinned"` (default), `"system"` or `"off"`, from `popupStyle` in
/// notifications.json. Anything unreadable or unrecognised is the default.
pub(crate) fn notification_popup_style() -> String {
    popup_style_from(notification_prefs().as_ref())
}

pub(crate) fn notification_prefs() -> Option<serde_json::Value> {
    std::fs::read_to_string(farder_data_dir().join("notifications.json")).ok().and_then(|s| serde_json::from_str(&s).ok())
}

/// The decision, separated from the file read so it can be tested.
pub(crate) fn popup_style_from(prefs: Option<&serde_json::Value>) -> String {
    match prefs.and_then(|v| v.get("popupStyle")).and_then(|p| p.as_str()) {
        Some("system") => "system".to_string(),
        Some("off") => "off".to_string(),
        _ => "skinned".to_string(),
    }
}

#[tauri::command]
pub fn get_notification_prefs() -> Result<serde_json::Value, String> {
    let path = farder_data_dir().join("notifications.json");
    let data = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        // Default prefs
        serde_json::json!({
            "dmNotifications": "all",
            "dmAllowedUsers": [],
            "servers": {},
            "mentionNotifications": true,
            "keywords": [],
            "mutedUsers": []
        }).to_string()
    });
    let v: serde_json::Value = serde_json::from_str(&data).map_err(|e| e.to_string())?;
    Ok(v)
}

#[tauri::command]
pub async fn save_notification_prefs(app: tauri::AppHandle, prefs: serde_json::Value) -> Result<(), String> {
    let path = farder_data_dir().join("notifications.json");
    std::fs::write(&path, prefs.to_string()).map_err(|e| e.to_string())?;
    // The pop-up window is a whole extra browser process. Keep it only while the
    // chosen style needs it: leaving "skinned" frees it now, returning builds it.
    if popup_style_from(Some(&prefs)) == "skinned" {
        let _ = crate::notify_popup::ensure_window(&app);
    } else {
        crate::notify_popup::close_window(&app);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// DM E2EE commands
// ---------------------------------------------------------------------------

/// Encrypt a plaintext string for a DM peer, returning hex-encoded ciphertext.
///
/// The shared secret is derived from our Ed25519 signing key and the peer's
/// Ed25519 verifying key via X25519 ECDH.  The resulting 32-byte secret is
/// used directly as the AES-256-GCM key.
#[tauri::command]
pub fn dm_encrypt(
    state: State<'_, Arc<AppState>>,
    their_public_key: String,
    plaintext: String,
) -> Result<String, String> {
    let our_sk = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        lock.ok_or_else(|| "no identity — unlock your identity first".to_string())?
    };
    let their_pk = parse_public_key(&their_public_key)?;
    let shared = farder_crypto::key_exchange::derive_dm_shared_secret(&our_sk, their_pk.as_bytes())
        .map_err(|e| e.to_string())?;
    let ciphertext = farder_crypto::encryption::encrypt(&shared, plaintext.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(hex::encode(ciphertext))
}

/// Decrypt a hex-encoded ciphertext from a DM peer, returning the plaintext string.
#[tauri::command]
pub fn dm_decrypt(
    state: State<'_, Arc<AppState>>,
    their_public_key: String,
    ciphertext_hex: String,
) -> Result<String, String> {
    let our_sk = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        lock.ok_or_else(|| "no identity — unlock your identity first".to_string())?
    };
    let their_pk = parse_public_key(&their_public_key)?;
    let shared = farder_crypto::key_exchange::derive_dm_shared_secret(&our_sk, their_pk.as_bytes())
        .map_err(|e| e.to_string())?;
    let ciphertext = hex::decode(&ciphertext_hex).map_err(|e| e.to_string())?;
    let plaintext_bytes = farder_crypto::encryption::decrypt(&shared, &ciphertext)
        .map_err(|e| e.to_string())?;
    String::from_utf8(plaintext_bytes).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Media stream commands (replaces the old voice arms)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn join_channel_media(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64) -> Result<(), String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::JoinChannelMedia { channel_id })
        .await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn leave_channel_media(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64) -> Result<(), String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::LeaveChannelMedia { channel_id })
        .await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn get_media_state(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64) -> Result<serde_json::Value, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::GetMediaState { channel_id })
        .await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::MediaStateResp { participants } => Ok(serde_json::to_value(participants).unwrap()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn join_stream(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64) -> Result<Vec<u8>, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::JoinStream { channel_id })
        .await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::StreamSessionStarted { session_id } => Ok(session_id.to_vec()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn leave_stream(state: State<'_, Arc<AppState>>, server_id: String) -> Result<(), String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::LeaveStream)
        .await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

fn parse_track_kind(kind: &str) -> Result<farder_protocol::server::TrackKind, String> {
    match kind {
        "audio" | "Audio" => Ok(farder_protocol::server::TrackKind::Audio),
        "camera" | "Camera" => Ok(farder_protocol::server::TrackKind::Camera),
        "video" | "Video" => Ok(farder_protocol::server::TrackKind::Video),
        "screenAudio" | "screen_audio" | "ScreenAudio" => {
            Ok(farder_protocol::server::TrackKind::ScreenAudio)
        }
        other => Err(format!("invalid track kind: {other}")),
    }
}

#[tauri::command]
pub async fn enable_track(state: State<'_, Arc<AppState>>, server_id: String, kind: String) -> Result<(), String> {
    let kind = parse_track_kind(&kind)?;
    let response = bridge::send_request(&state, &server_id, ServerRequest::EnableTrack { kind })
        .await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn disable_track(state: State<'_, Arc<AppState>>, server_id: String, kind: String) -> Result<(), String> {
    let kind = parse_track_kind(&kind)?;
    let response = bridge::send_request(&state, &server_id, ServerRequest::DisableTrack { kind })
        .await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn set_deafen(state: State<'_, Arc<AppState>>, server_id: String, deafened: bool) -> Result<(), String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::SetDeafen { deafened })
        .await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

#[tauri::command]
pub async fn offer_stream_key(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    kind: String,
    wrapped_keys: Vec<(Vec<u8>, Vec<u8>)>,
) -> Result<(), String> {
    use farder_crypto::identity::PublicKey;
    let kind = parse_track_kind(&kind)?;
    let wrapped: Vec<(PublicKey, Vec<u8>)> = wrapped_keys.into_iter()
        .map(|(pk_bytes, wrapped)| {
            if pk_bytes.len() != 32 { return Err("pubkey must be 32 bytes".to_string()); }
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&pk_bytes);
            Ok((PublicKey::from_bytes(arr), wrapped))
        })
        .collect::<Result<_, _>>()?;
    let response = bridge::send_request(&state, &server_id,
        ServerRequest::OfferStreamKey { kind, wrapped_keys: wrapped })
        .await.map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Voice controller commands (sub-project #3.3 Task 11)
//
// Thin wrappers around `VoiceController`. The controller owns the audio
// pipeline + per-peer recv tasks; these commands just translate frontend
// invocations into controller calls and (for `voice_join`) construct the
// per-call `QuinnServerSession` adapter that wraps the right
// `ServerConnection` from `AppState::servers`.
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn voice_join(
    voice: State<'_, Arc<crate::voice::VoiceController>>,
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
) -> Result<(), String> {
    let server_conn = state.get_server(&server_id)?;
    crate::voice::keys::set(read_voice_keys());
    // Apply the saved mic sensitivity and clean-up before the send task spawns.
    crate::voice::apm::set(read_sound_cleaning());
    voice.set_speak_threshold(crate::voice::sensitivity_to_threshold(read_voice_sensitivity()));
    let session = crate::voice_bridge::QuinnServerSession::new(
        Arc::clone(&state),
        server_id.clone(),
        channel_id,
    )?;
    let config = crate::voice::JoinConfig {
        mode: if read_voice_mode() == "PushToTalk" {
            crate::voice::VoiceMode::PushToTalk
        } else {
            crate::voice::VoiceMode::OpenMic
        },
        peer_volumes: read_peer_volumes(),
        connection: Some(server_conn.connection.clone()),
        input_device: read_input_device(),
        output_device: read_output_device(),
    };
    voice
        .join_with_config(
            channel_id,
            Arc::new(session) as Arc<dyn crate::voice::ServerSession>,
            config,
        )
        .await
}

#[tauri::command]
pub async fn voice_set_peer_volume(
    voice: State<'_, Arc<crate::voice::VoiceController>>,
    pubkey_hex: String,
    volume: f32,
) -> Result<(), String> {
    let clamped = volume.clamp(0.0, 2.0);
    persist_peer_volume(&pubkey_hex, clamped)?;
    voice.set_peer_volume(pubkey_hex, clamped).await
}

#[tauri::command]
pub async fn voice_set_screen_audio_gain(
    voice: State<'_, Arc<crate::voice::VoiceController>>,
    pubkey_hex: String,
    gain: f32,
) -> Result<(), String> {
    voice.set_screen_audio_gain(pubkey_hex, gain).await
}

#[tauri::command]
pub async fn voice_leave(
    voice: State<'_, Arc<crate::voice::VoiceController>>,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    if let Some(l) = state.direct_line.lock().unwrap().take() { l.close(); }
    voice.leave().await
}

#[tauri::command]
pub async fn list_display_sources() -> Result<Vec<crate::display::DisplaySource>, String> {
    crate::display::make_display_backend().enumerate_sources()
}

#[tauri::command]
pub async fn voice_start_screen_share(
    voice: State<'_, Arc<crate::voice::VoiceController>>,
    fps: u32,
    max_width: u32,
    max_height: u32,
    source_id: Option<String>,
    sound: Option<String>,
    picture: Option<bool>,
) -> Result<Option<String>, String> {
    voice.start_screen_share_with(picture.unwrap_or(true), fps, max_width, max_height, source_id, sound).await
}

/// Takes the picture away from what is shared and goes on with its sound.
#[tauri::command]
pub async fn voice_share_sound_only(voice: State<'_, Arc<crate::voice::VoiceController>>) -> Result<(), String> {
    voice.share_sound_only_now().await
}

#[tauri::command]
pub async fn voice_stop_screen_share(
    voice: State<'_, Arc<crate::voice::VoiceController>>,
) -> Result<(), String> {
    voice.stop_screen_share().await
}

/// Lets this app's own page (and nothing else) use the camera, so Windows' web view does not ask a second time after the
/// person clicked the button. Other pages in Farder have web views of their own and gain nothing.
#[tauri::command]
pub async fn allow_own_camera(window: tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(windows)]
    {
        let url = window.url().map_err(|e| e.to_string())?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        window.with_webview(move |view| unsafe {
            use webview2_com::{Microsoft::Web::WebView2::Win32::*, SetPermissionStateCompletedHandler};
            use windows_core_061::{Interface, HSTRING};
            let tx = std::sync::Arc::new(std::sync::Mutex::new(Some(tx)));
            let said = tx.clone();
            let set = || -> windows_core_061::Result<()> {
                let profile = view.controller().CoreWebView2()?.cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile4>()?;
                profile.SetPermissionState(COREWEBVIEW2_PERMISSION_KIND_CAMERA, &HSTRING::from(url.origin().ascii_serialization()), COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                    &SetPermissionStateCompletedHandler::create(Box::new(move |_| { if let Some(t) = said.lock().unwrap().take() { let _ = t.send(()); } Ok(()) })))
            };
            // An older WebView2 without this asks the person itself.
            if let Err(e) = set() { eprintln!("[camera] permission: {e}"); if let Some(t) = tx.lock().unwrap().take() { let _ = t.send(()); } }
        }).map_err(|e| e.to_string())?;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), rx).await;
    }
    #[cfg(not(windows))]
    let _ = window;
    Ok(())
}

/// Turns the own camera on for the others in the call.
#[tauri::command]
pub async fn voice_start_camera(voice: State<'_, Arc<crate::voice::VoiceController>>) -> Result<(), String> {
    voice.start_camera().await
}

/// One compressed picture of it, as base64.
#[tauri::command]
pub async fn voice_send_camera(voice: State<'_, Arc<crate::voice::VoiceController>>, data: String, key: bool) -> Result<(), String> {
    use base64::Engine;
    voice.send_camera(base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| e.to_string())?, key).await;
    Ok(())
}

#[tauri::command]
pub async fn voice_stop_camera(voice: State<'_, Arc<crate::voice::VoiceController>>) -> Result<(), String> {
    voice.stop_camera().await
}

#[tauri::command]
pub async fn voice_request_keyframe(
    voice: State<'_, Arc<crate::voice::VoiceController>>,
) -> Result<(), String> {
    voice.request_keyframe().await;
    Ok(())
}

#[tauri::command]
pub async fn voice_set_mute(
    voice: State<'_, Arc<crate::voice::VoiceController>>,
    muted: bool,
) -> Result<(), String> {
    voice.set_mute(muted).await
}

#[tauri::command]
pub async fn voice_set_deafen(
    voice: State<'_, Arc<crate::voice::VoiceController>>,
    deafened: bool,
) -> Result<(), String> {
    voice.set_deafen(deafened).await
}

#[tauri::command]
pub async fn voice_get_state(
    voice: State<'_, Arc<crate::voice::VoiceController>>,
) -> Result<crate::voice::VoiceState, String> {
    Ok(voice.state().await)
}

#[tauri::command]
pub async fn list_audio_output_devices() -> Result<Vec<crate::screen_audio::OutputDevice>, String> {
    crate::screen_audio::list_output_devices()
}

// ---------------------------------------------------------------------------
// Local server management commands
// ---------------------------------------------------------------------------

/// Resolve the create-server relay choice into an optional (relay addr, cert fp).
/// `None` means a direct server. Validates self-host inputs.
fn resolve_relay_choice(
    mode: &str,
    addr: Option<&str>,
    fp: Option<&str>,
) -> Result<Option<(std::net::SocketAddr, Vec<u8>)>, String> {
    match mode {
        "direct" => Ok(None),
        "farder" => crate::default_relay::default_relay()
            .map(Some)
            .ok_or_else(|| "the Farder default relay is not configured in this build".to_string()),
        "selfhost" => {
            let addr = addr.unwrap_or("").trim();
            let fp = fp.unwrap_or("").trim();
            let sock: std::net::SocketAddr = addr
                .parse()
                .map_err(|_| format!("invalid relay address '{}' (expected host:port)", addr))?;
            let fp_bytes = hex::decode(fp).map_err(|_| "relay fingerprint must be hexadecimal".to_string())?;
            if fp_bytes.len() != 32 {
                return Err(format!(
                    "relay fingerprint must be 64 hex characters (32 bytes); got {} bytes",
                    fp_bytes.len()
                ));
            }
            Ok(Some((sock, fp_bytes)))
        }
        other => Err(format!("unknown relay mode '{}'", other)),
    }
}

#[tauri::command]
pub async fn create_local_server(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    procs: State<'_, crate::server_manager::ServerProcesses>,
    name: String,
    template: String,
    privacy: String,
    icon_path: Option<String>,
    relay_mode: String,            // "farder" | "selfhost" | "direct"
    relay_addr: Option<String>,    // self-host only
    relay_fp: Option<String>,      // self-host only
) -> Result<serde_json::Value, String> {
    // Refuse to create a duplicate local server. Names are unique per machine
    // because they map to a single data directory — letting "1" exist twice
    // means two server processes fighting over one SQLite database, which
    // produces hard-to-diagnose corruption.
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() {
        return Err("server name cannot be empty".to_string());
    }
    if let Some(dup) = load_server_entries()
        .into_iter()
        .find(|e| e.local.is_some() && e.name.eq_ignore_ascii_case(trimmed_name))
    {
        return Err(format!(
            "A local server named '{}' already exists at {}. Pick a different name or delete the existing one first.",
            dup.name, dup.id
        ));
    }

    let relay = resolve_relay_choice(&relay_mode, relay_addr.as_deref(), relay_fp.as_deref())?;

    // Load the owner keypair up front (needed for both paths).
    let keypair = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        match lock.as_ref() {
            Some(bytes) => Keypair::from_signing_key_bytes(bytes),
            None => return Err("no identity keypair set -- unlock your identity first".to_string()),
        }
    };

    let (info, child) = crate::server_manager::spawn_server(
        &name,
        &template,
        &privacy,
        relay.as_ref().map(|(a, fp)| farder_protocol::default_relay::with_spares(*a, fp).into_iter().map(|(a, _)| a).collect()),
    )?;
    let port = info.port;
    let relayed = info.relayed;
    let local_data_dir = info.data_dir.clone();
    let local_template = info.template.clone();
    procs.register(info, child);

    // Connect + obtain the entry id (relay link or 127.0.0.1:port).
    let (conn, send, recv, session_token, address, endpoint) = if let Some((relay_addr, cert_fp)) = relay {
        let target = crate::connection::RelayTarget {
            relay_addr,
            server_id: crate::server_manager::server_id(&local_data_dir)?.to_vec(),
            cert_fp,
            invite_token: String::new(), // owner: no invite
        };
        // Wait for the just-spawned local server to register with the relay,
        // then connect. We give it a ~1s head start and poll GENTLY (every
        // ~1.5s) rather than hammering: rapid retries open a fresh relay
        // connection each time and would trip the relay's per-IP rate limit,
        // which then refuses the server's own registration too (deadlocking it).
        let mut last_error = String::from("no answer");
        let connected = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            loop {
                match crate::connection::connect_via_any_relay(&target, &keypair, None).await {
                    Ok(t) => return t,
                    Err(e) => {
                        last_error = format!("{e:#}");
                        tokio::time::sleep(std::time::Duration::from_millis(1500)).await
                    }
                }
            }
        })
        .await;
        let (endpoint, conn, send, recv, session_token) = match connected {
            Ok(t) => t,
            Err(_) => {
                crate::server_manager::stop_server(&procs, port)?;
                return Err(format!("could not reach the new server through the relay within 30 seconds ({last_error})"));
            }
        };
        let link = crate::connection::build_relay_link(&target, "");
        (conn, send, recv, session_token, link, endpoint)
    } else {
        let address = format!("127.0.0.1:{}", port);
        // Wait for the direct server to be ready (poll up to 5 seconds).
        let ready = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if let Ok(endpoint) = crate::tls::make_client_endpoint() {
                    if let Ok(addr) = address.parse::<std::net::SocketAddr>() {
                        if let Ok(connecting) = endpoint.connect(addr, "farder-server") {
                            if let Ok(conn) = connecting.await {
                                conn.close(0u32.into(), b"probe");
                                return;
                            }
                        }
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        })
        .await;
        if ready.is_err() {
            crate::server_manager::stop_server(&procs, port)?;
            return Err("server failed to start within 5 seconds".to_string());
        }
        let endpoint = make_client_endpoint().map_err(|e| e.to_string())?;
        let addr: std::net::SocketAddr = address.parse().map_err(|e: std::net::AddrParseError| e.to_string())?;
        let (conn, send, recv, session_token) =
            match connect_and_authenticate(endpoint.clone(), addr, &keypair, None, None).await {
                Ok(t) => t,
                Err(e) => {
                    let _ = crate::server_manager::stop_server(&procs, port);
                    return Err(e.to_string());
                }
            };
        (conn, send, recv, session_token, address, endpoint)
    };

    let media_dispatcher = std::sync::Arc::new(crate::voice::MediaInboundDispatcher::default());
    {
        let dispatcher_for_loop = media_dispatcher.clone();
        let conn_for_loop = conn.clone();
        tokio::spawn(async move {
            loop {
                match conn_for_loop.read_datagram().await {
                    Ok(bytes) => dispatcher_for_loop.dispatch(bytes).await,
                    Err(quinn::ConnectionError::ApplicationClosed { .. })
                    | Err(quinn::ConnectionError::ConnectionClosed { .. })
                    | Err(quinn::ConnectionError::LocallyClosed)
                    | Err(quinn::ConnectionError::TimedOut) => break,
                    Err(_) => break,
                }
            }
        });
    }

    // Store connection
    let server_conn = Arc::new(ServerConnection {
        endpoint,
        connection: conn,
        send_stream: tokio::sync::Mutex::new(send),
        next_request_id: AtomicU32::new(1),
        pending_requests: Mutex::new(HashMap::new()),
        event_reader_handle: Mutex::new(None),
        server_name: Mutex::new(name.clone()),
        media_dispatcher,
        session_token,
        relayed,
        on_fallback: Mutex::new(None),
        moved_to: Mutex::new(None),
        server_version: AtomicU32::new(1),
        outbox_sent: Default::default(),
    });

    let handle = bridge::spawn_event_reader(app.clone(), address.clone(), Arc::clone(&server_conn), recv);
    *server_conn.event_reader_handle.lock().unwrap() = Some(handle);

    {
        let before = state.servers.lock().unwrap().insert(address.clone(), Arc::clone(&server_conn));
        if let Some(old) = before { old.end(b"replaced"); }
    }

    // Save to server list (with local config so we can respawn on relaunch)
    save_server_entry_with_config(&address, &name, Some(LocalServerConfig {
        data_dir: local_data_dir,
        template: local_template,
    }));

    // Set server avatar if provided
    if let Some(path) = icon_path {
        if let Ok(data) = std::fs::read(&path) {
            let dir = farder_data_dir().join("server_avatars");
            let _ = std::fs::create_dir_all(&dir);
            let safe_name = address.replace([':', '.', '/'], "_");
            let avatar_path = dir.join(format!("{}.png", safe_name));
            let _ = std::fs::write(&avatar_path, &data);
        }
    }

    // Fetch server info
    let response = bridge::send_request(
        &state,
        &address,
        ServerRequest::GetServerInfo,
    )
    .await
    .map_err(|e| e.to_string())?;

    match response {
        ServerResponse::ServerInfo {
            name: srv_name,
            member_count,
            channels,
            categories,
            roles,
            owner_public_key,
            server_id: log_server_id,
        } => {
            *server_conn.server_name.lock().unwrap() = srv_name.clone();
            // Sync our signed profile to the newly created server in the background.
            {
                let state_arc: Arc<AppState> = Arc::clone(state.inner());
                let sid = address.clone();
                tokio::spawn(async move {
                    if let Err(e) = crate::profile_sync::push_profile_on_connect(&state_arc, &sid).await {
                        eprintln!("[profile-sync] push after create to {} failed: {}", sid, e);
                    }
                });
            }
            // Negotiate v2 on this freshly-created connection too: a server the
            // user just created is the FIRST one they'll open, so its connection
            // must be v2-negotiated before the frontend's `get_server_info_v2`.
            negotiate_protocol(&state, &address).await;
            // This server does not know yet whether this person is away or busy.
            crate::presence::PRESENCE_WAKE.notify_one();

            Ok(serde_json::json!({
                "address": address,
                "server_name": srv_name,
                "member_count": member_count,
                "channels": channels,
                "categories": categories,
                "roles": roles,
                "owner_public_key": owner_public_key,
                "relayed": relayed,
                "server_id": log_server_id,
            }))
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

#[tauri::command]
pub fn stop_local_server(
    procs: State<'_, crate::server_manager::ServerProcesses>,
    port: u16,
) -> Result<(), String> {
    crate::server_manager::stop_server(&procs, port)
}

#[tauri::command]
pub fn get_local_servers(
    procs: State<'_, crate::server_manager::ServerProcesses>,
) -> Vec<crate::server_manager::ManagedServer> {
    procs.list()
}

#[tauri::command]
pub fn list_templates() -> Vec<serde_json::Value> {
    vec![
        serde_json::json!({
            "id": "blank",
            "name": "Blank",
            "description": "Empty server — start from scratch"
        }),
        serde_json::json!({
            "id": "friend-group",
            "name": "Friends",
            "description": "Casual hangout for a small group of friends"
        }),
        serde_json::json!({
            "id": "gaming-community",
            "name": "Gaming",
            "description": "Voice lobbies, LFG, and game channels"
        }),
        serde_json::json!({
            "id": "organization",
            "name": "Organization",
            "description": "Teams, projects, and announcements"
        }),
        serde_json::json!({
            "id": "public-community",
            "name": "Community",
            "description": "Public community with moderation tools"
        }),
    ]
}

/// Find and kill any orphan farder-server processes pointing at the given
/// data directory. Used at startup to clean up zombies left over from prior
/// dev sessions where the Tauri exit hook didn't fire (Ctrl+C in dev,
/// kill -9, OOM, crashes). Each orphan against the same SQLite DB is a
/// concurrency hazard.
///
/// Best-effort: uses `pgrep -af farder-server` on Unix, PowerShell on Windows.
fn reap_orphan_servers_for_data_dir(data_dir: &str) {
    #[cfg(unix)]
    {
        let output = match std::process::Command::new("pgrep")
            .args(["-af", "farder-server"])
            .output()
        {
            Ok(o) => o,
            Err(_) => return, // pgrep not available — skip silently
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        let our_pid = std::process::id();
        for line in stdout.lines() {
            let mut parts = line.splitn(2, ' ');
            let pid_str = match parts.next() {
                Some(p) => p,
                None => continue,
            };
            let cmdline = parts.next().unwrap_or("");
            // Only kill orphans whose --db arg matches OUR data directory.
            if !cmdline.contains(&format!("{data_dir}/server.db")) {
                continue;
            }
            let pid: u32 = match pid_str.parse() {
                Ok(p) => p,
                Err(_) => continue,
            };
            if pid == our_pid {
                continue;
            }
            // SIGKILL — these processes have already escaped graceful shutdown.
            let _ = std::process::Command::new("kill")
                .args(["-9", pid_str])
                .status();
            eprintln!("[restart] Killed orphan farder-server pid {} for data dir {}", pid, data_dir);
        }
    }
    // Windows has no pgrep: without this a server left running by the last session
    // keeps its port, so the new one lands on the next port (a NEW address that
    // everyone who joined the old one can no longer reach) and both share one
    // database.
    #[cfg(windows)]
    crate::server_manager::reap_orphans_windows(data_dir);
    #[cfg(not(any(unix, windows)))]
    let _ = data_dir;
}

/// The list entry of a server hosted here. A relayed server from before servers had keys gets its key now, and with it a new
/// id: its link changes this once, and what is filed under the old link moves along.
fn hosted_link(entry_id: &str, target: Option<&crate::connection::RelayTarget>, data_dir: &str) -> Result<String, String> {
    let Some(t) = target else { return Ok(entry_id.to_string()) };
    let id = crate::server_manager::server_id(data_dir)?;
    // Any other id: this computer took the server over, and keeps the first host's address.
    if farder_crypto::server_key::old_id(std::path::Path::new(data_dir)).is_none_or(|old| t.server_id != old) { return Ok(entry_id.to_string()); }
    let (old, new) = (hex::encode(&t.server_id), hex::encode(id));
    crate::accounts::server_id_changed(&shared_data_dir(), &old, &new);
    Ok(entry_id.replacen(&old, &new, 1))
}

/// Restart any locally-managed servers from the saved server list.
/// Called on app startup before connecting.
#[tauri::command]
pub fn restart_local_servers(
    procs: State<'_, crate::server_manager::ServerProcesses>,
) -> Vec<ServerEntry> {
    let entries = load_server_entries();
    let mut restarted = Vec::new();

    for entry in &entries {
        if let Some(ref local) = entry.local {
            // Our own from before, when only the page was loaded again: it says goodbye and gives its port back.
            let _ = crate::server_manager::stop_server_in(&procs, &local.data_dir);
            reap_orphan_servers_for_data_dir(&local.data_dir);

            // A relayed server's id is its relay link (stable across restarts);
            // respawn it in relay mode and keep the same id. A direct server gets
            // a fresh local port (and id) each launch.
            let target = crate::connection::parse_relay_target(&entry.id);
            let relays = target.as_ref().map(|t| t.relay_addrs());
            let relayed = relays.is_some();
            let link = match hosted_link(&entry.id, target.as_ref(), &local.data_dir) {
                Ok(link) => link,
                Err(e) => {
                    eprintln!("Failed to restart local server '{}': {}", entry.name, e);
                    restarted.push(entry.clone());
                    continue;
                }
            };
            match crate::server_manager::spawn_server_with_data_dir(
                &entry.name,
                &local.template,
                &local.data_dir,
                relays,
                // Keep the address it had, so people who joined can still find it.
                entry.id.strip_prefix("127.0.0.1:").and_then(|p| p.parse::<u16>().ok()),
            ) {
                Ok((info, child)) => {
                    let new_id = if relayed {
                        link
                    } else {
                        format!("127.0.0.1:{}", info.port)
                    };
                    eprintln!("[restart] Respawned '{}' as {}", entry.name, new_id);
                    procs.register(info, child);
                    restarted.push(ServerEntry {
                        id: new_id,
                        name: entry.name.clone(),
                        local: entry.local.clone(),
                        fallbacks: entry.fallbacks.clone(),
                        host_term: entry.host_term.clone(),
                        keep_copy: entry.keep_copy,
                        copy_leave_to_return: entry.copy_leave_to_return,
                        copy_open: entry.copy_open,
                        friends: entry.friends.clone(),
                    });
                }
                Err(e) => {
                    eprintln!("Failed to restart local server '{}': {}", entry.name, e);
                    // Stays in the list, which is written below: one bad start must not lose the server for good.
                    restarted.push(entry.clone());
                }
            }
        } else {
            restarted.push(entry.clone());
        }
    }

    // Update the saved entries with new addresses (ports may differ)
    let _ = std::fs::write(servers_list_path(), serde_json::to_string(&restarted).unwrap());

    restarted
}

// ---------------------------------------------------------------------------
// submit_event — build + sign a MessagePosted event and submit it to the server
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
pub struct EventAcceptedResult {
    pub event_hash: String,
    pub timestamp: u64,
}

#[tauri::command]
pub async fn submit_event(
    state: State<'_, Arc<AppState>>,
    server_id: String,     // connection key (address) — routes the request to the right server
    log_server_id: String, // genesis hash — stamps EventCore.server_id and keys the device chain
    channel_id: u64,
    content: String,
    reply_to: Option<String>, // event-hash ref; None for top-level
    attachments: Vec<AttachmentCapInput>,
) -> Result<EventAcceptedResult, String> {
    use farder_crypto::event_log::EventPayload;

    // Identity (must be unlocked) + device key.
    let identity = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        let bytes = lock.ok_or_else(|| "identity is locked".to_string())?;
        Keypair::from_signing_key_bytes(&bytes)
    };
    let device = crate::device::load_or_create_device_keypair(identity.signing_key_bytes())?;

    // Serialize all chain writes: load → mutate → save must not interleave with
    // concurrent commands (join_log_server, create_invite) that touch the same
    // per-(server,device) state file.  tokio::sync::Mutex is held across awaits.
    let _chain_guard = state.device_chain_lock.lock().await;

    // Per-(server, device) chain state. Keyed by the log server_id (genesis hash).
    let mut ds = crate::device::DeviceState::load(&log_server_id)?
        .unwrap_or_else(|| crate::device::DeviceState::fresh(&device));

    // 1. First time on this server: authorize the device.
    if !ds.authorized {
        let cert = crate::device::device_cert(&identity, &device);
        let da = event_build_next(
            &device,
            &identity,
            &log_server_id,
            ds.last_event_hash.clone(),
            ds.next_seq,
            ds.lamport,
            EventPayload::DeviceAuthorized { cert },
        );
        event_send_submit(&state, &server_id, &da).await?;
        ds.next_seq = da.core.seq + 1;
        ds.last_event_hash = Some(da.hash());
        ds.lamport = da.core.lamport;
        ds.authorized = true;
        ds.save(&log_server_id)?;
    }

    // 2. Build + submit the message event, chaining from the stored head.
    // Map AttachmentCapInputs -> AttachmentCaps, stamping uploader = caller's identity.
    // NOTE: pure construction — no network I/O; correctness is verified in the inline
    // test in farder-crypto's event_log tests (see AttachmentCap round-trip test there).
    let caps: Vec<farder_crypto::event_log::AttachmentCap> = attachments
        .into_iter()
        .map(|a| farder_crypto::event_log::AttachmentCap {
            content_hash: a.content_hash,
            declared_type: a.declared_type,
            size: a.size,
            uploader: identity.public_key(),
        })
        .collect();
    let payload = EventPayload::MessagePosted {
        channel_id,
        content,
        reply_to,
        attachments: caps,
    };
    let msg = event_build_next(
        &device,
        &identity,
        &log_server_id,
        ds.last_event_hash.clone(),
        ds.next_seq,
        ds.lamport,
        payload.clone(),
    );
    let (msg, result) = match event_send_submit(&state, &server_id, &msg).await {
        Ok(r) => (msg, r),
        Err(reason) => {
            // A lost acceptance leaves our chain one behind the server's: recover ONCE.
            let Some(retry) = chain_recover_once(
                &state, &server_id, &log_server_id, &identity, &device, &mut ds, &reason, payload,
            )
            .await?
            else {
                return Err(reason);
            };
            let r = event_send_submit(&state, &server_id, &retry).await?;
            (retry, r)
        }
    };

    // 3. Advance + persist chain state ONLY on confirmed acceptance.
    ds.next_seq = msg.core.seq + 1;
    ds.last_event_hash = Some(msg.hash());
    ds.lamport = msg.core.lamport;
    ds.save(&log_server_id)?;
    Ok(result)
}

/// A submit was refused with `reason`. If it is one of the two chain reasons, ask the server for
/// this device's own newest event and adopt it ONLY if it verifies (signed by THIS device's key,
/// our identity + device, ahead of our head — `farder_e2ee_client::adopt_own_chain_head`). On
/// adoption the new head is persisted and the event is rebuilt + re-signed on it; the caller
/// submits it ONCE. `Ok(None)` means "not recoverable": surface the original error. Never loops.
#[allow(clippy::too_many_arguments)]
async fn chain_recover_once(
    state: &AppState,
    server_id: &str,
    log_server_id: &str,
    identity: &Keypair,
    device: &Keypair,
    ds: &mut crate::device::DeviceState,
    reason: &str,
    payload: farder_crypto::event_log::EventPayload,
) -> Result<Option<farder_crypto::event_log::Event>, String> {
    use farder_e2ee_client::{Actor, ChainState, TransportError};
    if !TransportError::rejected(reason).is_chain_refused() {
        return Ok(None);
    }
    // Sending it first brought the outbox up to date, and what was in there had to be signed again (`outbox.rs`): the chain on
    // disk is the right one then. It may even be shorter than ours, so asking for a newer head would not help.
    if let Some(disk) = crate::device::DeviceState::load(log_server_id)?.filter(|d| d.last_event_hash != ds.last_event_hash) {
        *ds = disk;
        return Ok(Some(event_build_next(device, identity, log_server_id, ds.last_event_hash.clone(), ds.next_seq, ds.lamport, payload)));
    }
    let dev_id = farder_crypto::event_log::device_id(&device.public_key());
    let head = match bridge::send_request(state, server_id, ServerRequest::GetOwnChainHead { device: dev_id }).await {
        Ok(ServerResponse::OwnChainHead { event: Some(e) }) => e,
        _ => return Ok(None),
    };
    let mut chain = ChainState { next_seq: ds.next_seq, last_event_hash: ds.last_event_hash.clone(), lamport: ds.lamport };
    let actor = Actor { device, identity, log_server_id };
    if !farder_e2ee_client::adopt_own_chain_head(&actor, &mut chain, &head) {
        return Ok(None);
    }
    ds.next_seq = chain.next_seq;
    ds.last_event_hash = chain.last_event_hash.clone();
    ds.lamport = chain.lamport;
    ds.save(log_server_id)?;
    Ok(Some(event_build_next(
        device, identity, log_server_id, ds.last_event_hash.clone(), ds.next_seq, ds.lamport, payload,
    )))
}

/// Build the next chained event. We only store the prev hash (not the prev
/// Event), so we construct EventCore directly and sign it.
fn event_build_next(
    device: &Keypair,
    identity: &Keypair,
    server_id: &str,
    prev: Option<String>,
    seq: u64,
    lamport_observed: u64,
    payload: farder_crypto::event_log::EventPayload,
) -> farder_crypto::event_log::Event {
    use farder_crypto::event_log::{device_id, Event, EventCore};
    let core = EventCore {
        server_id: server_id.to_string(),
        author: identity.public_key(),
        device: device_id(&device.public_key()),
        seq,
        prev,
        lamport: lamport_observed + 1,
        timestamp: event_now_secs(),
        payload,
    };
    Event::sign(core, device)
}

fn event_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

async fn event_send_submit(
    state: &AppState,
    server_id: &str,
    event: &farder_crypto::event_log::Event,
) -> Result<EventAcceptedResult, String> {
    let response = bridge::send_request(
        state,
        server_id,
        ServerRequest::SubmitEvent { event: event.clone() },
    )
    .await
    .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::EventAccepted { event_hash, timestamp } => {
            Ok(EventAcceptedResult { event_hash, timestamp })
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// run_e2ee — the shared skeleton for the E2EE vertical (T7-T10)
//
// Every E2EE command (create / add-members / publish-key-package / steward)
// loads the identity + device keypair, then runs a `!Send` body: the vertical
// holds `&FarderMlsStore` across awaits, and `FarderMlsStore` is `Send` but NOT
// `Sync` (rusqlite's Connection holds a RefCell), so those futures are `!Send`
// and cannot run on a Tauri command's `Send` future. The body therefore runs on
// a dedicated current-thread runtime inside `spawn_blocking`, under the same
// `device_chain_lock` critical section as `submit_event`, after the device is
// authorized and the `ChainState` is built from `DeviceState`.
// ---------------------------------------------------------------------------

/// Run one E2EE body on the nested runtime, wired for identity + device +
/// device-chain lock. The body receives the already-authorized `DeviceState`
/// and the `ChainState` built from it; it owns both and must persist them
/// itself (the same load → mutate → save contract as the direct commands).
async fn run_e2ee<F, Fut, T>(
    state: &Arc<AppState>,
    server_id: String,
    log_server_id: String,
    body: F,
) -> Result<T, String>
where
    F: FnOnce(
            Arc<AppState>,
            String,
            String,
            Keypair,
            Keypair,
            crate::device::DeviceState,
            farder_e2ee_client::ChainState,
        ) -> Fut
        + Send
        + 'static,
    Fut: std::future::Future<Output = Result<T, String>>,
    T: Send + 'static,
{
    // Identity (must be unlocked) + device key. Both are Send, so they move
    // into the blocking task where the `Actor` borrows them across awaits.
    let identity = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        let bytes = lock.ok_or_else(|| "identity is locked".to_string())?;
        Keypair::from_signing_key_bytes(&bytes)
    };
    let device = crate::device::load_or_create_device_keypair(identity.signing_key_bytes())?;

    let state_arc = Arc::clone(state);
    let result = tokio::task::spawn_blocking(move || -> Result<T, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;

        rt.block_on(async move {
            // Serialize all chain writes: load → mutate → save must not
            // interleave with concurrent commands (submit_event, create_invite,
            // join_log_server) that touch the same per-(server, device) state
            // file. Held across awaits.
            let _chain_guard = state_arc.device_chain_lock.lock().await;

            // Per-(server, device) chain state. Keyed by the log server_id.
            let mut ds = crate::device::DeviceState::load(&log_server_id)?
                .unwrap_or_else(|| crate::device::DeviceState::fresh(&device));

            authorize_device_if_needed(
                &state_arc,
                &server_id,
                &log_server_id,
                &identity,
                &device,
                &mut ds,
            )
            .await?;

            let chain = farder_e2ee_client::ChainState {
                next_seq: ds.next_seq,
                last_event_hash: ds.last_event_hash.clone(),
                lamport: ds.lamport,
            };

            // The body gets its own clone: the chain guard still borrows
            // `state_arc` and is dropped at the end of this block.
            body(
                Arc::clone(&state_arc),
                server_id,
                log_server_id,
                identity,
                device,
                ds,
                chain,
            )
            .await
        })
    })
    .await
    .map_err(|e| e.to_string())??;

    Ok(result)
}

// ---------------------------------------------------------------------------
// create_e2ee_channel — owner creates an E2EE channel (LOG event, not
// CreateChannel): submit ChannelCreated { class: E2ee }, mint the group + store,
// publish the owner's KeyPackage, then bootstrap so the owner's leaf is
// confirmed. Persists both the device chain and the per-channel MLS state.
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
pub struct CreateE2eeChannelResult {
    pub channel_id: u64,
    pub class: String,
    pub event_hash: String,
}

#[tauri::command]
pub async fn create_e2ee_channel(
    state: State<'_, Arc<AppState>>,
    server_id: String,     // connection key (address) — routes the request
    log_server_id: String, // genesis hash — stamps EventCore.server_id + keys the device chain
    name: String,
) -> Result<CreateE2eeChannelResult, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("channel name cannot be empty".to_string());
    }

    run_e2ee(
        state.inner(),
        server_id,
        log_server_id,
        move |state, server_id, log_server_id, identity, device, ds, chain| async move {
            run_create_e2ee_channel(
                state, server_id, log_server_id, identity, device, name, ds, chain,
            )
            .await
        },
    )
    .await
}

/// The non-Send body of [`create_e2ee_channel`], driven on a current-thread
/// runtime by [`run_e2ee`] (which already holds the device-chain lock,
/// authorized the device, and built `chain` from `ds`).
async fn run_create_e2ee_channel(
    state: Arc<AppState>,
    server_id: String,
    log_server_id: String,
    identity: Keypair,
    device: Keypair,
    name: String,
    mut ds: crate::device::DeviceState,
    mut chain: farder_e2ee_client::ChainState,
) -> Result<CreateE2eeChannelResult, String> {
    use farder_crypto::event_log::E2EE_CHANNEL_ID_FLOOR;
    use farder_e2ee_client::{
        bootstrap_group, create_e2ee_channel, publish_key_package, Actor, ChainState, ChannelKey,
        ChannelSpec,
    };

    // channel_id is CLIENT-chosen and must clear the legacy DB AUTOINCREMENT
    // space (>= E2EE_CHANNEL_ID_FLOOR). The crate validates the floor; we pick
    // a fresh value at/above it (never a hand-rolled small id).
    let channel_id = E2EE_CHANNEL_ID_FLOOR + (rand::random::<u32>() as u64);
    let key = ChannelKey::new(log_server_id.clone(), channel_id)?;
    let spec = ChannelSpec {
        key: key.clone(),
        name,
        // This rung the server only accepts `kind == "text"` with no parent
        // (event_ingest::materialize_channel_created), so encrypted channels are
        // text-only and uncategorized regardless of the legacy type select.
        kind: "text".to_string(),
        parent: None,
    };

    let actor = Actor {
        device: &device,
        identity: &identity,
        log_server_id: &log_server_id,
    };
    let transport = crate::e2ee_transport::E2eeTransportImpl::new(&state, server_id.clone());
    let data_dir = farder_data_dir();

    // Advance + persist the device chain only on accepted events. Each of the
    // three crate calls submits exactly one event and advances `chain` only
    // after the server accepts it, so we sync + save after each (mirrors the
    // per-event save in submit_event).
    let sync_chain = |ds: &mut crate::device::DeviceState, chain: &ChainState| {
        ds.next_seq = chain.next_seq;
        ds.last_event_hash = chain.last_event_hash.clone();
        ds.lamport = chain.lamport;
    };

    // 2. Submit ChannelCreated { class: E2ee } + mint the group/store.
    let mut created = create_e2ee_channel(&transport, &actor, &mut chain, &spec, &data_dir)
        .await
        .map_err(|e| e.to_string())?;
    sync_chain(&mut ds, &chain);
    ds.save(&log_server_id)?;

    // 3. Publish this device's KeyPackage so members can add it (T8).
    let _published = publish_key_package(
        &transport,
        &actor,
        &mut chain,
        &created.store,
        &created.store_instance_hash,
    )
    .await
    .map_err(|e| e.to_string())?;
    sync_chain(&mut ds, &chain);
    ds.save(&log_server_id)?;

    // 4. Bootstrap the creator's own leaf (generation 0 / epoch 0 -> 1).
    let commit = bootstrap_group(
        &transport,
        &actor,
        &mut chain,
        &key,
        &mut created.group,
        &created.store,
        &created.store_instance_hash,
    )
    .await
    .map_err(|e| e.to_string())?;
    sync_chain(&mut ds, &chain);
    ds.save(&log_server_id)?;

    // 5. Persist the per-channel MLS state so T9/T10 can resume the group.
    //    The bootstrap is this identity's first commit here: record it (in the
    //    epoch it was authored in, as the server's commit-rate rule counts it)
    //    so the local refresh policy agrees with the server.
    let mut fresh = crate::mls_state::MlsChannelState {
        generation: 0,
        epoch: commit.local_epoch,
        store_instance_hash: hex::encode(created.store_instance_hash),
        confirmed: true,
        cursor: 0,
        poisoned: None,
        ..Default::default()
    };
    fresh.note_own_commit(commit.local_epoch.saturating_sub(1));
    fresh.save(&log_server_id, channel_id)?;

    // 6. Auto-add current server members (T8): every current member's device is
    //    added to the group so the fresh channel is usable without another
    //    click. Best-effort per member — a member with no (or a non-farder)
    //    key package is skipped with a log line, never failing the create; a
    //    stale-epoch divergence is terminal and surfaces as an error.
    add_current_members_to_group(
        &state,
        &server_id,
        &log_server_id,
        channel_id,
        &identity,
        &device,
        &mut ds,
        &mut chain,
        &key,
        0,
        &created.store,
        &created.store_instance_hash,
        &mut created.group,
    )
    .await?;

    Ok(CreateE2eeChannelResult {
        channel_id,
        class: "E2ee".to_string(),
        event_hash: created.event_hash,
    })
}

// ---------------------------------------------------------------------------
// add_members_to_e2ee_channel + publish_own_key_package (T8)
//
// Both run the same `spawn_blocking` + nested current-thread runtime bridge as
// `create_e2ee_channel` (T7): the E2EE vertical holds `&FarderMlsStore` across
// awaits, and `FarderMlsStore` is `Send` but NOT `Sync`, so those futures are
// `!Send` and cannot run on a Tauri command's `Send` future. The whole
// sequence therefore runs on a dedicated current-thread runtime inside
// `spawn_blocking`, under the same `device_chain_lock` critical section as
// `submit_event` / `create_e2ee_channel`.
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
pub struct AddMembersResult {
    pub added: Vec<AddedE2eeMember>,
    pub skipped: Vec<SkippedE2eeMember>,
    /// Someone else's commit won the epoch, so an add was refused (nothing changed
    /// locally: adds are staged). Every later add in this pass would be refused the
    /// same way, so the pass stopped. The caller applies the winning commit
    /// (`process_mls_control_events`) and runs the add again.
    pub catch_up_needed: bool,
}

#[derive(serde::Serialize)]
pub struct AddedE2eeMember {
    pub identity: String,
    pub device: String,
    pub epoch: u64,
}

#[derive(serde::Serialize)]
pub struct SkippedE2eeMember {
    pub identity: String,
    pub device: Option<String>,
    pub reason: String,
}

#[derive(serde::Serialize)]
pub struct PublishOwnKeyPackageResult {
    pub channel_id: u64,
    /// Empty when `skipped`.
    pub event_hash: String,
    /// True when nothing was published because this device is already a confirmed member (or the channel
    /// is frozen after an equivocation): publishing would have reset that state.
    #[serde(default)]
    pub skipped: bool,
}

/// Authorize this device on the server (one `DeviceAuthorized` event) the first
/// time it acts — mirrors the head of `run_create_e2ee_channel` and
/// `submit_event`. Advances + persists `ds` only on acceptance.
async fn authorize_device_if_needed(
    state: &AppState,
    server_id: &str,
    log_server_id: &str,
    identity: &Keypair,
    device: &Keypair,
    ds: &mut crate::device::DeviceState,
) -> Result<(), String> {
    use farder_crypto::event_log::EventPayload;

    if ds.authorized {
        return Ok(());
    }
    let cert = crate::device::device_cert(identity, device);
    let da = event_build_next(
        device,
        identity,
        log_server_id,
        ds.last_event_hash.clone(),
        ds.next_seq,
        ds.lamport,
        EventPayload::DeviceAuthorized { cert },
    );
    event_send_submit(state, server_id, &da).await?;
    ds.next_seq = da.core.seq + 1;
    ds.last_event_hash = Some(da.hash());
    ds.lamport = da.core.lamport;
    ds.authorized = true;
    ds.save(log_server_id)?;
    Ok(())
}

/// Add every current server member's device to `group` (the steward side of the
/// membership bridge at channel-creation time). Reuses the crate's
/// `fetch_key_packages` / `decode_key_package` / `add_member` — never a
/// hand-rolled MLS path.
///
/// Resilience contract: a member (or one of its devices) with NO published
/// key package, or a key package that fails the farder-credential gate, is
/// SKIPPED with a clear `eprintln!` and a structured reason — it must not fail
/// the whole channel create. A `stale-epoch` divergence from `add_member` is
/// terminal (the local group is then one epoch ahead of the server) and aborts.
///
/// Advances + saves both the device chain and `mls_state.json` after each
/// accepted commit, so a later failure leaves an honest resume point.
async fn add_current_members_to_group(
    state: &AppState,
    server_id: &str,
    log_server_id: &str,
    channel_id: u64,
    identity: &Keypair,
    device: &Keypair,
    ds: &mut crate::device::DeviceState,
    chain: &mut farder_e2ee_client::ChainState,
    key: &farder_e2ee_client::ChannelKey,
    generation: u64,
    store: &farder_mls::store::FarderMlsStore,
    store_instance_hash: &[u8; 32],
    group: &mut farder_mls::group::MlsChannelGroup,
) -> Result<AddMembersResult, String> {
    use farder_crypto::event_log::{Event, EventPayload};
    use farder_e2ee_client::{add_member, Actor, E2eeTransport, StewardContext};
    use farder_mls::group::{decode_key_package, DeclaredMember};

    let members: Vec<MemberInfo> = {
        let response = bridge::send_request(state, server_id, ServerRequest::GetMembers)
            .await
            .map_err(|e| e.to_string())?;
        match response {
            ServerResponse::Members { members } => members,
            ServerResponse::Error { reason } => return Err(reason),
            other => return Err(format!("unexpected response to GetMembers: {:?}", other)),
        }
    };

    let actor = Actor {
        device,
        identity,
        log_server_id,
    };
    let transport = crate::e2ee_transport::E2eeTransportImpl::new(state, server_id.to_string());
    let ctx = StewardContext {
        key,
        generation,
        store,
        store_instance_hash,
    };

    let mut result = AddMembersResult {
        added: Vec::new(),
        skipped: Vec::new(),
        catch_up_needed: false,
    };

    'members: for member in members {
        if member.public_key == identity.public_key() {
            continue; // the owner is already the creator + bootstrapped leaf
        }
        let member_identity = member.public_key.clone();
        let member_name = member.display_name.clone();

        // Enumerate this identity's LIVE devices (the roster carries only the
        // identity, not the device id — leaves are per (identity, device)).
        //
        // `member_live_leaves` is the crate's single definition of "live":
        // authorized, un-revoked (sub-5 S1 widened this fetch to carry
        // `DeviceRevoked`), and cert-unexpired — the same three facts the fold
        // checks in `declared add of a device that is not live (unknown,
        // revoked, or cert-expired)` (`event_log_state.rs:1114-1119`).
        //
        // Filtering HERE is load-bearing, not tidiness (finding F3). `add_member`
        // merges the add into the local group BEFORE it submits, and there is no
        // rollback, so authoring an add the fold will refuse leaves this
        // steward's group one epoch ahead of the server — diverged, and
        // recoverable only by re-provisioning. A revoked-but-still-authorized
        // device is the reachable case: `reprovision_device` revokes the old
        // device and publishes a KeyPackage for the fresh one, and that publish
        // is itself an auto-add trigger, so the old device's surviving
        // KeyPackages would be offered to `add_member` on the very next run.
        let device_ids: Vec<String> = {
            match farder_e2ee_client::member_live_leaves(&transport, &member_identity).await {
                Ok(leaves) => leaves.into_iter().map(|l| l.device).collect(),
                Err(e) => {
                    let reason = format!("fetch device certs: {e}");
                    eprintln!(
                        "E2EE add: skipping member {} ({member_identity}) — {reason}",
                        member_name
                    );
                    result.skipped.push(SkippedE2eeMember {
                        identity: member_identity.to_string(),
                        device: None,
                        reason,
                    });
                    continue;
                }
            }
        };

        if device_ids.is_empty() {
            let reason = "no authorized device".to_string();
            eprintln!(
                "E2EE add: skipping member {} ({member_identity}) — {reason}",
                member_name
            );
            result.skipped.push(SkippedE2eeMember {
                identity: member_identity.to_string(),
                device: None,
                reason,
            });
            continue;
        }

        for device_id in device_ids {
            // Idempotency guard (REQUIRED before any auto-add trigger): skip any
            // `(identity, device)` already present as a leaf in the group, so a
            // re-add never submits a redundant `MlsCommit` — which would advance
            // the epoch and could trip the server's commit-rate rule. We use
            // `leaves()` (the ACTUAL view: real credential + signature key), not
            // `members()` (the claimed view), matching the add loop's own
            // security posture. A non-farder leaf in the tree fails the whole
            // add (fail-closed) rather than being silently treated as absent.
            {
                let already_present = match group.leaves() {
                    Ok(leaves) => leaves
                        .iter()
                        .any(|l| l.member.identity == member_identity && l.member.device == device_id),
                    Err(e) => return Err(format!("read group leaves: {e}")),
                };
                if already_present {
                    eprintln!(
                        "E2EE add: skipping member {} ({member_identity}) device \
                         {device_id} — already a member",
                        member_name
                    );
                    result.skipped.push(SkippedE2eeMember {
                        identity: member_identity.to_string(),
                        device: Some(device_id.clone()),
                        reason: "already a member".to_string(),
                    });
                    continue;
                }
            }

            // 1. Fetch + decode the newest key package, failing closed on a
            //    non-farder credential BEFORE `add_member` merges anything. This
            //    is what lets a member with no package (or a bad one) be skipped
            //    precisely instead of aborted. `add_member` re-fetches +
            //    re-decodes internally — this is the sanctioned pre-gate, not a
            //    reimplementation of the add path.
            let key_package_bytes: Vec<u8> = {
                let events =
                    match transport.fetch_key_packages(&member_identity, &device_id).await {
                        Ok(events) => events,
                        Err(e) => {
                            let reason = format!("fetch key packages: {e}");
                            eprintln!(
                                "E2EE add: skipping member {} ({member_identity}) device \
                                 {device_id} — {reason}",
                                member_name
                            );
                            result.skipped.push(SkippedE2eeMember {
                                identity: member_identity.to_string(),
                                device: Some(device_id.clone()),
                                reason,
                            });
                            continue;
                        }
                    };
                let Some(last) = events.into_iter().last() else {
                    let reason = "no published key package".to_string();
                    eprintln!(
                        "E2EE add: skipping member {} ({member_identity}) device \
                         {device_id} — {reason}",
                        member_name
                    );
                    result.skipped.push(SkippedE2eeMember {
                        identity: member_identity.to_string(),
                        device: Some(device_id.clone()),
                        reason,
                    });
                    continue;
                };
                let kp_event = match Event::from_bytes(&last) {
                    Ok(event) => event,
                    Err(e) => {
                        let reason = format!("decode key package event: {e}");
                        eprintln!(
                            "E2EE add: skipping member {} ({member_identity}) device \
                             {device_id} — {reason}",
                            member_name
                        );
                        result.skipped.push(SkippedE2eeMember {
                            identity: member_identity.to_string(),
                            device: Some(device_id.clone()),
                            reason,
                        });
                        continue;
                    }
                };
                match &kp_event.core.payload {
                    EventPayload::MlsKeyPackagePublished { key_package, .. } => key_package.clone(),
                    _ => {
                        let reason =
                            "fetch_key_packages returned a non-key-package event".to_string();
                        eprintln!(
                            "E2EE add: skipping member {} ({member_identity}) device \
                             {device_id} — {reason}",
                            member_name
                        );
                        result.skipped.push(SkippedE2eeMember {
                            identity: member_identity.to_string(),
                            device: Some(device_id.clone()),
                            reason,
                        });
                        continue;
                    }
                }
            };

            if let Err(e) = decode_key_package(store, &key_package_bytes) {
                let reason = format!("key package fails the farder-credential gate: {e}");
                eprintln!(
                    "E2EE add: skipping member {} ({member_identity}) device {device_id} — \
                     {reason}",
                    member_name
                );
                result.skipped.push(SkippedE2eeMember {
                    identity: member_identity.to_string(),
                    device: Some(device_id.clone()),
                    reason,
                });
                continue;
            }

            // 2. The crate's full steward add: re-fetch, re-decode, add locally,
            //    then submit MlsCommit + MlsWelcome. Any error here is a skip
            //    EXCEPT a stale-epoch divergence (the local group is then one
            //    epoch ahead of the server — continuing would emit doomed commits).
            let declared = DeclaredMember {
                identity: member_identity.clone(),
                device: device_id.clone(),
            };
            match add_member(&transport, &actor, chain, &ctx, group, &declared).await {
                Ok(outcome) => {
                    ds.next_seq = chain.next_seq;
                    ds.last_event_hash = chain.last_event_hash.clone();
                    ds.lamport = chain.lamport;
                    ds.save(log_server_id)?;
                    // UPDATE the channel record, never rebuild it. Rebuilding
                    // it from defaults wiped the refresh history and the
                    // cursor, so right after adding a friend this device
                    // believed it had never committed and refreshed on its
                    // very next send, racing the friend's own first refresh.
                    // One of the two always lost (two-app suite, 2026-11-26).
                    let mut st =
                        crate::mls_state::MlsChannelState::load(log_server_id, channel_id)?
                            .unwrap_or_default();
                    st.generation = generation;
                    st.epoch = outcome.local_epoch;
                    st.store_instance_hash = hex::encode(store_instance_hash);
                    st.confirmed = true;
                    st.poisoned = None;
                    // In the epoch it was authored in, as the server counts it.
                    st.note_own_commit(outcome.local_epoch.saturating_sub(1));
                    st.save(log_server_id, channel_id)?;
                    result.added.push(AddedE2eeMember {
                        identity: member_identity.to_string(),
                        device: device_id.clone(),
                        epoch: outcome.local_epoch,
                    });
                }
                Err(e) if e.is_commit_refused() => {
                    // A clean refusal (usually: another commit won this epoch). The
                    // group did not move, so stop here and let the caller catch up
                    // and retry, instead of authoring more doomed adds.
                    eprintln!("E2EE add: refused for {device_id} ({e}); stopping this pass to catch up");
                    result.skipped.push(SkippedE2eeMember {
                        identity: member_identity.to_string(),
                        device: Some(device_id.clone()),
                        reason: format!("add member: {e}"),
                    });
                    result.catch_up_needed = true;
                    break 'members;
                }
                Err(farder_e2ee_client::E2eeError::AddAnswerLost { unsent, source }) => {
                    // No answer to the commit: it stays staged, and this is the
                    // only copy of the Welcome. Keep it beside the channel state;
                    // the steward sends it once the log shows the commit as ours
                    // (`settle_leftover_refresh`), or deletes it if it was not.
                    // Further adds cannot be authored over a staged commit, so
                    // this pass stops here and the caller catches up.
                    crate::mls_state::PendingAddWelcome::from_unsent(&unsent)
                        .save(log_server_id, channel_id)?;
                    eprintln!(
                        "E2EE add: no answer for {device_id} ({source}); Welcome kept until the \
                         log settles the commit"
                    );
                    result.skipped.push(SkippedE2eeMember {
                        identity: member_identity.to_string(),
                        device: Some(device_id.clone()),
                        reason: format!("add member: no answer from the server ({source})"),
                    });
                    result.catch_up_needed = true;
                    break 'members;
                }
                Err(e) if e.is_stale_epoch_diverged() => {
                    return Err(format!(
                        "add member {member_identity} / {device_id} diverged (stale-epoch): \
                         the local group is one epoch ahead of the server — aborting: {e}"
                    ));
                }
                Err(e) => {
                    let reason = format!("add member: {e}");
                    eprintln!(
                        "E2EE add: skipping member {} ({member_identity}) device {device_id} — \
                         {reason}",
                        member_name
                    );
                    result.skipped.push(SkippedE2eeMember {
                        identity: member_identity.to_string(),
                        device: Some(device_id.clone()),
                        reason,
                    });
                }
            }
        }
    }

    Ok(result)
}

/// Auto-add current server members to an existing E2EE channel's group.
/// Standalone entry for retry/T9/T10; `create_e2ee_channel` calls the same
/// [`add_current_members_to_group`] helper inline after bootstrap.
#[tauri::command]
pub async fn add_members_to_e2ee_channel(
    state: State<'_, Arc<AppState>>,
    server_id: String,     // connection key (address) — routes the request
    log_server_id: String, // genesis hash — keys the device chain
    channel_id: u64,
) -> Result<AddMembersResult, String> {
    run_e2ee(
        state.inner(),
        server_id,
        log_server_id,
        move |state, server_id, log_server_id, identity, device, ds, chain| async move {
            run_add_members_to_e2ee_channel(
                state, server_id, log_server_id, channel_id, identity, device, ds, chain,
            )
            .await
        },
    )
    .await
}

/// The non-Send body of [`add_members_to_e2ee_channel`]: resume the store +
/// group this device persisted at create time, then run the add loop.
async fn run_add_members_to_e2ee_channel(
    state: Arc<AppState>,
    server_id: String,
    log_server_id: String,
    channel_id: u64,
    identity: Keypair,
    device: Keypair,
    mut ds: crate::device::DeviceState,
    mut chain: farder_e2ee_client::ChainState,
) -> Result<AddMembersResult, String> {
    use farder_e2ee_client::{resume_store, ChannelKey};

    let key = ChannelKey::new(log_server_id.clone(), channel_id)?;
    let data_dir = farder_data_dir();

    // Resume the MLS store + group this device persisted at create/bootstrap
    // time. `resume_store` is terminal on a missing/mismatched instance hash.
    let (store, store_instance_hash) = resume_store(&data_dir, &key).map_err(|e| e.to_string())?;
    let generation = crate::mls_state::MlsChannelState::load(&log_server_id, channel_id)?
        .map(|s| s.generation)
        .unwrap_or(0);
    let mut group = farder_mls::group::MlsChannelGroup::load(
        &store,
        &farder_mls::credential::DeviceSigner(&device),
        farder_e2ee_client::channel_group_id(&log_server_id, channel_id, generation).as_bytes(),
    )
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "no MLS group for this channel".to_string())?;

    add_current_members_to_group(
        &state,
        &server_id,
        &log_server_id,
        channel_id,
        &identity,
        &device,
        &mut ds,
        &mut chain,
        &key,
        generation,
        &store,
        &store_instance_hash,
        &mut group,
    )
    .await
}

/// Publish THIS device's KeyPackage for an E2EE channel so a steward can add it
/// to the group. A member calls this when it first opens an E2EE channel it is
/// not yet a confirmed member of (T9/T10 wire the trigger). Creates (or resumes)
/// the joiner store, publishes, and records `mls_state.json` (`confirmed: false`).
#[tauri::command]
pub async fn publish_own_key_package(
    state: State<'_, Arc<AppState>>,
    server_id: String,     // connection key (address) — routes the request
    log_server_id: String, // genesis hash — keys the device chain
    channel_id: u64,
) -> Result<PublishOwnKeyPackageResult, String> {
    run_e2ee(
        state.inner(),
        server_id,
        log_server_id,
        move |state, server_id, log_server_id, identity, device, ds, chain| async move {
            run_publish_own_key_package(
                state, server_id, log_server_id, channel_id, identity, device, ds, chain,
            )
            .await
        },
    )
    .await
}

/// The non-Send body of [`publish_own_key_package`]: create-once or resume the
/// joiner store, publish the KeyPackage, and record the resume point.
async fn run_publish_own_key_package(
    state: Arc<AppState>,
    server_id: String,
    log_server_id: String,
    channel_id: u64,
    identity: Keypair,
    device: Keypair,
    mut ds: crate::device::DeviceState,
    mut chain: farder_e2ee_client::ChainState,
) -> Result<PublishOwnKeyPackageResult, String> {
    use farder_e2ee_client::{
        create_joiner_store, publish_key_package, resume_store, Actor, ChannelKey,
    };

    let key = ChannelKey::new(log_server_id.clone(), channel_id)?;
    let data_dir = farder_data_dir();

    // Never publish over a confirmed or poisoned state: the save below resets it to `confirmed: false` /
    // epoch 0. The frontend checks this too, but between its `process` and this call the lock is released,
    // and a Welcome can be applied in that gap (more likely since members publish as soon as a channel
    // appears). Checked HERE, under the device-chain lock `run_e2ee` holds, so no interleaving can reset a member.
    if let Some(existing) = crate::mls_state::MlsChannelState::load(&log_server_id, channel_id)? {
        if existing.confirmed || existing.poisoned.is_some() {
            return Ok(PublishOwnKeyPackageResult { channel_id, event_hash: String::new(), skipped: true });
        }
    }

    // Create-once or resume the joiner store: the KeyPackage's private material
    // must live in the same store that later joins from the Welcome (the store
    // lifecycle contract in `join.rs`).
    let store_path = key.mls_store_path(&data_dir).map_err(|e| e.to_string())?;
    let (store, store_instance_hash) = if store_path.exists() {
        resume_store(&data_dir, &key).map_err(|e| e.to_string())?
    } else {
        create_joiner_store(&data_dir, &key).map_err(|e| e.to_string())?
    };

    let actor = Actor {
        device: &device,
        identity: &identity,
        log_server_id: &log_server_id,
    };
    let transport = crate::e2ee_transport::E2eeTransportImpl::new(&state, server_id.clone());

    let published = publish_key_package(&transport, &actor, &mut chain, &store, &store_instance_hash)
        .await
        .map_err(|e| e.to_string())?;

    ds.next_seq = chain.next_seq;
    ds.last_event_hash = chain.last_event_hash.clone();
    ds.lamport = chain.lamport;
    ds.save(&log_server_id)?;

    // Record the resume point: not yet joined/confirmed (T9/T10 complete the join).
    crate::mls_state::MlsChannelState {
        generation: 0,
        epoch: 0,
        store_instance_hash: hex::encode(store_instance_hash),
        confirmed: false,
        cursor: 0,
        poisoned: None,
        ..Default::default()
    }
    .save(&log_server_id, channel_id)?;

    Ok(PublishOwnKeyPackageResult {
        channel_id,
        event_hash: published.event_hash,
        skipped: false,
    })
}

// ---------------------------------------------------------------------------
// process_mls_control_events — the steward (T9): advance a member's MLS group
// when someone else commits, and join + confirm our own leaf from a Welcome.
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
pub struct ProcessMlsControlEventsResult {
    pub channel_id: u64,
    /// `"advanced"` (the group advanced, possibly zero steps) or
    /// `"equivocation"` (F4: the group is POISONED by an impostor leaf and must
    /// never be used further — the frontend maps this to the "channel state
    /// could not be confirmed" terminal state).
    pub outcome: String,
    /// Set when `outcome == "equivocation"`; the impostor-leaf detail.
    pub reason: Option<String>,
    /// How many accepted steps (applied commits / joined welcomes) ran.
    pub processed: usize,
    pub epoch: u64,
    pub generation: u64,
    pub confirmed: bool,
    pub cursor: u64,
    /// Devices that GAINED the ability to read this channel during this run
    /// (sub-5b K5) — the fact the in-channel transparency notice is made of.
    /// Derived from the group's ACTUAL leaf view before and after, never from a
    /// commit's declared adds: a notice built from declared data is a notice an
    /// attacker writes.
    pub leaves_gained: Vec<LeafChangeInfo>,
    /// Devices that LOST it (a removal, a revocation, a ban's drift discharge).
    pub leaves_lost: Vec<LeafChangeInfo>,
}

/// One `(identity, device)` whose read access to a channel changed.
#[derive(serde::Serialize)]
pub struct LeafChangeInfo {
    /// The owning identity, as the frontend's `vk_<hex>` string.
    pub identity: String,
    /// The device id.
    pub device: String,
}

impl From<farder_mls::group::DeclaredMember> for LeafChangeInfo {
    fn from(m: farder_mls::group::DeclaredMember) -> Self {
        Self {
            identity: m.identity.to_string(),
            device: m.device,
        }
    }
}

/// Advance one E2EE channel's MLS group to the server's current control-plane
/// state: resume the store + group, fetch outstanding
/// `MlsCommit`/`MlsWelcome`/`MlsLeafConfirmed`/`MlsGroupReset` events from the
/// recorded cursor, apply each commit in order through the crate's two
/// receive-side gates, and confirm our own leaf when a Welcome is aimed at us.
#[tauri::command]
pub async fn process_mls_control_events(
    state: State<'_, Arc<AppState>>,
    server_id: String,     // connection key (address) — routes the request
    log_server_id: String, // genesis hash — keys the device chain
    channel_id: u64,
) -> Result<ProcessMlsControlEventsResult, String> {
    run_e2ee(
        state.inner(),
        server_id,
        log_server_id,
        move |state, server_id, log_server_id, identity, device, ds, chain| async move {
            run_process_mls_control_events(
                state,
                server_id,
                log_server_id,
                channel_id,
                identity,
                device,
                ds,
                chain,
            )
            .await
        },
    )
    .await
}

/// The non-Send body of [`process_mls_control_events`], driven on a
/// current-thread runtime by [`run_e2ee`].
/// Settle a key refresh left staged by a submit whose answer never arrived
/// (`farder_e2ee_client::settle_staged_refresh`), and keep the device chain and
/// the channel record in line with what the log says happened to it.
#[allow(clippy::too_many_arguments)]
async fn settle_leftover_refresh<T: farder_e2ee_client::E2eeTransport + Sync>(
    transport: &T,
    actor: &farder_e2ee_client::Actor<'_>,
    key: &farder_e2ee_client::ChannelKey,
    store: &farder_mls::store::FarderMlsStore,
    group: &mut farder_mls::group::MlsChannelGroup,
    events: &[farder_crypto::event_log::Event],
    my_device: &str,
    chain: &mut farder_e2ee_client::ChainState,
    ds: &mut crate::device::DeviceState,
    mls: &mut crate::mls_state::MlsChannelState,
    log_server_id: &str,
    channel_id: u64,
) -> Result<(), String> {
    let (settled, accepted) =
        farder_e2ee_client::settle_staged_refresh(store, group, events, my_device)
            .map_err(|e| e.to_string())?;
    if settled == farder_e2ee_client::StagedRefreshSettled::WasAccepted {
        if let Some(event) = accepted {
            chain.advance(event);
            ds.next_seq = chain.next_seq;
            ds.last_event_hash = chain.last_event_hash.clone();
            ds.lamport = chain.lamport;
            ds.save(log_server_id)?;
        }
        mls.note_rekey(group.epoch(), farder_e2ee_client::event_now_secs());
        mls.epoch = group.epoch();
        mls.save(log_server_id, channel_id)?;
    }
    // An add whose answer was lost left its Welcome on disk. Only a commit the
    // log shows as ours and accepted releases it, once; any other outcome (lost
    // the epoch, never arrived, or nothing staged so the record is stale) drops
    // it unsent. Delete BEFORE sending: a Welcome goes out at most once, and if
    // the submit fails the member just waits for a new add.
    if let Some(pending) = crate::mls_state::PendingAddWelcome::load(log_server_id, channel_id)? {
        crate::mls_state::PendingAddWelcome::delete(log_server_id, channel_id)?;
        if let (farder_e2ee_client::StagedCommitSettled::WasAccepted, Some(commit)) =
            (settled, accepted)
        {
            let unsent = pending.to_unsent()?;
            let sent = farder_e2ee_client::submit_unsent_welcome(
                transport, actor, chain, key, &unsent, commit,
            )
            .await;
            ds.next_seq = chain.next_seq;
            ds.last_event_hash = chain.last_event_hash.clone();
            ds.lamport = chain.lamport;
            ds.save(log_server_id)?;
            sent.map_err(|e| format!("send the Welcome of an add whose answer was lost: {e}"))?;
        }
    }
    Ok(())
}

async fn run_process_mls_control_events(
    state: Arc<AppState>,
    server_id: String,
    log_server_id: String,
    channel_id: u64,
    identity: Keypair,
    device: Keypair,
    mut ds: crate::device::DeviceState,
    mut chain: farder_e2ee_client::ChainState,
) -> Result<ProcessMlsControlEventsResult, String> {
    use farder_crypto::event_log::{device_id, EventPayload};
    use farder_e2ee_client::{
        build_cert_resolver, channel_group_id, confirm_leaf, fetch_mls_control_exhaustive,
        join_channel, process_incoming_commit, resume_store, Actor, ChannelKey, DeclaredCommit,
        IncomingCommitOutcome, PendingWelcome,
    };
    use farder_mls::group::{DeclaredMember, MlsChannelGroup};

    let key = ChannelKey::new(log_server_id.clone(), channel_id)?;
    let data_dir = farder_data_dir();

    // No store => this device has never published a KeyPackage for the channel
    // (the joiner store is created on first open, T8), so there is nothing to
    // steward yet. Report an honest no-op advance rather than erroring: the
    // steward fires on every control event, including for channels we have not
    // opened.
    let store_path = key.mls_store_path(&data_dir).map_err(|e| e.to_string())?;
    if !store_path.exists() {
        return Ok(ProcessMlsControlEventsResult {
            channel_id,
            outcome: "advanced".to_string(),
            reason: None,
            processed: 0,
            epoch: 0,
            generation: 0,
            confirmed: false,
            cursor: 0,
            leaves_gained: Vec::new(),
            leaves_lost: Vec::new(),
        });
    }

    let (store, store_instance_hash) = resume_store(&data_dir, &key).map_err(|e| e.to_string())?;

    let mut mls = crate::mls_state::MlsChannelState::load(&log_server_id, channel_id)?
        .unwrap_or(crate::mls_state::MlsChannelState {
            generation: 0,
            epoch: 0,
            store_instance_hash: hex::encode(store_instance_hash),
            confirmed: false,
            cursor: 0,
            poisoned: None,
            ..Default::default()
        });

    // Terminal from a previous run (F4): the impostor leaf is already merged
    // and cannot be rolled back. Refuse to continue, ever.
    if let Some(reason) = mls.poisoned.clone() {
        return Ok(ProcessMlsControlEventsResult {
            channel_id,
            outcome: "equivocation".to_string(),
            reason: Some(reason),
            processed: 0,
            epoch: mls.epoch,
            generation: mls.generation,
            confirmed: mls.confirmed,
            leaves_gained: Vec::new(),
            leaves_lost: Vec::new(),
            cursor: mls.cursor,
        });
    }

    let generation = mls.generation;
    let cursor = mls.cursor;

    // `None` until we have joined from our own Welcome (a member that published
    // its KeyPackage but has not yet been added).
    let mut group = MlsChannelGroup::load(
        &store,
        &farder_mls::credential::DeviceSigner(&device),
        channel_group_id(&log_server_id, channel_id, generation).as_bytes(),
    )
    .map_err(|e| e.to_string())?;

    let actor = Actor {
        device: &device,
        identity: &identity,
        log_server_id: &log_server_id,
    };
    let transport = crate::e2ee_transport::E2eeTransportImpl::new(&state, server_id.clone());

    let (events, next_cursor) = fetch_mls_control_exhaustive(&transport, channel_id, cursor)
        .await
        .map_err(|e| e.to_string())?;

    let my_identity = identity.public_key();
    let my_device = device_id(&device.public_key());

    let mut processed = 0usize;

    // A key refresh whose answer never arrived is still staged. The log now
    // says what happened to it: ours holds the epoch (accepted: apply it),
    // someone else's does (ours lost: dropped, theirs applies below), or none
    // (never arrived: dropped). Before this existed, a refused refresh was
    // merged anyway and the device forked off alone.
    if let Some(g) = group.as_mut() {
        settle_leftover_refresh(
            &transport, &actor, &key, &store, g, &events, &my_device, &mut chain, &mut ds,
            &mut mls, &log_server_id, channel_id,
        )
        .await?;
    }

    // K5: snapshot the ACTUAL leaf view before any commit is applied, so the
    // diff below reports what the tree really gained and lost.
    let leaves_before = group
        .as_ref()
        .map(farder_e2ee_client::leaf_snapshot)
        .unwrap_or_default();

    for event in &events {
        match &event.core.payload {
            EventPayload::MlsCommit {
                epoch,
                mls_message,
                adds,
                removes,
                post_tree_hash,
                ..
            } => {
                // Before we have joined from our own Welcome, every commit in
                // the control plane predates our membership (the Welcome carries
                // the post-add tree, so we join at its epoch directly). Skip
                // them — once joined, later commits are applied below.
                let Some(g) = group.as_mut() else { continue };

                let declared = DeclaredCommit {
                    epoch: *epoch,
                    adds: adds.clone(),
                    removes: removes.clone(),
                    post_tree_hash: *post_tree_hash,
                };
                // Gate 2's trust anchor is built over the commit's declared
                // adds, fetched from the log (never from the commit itself).
                let members: Vec<DeclaredMember> = declared
                    .adds
                    .iter()
                    .map(|a| DeclaredMember {
                        identity: a.identity.clone(),
                        device: a.device.clone(),
                    })
                    .collect();
                let certs = build_cert_resolver(&transport, &members)
                    .await
                    .map_err(|e| e.to_string())?;

                match process_incoming_commit(&store, g, mls_message, &declared, &certs)
                    .map_err(|e| e.to_string())?
                {
                    IncomingCommitOutcome::Applied { epoch, .. } => {
                        mls.epoch = epoch;
                        processed += 1;
                        // Persist after each accepted step so a later failure
                        // leaves an honest resume point (the cursor is only
                        // advanced at the end — a gap is retried, never skipped).
                        mls.save(&log_server_id, channel_id)?;
                    }
                    IncomingCommitOutcome::OutOfOrder { current_epoch, received_epoch }
                        if received_epoch < current_epoch =>
                    {
                        // Replay of a commit we already applied (e.g. after a
                        // crash before the cursor persisted): skip it.
                    }
                    IncomingCommitOutcome::OutOfOrder { received_epoch, .. } => {
                        return Err(format!(
                            "commit at epoch {received_epoch} arrived out of order — a gap \
                             blocks advancing the group"
                        ));
                    }
                    IncomingCommitOutcome::LeafBindingFailure { member, reason } => {
                        // F4 (terminal): Gate 1 already merged the impostor
                        // leaf and farder-mls offers no rollback. Persist the
                        // poisoned flag and stop — never retry, never continue.
                        let reason = format!(
                            "impostor leaf for {} / {}: {reason}",
                            member.identity, member.device
                        );
                        mls.poisoned = Some(reason.clone());
                        mls.cursor = next_cursor;
                        mls.save(&log_server_id, channel_id)?;
                        return Ok(ProcessMlsControlEventsResult {
                            channel_id,
                            outcome: "equivocation".to_string(),
                            reason: Some(reason),
                            processed,
                            epoch: mls.epoch,
                            generation: mls.generation,
                            confirmed: mls.confirmed,
                            leaves_gained: Vec::new(),
                            leaves_lost: Vec::new(),
                            cursor: next_cursor,
                        });
                    }
                }
            }
            EventPayload::MlsWelcome {
                channel_id: wc,
                generation: wgen,
                for_member,
                for_device,
                welcome,
                ..
            } => {
                // Only a Welcome addressed to THIS device advances us; others'
                // Welcomes are skipped (they are for the steward/other members).
                if for_member != &my_identity || for_device.as_str() != my_device {
                    continue;
                }
                if group.is_none() {
                    let (g, join_info) =
                        join_channel(&store, welcome).map_err(|e| e.to_string())?;
                    group = Some(g);

                    let pending = PendingWelcome {
                        channel_id: *wc,
                        generation: *wgen,
                        welcome: welcome.clone(),
                    };
                    let confirmation = confirm_leaf(
                        &transport,
                        &actor,
                        &mut chain,
                        &key,
                        &store_instance_hash,
                        &pending,
                        &join_info,
                    )
                    .await
                    .map_err(|e| e.to_string())?;

                    // `confirm_leaf` advanced the device chain; sync + persist
                    // the same way the other E2EE commands do.
                    ds.next_seq = chain.next_seq;
                    ds.last_event_hash = chain.last_event_hash.clone();
                    ds.lamport = chain.lamport;
                    ds.save(&log_server_id)?;

                    mls.epoch = confirmation.epoch;
                    mls.generation = *wgen;
                    mls.confirmed = true;
                    processed += 1;
                    mls.save(&log_server_id, channel_id)?;
                }
                // Already joined (replay / idempotent): nothing to do.
            }
            // MlsLeafConfirmed / MlsGroupReset / anything else: not needed to
            // advance the group. MlsGroupReset (generation bump) is out of T9's
            // scope — it arrives here and is skipped, not mis-handled.
            _ => {}
        }
    }

    // Advance the fetch cursor past everything we just consumed, so the next
    // run starts after this page (idempotent: an already-applied commit is a
    // replay, an un-joined member skips pre-membership commits).
    mls.cursor = next_cursor;
    // Report the group's REAL epoch. The saved number is bookkeeping that
    // other paths can leave behind; the two-app suite once read "epoch 2"
    // from a device whose group was really somewhere else.
    if let Some(g) = group.as_ref() {
        mls.epoch = g.epoch();
    }
    mls.save(&log_server_id, channel_id)?;

    let diff = farder_e2ee_client::leaf_diff(
        &leaves_before,
        &group
            .as_ref()
            .map(farder_e2ee_client::leaf_snapshot)
            .unwrap_or_default(),
    );

    Ok(ProcessMlsControlEventsResult {
        channel_id,
        outcome: "advanced".to_string(),
        reason: None,
        processed,
        epoch: mls.epoch,
        generation: mls.generation,
        confirmed: mls.confirmed,
        cursor: next_cursor,
        leaves_gained: diff.gained.into_iter().map(LeafChangeInfo::from).collect(),
        leaves_lost: diff.lost.into_iter().map(LeafChangeInfo::from).collect(),
    })
}

// ---------------------------------------------------------------------------
// send_sealed_message — seal + submit one E2EE channel message (T10)
//
// Wraps the crate's proven `send_sealed` path (build MessageEnvelope with empty
// attachment vecs, enforce the client-side caps, seal, submit
// `MessagePostedE2ee`); on a bare `stale-epoch` rejection it runs the crate's
// bounded `send_sealed_resync` loop. Both call the crate, never a hand-rolled
// MLS path. Runs under `run_e2ee` (spawn_blocking + nested runtime) because the
// vertical holds `&FarderMlsStore` across awaits.
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
pub struct SendSealedMessageResult {
    /// Server-assigned hash of the accepted `MessagePostedE2ee` event.
    pub event_hash: String,
    /// The epoch the ciphertext was sealed in (the group's current epoch at
    /// seal time; sealing never advances it).
    pub epoch: u64,
}

/// One already-sealed, already-uploaded attachment, exactly as
/// [`upload_sealed_file`] returned it (sub-6 W2).
///
/// The uploader is deliberately NOT a field: it is this identity, filled in
/// below. A caller-supplied uploader would be a cap the server refuses anyway
/// (it validates the cap against the blob's `uploaded_by`), so accepting one
/// would only create a way to build an event that can never materialize.
#[derive(serde::Deserialize)]
pub struct SealedAttachmentInput {
    /// SHA-256 of the uploaded CIPHERTEXT.
    pub content_hash: String,
    /// Size of the ciphertext.
    pub size: u64,
    /// Hex per-file key. Travels inside the message ciphertext only.
    pub key_hex: String,
    /// The real filename, sealed with the message.
    pub file_name: String,
    /// The real MIME, sealed with the message.
    pub mime_type: String,
}

#[tauri::command]
pub async fn send_sealed_message(
    state: State<'_, Arc<AppState>>,
    server_id: String,     // connection key (address) — routes the request
    log_server_id: String, // genesis hash — stamps the event + keys the device chain
    channel_id: u64,
    content: String,
    reply_to: Option<String>, // event-hash ref; None for top-level (legacy numeric replies are not mapped yet)
    attachments: Option<Vec<SealedAttachmentInput>>, // from upload_sealed_file; empty/omitted for text-only
) -> Result<SendSealedMessageResult, String> {
    let content = content.trim().to_string();
    let attachments = attachments.unwrap_or_default();
    // A voice message is an attachment with nothing typed, so emptiness is only
    // an error when there is no attachment either.
    if content.is_empty() && attachments.is_empty() {
        return Err("message content cannot be empty".to_string());
    }

    run_e2ee(
        state.inner(),
        server_id,
        log_server_id,
        move |state, server_id, log_server_id, identity, device, ds, chain| async move {
            run_send_sealed_message(
                state,
                server_id,
                log_server_id,
                channel_id,
                identity,
                device,
                ds,
                chain,
                content,
                reply_to,
                attachments,
            )
            .await
        },
    )
    .await
}

/// Turn the frontend's [`SealedAttachmentInput`]s into the crate's
/// [`SealedAttachment`]s, filling in the uploader and decoding the per-file keys.
///
/// A malformed key is refused rather than truncated or padded: a wrong-length
/// key would seal a message whose attachment nobody — including the sender —
/// could ever open, and the failure would only surface on the recipient's side.
fn build_sealed_attachments(
    inputs: &[SealedAttachmentInput],
    uploader: farder_crypto::identity::PublicKey,
) -> Result<Vec<farder_e2ee_client::SealedAttachment>, String> {
    use farder_crypto::event_log::AttachmentCap;

    inputs
        .iter()
        .map(|a| {
            let raw = hex::decode(&a.key_hex).map_err(|_| "attachment key is not hex".to_string())?;
            let key: [u8; 32] = raw
                .try_into()
                .map_err(|_| "attachment key must be 32 bytes".to_string())?;
            Ok(farder_e2ee_client::SealedAttachment {
                cap: AttachmentCap {
                    content_hash: a.content_hash.clone(),
                    declared_type: "application/octet-stream".to_string(),
                    size: a.size,
                    uploader: uploader.clone(),
                },
                key,
                filename: a.file_name.clone(),
                mime: a.mime_type.clone(),
            })
        })
        .collect()
}

/// The non-Send body of [`send_sealed_message`], driven on a current-thread
/// runtime by [`run_e2ee`] (which already holds the device-chain lock and
/// authorized the device). `send_sealed` advances `chain` only after the server
/// accepts the event, so the chain is synced + persisted once on success.
async fn run_send_sealed_message(
    state: Arc<AppState>,
    server_id: String,
    log_server_id: String,
    channel_id: u64,
    identity: Keypair,
    device: Keypair,
    mut ds: crate::device::DeviceState,
    mut chain: farder_e2ee_client::ChainState,
    content: String,
    reply_to: Option<String>,
    attachments: Vec<SealedAttachmentInput>,
) -> Result<SendSealedMessageResult, String> {
    use farder_e2ee_client::{
        channel_group_id, resume_store, send_sealed_resync, Actor, ChannelKey, ResyncRequest,
        SealContext, SendEligibility,
    };
    use farder_mls::credential::DeviceSigner;
    use farder_mls::group::MlsChannelGroup;

    let key = ChannelKey::new(log_server_id.clone(), channel_id)?;
    let data_dir = farder_data_dir();

    let (store, store_instance_hash) = resume_store(&data_dir, &key).map_err(|e| e.to_string())?;
    let mut mls = crate::mls_state::MlsChannelState::load(&log_server_id, channel_id)?
        .unwrap_or(crate::mls_state::MlsChannelState {
            generation: 0,
            epoch: 0,
            store_instance_hash: hex::encode(store_instance_hash),
            confirmed: false,
            cursor: 0,
            poisoned: None,
            ..Default::default()
        });

    // F4 (terminal): the group is poisoned by an impostor leaf. Never send into
    // it; surface the equivocation state rather than continuing.
    if let Some(reason) = mls.poisoned.clone() {
        return Err(format!(
            "channel state could not be confirmed (poisoned): {reason}"
        ));
    }

    let generation = mls.generation;
    let mut group = MlsChannelGroup::load(
        &store,
        &DeviceSigner(&device),
        channel_group_id(&log_server_id, channel_id, generation).as_bytes(),
    )
    .map_err(|e| e.to_string())?
    .ok_or_else(|| "no MLS group for this channel".to_string())?;

    let actor = Actor {
        device: &device,
        identity: &identity,
        log_server_id: &log_server_id,
    };
    let transport = crate::e2ee_transport::E2eeTransportImpl::new(&state, server_id.clone());

    // A key refresh left staged by a lost answer must be settled before we
    // seal, or this message would go out in an epoch the log may already have
    // moved past.
    if group.has_staged_own_commit() {
        let (events, _) =
            farder_e2ee_client::fetch_mls_control_exhaustive(&transport, channel_id, mls.cursor)
                .await
                .map_err(|e| e.to_string())?;
        let my_device = farder_crypto::event_log::device_id(&device.public_key());
        settle_leftover_refresh(
            &transport, &actor, &key, &store, &mut group, &events, &my_device, &mut chain,
            &mut ds, &mut mls, &log_server_id, channel_id,
        )
        .await?;
    }

    // The caps describe the CIPHERTEXT (hash, size, octet-stream) and stay
    // outside; the keys, real names and real MIMEs go inside the envelope. The
    // uploader is this identity because the server validates the cap against
    // the blob's `uploaded_by` — anything else builds an event that can never
    // materialize an attachment.
    let sealed_attachments = build_sealed_attachments(&attachments, identity.public_key())?;

    let ctx = SealContext {
        key: &key,
        generation,
        store: &store,
        content: &content,
        reply_to: reply_to.clone(),
        attachments: &sealed_attachments,
    };
    let eligibility = if mls.confirmed {
        SendEligibility::confirmed()
    } else {
        SendEligibility::not_confirmed()
    };

    // Keep-alive (sub-5b K1): the fold seals a channel's sealed content once the
    // freshness ceiling is reached, and 5a's answer (`rekey_channel`) shipped
    // dormant with no caller — so an ordinary channel stopped accepting messages
    // after ~500 of them, permanently. `send_sealed_keepalive` rekeys once and
    // retries; every other rejection, including the divergence class, surfaces
    // unchanged. Pinned end-to-end by the harness's
    // `the_freshness_ceiling_does_not_brick_a_channel`.
    let rekey_ctx = farder_e2ee_client::RekeyContext {
        key: &key,
        generation,
        store: &store,
        store_instance_hash: &store_instance_hash,
    };
    let drift_ctx = farder_e2ee_client::DriftDischargeContext {
        key: &key,
        generation,
        store: &store,
        store_instance_hash: &store_instance_hash,
    };

    // First attempt with an EMPTY dead-leaf set: deriving it costs a roster
    // fetch plus a cert fetch per member, far too much to spend on every
    // message. A drift seal is rare, so we pay for the answer only when the
    // channel actually reports one.
    let first = farder_e2ee_client::send_sealed_keepalive(
        &transport,
        &actor,
        &mut chain,
        &ctx,
        &farder_e2ee_client::KeepaliveRepairs {
            rekey: &rekey_ctx,
            drift: &drift_ctx,
            dead: &[],
        },
        &mut group,
        &eligibility,
    )
    .await;

    let first = match first {
        Err(ref e) if e.is_sealed_pending_removals() => {
            // Now it is worth the round trips: derive whom the fold no longer
            // owes a leaf, discharge, and retry (sub-5b K3).
            let live =
                live_channel_leaves(&transport, &state, &server_id, &identity, &device).await?;
            let dead = farder_e2ee_client::dead_leaves(&group, &live).map_err(|e| e.to_string())?;
            farder_e2ee_client::send_sealed_keepalive(
                &transport,
                &actor,
                &mut chain,
                &ctx,
                &farder_e2ee_client::KeepaliveRepairs {
                    rekey: &rekey_ctx,
                    drift: &drift_ctx,
                    dead: &dead,
                },
                &mut group,
                &eligibility,
            )
            .await
        }
        other => other,
    };

    let outcome = match first {
        Ok(k) => k.send,
        // F6: the bare "stale-epoch" rejection also fires for
        // MessagePostedE2ee. Resync is bounded (unproductive + total caps) and
        // terminates under every transport behaviour; it never spins.
        Err(farder_e2ee_client::E2eeError::Transport(e)) if e.is_stale_epoch() => {
            let request = ResyncRequest {
                eligibility: &eligibility,
                since_accept_seq: mls.cursor,
            };
            let certs =
                build_roster_cert_resolver(&transport, &state, &server_id, &identity).await?;
            let resynced = match send_sealed_resync(
                &transport,
                &actor,
                &mut chain,
                &ctx,
                &mut group,
                &request,
                &certs,
            )
            .await
            {
                Ok(resynced) => resynced,
                // F4 (terminal): an impostor leaf is already merged and cannot
                // be rolled back. Persist the poisoned flag so a later send or
                // decrypt refuses this group, then surface the equivocation.
                Err(farder_e2ee_client::E2eeError::ResyncPoisoned { member, reason }) => {
                    let reason = format!(
                        "impostor leaf for {} / {}: {reason}",
                        member.identity, member.device
                    );
                    mls.poisoned = Some(reason.clone());
                    mls.save(&log_server_id, channel_id)?;
                    return Err(format!(
                        "channel state could not be confirmed (poisoned): {reason}"
                    ));
                }
                Err(e) => return Err(e.to_string()),
            };
            // Persist the advanced control-plane cursor + the group's new epoch
            // so the next resync/steward starts where this one left off.
            mls.cursor = resynced.next_accept_seq;
            mls.epoch = group.epoch();
            mls.save(&log_server_id, channel_id)?;
            resynced.send
        }
        Err(e) => return Err(e.to_string()),
    };

    // Advance + persist the device chain on acceptance (mirrors submit_event).
    ds.next_seq = chain.next_seq;
    ds.last_event_hash = chain.last_event_hash.clone();
    ds.lamport = chain.lamport;
    ds.save(&log_server_id)?;

    // -- Proactive rekey cadence (sub-5b K2) ------------------------------
    //
    // K1 handles the ceiling REACTIVELY: a send bounces, we rekey, we retry.
    // That alone leaves every 500th message paying a visible round trip and
    // relies on the wall always being hit rather than avoided. `should_rekey` is
    // 5a's pure, loop-free policy for refreshing BEFORE that: it fires on the
    // send-count or wall-clock cadence, but only when the commit-rate rule would
    // accept the commit, so it can never spin against a server saying no.
    //
    // Best-effort on purpose: the message is already delivered and the device
    // chain is already persisted. A failed proactive rekey must not fail the
    // send — the ceiling backstop still catches the channel if this never works.
    mls.note_sealed_send();
    let decision = farder_e2ee_client::should_rekey(
        false,
        &mls.cadence(group.epoch(), farder_e2ee_client::committing_identities(&group)),
        farder_e2ee_client::event_now_secs(),
    );
    if matches!(decision, farder_e2ee_client::RekeyDecision::Rekey(_)) {
        match farder_e2ee_client::rekey_channel(&transport, &actor, &mut chain, &rekey_ctx, &mut group)
            .await
        {
            Ok(rekeyed) => {
                mls.note_rekey(rekeyed.local_epoch, farder_e2ee_client::event_now_secs());
                mls.epoch = rekeyed.local_epoch;
                ds.next_seq = chain.next_seq;
                ds.last_event_hash = chain.last_event_hash.clone();
                ds.lamport = chain.lamport;
                if let Err(e) = ds.save(&log_server_id) {
                    eprintln!("E2EE: chain save after proactive rekey failed: {e}");
                }
            }
            Err(e) => {
                // NEVER poison the channel from here. `poisoned` is the F4
                // terminal state for an impostor leaf that is already merged and
                // cannot be rolled back — it blocks every send AND every decrypt,
                // permanently. A refused proactive rekey is nothing of the kind:
                // the refresh was only staged and has been thrown away
                // (`E2eeError::RekeyRefused`), so the group is unchanged and the
                // steward applies whatever commit won the epoch. (It used to be
                // merged first, which forked this device off on its own the
                // moment two members refreshed at once: the two-app suite's
                // "nothing opens after the first exchange".) A lost answer
                // leaves it staged; the next steward run or send settles it.
                //
                // A rate-limit refusal is also worth LEARNING from: it means the
                // server has seen a commit from us that our local cadence did not
                // know about (a record written before the cadence fields existed
                // defaults to `has_committed: false`, so we wrongly believed we
                // were exempt). Record the commit so the cadence backs off instead
                // of asking again on every single send.
                if e.is_rekey_rate_limited() {
                    mls.note_own_commit(group.epoch());
                }
                eprintln!("E2EE: proactive rekey skipped for channel {channel_id}: {e}");
            }
        }
    }
    if let Err(e) = mls.save(&log_server_id, channel_id) {
        eprintln!("E2EE: cadence save failed for channel {channel_id}: {e}");
    }

    // NOTHING below the accepted send may return Err. The message is already
    // delivered and broadcast by this point, so reporting failure makes the UI
    // treat a sent message as unsent — and for a sealed send that is not a
    // cosmetic difference: the frontend records the author's own plaintext ONLY
    // on the success path, so a late Err loses the one copy of the text that can
    // ever be displayed to its author, and the message renders to them as
    // "couldn't decrypt" forever.
    Ok(SendSealedMessageResult {
        event_hash: outcome.event_hash,
        epoch: outcome.epoch,
    })
}

/// The client's view of which `(identity, device)` leaves are still ENTITLED to
/// be in an E2EE channel's group: every current roster member crossed with their
/// live (authorized, un-revoked, un-expired) devices, plus our own leaf.
///
/// Subtracting this from the group's ACTUAL leaf view yields the fold's
/// `pending_removals` — the drift that seals the channel (sub-5b K3). A banned
/// member vanishes from the roster; a revoked or expired device vanishes from
/// `member_live_leaves`. Deliberately computed ONLY when a send comes back
/// sealed: it costs a roster fetch plus one cert fetch per member, which is far
/// too much to spend on every message.
async fn live_channel_leaves(
    transport: &crate::e2ee_transport::E2eeTransportImpl<'_>,
    state: &AppState,
    server_id: &str,
    identity: &Keypair,
    own_device: &Keypair,
) -> Result<Vec<farder_mls::group::DeclaredMember>, String> {
    use farder_crypto::event_log::device_id;
    use farder_mls::group::DeclaredMember;

    let members: Vec<MemberInfo> = {
        let response = bridge::send_request(state, server_id, ServerRequest::GetMembers)
            .await
            .map_err(|e| e.to_string())?;
        match response {
            ServerResponse::Members { members } => members,
            ServerResponse::Error { reason } => return Err(reason),
            other => return Err(format!("unexpected response to GetMembers: {other:?}")),
        }
    };

    let mut live: Vec<DeclaredMember> = vec![DeclaredMember {
        identity: identity.public_key(),
        device: device_id(&own_device.public_key()),
    }];
    for member in members {
        if member.public_key == identity.public_key() {
            continue;
        }
        let leaves = farder_e2ee_client::member_live_leaves(transport, &member.public_key)
            .await
            .map_err(|e| e.to_string())?;
        live.extend(leaves);
    }
    Ok(live)
}

/// Build the Gate-2 trust anchor for the bounded resync loop: a
/// [`farder_e2ee_client::VerifiedCertResolver`] over every current server
/// member's authorized devices. A `stale-epoch` winning commit may add a
/// member, and `send_sealed_resync` resolves each fetched commit's declared
/// `adds` against this resolver — so it must cover the roster, fetched from the
/// log via the crate's own `resolve_device_cert` (never synthesized from the
/// commit). Reuses the same device-enumeration shape as
/// `add_current_members_to_group`.
async fn build_roster_cert_resolver(
    transport: &crate::e2ee_transport::E2eeTransportImpl<'_>,
    state: &AppState,
    server_id: &str,
    identity: &Keypair,
) -> Result<farder_e2ee_client::VerifiedCertResolver, String> {
    use farder_crypto::event_log::Event;
    use farder_e2ee_client::{build_cert_resolver, E2eeTransport};
    use farder_mls::group::DeclaredMember;

    let members: Vec<MemberInfo> = {
        let response = bridge::send_request(state, server_id, ServerRequest::GetMembers)
            .await
            .map_err(|e| e.to_string())?;
        match response {
            ServerResponse::Members { members } => members,
            ServerResponse::Error { reason } => return Err(reason),
            other => return Err(format!("unexpected response to GetMembers: {other:?}")),
        }
    };

    let mut declared: Vec<DeclaredMember> = Vec::new();
    for member in members {
        // Our own leaf is already in the group; Gate 2 only resolves a commit's
        // declared ADDS (other members), so self is irrelevant here.
        if member.public_key == identity.public_key() {
            continue;
        }
        let events = transport
            .fetch_device_certs(&member.public_key)
            .await
            .map_err(|e| e.to_string())?;
        let mut ids: Vec<String> = events
            .iter()
            .filter_map(|bytes| Event::from_bytes(bytes).ok().map(|ev| ev.core.device))
            .collect();
        ids.sort();
        ids.dedup();
        for device_id in ids {
            declared.push(DeclaredMember {
                identity: member.public_key.clone(),
                device: device_id,
            });
        }
    }
    build_cert_resolver(transport, &declared)
        .await
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// decrypt_sealed_message — open ONE ciphertext (T10)
//
// The ratchet is consumed on open (4a): this command is the ONLY place that
// opens a given ciphertext, and it calls `receive_sealed` exactly once. The
// ciphertext is taken by value and moved into `receive_sealed`; the returned
// `SealedOutcome` carries the bytes in neither variant, so a re-open is
// structurally impossible. The frontend must call this once per sealed message
// and cache the result (see useSealedDecrypt.ts).
//
// This is deliberately NOT `run_e2ee`: decryption is a local, read-only open
// that needs only the device subkey + on-disk store (not the unlocked identity,
// and not device authorization). It holds `device_chain_lock` so the
// synchronous store open cannot race a concurrent send/steward write to the
// same sqlite store.
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecryptSealedMessageResult {
    /// The ciphertext opened and decoded to a valid [`MessageEnvelope`].
    Decrypted {
        envelope: farder_mls::envelope::MessageEnvelope,
    },
    /// The ciphertext could not be opened — tampered, wrong group/epoch, or a
    /// poisoned group. The generation's decryption key is already consumed; a
    /// retry on the same bytes is impossible and pointless.
    Undecryptable { reason: String },
    /// This device has no group for the channel YET (its Welcome has not been
    /// processed). Nothing was opened and no key was consumed, so the caller
    /// must NOT cache this as final: the same bytes open once the group exists.
    /// Seen live: the first message after a member is added arrived a moment
    /// before that member's Welcome, and was shown as "couldn't decrypt" forever.
    NotReady { reason: String },
}

#[tauri::command]
pub async fn decrypt_sealed_message(
    state: State<'_, Arc<AppState>>,
    server_id: String,     // connection key (address) — only used for diagnostics (the store is keyed by log_server_id)
    log_server_id: String, // genesis hash — keys the per-channel MLS store
    channel_id: u64,
    ciphertext: Vec<u8>,
) -> Result<DecryptSealedMessageResult, String> {
    // The device subkey is now WRAPPED under the identity (sub-7a H1), so an
    // open needs the identity unlocked. That is a deliberate narrowing of this
    // command's old contract ("needs only the device subkey + on-disk store"):
    // reading sealed history while the app is locked was a hole in the very
    // property the PIN exists to provide. It stays fail-closed rather than an
    // Err, matching how this command reports every other local failure.
    let identity_seed = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        match *lock {
            Some(bytes) => bytes,
            None => {
                return Ok(DecryptSealedMessageResult::Undecryptable {
                    reason: "identity is locked".to_string(),
                })
            }
        }
    };
    let device = crate::device::load_or_create_device_keypair(&identity_seed)?;
    let data_dir = farder_data_dir();
    let key = farder_e2ee_client::ChannelKey::new(log_server_id.clone(), channel_id)?;

    // Serialize with the other E2EE commands that write the same sqlite store
    // (send/steward) so a concurrent `open_message` never hits SQLITE_BUSY.
    let _store_guard = state.device_chain_lock.lock().await;

    // A missing store (never published a KeyPackage / not yet added) is the
    // honest "cannot decrypt yet" case, not a command failure — surfaced as
    // Undecryptable so the frontend renders a fail-closed state (T11 refines
    // the channel-level "waiting for keys" interstitial).
    let (store, store_instance_hash) = match farder_e2ee_client::resume_store(&data_dir, &key) {
        Ok(store) => store,
        Err(e) => {
            return Ok(DecryptSealedMessageResult::Undecryptable {
                reason: format!("no usable MLS store for channel {channel_id} on {server_id}: {e}"),
            });
        }
    };

    let mls = crate::mls_state::MlsChannelState::load(&log_server_id, channel_id)?
        .unwrap_or(crate::mls_state::MlsChannelState {
            generation: 0,
            epoch: 0,
            store_instance_hash: hex::encode(store_instance_hash),
            confirmed: false,
            cursor: 0,
            poisoned: None,
            ..Default::default()
        });

    if let Some(reason) = mls.poisoned.clone() {
        return Ok(DecryptSealedMessageResult::Undecryptable {
            reason: format!("channel state could not be confirmed (poisoned): {reason}"),
        });
    }

    let generation = mls.generation;
    let mut group = match farder_mls::group::MlsChannelGroup::load(
        &store,
        &farder_mls::credential::DeviceSigner(&device),
        farder_e2ee_client::channel_group_id(&log_server_id, channel_id, generation).as_bytes(),
    ) {
        Ok(Some(group)) => group,
        Ok(None) => {
            return Ok(DecryptSealedMessageResult::NotReady {
                reason: format!("no MLS group for channel {channel_id} on {server_id} yet"),
            });
        }
        Err(e) => return Err(e.to_string()),
    };

    // The ratchet is consumed on open: `receive_sealed` takes the ciphertext BY
    // VALUE and is invoked exactly once here — the bytes are moved in and never
    // referenced again, so there is no path that re-opens them.
    match farder_e2ee_client::receive_sealed(&store, &mut group, ciphertext) {
        farder_e2ee_client::SealedOutcome::Decrypted(envelope) => {
            Ok(DecryptSealedMessageResult::Decrypted { envelope })
        }
        farder_e2ee_client::SealedOutcome::Undecryptable { reason } => {
            Ok(DecryptSealedMessageResult::Undecryptable { reason })
        }
    }
}

// ---------------------------------------------------------------------------
// redact_attachment — moderator redacts an attachment from the log
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn redact_attachment(
    state: State<'_, Arc<AppState>>,
    server_id: String,     // connection key (address) — routes the request
    log_server_id: String, // genesis hash — stamps EventCore.server_id + keys the device chain
    content_hash: String,
) -> Result<EventAcceptedResult, String> {
    use farder_crypto::event_log::EventPayload;

    // Identity (must be unlocked) + device key.
    let identity = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        let bytes = lock.ok_or_else(|| "identity is locked".to_string())?;
        Keypair::from_signing_key_bytes(&bytes)
    };
    let device = crate::device::load_or_create_device_keypair(identity.signing_key_bytes())?;

    // Serialize all chain writes: load → mutate → save must not interleave with
    // concurrent commands (join_log_server, submit_event) that touch the same
    // per-(server,device) state file.  tokio::sync::Mutex is held across awaits.
    let _chain_guard = state.device_chain_lock.lock().await;

    // Per-(server, device) chain state. Keyed by the log server_id (genesis hash).
    let mut ds = crate::device::DeviceState::load(&log_server_id)?
        .unwrap_or_else(|| crate::device::DeviceState::fresh(&device));

    // 1. First time on this server: authorize the device.
    if !ds.authorized {
        let cert = crate::device::device_cert(&identity, &device);
        let da = event_build_next(
            &device,
            &identity,
            &log_server_id,
            ds.last_event_hash.clone(),
            ds.next_seq,
            ds.lamport,
            EventPayload::DeviceAuthorized { cert },
        );
        event_send_submit(&state, &server_id, &da).await?;
        ds.next_seq = da.core.seq + 1;
        ds.last_event_hash = Some(da.hash());
        ds.lamport = da.core.lamport;
        ds.authorized = true;
        ds.save(&log_server_id)?;
    }

    // 2. Build + submit the AttachmentRedacted event, chaining from the stored head.
    let redact = event_build_next(
        &device,
        &identity,
        &log_server_id,
        ds.last_event_hash.clone(),
        ds.next_seq,
        ds.lamport,
        EventPayload::AttachmentRedacted { content_hash },
    );
    let result = event_send_submit(&state, &server_id, &redact).await?;

    // 3. Advance + persist chain state ONLY on confirmed acceptance.
    ds.next_seq = redact.core.seq + 1;
    ds.last_event_hash = Some(redact.hash());
    ds.lamport = redact.core.lamport;
    ds.save(&log_server_id)?;
    Ok(result)
}

// ---------------------------------------------------------------------------
// join_log_server — joiner emits MemberJoined so they can post to the log
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn join_log_server(
    state: State<'_, Arc<AppState>>,
    server_id: String,       // connection key (address) — routes requests
    log_server_id: String,   // genesis hash — stamps events + keys the device chain
    invite_code: String,
) -> Result<(), String> {
    use farder_crypto::event_log::EventPayload;

    let identity = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        let bytes = lock.ok_or_else(|| "identity is locked".to_string())?;
        Keypair::from_signing_key_bytes(&bytes)
    };
    let device = crate::device::load_or_create_device_keypair(identity.signing_key_bytes())?;

    // Serialize chain writes against submit_event and create_invite.
    let _chain_guard = state.device_chain_lock.lock().await;

    let mut ds = crate::device::DeviceState::load(&log_server_id)?
        .unwrap_or_else(|| crate::device::DeviceState::fresh(&device));

    if ds.joined {
        // The local note can be stale: a kick (MemberRemoved) ends the membership on the server, and coming
        // back with a new invite must then post a new MemberJoined. Trusting the note skipped it, so a kicked
        // friend who rejoined was in the member table but not in the signed history, and kept a "vk_..." name.
        // Ask the server; only "none" means join again (the device stays authorized: a kick does not revoke it).
        match bridge::send_request(&state, &server_id, ServerRequest::GetMembershipStatus).await {
            Ok(ServerResponse::MembershipStatus { status }) if status == "none" => { ds.joined = false; }
            _ => return Ok(()), // a member (or pending), or the server cannot say: as before
        }
    }

    // 1. Authorize this device if needed (mirrors submit_event / create_invite).
    if !ds.authorized {
        let cert = crate::device::device_cert(&identity, &device);
        let da = event_build_next(&device, &identity, &log_server_id, ds.last_event_hash.clone(),
            ds.next_seq, ds.lamport, EventPayload::DeviceAuthorized { cert });
        event_send_submit(&state, &server_id, &da).await?;
        ds.next_seq = da.core.seq + 1;
        ds.last_event_hash = Some(da.hash());
        ds.lamport = da.core.lamport;
        ds.authorized = true;
        ds.save(&log_server_id)?;
    }

    // 2. Resolve the invite code to its InviteCreated event hash.
    let resolved = bridge::send_request(&state, &server_id,
        ServerRequest::ResolveInvite { code: invite_code })
        .await.map_err(|e| e.to_string())?;
    let invite_event = match resolved {
        ServerResponse::InviteResolved { invite_event: Some(h) } => h,
        ServerResponse::InviteResolved { invite_event: None } =>
            return Err("invite not found on this server (it may not be a mesh invite)".to_string()),
        ServerResponse::Error { reason } => return Err(reason),
        other => return Err(format!("unexpected response to ResolveInvite: {:?}", other)),
    };

    // 3. Emit the self-signed MemberJoined citing the invite.
    let join = event_build_next(&device, &identity, &log_server_id, ds.last_event_hash.clone(),
        ds.next_seq, ds.lamport, EventPayload::MemberJoined { member: identity.public_key(), invite: invite_event });
    match event_send_submit(&state, &server_id, &join).await {
        Ok(_) => {
            ds.next_seq = join.core.seq + 1;
            ds.last_event_hash = Some(join.hash());
            ds.lamport = join.core.lamport;
            ds.joined = true;
            ds.save(&log_server_id)?;
            // The connect-time profile push ran BEFORE we were a member, so the
            // server dropped it and everyone saw this person as "Anonymous" until
            // their next reconnect. Now that the join went through, send it again.
            {
                let state_arc: Arc<AppState> = Arc::clone(state.inner());
                let sid = server_id.clone();
                tokio::spawn(async move {
                    if let Err(e) = crate::profile_sync::push_profile_on_connect(&state_arc, &sid).await {
                        eprintln!("[profile-sync] push after join to {} failed: {}", sid, e);
                    }
                });
            }
            Ok(())
        }
        // Already a member (e.g. joined on another device): treat as success so we
        // stop retrying. The chain head advanced server-side only if accepted; on a
        // rejection nothing advanced, so just mark joined and move on.
        Err(e) if e.to_string().contains("already a member") => {
            ds.joined = true;
            ds.save(&log_server_id)?;
            Ok(())
        }
        Err(e) => Err(e.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Membership approval — approve_member / deny_member
// ---------------------------------------------------------------------------

/// Shared helper: emit any membership-moderation event signed by the approver's
/// device. Mirrors `join_log_server`'s emit section: acquires the chain lock,
/// loads identity+device+DeviceState, auto-emits DeviceAuthorized if needed,
/// builds+submits the given payload, and advances+saves chain state ONLY on Ok.
async fn moderate_member(
    state: &AppState,
    server_id: &str,
    log_server_id: &str,
    payload: farder_crypto::event_log::EventPayload,
) -> Result<(), String> {
    use farder_crypto::event_log::EventPayload;

    let identity = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        let bytes = lock.ok_or_else(|| "identity is locked".to_string())?;
        Keypair::from_signing_key_bytes(&bytes)
    };
    let device = crate::device::load_or_create_device_keypair(identity.signing_key_bytes())?;

    // Serialize chain writes against submit_event and join_log_server.
    let _chain_guard = state.device_chain_lock.lock().await;

    let mut ds = crate::device::DeviceState::load(log_server_id)?
        .unwrap_or_else(|| crate::device::DeviceState::fresh(&device));

    // 1. Authorize this device if needed (mirrors submit_event / join_log_server).
    if !ds.authorized {
        let cert = crate::device::device_cert(&identity, &device);
        let da = event_build_next(
            &device,
            &identity,
            log_server_id,
            ds.last_event_hash.clone(),
            ds.next_seq,
            ds.lamport,
            EventPayload::DeviceAuthorized { cert },
        );
        event_send_submit(state, server_id, &da).await?;
        ds.next_seq = da.core.seq + 1;
        ds.last_event_hash = Some(da.hash());
        ds.lamport = da.core.lamport;
        ds.authorized = true;
        ds.save(log_server_id)?;
    }

    // 2. Build + submit the moderation event, chaining from the stored head.
    let ev = event_build_next(
        &device,
        &identity,
        log_server_id,
        ds.last_event_hash.clone(),
        ds.next_seq,
        ds.lamport,
        payload,
    );
    match event_send_submit(state, server_id, &ev).await {
        Ok(_) => {
            ds.next_seq = ev.core.seq + 1;
            ds.last_event_hash = Some(ev.hash());
            ds.lamport = ev.core.lamport;
            ds.save(log_server_id)?;
            Ok(())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Approve a pending member: emits a signed `MemberApproved { member }` event.
#[tauri::command]
pub async fn approve_member(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    member: String,
) -> Result<(), String> {
    let target = parse_public_key(&member)?;
    moderate_member(
        &state,
        &server_id,
        &log_server_id,
        farder_crypto::event_log::EventPayload::MemberApproved { member: target },
    )
    .await
}

/// Deny / remove a pending member: emits a signed `MemberRemoved { member }` event.
#[tauri::command]
pub async fn deny_member(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    member: String,
) -> Result<(), String> {
    let target = parse_public_key(&member)?;
    moderate_member(
        &state,
        &server_id,
        &log_server_id,
        farder_crypto::event_log::EventPayload::MemberRemoved { member: target },
    )
    .await
}

/// Return the caller's membership status on this server: "member" / "pending" / "none".
/// Allowed for non-members so a pending joiner can poll their own status.
#[tauri::command]
pub async fn get_membership_status(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<String, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::GetMembershipStatus)
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::MembershipStatus { status } => Ok(status),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Return the list of members currently awaiting approval.
/// Gated server-side to holders of KICK_MEMBERS and the owner.
#[tauri::command]
pub async fn get_pending_members(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<Vec<MemberInfo>, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::GetPendingMembers)
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::PendingMembers { members } => Ok(members),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Poll & giveaway widget interactions
// ---------------------------------------------------------------------------

/// Full poll state for the widget: the shared `PollInfo` plus the requester's
/// own vote (self-only — never another member's).
#[derive(serde::Serialize)]
pub struct PollState {
    pub poll: PollInfo,
    pub my_vote: Option<u32>,
    /// How many answers one may pick, and names; everything this person picked. `None` from a server that is too old for it.
    pub more: Option<farder_protocol::server::PollMore>,
    pub mine: Vec<u32>,
}

/// Fetch a poll's current state (counts, closed flag) plus my own vote.
/// The widget's state-recovery path on mount/reconnect/server switch.
#[tauri::command]
pub async fn get_poll(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    poll_id: i64,
) -> Result<PollState, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::GetPoll { poll_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Poll { poll, my_vote } => {
            let (mut more, mut mine) = (None, my_vote.into_iter().collect());
            if needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_POLL_MORE).is_ok() {
                if let Ok(ServerResponse::PollMore { more: m, mine: all }) = bridge::send_request(&state, &server_id, ServerRequest::GetPollMore { poll_id }).await {
                    (more, mine) = (Some(m), all);
                }
            }
            Ok(PollState { poll, my_vote, more, mine })
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Cast (or change) my vote on a poll option. The server broadcasts the
/// updated counts as `server:poll_updated`.
#[tauri::command]
pub async fn vote_poll(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    poll_id: i64,
    option_index: u32,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::VotePoll { poll_id, option_index })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// All answers I pick in a poll, in place of the ones before; none takes my vote back.
#[tauri::command]
pub async fn vote_poll_for(state: State<'_, Arc<AppState>>, server_id: String, poll_id: i64, options: Vec<u32>) -> Result<(), String> {
    needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_POLL_MORE)?;
    match bridge::send_request(&state, &server_id, ServerRequest::VotePollFor { poll_id, options }).await.map_err(|e| e.to_string())? {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// The protocol version this server speaks (`docs/modules/protocol.md`), to leave out what it cannot do.
#[tauri::command]
pub fn server_version(state: State<'_, Arc<AppState>>, server_id: String) -> Result<u32, String> {
    Ok(state.get_server(&server_id)?.server_version.load(std::sync::atomic::Ordering::Relaxed))
}

/// Puts an event into the downloads folder as a calendar file and says where. Only this kind of file, whatever the name says.
#[tauri::command]
pub async fn save_calendar_file(name: String, text: String) -> Result<String, String> {
    let path = tauri::async_runtime::spawn_blocking(move || crate::downloads::save(&format!("{}.ics", name.chars().take(60).collect::<String>()), text.as_bytes())).await.map_err(|e| e.to_string())??;
    Ok(path.to_string_lossy().into_owned())
}

/// Retract my vote on an open poll.
#[tauri::command]
pub async fn retract_vote(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    poll_id: i64,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::RetractVote { poll_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Close a poll early (creator or MANAGE_SERVER — enforced server-side).
#[tauri::command]
pub async fn close_poll(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    poll_id: i64,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::ClosePoll { poll_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Map a `GiveawayInfo` to its frontend JSON shape: `winner` becomes the
/// "vk_<hex>" string form (the spec'd TS type — matching the pk-to-string
/// convention for standalone keys in bridge.rs) instead of serde's `{ bytes }`
/// object; every other field keeps its plain serde encoding (`creator` stays
/// `{ bytes }`, same shape as `MessageInfo.author`). Used by both the
/// `get_giveaway` command and the `server:giveaway_updated` event in bridge.rs
/// so the two paths can never drift.
pub(crate) fn giveaway_json(g: &GiveawayInfo) -> serde_json::Value {
    let mut v = serde_json::to_value(g).unwrap_or_else(|_| serde_json::json!({}));
    if let Some(obj) = v.as_object_mut() {
        obj.insert(
            "winner".to_string(),
            match &g.winner {
                Some(pk) => serde_json::Value::String(pk.to_string()),
                None => serde_json::Value::Null,
            },
        );
    }
    v
}

/// Full giveaway state for the widget: the shared giveaway state (frontend
/// JSON shape via `giveaway_json`) plus whether I have entered (self-only).
#[derive(serde::Serialize)]
pub struct GiveawayState {
    pub giveaway: serde_json::Value,
    pub my_entered: bool,
}

/// Fetch a giveaway's current state plus whether I have entered.
/// The widget's state-recovery path on mount/reconnect/server switch.
#[tauri::command]
pub async fn get_giveaway(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    giveaway_id: i64,
) -> Result<GiveawayState, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::GetGiveaway { giveaway_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Giveaway { giveaway, my_entered } => {
            Ok(GiveawayState { giveaway: giveaway_json(&giveaway), my_entered })
        }
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Enter an open giveaway (idempotent — already-entered is Ok).
#[tauri::command]
pub async fn enter_giveaway(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    giveaway_id: i64,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::EnterGiveaway { giveaway_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Leave an open giveaway (idempotent).
#[tauri::command]
pub async fn leave_giveaway(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    giveaway_id: i64,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::LeaveGiveaway { giveaway_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Cancel an open giveaway (creator or MANAGE_SERVER — enforced server-side).
#[tauri::command]
pub async fn cancel_giveaway(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    giveaway_id: i64,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::CancelGiveaway { giveaway_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Redraw a finished giveaway's winner (creator or MANAGE_SERVER — enforced
/// server-side).
#[tauri::command]
pub async fn reroll_giveaway(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    giveaway_id: i64,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::RerollGiveaway { giveaway_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Somebody else in place of one winner; the other winners stay.
#[tauri::command]
pub async fn reroll_giveaway_for(state: State<'_, Arc<AppState>>, server_id: String, giveaway_id: i64, winner: String) -> Result<(), String> {
    needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_GIVEAWAY_MORE)?;
    let winner = parse_public_key(&winner)?;
    match bridge::send_request(&state, &server_id, ServerRequest::RerollGiveawayFor { giveaway_id, winner }).await.map_err(|e| e.to_string())? {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// How many win, who may enter, and everybody who won. `None` from a server that is too old for it: one winner, everybody may.
#[tauri::command]
pub async fn get_giveaway_more(state: State<'_, Arc<AppState>>, server_id: String, giveaway_id: i64) -> Result<Option<farder_protocol::server::GiveawayMore>, String> {
    if needs_version(&state, &server_id, farder_protocol::server::MIN_VERSION_FOR_GIVEAWAY_MORE).is_err() { return Ok(None); }
    match bridge::send_request(&state, &server_id, ServerRequest::GetGiveawayMore { giveaway_id }).await.map_err(|e| e.to_string())? {
        ServerResponse::GiveawayMore { more } => Ok(Some(more)),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Event widget interactions
// ---------------------------------------------------------------------------

/// Full event state for the widget: the shared `EventInfo` plus MY OWN RSVP
/// (self-only — the broadcast never carries it). `EventInfo` needs no
/// `giveaway_json`-style remapping: it has no `Option<PublicKey>`, so plain
/// serde gives the frontend shape (`creator` as `{ bytes }`, same as
/// `PollInfo.creator`).
#[derive(serde::Serialize)]
pub struct EventState {
    pub event: EventInfo,
    pub my_rsvp: Option<String>,
}

/// Fetch an event's current state (roster, counts, status) plus my own RSVP.
/// The widget's state-recovery path on mount/reconnect/server switch.
/// Missing/invisible events come back as the server's opaque "event not found".
#[tauri::command]
pub async fn get_event(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    event_id: i64,
) -> Result<EventState, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::GetEvent { event_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Event { event, my_rsvp } => Ok(EventState { event, my_rsvp }),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Set (or change) my RSVP on an upcoming event — "going" | "maybe" | "no".
/// The server broadcasts the updated roster as `server:event_updated`.
#[tauri::command]
pub async fn rsvp_event(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    event_id: i64,
    response: String,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::RsvpEvent { event_id, response })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Withdraw my RSVP entirely (the poll-retract idiom: pressing my own option).
#[tauri::command]
pub async fn clear_rsvp(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    event_id: i64,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::ClearRsvp { event_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Cancel an upcoming event (creator or MANAGE_SERVER — enforced server-side).
/// The server DMs every responder once.
#[tauri::command]
pub async fn cancel_event(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    event_id: i64,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::CancelEvent { event_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Edit an upcoming event. FULL REPLACE of the editable fields (no partial
/// patch): every field is sent every time, validated exactly as on creation.
/// Creator or MANAGE_SERVER — enforced server-side.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn edit_event(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    event_id: i64,
    title: String,
    description: Option<String>,
    location: Option<String>,
    starts_at: u64,
    remind_lead: Option<u64>,
) -> Result<(), String> {
    match bridge::send_request(
        &state,
        &server_id,
        ServerRequest::EditEvent { event_id, title, description, location, starts_at, remind_lead },
    )
    .await
    .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------
// Personal reminders
// ---------------------------------------------------------------------------

/// My own pending reminders, soonest first. Owner-scoped server-side by the
/// authenticated connection key — the request carries no owner field.
#[tauri::command]
pub async fn list_my_reminders(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<Vec<ReminderInfo>, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::ListMyReminders)
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::MyReminders { reminders } => Ok(reminders),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// Cancel one of MY pending reminders. Someone else's id gets the same opaque
/// "reminder not found" as a nonexistent one.
#[tauri::command]
pub async fn cancel_reminder(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    reminder_id: i64,
) -> Result<(), String> {
    match bridge::send_request(&state, &server_id, ServerRequest::CancelReminder { reminder_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::Ok => Ok(()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

/// The channel's OPEN widgets for the active-widgets bar. Shared state only —
/// no per-viewer fields (`my_vote`/`my_entered`/`my_rsvp` stay exclusive to
/// `get_poll` / `get_giveaway` / `get_event`; the chip dropdown's widget pulls
/// those via its own mount fetch). Giveaways go through `giveaway_json` so the
/// frontend shape (`winner` as a "vk_<hex>" string) can never drift from the
/// `get_giveaway` and `server:giveaway_updated` paths; events pass through raw
/// (no optional pubkey to remap).
#[derive(serde::Serialize)]
pub struct ActiveWidgets {
    pub polls: Vec<PollInfo>,
    pub giveaways: Vec<serde_json::Value>,
    pub events: Vec<EventInfo>,
}

/// Fetch a channel's open polls + giveaways + upcoming events (each list
/// oldest-first, 20 combined server-side). Visibility failures come back as
/// the server's opaque "channel not found".
#[tauri::command]
pub async fn list_active_widgets(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
) -> Result<ActiveWidgets, String> {
    match bridge::send_request(&state, &server_id, ServerRequest::ListActiveWidgets { channel_id })
        .await
        .map_err(|e| e.to_string())?
    {
        ServerResponse::ActiveWidgets { polls, giveaways, events } => Ok(ActiveWidgets {
            polls,
            giveaways: giveaways.iter().map(giveaway_json).collect(),
            events,
        }),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {:?}", other)),
    }
}

// ---------------------------------------------------------------------------

// Public re-export so other modules can resolve paths under ~/.farder/.
pub(crate) fn farder_data_dir_pub() -> std::path::PathBuf {
    farder_data_dir()
}

#[cfg(test)]
mod voice_settings_tests {
    use super::*;

    /// Point FARDER_DATA at a fresh temp dir for the duration of `f`, so the
    /// real `read_settings`/`write_settings` helpers operate on an isolated
    /// settings.json. Mirrors how the crate already isolates `farder_data_dir`.
    fn with_temp_config<F: FnOnce()>(f: F) {
        // Shared with every other FARDER_DATA-mutating test group, not just
        // this one — see `crate::test_env`.
        let _guard = crate::test_env::lock();
        let prev = std::env::var("FARDER_DATA").ok();
        let tmp = std::env::temp_dir().join(format!(
            "farder-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::env::set_var("FARDER_DATA", &tmp);
        let _ = std::fs::remove_file(settings_path());
        f();
        let _ = std::fs::remove_dir_all(&tmp);
        match prev {
            Some(v) => std::env::set_var("FARDER_DATA", v),
            None => std::env::remove_var("FARDER_DATA"),
        }
    }

    #[test]
    fn voice_mode_defaults_to_open_mic_and_round_trips() {
        with_temp_config(|| {
            assert_eq!(read_voice_mode(), "OpenMic");
            assert_eq!(read_voice_keys().talk.as_deref(), Some("Backquote"));
            assert_eq!((normal_voice_mode("PushToTalk"), normal_voice_mode("garbage")), ("PushToTalk", "OpenMic"));
            settings_set("voice_mode", serde_json::json!(normal_voice_mode("PushToTalk"))).unwrap();
            assert_eq!(read_voice_mode(), "PushToTalk");
            settings_set("ptt_key", serde_json::json!("KeyV")).unwrap();
            settings_set("mute_key", serde_json::json!("nonsense")).unwrap();
            assert_eq!(read_voice_keys(), crate::voice::keys::Keys { talk: Some("KeyV".into()), mute: None, deafen: None });
        });
    }

    #[test]
    fn sound_cleaning_is_on_by_default_round_trips_and_survives_an_unknown_file() {
        use crate::voice::apm::{Cleaning, SendWhen};
        with_temp_config(|| {
            assert_eq!(read_sound_cleaning(), Cleaning::DEFAULT);
            let mine = Cleaning { noise: false, send_when: SendWhen::Level, incoming: true, ..Cleaning::DEFAULT };
            settings_set("sound_cleaning", serde_json::to_value(mine).unwrap()).unwrap();
            assert_eq!(read_sound_cleaning(), mine);
            settings_set("sound_cleaning", serde_json::json!({ "echo": false })).unwrap();
            assert_eq!(read_sound_cleaning(), Cleaning { echo: false, ..Cleaning::DEFAULT });
            settings_set("sound_cleaning", serde_json::json!("nonsense")).unwrap();
            assert_eq!(read_sound_cleaning(), Cleaning::DEFAULT);
        });
    }

    #[test]
    fn a_stereo_44100_recording_comes_back_as_one_48000_channel_of_the_same_length() {
        with_temp_config(|| {
            let p = std::env::temp_dir().join(format!("farder-clean-{}.wav", std::process::id()));
            let spec = hound::WavSpec { channels: 2, sample_rate: 44_100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
            let mut w = hound::WavWriter::create(&p, spec).unwrap();
            for _ in 0..44_100 * 2 { w.write_sample(0i16).unwrap(); }
            w.finalize().unwrap();
            clean_wav(p.to_str().unwrap()).unwrap();
            let r = hound::WavReader::open(&p).unwrap();
            assert_eq!((r.spec().channels, r.spec().sample_rate), (1, 48_000));
            assert!((47_000..=48_000).contains(&r.duration()), "{}", r.duration());
            let _ = std::fs::remove_file(p);
        });
    }

    #[test]
    fn persist_peer_volume_clamps_and_roundtrips() {
        with_temp_config(|| {
            persist_peer_volume("deadbeef", 9.0).unwrap();
            assert_eq!(read_peer_volumes().get("deadbeef"), Some(&2.0));
            persist_peer_volume("deadbeef", -3.0).unwrap();
            assert_eq!(read_peer_volumes().get("deadbeef"), Some(&0.0));
        });
    }

    #[test]
    fn data_saver_embeds_defaults_to_false_and_round_trips() {
        with_temp_config(|| {
            // Default must be false (auto-show embeds).
            assert!(!read_data_saver_embeds());

            // Round-trip: enable, verify, disable, verify.
            set_data_saver_embeds(true).unwrap();
            assert!(read_data_saver_embeds());

            set_data_saver_embeds(false).unwrap();
            assert!(!read_data_saver_embeds());
        });
    }
}

#[cfg(test)]
mod hosted_link_tests {
    #[test]
    fn a_relayed_server_from_before_keys_gets_its_new_link_once() {
        let _guard = crate::test_env::lock();
        let dir = std::env::temp_dir().join(format!("farder-hosted-link-{}", std::process::id()));
        let prev = std::env::var("FARDER_DATA").ok();
        std::env::set_var("FARDER_DATA", dir.join("data"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("server_id"), [9u8; 32]).unwrap();
        let folder = dir.to_string_lossy().to_string();
        for old in [
            format!("farder://relayd/{}/", hex::encode([9u8; 32])),
            format!("farder://relay/203.0.113.4:4433/{}/{}/", hex::encode([9u8; 32]), hex::encode([1u8; 32])),
        ] {
            let read = |l: &str| crate::connection::parse_relay_target(l).unwrap();
            let new = super::hosted_link(&old, Some(&read(&old)), &folder).unwrap();
            assert_eq!(read(&new).server_id, crate::server_manager::server_id(&folder).unwrap());
            assert_eq!((read(&new).relay_addr, read(&new).cert_fp), (read(&old).relay_addr, read(&old).cert_fp));
            assert_eq!(super::hosted_link(&new, Some(&read(&new)), &folder).unwrap(), new, "and stays");
        }
        assert_eq!(super::hosted_link("127.0.0.1:4435", None, &folder).unwrap(), "127.0.0.1:4435");
        match prev { Some(p) => std::env::set_var("FARDER_DATA", p), None => std::env::remove_var("FARDER_DATA") }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod relay_choice_tests {
    use super::*;

    #[test]
    fn direct_resolves_to_none() {
        assert!(resolve_relay_choice("direct", None, None).unwrap().is_none());
    }

    #[test]
    fn farder_resolves_to_the_default_relay() {
        let r = resolve_relay_choice("farder", None, None).unwrap();
        assert!(r.is_some(), "default relay is configured");
    }

    #[test]
    fn selfhost_validates_addr_and_fingerprint() {
        let ok = resolve_relay_choice("selfhost", Some("1.2.3.4:4433"), Some(&"ab".repeat(32))).unwrap();
        assert!(ok.is_some());
        assert!(resolve_relay_choice("selfhost", Some("nope"), Some(&"ab".repeat(32))).is_err());
        assert!(resolve_relay_choice("selfhost", Some("1.2.3.4:4433"), Some("zz")).is_err());
        assert!(resolve_relay_choice("selfhost", Some("1.2.3.4:4433"), Some("abcd")).is_err()); // not 32 bytes
    }
}

#[cfg(test)]
mod sealed_attachment_tests {
    use super::*;
    use farder_crypto::identity::Keypair;

    fn input(key_hex: &str) -> SealedAttachmentInput {
        SealedAttachmentInput {
            content_hash: "abc".into(),
            size: 10,
            key_hex: key_hex.into(),
            file_name: "note.txt".into(),
            mime_type: "text/plain".into(),
        }
    }

    #[test]
    fn the_cap_describes_the_ciphertext_and_names_this_identity() {
        let me = Keypair::generate();
        let out = build_sealed_attachments(&[input(&"ab".repeat(32))], me.public_key()).unwrap();
        assert_eq!(out.len(), 1);
        let a = &out[0];
        assert_eq!(a.cap.declared_type, "application/octet-stream", "the blob is uniform");
        assert_eq!(a.cap.content_hash, "abc");
        assert_eq!(a.cap.size, 10);
        assert_eq!(a.cap.uploader, me.public_key(), "the server checks this against the blob");
        // The name and type the recipient will see travel inside the ciphertext.
        assert_eq!(a.filename, "note.txt");
        assert_eq!(a.mime, "text/plain");
        assert_eq!(a.key, [0xabu8; 32]);
    }

    #[test]
    fn a_malformed_key_is_refused_rather_than_resized() {
        let me = Keypair::generate();
        // Too short, too long, and not hex at all: each would otherwise produce
        // a message whose attachment nobody could open, failing only on the
        // recipient's side.
        for bad in ["ab", &"ab".repeat(33), "zz".repeat(32).as_str()] {
            assert!(
                build_sealed_attachments(&[input(bad)], me.public_key()).is_err(),
                "key {bad} must be refused",
            );
        }
    }

    /// The two halves of the file policy have to agree: a name the allowlist
    /// permits must resolve to a type the content check can confirm. An
    /// extension missing from the MIME table falls through to octet-stream,
    /// which no sniffed type ever agrees with -- so the file would be allowed by
    /// name and refused by content, every time.
    #[test]
    fn every_allowed_extension_resolves_to_a_checkable_type() {
        for ext in farder_crypto::file_policy::ALLOWED_EXTENSIONS {
            let mime = mime_for_extension(&format!("file.{ext}"));
            assert_ne!(
                mime, "application/octet-stream",
                ".{ext} is on the allowlist but has no MIME, so it could never be sent",
            );
        }
    }

    #[test]
    fn no_attachments_is_an_empty_vec_not_an_error() {
        let me = Keypair::generate();
        assert!(build_sealed_attachments(&[], me.public_key()).unwrap().is_empty());
    }
}

#[cfg(test)]
mod link_embed_tests {
    use super::*;

    #[test]
    fn link_embed_cache_roundtrip() {
        use farder_protocol::messages::EmbedOutcome;
        let c = link_embed_cache();
        {
            let mut m = c.lock().unwrap();
            m.insert("u".into(), (std::time::Instant::now(), EmbedOutcome::Unsupported));
        }
        let hit = {
            let m = c.lock().unwrap();
            m.get("u").map(|(_, v)| v.clone())
        };
        assert_eq!(hit, Some(EmbedOutcome::Unsupported));
    }
}

#[cfg(test)]
mod submit_event_tests {
    use super::*;
    use farder_crypto::event_log::EventPayload;

    /// Build an event via `event_build_next` and assert it verifies under the
    /// device key and that the chaining fields are set correctly.
    #[test]
    fn build_next_verifies_and_chains() {
        let identity = Keypair::generate();
        let device = Keypair::generate();
        let server_id = "a".repeat(64); // fake hex server_id (64 hex chars = 32 bytes)

        // seq=0, no prev
        let ev0 = event_build_next(
            &device,
            &identity,
            &server_id,
            None,
            0,
            0,
            EventPayload::MessagePosted {
                channel_id: 1,
                content: "hello".to_string(),
                reply_to: None,
                attachments: vec![],
            },
        );
        assert!(ev0.verify(&device.public_key()).is_ok());
        assert_eq!(ev0.core.seq, 0);
        assert!(ev0.core.prev.is_none());
        assert_eq!(ev0.core.lamport, 1); // lamport_observed(0) + 1

        // seq=1, prev = hash of ev0
        let hash0 = ev0.hash();
        let ev1 = event_build_next(
            &device,
            &identity,
            &server_id,
            Some(hash0.clone()),
            1,
            ev0.core.lamport,
            EventPayload::MessagePosted {
                channel_id: 1,
                content: "world".to_string(),
                reply_to: None,
                attachments: vec![],
            },
        );
        assert!(ev1.verify(&device.public_key()).is_ok());
        assert_eq!(ev1.core.seq, 1);
        assert_eq!(ev1.core.prev.as_deref(), Some(hash0.as_str()));
        assert_eq!(ev1.core.lamport, 2);
    }
}

// ---------------------------------------------------------------------------
// E2EE lifecycle actions (sub-5b K4)
// ---------------------------------------------------------------------------
//
// 5a built the whole lifecycle — rekey, device revocation, group reset — and
// shipped it with no caller. These are the thin wrappers that make it reachable.
// Every rule lives in `farder-e2ee-client`, where root tests can link it; each
// command here resolves state, calls one crate function, and persists.
//
// All four are IRREVERSIBLE in some way, so none of them is a bare button: the
// frontend gates each behind a confirmation that states what is lost (G4).

#[derive(serde::Serialize)]
pub struct RekeyChannelResult {
    pub event_hash: String,
    pub epoch: u64,
}

/// Manually refresh an E2EE channel's keys — the escape hatch when a channel is
/// sealed by the freshness ceiling and the user would rather not wait for a send
/// to trigger it (K1/K2 handle the automatic cases).
#[tauri::command]
pub async fn rekey_e2ee_channel(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    channel_id: u64,
) -> Result<RekeyChannelResult, String> {
    run_e2ee(
        state.inner(),
        server_id,
        log_server_id,
        move |state, server_id, log_server_id, identity, device, mut ds, mut chain| async move {
            use farder_e2ee_client::{
                channel_group_id, rekey_channel, resume_store, Actor, ChannelKey, RekeyContext,
            };
            use farder_mls::credential::DeviceSigner;
            use farder_mls::group::MlsChannelGroup;

            let key = ChannelKey::new(log_server_id.clone(), channel_id)?;
            let (store, store_instance_hash) =
                resume_store(&farder_data_dir(), &key).map_err(|e| e.to_string())?;
            let mut mls = crate::mls_state::MlsChannelState::load(&log_server_id, channel_id)?
                .ok_or_else(|| "no local MLS state for this channel".to_string())?;
            if let Some(reason) = mls.poisoned.clone() {
                return Err(format!("channel state could not be confirmed (poisoned): {reason}"));
            }

            let mut group = MlsChannelGroup::load(
                &store,
                &DeviceSigner(&device),
                channel_group_id(&log_server_id, channel_id, mls.generation).as_bytes(),
            )
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "no local MLS group for this channel".to_string())?;

            let actor = Actor {
                device: &device,
                identity: &identity,
                log_server_id: &log_server_id,
            };
            let transport =
                crate::e2ee_transport::E2eeTransportImpl::new(&state, server_id.clone());
            let ctx = RekeyContext {
                key: &key,
                generation: mls.generation,
                store: &store,
                store_instance_hash: &store_instance_hash,
            };

            let outcome = rekey_channel(&transport, &actor, &mut chain, &ctx, &mut group)
                .await
                // A refused rekey was only staged and has been discarded: the
                // group is unchanged (`E2eeError::RekeyRefused`).
                .map_err(|e| e.to_string())?;

            ds.next_seq = chain.next_seq;
            ds.last_event_hash = chain.last_event_hash.clone();
            ds.lamport = chain.lamport;
            ds.save(&log_server_id)?;

            mls.note_rekey(outcome.local_epoch, farder_e2ee_client::event_now_secs());
            mls.epoch = outcome.local_epoch;
            mls.save(&log_server_id, channel_id)?;

            Ok(RekeyChannelResult {
                event_hash: outcome.event_hash,
                epoch: outcome.local_epoch,
            })
        },
    )
    .await
}

/// Retire THIS device: emit a self-`DeviceRevoked`.
///
/// Irreversible and server-wide, not per channel: the fold's `revoked_devices`
/// set is permanent, so this device can never hold a leaf again anywhere. Its
/// decrypted history stays on this machine (the local store is untouched), but
/// it will not receive new sealed content. The caller must warn accordingly.
#[tauri::command]
pub async fn revoke_own_device(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
) -> Result<String, String> {
    run_e2ee(
        state.inner(),
        server_id,
        log_server_id,
        move |state, server_id, log_server_id, identity, device, mut ds, mut chain| async move {
            use farder_crypto::event_log::device_id;
            use farder_e2ee_client::{revoke_device, Actor};

            let actor = Actor {
                device: &device,
                identity: &identity,
                log_server_id: &log_server_id,
            };
            let transport =
                crate::e2ee_transport::E2eeTransportImpl::new(&state, server_id.clone());

            // The self-revoke shape: the victim IS the signer, which is the arm
            // of the fold's rule that authorizes an identity's own device.
            let victim = device_id(&device.public_key());
            let outcome = revoke_device(&transport, &actor, &mut chain, victim)
                .await
                .map_err(|e| e.to_string())?;

            ds.next_seq = chain.next_seq;
            ds.last_event_hash = chain.last_event_hash.clone();
            ds.lamport = chain.lamport;
            ds.save(&log_server_id)?;

            Ok(outcome.event_hash)
        },
    )
    .await
}

/// Revoke ANOTHER member's device (owner action).
///
/// The fold authorizes this by "the owning identity OR the server owner", so a
/// non-owner's attempt is refused server-side with the fold's own reason — the
/// frontend gate is a courtesy, not the boundary.
#[tauri::command]
pub async fn revoke_member_device(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    device: String,
) -> Result<String, String> {
    run_e2ee(
        state.inner(),
        server_id,
        log_server_id,
        move |state, server_id, log_server_id, identity, own_device, mut ds, mut chain| async move {
            use farder_e2ee_client::{revoke_device, Actor};

            let actor = Actor {
                device: &own_device,
                identity: &identity,
                log_server_id: &log_server_id,
            };
            let transport =
                crate::e2ee_transport::E2eeTransportImpl::new(&state, server_id.clone());

            let outcome = revoke_device(&transport, &actor, &mut chain, device)
                .await
                .map_err(|e| e.to_string())?;

            ds.next_seq = chain.next_seq;
            ds.last_event_hash = chain.last_event_hash.clone();
            ds.lamport = chain.lamport;
            ds.save(&log_server_id)?;

            Ok(outcome.event_hash)
        },
    )
    .await
}

#[derive(serde::Serialize)]
pub struct ResetChannelResult {
    pub event_hash: String,
    pub new_generation: u64,
    pub welcomed: usize,
}

/// Rebuild an E2EE channel's group from scratch at the next generation — the
/// owner's recovery hammer for a channel that cannot be repaired any other way.
///
/// The fold requires EXACT COVER: the staged Welcomes must match the current
/// member × live-device set minus the resetter's own device, no more and no
/// fewer, or the reset is refused and the channel stays dead. The member set is
/// therefore derived from the same live view drift detection uses, so the two
/// can never disagree about who is entitled to a leaf.
#[tauri::command]
pub async fn reset_e2ee_channel(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    channel_id: u64,
) -> Result<ResetChannelResult, String> {
    run_e2ee(
        state.inner(),
        server_id,
        log_server_id,
        move |state, server_id, log_server_id, identity, device, mut ds, mut chain| async move {
            use farder_crypto::event_log::device_id;
            use farder_e2ee_client::{reset_group, resume_store, Actor, ChannelKey, ResetContext};

            let key = ChannelKey::new(log_server_id.clone(), channel_id)?;
            let (store, store_instance_hash) =
                resume_store(&farder_data_dir(), &key).map_err(|e| e.to_string())?;
            let mut mls = crate::mls_state::MlsChannelState::load(&log_server_id, channel_id)?
                .ok_or_else(|| "no local MLS state for this channel".to_string())?;

            let actor = Actor {
                device: &device,
                identity: &identity,
                log_server_id: &log_server_id,
            };
            let transport =
                crate::e2ee_transport::E2eeTransportImpl::new(&state, server_id.clone());

            // Exact cover: everyone entitled to a leaf, MINUS our own authoring
            // device (which is the fresh group's tree by construction).
            let own = device_id(&device.public_key());
            let members: Vec<farder_mls::group::DeclaredMember> =
                live_channel_leaves(&transport, &state, &server_id, &identity, &device)
                    .await?
                    .into_iter()
                    .filter(|m| !(m.identity == identity.public_key() && m.device == own))
                    .collect();

            let ctx = ResetContext {
                key: &key,
                store: &store,
                store_instance_hash: &store_instance_hash,
            };
            let outcome = reset_group(&transport, &actor, &mut chain, &ctx, mls.generation, &members)
                .await
                .map_err(|e| e.to_string())?;

            ds.next_seq = chain.next_seq;
            ds.last_event_hash = chain.last_event_hash.clone();
            ds.lamport = chain.lamport;
            ds.save(&log_server_id)?;

            // The reset moves the channel to a NEW generation with a fresh group
            // and a fresh store instance; the old cadence and cursor describe a
            // group that no longer exists, so they reset with it.
            mls.generation = outcome.new_generation;
            mls.epoch = 0;
            mls.cursor = 0;
            mls.confirmed = true; // the resetter's own leaf IS the new tree
            mls.poisoned = None;
            mls.has_committed = false;
            mls.last_commit_epoch = 0;
            mls.sealed_sends_since_last_commit = 0;
            mls.last_rekey_secs = farder_e2ee_client::event_now_secs();
            mls.save(&log_server_id, channel_id)?;

            Ok(ResetChannelResult {
                event_hash: outcome.event_hash,
                new_generation: outcome.new_generation,
                welcomed: members.len(),
            })
        },
    )
    .await
}

/// One `(identity, device)` leaf of an E2EE channel's group.
#[derive(serde::Serialize)]
pub struct ChannelLeafInfo {
    /// Owning identity as the frontend's `vk_<hex>` string.
    pub identity: String,
    pub device: String,
    /// True for this device's own leaf, so the UI can label it "this device"
    /// and refuse to offer a revoke that would lock the user out silently.
    pub is_own: bool,
}

/// The devices that can read one E2EE channel, read from the group's ACTUAL leaf
/// view (sub-5b G2/G4).
///
/// This is the security-relevant number for "how many of Alice's devices can read
/// #vault" — the claimed roster is not, which is the same reason Gate 2 and the
/// add idempotency guard both use `leaves()`. It also costs no round trip per
/// member: the group already knows.
///
/// Deliberately NOT `run_e2ee`: this is a local read of the on-disk store needing
/// only the device subkey, like `decrypt_sealed_message`. It still takes the
/// device-chain lock so the read cannot race a concurrent steward/send write to
/// the same sqlite store.
#[tauri::command]
pub async fn e2ee_channel_leaves(
    state: State<'_, Arc<AppState>>,
    log_server_id: String,
    channel_id: u64,
) -> Result<Vec<ChannelLeafInfo>, String> {
    use farder_crypto::event_log::device_id;
    use farder_e2ee_client::{channel_group_id, resume_store, ChannelKey};
    use farder_mls::credential::DeviceSigner;
    use farder_mls::group::MlsChannelGroup;

    let identity_seed = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        match *lock {
            Some(bytes) => bytes,
            // Locked identity: an empty list, not an error. The caller is
            // decorating a member list; it must not fail the whole sidebar.
            None => return Ok(Vec::new()),
        }
    };
    let device = crate::device::load_or_create_device_keypair(&identity_seed)?;
    let own_device = device_id(&device.public_key());

    let key = ChannelKey::new(log_server_id.clone(), channel_id)?;
    let mls = match crate::mls_state::MlsChannelState::load(&log_server_id, channel_id)? {
        Some(m) => m,
        None => return Ok(Vec::new()),
    };

    let _guard = state.device_chain_lock.lock().await;
    let (store, _hash) = match resume_store(&farder_data_dir(), &key) {
        Ok(s) => s,
        // No local store yet (never opened, or re-provisioning): nothing to show.
        Err(_) => return Ok(Vec::new()),
    };
    let group = match MlsChannelGroup::load(
        &store,
        &DeviceSigner(&device),
        channel_group_id(&log_server_id, channel_id, mls.generation).as_bytes(),
    ) {
        Ok(Some(g)) => g,
        _ => return Ok(Vec::new()),
    };

    let leaves = farder_e2ee_client::leaf_snapshot(&group);
    Ok(leaves
        .into_iter()
        .map(|m| ChannelLeafInfo {
            identity: m.identity.to_string(),
            is_own: m.device == own_device,
            device: m.device,
        })
        .collect())
}

/// Delete a log-sourced message by writing a `MessageDeleted` **event**, rather
/// than only asking the server to drop the derived row.
///
/// # Why this exists
///
/// On a mesh server a message is an event in the log, and the visible row is
/// DERIVED from it. The legacy `DeleteMessage` request deletes only that row —
/// it writes no tombstone — so `reconcile_messages` at the next startup sees an
/// event with no row and no tombstone and **re-derives it. The message comes
/// back.** Reported by the owner on the first Windows run, and confirmed by
/// reading the ingest path: everything server-side was already correct
/// (`apply_tombstone` hard-deletes the row, the broadcast fires, and reconcile
/// consults the tombstone set at every boot) — nothing was writing the event.
///
/// `reason` follows the fold's own split: `Author` for your own message (ingest
/// checks authorship against the row), `Moderation` otherwise (the fold checks
/// the `kick` capability itself). Sending the wrong one is refused rather than
/// silently downgraded.
#[tauri::command]
pub async fn submit_message_deleted(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    channel_id: u64,
    target: String,   // the target message's event hash
    own_message: bool,
) -> Result<EventAcceptedResult, String> {
    use farder_crypto::event_log::{DeleteReason, EventPayload};

    let identity = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        let bytes = lock.ok_or_else(|| "identity is locked".to_string())?;
        Keypair::from_signing_key_bytes(&bytes)
    };
    let device = crate::device::load_or_create_device_keypair(identity.signing_key_bytes())?;

    let _chain_guard = state.device_chain_lock.lock().await;
    let mut ds = crate::device::DeviceState::load(&log_server_id)?
        .unwrap_or_else(|| crate::device::DeviceState::fresh(&device));

    let event = event_build_next(
        &device,
        &identity,
        &log_server_id,
        ds.last_event_hash.clone(),
        ds.next_seq,
        ds.lamport,
        EventPayload::MessageDeleted {
            channel_id,
            target,
            reason: if own_message { DeleteReason::Author } else { DeleteReason::Moderation },
        },
    );
    let result = event_send_submit(&state, &server_id, &event).await?;

    ds.next_seq = event.core.seq + 1;
    ds.last_event_hash = Some(event.hash());
    ds.lamport = event.core.lamport;
    ds.save(&log_server_id)?;
    Ok(result)
}

// ---------------------------------------------------------------------------
// Speech garbling over the log (moderation + consent)
// ---------------------------------------------------------------------------

/// Sign and submit one garble payload as this device, advancing its chain on
/// success. Shared by `garble_set` / `garble_clear` / `garble_consent`, which
/// differ only in the payload they build.
async fn submit_garble_payload(
    state: &State<'_, Arc<AppState>>,
    server_id: &str,
    log_server_id: &str,
    payload: farder_crypto::event_log::EventPayload,
) -> Result<EventAcceptedResult, String> {
    let identity = {
        let lock = state.signing_key_bytes.lock().map_err(|e| e.to_string())?;
        let bytes = lock.ok_or_else(|| "identity is locked".to_string())?;
        Keypair::from_signing_key_bytes(&bytes)
    };
    let device = crate::device::load_or_create_device_keypair(identity.signing_key_bytes())?;

    let _chain_guard = state.device_chain_lock.lock().await;
    let mut ds = crate::device::DeviceState::load(log_server_id)?
        .unwrap_or_else(|| crate::device::DeviceState::fresh(&device));

    let event = event_build_next(
        &device,
        &identity,
        log_server_id,
        ds.last_event_hash.clone(),
        ds.next_seq,
        ds.lamport,
        payload,
    );
    let result = event_send_submit(state, server_id, &event).await?;

    ds.next_seq = event.core.seq + 1;
    ds.last_event_hash = Some(event.hash());
    ds.lamport = event.core.lamport;
    ds.save(log_server_id)?;
    Ok(result)
}

/// Garble `target`'s next `messages` messages as every viewer draws them.
/// `consensual: false` is a MODERATION action (needs the "garble" capability;
/// the fold refuses otherwise); `consensual: true` needs the target's earlier
/// `garble_consent` naming this identity. The fold is the authority on both.
#[tauri::command]
pub async fn garble_set(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    target: String,
    mode: String,
    phrase: String,
    messages: u32,
    consensual: bool,
) -> Result<EventAcceptedResult, String> {
    let target = parse_public_key(&target)?;
    submit_garble_payload(
        &state,
        &server_id,
        &log_server_id,
        farder_crypto::event_log::EventPayload::GarbleSet { target, mode, phrase, messages, consensual },
    )
    .await
}

/// End the garble running on `target` (the target's own kill switch for a
/// consensual one; a moderator or the setter otherwise).
#[tauri::command]
pub async fn garble_clear(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    target: String,
) -> Result<EventAcceptedResult, String> {
    let target = parse_public_key(&target)?;
    submit_garble_payload(
        &state,
        &server_id,
        &log_server_id,
        farder_crypto::event_log::EventPayload::GarbleCleared { target },
    )
    .await
}

/// Let `controller` garble ME, up to `max_messages` at a time. `0` revokes.
#[tauri::command]
pub async fn garble_consent(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    controller: String,
    max_messages: u32,
) -> Result<EventAcceptedResult, String> {
    let controller = parse_public_key(&controller)?;
    submit_garble_payload(
        &state,
        &server_id,
        &log_server_id,
        farder_crypto::event_log::EventPayload::GarbleConsent { controller, max_messages },
    )
    .await
}

// ---------------------------------------------------------------------------
// Delegating powers (log capabilities)
// ---------------------------------------------------------------------------

/// The log capabilities a screen may hand out. The fold would accept any string,
/// but an unknown one is a dead power that looks real, so the app only ever sends
/// these.
pub const GRANTABLE_CAPABILITIES: &[&str] = &["invite", "kick", "ban", "garble"];

fn check_grantable(capability: &str) -> Result<(), String> {
    if GRANTABLE_CAPABILITIES.contains(&capability) {
        Ok(())
    } else {
        Err(format!("unknown power {capability:?}"))
    }
}

/// Give `member` a power (`invite`, `kick`, `ban` or `garble`). The fold refuses
/// unless this identity is the owner or holds the power itself.
#[tauri::command]
pub async fn grant_capability(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    member: String,
    capability: String,
) -> Result<EventAcceptedResult, String> {
    check_grantable(&capability)?;
    let member = parse_public_key(&member)?;
    submit_garble_payload(
        &state,
        &server_id,
        &log_server_id,
        farder_crypto::event_log::EventPayload::PermissionGranted { member, capability },
    )
    .await
}

/// Take a power away from `member` (the owner may; a member may give up their own).
#[tauri::command]
pub async fn revoke_capability(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    member: String,
    capability: String,
) -> Result<EventAcceptedResult, String> {
    check_grantable(&capability)?;
    let member = parse_public_key(&member)?;
    submit_garble_payload(
        &state,
        &server_id,
        &log_server_id,
        farder_crypto::event_log::EventPayload::PermissionRevoked { member, capability },
    )
    .await
}

// ---------------------------------------------------------------------------
// Recovery owner (docs/recovery-owner-design.md)
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
pub struct RecoveryCreatedView {
    /// The 24 words. Shown ONCE and kept nowhere on this computer.
    pub phrase: String,
    /// The recovery key's public half (what the server stores).
    pub recovery_key: String,
}

/// Make a recovery key for this server and name it in the server's signed history.
/// Only the owner can. The words are returned for the person to write down and are NOT
/// stored anywhere here: losing them means this recovery key is gone (make another).
#[tauri::command]
pub async fn recovery_create(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
) -> Result<RecoveryCreatedView, String> {
    let seed: [u8; 32] = rand::random();
    let phrase = farder_crypto::recovery::phrase_from_key(&seed).map_err(|e| e.to_string())?;
    let recovery = Keypair::from_signing_key_bytes(&seed);
    submit_garble_payload(
        &state,
        &server_id,
        &log_server_id,
        farder_crypto::event_log::EventPayload::RecoveryKeySet { recovery: recovery.public_key() },
    )
    .await?;
    Ok(RecoveryCreatedView { phrase, recovery_key: recovery.public_key().to_string() })
}

#[derive(serde::Serialize)]
pub struct RecoveryPendingView {
    pub claim: String,
    pub new_owner: String,
    pub accepted_at: u64,
    pub ready_at: u64,
}

#[derive(serde::Serialize)]
pub struct RecoveryStatusView {
    pub key_set: bool,
    pub recovery_key: Option<String>,
    pub wait_secs: u64,
    pub pending: Option<RecoveryPendingView>,
}

/// Whether this server has a recovery key and whether a takeover is waiting (anyone may ask:
/// a takeover is meant to be seen by everybody).
#[tauri::command]
pub async fn recovery_status(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<RecoveryStatusView, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::GetRecoveryStatus)
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::RecoveryStatus { key_set, recovery_key, wait_secs, pending } => Ok(RecoveryStatusView {
            key_set,
            recovery_key: recovery_key.map(|k| k.to_string()),
            wait_secs,
            pending: pending.map(|p| RecoveryPendingView {
                claim: p.claim,
                new_owner: p.new_owner.to_string(),
                accepted_at: p.accepted_at,
                ready_at: p.ready_at,
            }),
        }),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// Sign and send ONE recovery step as the recovery key (made from its 24 words).
///
/// The recovery key is not a member of the server and has no device there, so each step
/// registers a throwaway device (valid for one hour, so it frees its slot afterwards) and then
/// sends the step from it. The words are used here and never stored.
async fn submit_as_recovery_key(
    state: &State<'_, Arc<AppState>>,
    server_id: &str,
    log_server_id: &str,
    phrase: &str,
    payload: farder_crypto::event_log::EventPayload,
) -> Result<EventAcceptedResult, String> {
    use farder_crypto::event_log::{DeviceCert, EventPayload};
    let seed = farder_crypto::recovery::key_from_phrase(phrase)
        .map_err(|_| "those 24 words are not a valid recovery phrase (check the spelling and the order)".to_string())?;
    let recovery = Keypair::from_signing_key_bytes(&seed);
    // The words must be THIS server's recovery key, or the server would just refuse a signed
    // step with a confusing message.
    let status = recovery_status(state.clone(), server_id.to_string()).await?;
    if status.recovery_key.as_deref() != Some(recovery.public_key().to_string().as_str()) {
        return Err("these words are not the recovery key of this server".to_string());
    }
    let device = Keypair::generate();
    let now = event_now_secs();
    let cert = DeviceCert::create_expiring(&recovery, &device.public_key(), now, now + 3600);
    let authorize = event_build_next(&device, &recovery, log_server_id, None, 0, 0, EventPayload::DeviceAuthorized { cert });
    event_send_submit(state, server_id, &authorize).await?;
    let step = event_build_next(&device, &recovery, log_server_id, Some(authorize.hash()), 1, authorize.core.lamport, payload);
    event_send_submit(state, server_id, &step).await
}

/// Start a takeover: make `new_owner` (a member of the server) the owner after the waiting
/// period. Needs the recovery key's 24 words.
#[tauri::command]
pub async fn recovery_claim(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    phrase: String,
    new_owner: String,
) -> Result<EventAcceptedResult, String> {
    let new_owner = parse_public_key(&new_owner)?;
    submit_as_recovery_key(
        &state, &server_id, &log_server_id, &phrase,
        farder_crypto::event_log::EventPayload::RecoveryClaim { new_owner },
    ).await
}

/// Replace the recovery key with a new one, using the CURRENT words (the everyday owner key
/// cannot: otherwise a thief would swap in their own). Returns the new 24 words, shown once.
#[tauri::command]
pub async fn recovery_rotate(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    phrase: String,
) -> Result<RecoveryCreatedView, String> {
    let seed: [u8; 32] = rand::random();
    let new_phrase = farder_crypto::recovery::phrase_from_key(&seed).map_err(|e| e.to_string())?;
    let new_key = Keypair::from_signing_key_bytes(&seed);
    submit_as_recovery_key(
        &state, &server_id, &log_server_id, &phrase,
        farder_crypto::event_log::EventPayload::RecoveryKeySet { recovery: new_key.public_key() },
    ).await?;
    Ok(RecoveryCreatedView { phrase: new_phrase, recovery_key: new_key.public_key().to_string() })
}

/// Withdraw the takeover that is waiting.
#[tauri::command]
pub async fn recovery_cancel(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    phrase: String,
) -> Result<EventAcceptedResult, String> {
    let status = recovery_status(state.clone(), server_id.clone()).await?;
    let claim = status.pending.ok_or_else(|| "there is no takeover waiting".to_string())?.claim;
    submit_as_recovery_key(
        &state, &server_id, &log_server_id, &phrase,
        farder_crypto::event_log::EventPayload::RecoveryCancel { claim },
    ).await
}

/// Finish the takeover once the waiting period is over (the server refuses earlier).
#[tauri::command]
pub async fn recovery_finalize(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    log_server_id: String,
    phrase: String,
) -> Result<EventAcceptedResult, String> {
    let status = recovery_status(state.clone(), server_id.clone()).await?;
    let claim = status.pending.ok_or_else(|| "there is no takeover waiting".to_string())?.claim;
    submit_as_recovery_key(
        &state, &server_id, &log_server_id, &phrase,
        farder_crypto::event_log::EventPayload::RecoveryFinalize { claim },
    ).await
}

#[derive(serde::Serialize)]
pub struct CapabilityHolderView {
    pub member: String,
    pub capabilities: Vec<String>,
}

/// Who holds which power. The owner is told everyone's; anyone else only their own.
#[tauri::command]
pub async fn get_capabilities(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<Vec<CapabilityHolderView>, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::GetCapabilities)
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::Capabilities { holders } => Ok(holders
            .into_iter()
            .map(|h| CapabilityHolderView { member: h.member.to_string(), capabilities: h.capabilities })
            .collect()),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// A garble rule as the frontend sees it (keys as `vk_<hex>` strings).
#[derive(serde::Serialize)]
pub struct GarbleRuleView {
    pub target: String,
    pub mode: String,
    pub phrase: String,
    pub remaining: u32,
    pub by: String,
    pub moderation: bool,
}

#[derive(serde::Serialize)]
pub struct GarbleConsentView {
    pub target: String,
    pub controller: String,
    pub max_messages: u32,
}

#[derive(serde::Serialize)]
pub struct GarbleStateView {
    pub rules: Vec<GarbleRuleView>,
    pub consents: Vec<GarbleConsentView>,
    /// Whether I may start a moderation garble on this server.
    pub can_moderate: bool,
}

/// What garbling touches me: rules on me or set by me (all of them for a
/// moderator) and the consents I gave or hold. The server filters; this just
/// reshapes keys.
#[tauri::command]
pub async fn get_garble_state(
    state: State<'_, Arc<AppState>>,
    server_id: String,
) -> Result<GarbleStateView, String> {
    let response = bridge::send_request(&state, &server_id, ServerRequest::GetGarbleState)
        .await
        .map_err(|e| e.to_string())?;
    match response {
        ServerResponse::GarbleState { rules, consents, can_moderate } => Ok(GarbleStateView {
            can_moderate,
            rules: rules
                .into_iter()
                .map(|r| GarbleRuleView {
                    target: r.target.to_string(),
                    mode: r.mode,
                    phrase: r.phrase,
                    remaining: r.remaining,
                    by: r.by.to_string(),
                    moderation: r.moderation,
                })
                .collect(),
            consents: consents
                .into_iter()
                .map(|c| GarbleConsentView {
                    target: c.target.to_string(),
                    controller: c.controller.to_string(),
                    max_messages: c.max_messages,
                })
                .collect(),
        }),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected: {:?}", other)),
    }
}

/// The result of sealing and uploading one attachment for an E2EE channel.
///
/// `key` is hex so it can cross the Tauri boundary; the frontend hands it
/// straight back to `send_sealed_message` and never stores it. It is the ONLY
/// thing that can open the uploaded blob, and it travels inside the message
/// ciphertext from there.
#[derive(serde::Serialize)]
pub struct SealedUploadOutcome {
    pub file_id: u64,
    /// SHA-256 of the CIPHERTEXT — what the cap describes.
    pub content_hash: String,
    /// Size of the ciphertext.
    pub size: u64,
    /// Hex per-file key.
    pub key_hex: String,
    /// The real filename, to be carried inside the message ciphertext.
    pub file_name: String,
    /// The real MIME, likewise.
    pub mime_type: String,
}

/// Seal a file and upload the CIPHERTEXT, for an E2EE channel (sub-6 W1).
///
/// What the server receives is deliberately uniform and uninformative: a blob
/// named `attachment.bin` with type `application/octet-stream`. The real name
/// and type, and the key that opens it, go back to the caller to be placed
/// inside the message ciphertext.
///
/// The sender's own file is checked against the SAME policy the recipient will
/// apply. That is not belt-and-braces politeness: it means a file that cannot be
/// safely delivered is refused at the point where the user can still do
/// something about it, rather than arriving as an undisplayable blob.
#[tauri::command]
pub async fn upload_sealed_file(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    channel_id: u64,
    file_path: String,
) -> Result<SealedUploadOutcome, String> {
    let data = std::fs::read(&file_path).map_err(|e| e.to_string())?;
    let raw_name = std::path::Path::new(&file_path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    seal_and_upload(&state, &server_id, channel_id, data, &raw_name).await
}

/// The picture behind a link, for a private conversation: this computer fetches it, so the server learns neither the link nor the picture.
#[tauri::command]
pub async fn upload_sealed_url(state: State<'_, Arc<AppState>>, server_id: String, channel_id: u64, url: String) -> Result<SealedUploadOutcome, String> {
    let data = fetch_picture(&url).await?;
    let ending = picture_ending(&data).ok_or("There is no picture behind this link.")?;
    seal_and_upload(&state, &server_id, channel_id, data, &format!("picture.{ending}")).await
}

fn picture_ending(data: &[u8]) -> Option<&'static str> {
    match farder_crypto::file_policy::sniff(data)?.mime {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        _ => None,
    }
}

async fn fetch_picture(url: &str) -> Result<Vec<u8>, String> {
    const BIGGEST: usize = 25 * 1024 * 1024;
    if !url.starts_with("https://") && !url.starts_with("http://") { return Err("This is not a link to a picture.".into()); }
    let net = reqwest::Client::builder().timeout(std::time::Duration::from_secs(20)).build().map_err(|e| e.to_string())?;
    let mut answer = net.get(url).send().await.and_then(|r| r.error_for_status()).map_err(|e| format!("The picture could not be fetched: {e}"))?;
    let mut data = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(|e| format!("The picture could not be fetched: {e}"))? {
        if data.len() + part.len() > BIGGEST { return Err("The picture is too big.".into()); }
        data.extend_from_slice(&part);
    }
    Ok(data)
}

/// The part of `upload_sealed_file` after reading the file.
pub(crate) async fn seal_and_upload(state: &AppState, server_id: &str, channel_id: u64, data: Vec<u8>, raw_name: &str) -> Result<SealedUploadOutcome, String> {
    use farder_crypto::file_policy;

    // Refuse here, where the user can still pick a different file.
    let file_name = file_policy::safe_filename(raw_name).map_err(|e| e.to_string())?;
    let mime_type = mime_for_extension(&file_name);
    file_policy::check_contents(&data, &mime_type).map_err(|e| e.to_string())?;

    let (key, ciphertext) = file_policy::seal_file(&data).map_err(|e| e.to_string())?;
    let outcome = upload_bytes_with_channel(
        state,
        server_id,
        channel_id,
        ciphertext,
        // A uniform, uninformative blob name. The real one is sealed.
        "attachment.bin".to_string(),
        "application/octet-stream".to_string(),
    )
    .await?;

    Ok(SealedUploadOutcome {
        file_id: outcome.file_id,
        content_hash: outcome.content_hash,
        size: outcome.size,
        key_hex: hex::encode(key),
        file_name,
        mime_type,
    })
}

/// Where a locked attachment's key and real name come from (inside the message).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileKey {
    key_hex: String,
    file_name: String,
    mime_type: String,
}

impl FileKey {
    /// The file, its safe name and its kind as its bytes show it, or why not.
    pub(crate) fn open(&self, locked: &[u8]) -> Result<(Vec<u8>, String, String), String> {
        use farder_crypto::file_policy;
        let key: [u8; 32] = hex::decode(&self.key_hex).ok().and_then(|b| b.try_into().ok()).ok_or("malformed attachment key")?;
        let data = file_policy::open_file(&key, locked).map_err(|_| "This file could not be unscrambled.".to_string())?;
        let name = file_policy::safe_filename(&self.file_name).map_err(|e| e.to_string())?;
        let mime = file_policy::check_contents(&data, &self.mime_type).map_err(|e| e.to_string())?.mime.to_string();
        Ok((data, name, mime))
    }
}

/// A file taken along with a forwarded message.
#[derive(serde::Serialize)]
pub struct ForwardedFile {
    file_id: u64,
    content_hash: String,
    size: u64,
    key_hex: Option<String>,
    file_name: String,
    mime_type: String,
}

/// Fetches an attachment and uploads it for another conversation. `key`: it comes out of a locked channel; it passes the same checks
/// as when it is opened. `seal`: it goes into one. It stays in memory: nothing is written to this computer.
#[tauri::command]
pub async fn forward_file(
    state: State<'_, Arc<AppState>>,
    from_server: String,
    file_id: u64,
    key: Option<FileKey>,
    to_server: String,
    to_channel: u64,
    seal: bool,
) -> Result<ForwardedFile, String> {
    let (data, name, mime) = download_file_raw(&state, &from_server, file_id).await?;
    let (data, name, mime) = match key {
        None => (data, name, mime),
        Some(k) => k.open(&data)?,
    };
    if seal {
        let o = seal_and_upload(&state, &to_server, to_channel, data, &name).await?;
        return Ok(ForwardedFile { file_id: o.file_id, content_hash: o.content_hash, size: o.size, key_hex: Some(o.key_hex), file_name: o.file_name, mime_type: o.mime_type });
    }
    let o = upload_bytes_with_channel(&state, &to_server, to_channel, data, name.clone(), mime).await?;
    Ok(ForwardedFile { file_id: o.file_id, content_hash: o.content_hash, size: o.size, key_hex: None, file_name: name, mime_type: o.declared_type })
}

/// The extension→MIME table, shared by the plaintext and sealed upload paths so
/// they cannot disagree about what a file claims to be.
pub(crate) fn mime_for_extension(file_name: &str) -> String {
    match file_name.rsplit('.').next().map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("wav") => "audio/wav",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("m4a") => "audio/mp4",
        Some("flac") => "audio/flac",
        Some("webm") => "audio/webm",
        Some("mp4") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("pdf") => "application/pdf",
        // The rest of `file_policy::ALLOWED_EXTENSIONS`. A type missing here
        // resolves to octet-stream, which no sniffed type can ever agree with —
        // i.e. an allowlisted file that can never actually be sent.
        Some("txt") | Some("log") => "text/plain",
        Some("md") => "text/markdown",
        Some("csv") => "text/csv",
        Some("json") => "application/json",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
    .to_string()
}

/// The result of opening a sealed attachment.
///
/// Tag-discriminated on purpose. A file that fails the policy is NOT a download
/// that happens to have an error string attached — it is a thing the client
/// refuses to write or render, and the UI has to be unable to accidentally treat
/// it as a file.
#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SealedDownloadResult {
    Opened {
        /// Data URL for inline rendering (images/audio), else null.
        data_url: Option<String>,
        /// The SANITIZED filename — never the raw one from the ciphertext.
        file_name: String,
        mime_type: String,
        saved_path: Option<String>,
    },
    /// The blob could not be opened, or the file failed the client-side policy.
    Refused { reason: String },
}

/// Fetch, open and check one sealed attachment (sub-6 W3).
///
/// # The ordering is the point
///
/// Fetch ciphertext → open with the per-file key → **run the policy** → only
/// then render or write. The server applied no file hardening to these bytes and
/// could not have: it never saw them. Everything protecting the recipient
/// happens here, in this order.
///
/// A sanitizer that runs after the write is decoration. So the sanitized name is
/// computed immediately before use, the raw name from the ciphertext is never
/// written anywhere, and a refusal returns a REFUSAL rather than a file with a
/// warning attached.
#[tauri::command]
pub async fn download_sealed_file(
    state: State<'_, Arc<AppState>>,
    server_id: String,
    file_id: u64,
    key_hex: String,
    // `claimed_name` and `claimed_mime` come from inside the message ciphertext
    // and are ATTACKER-CONTROLLED: no server sanitizer has ever seen them.
    claimed_name: String,
    claimed_mime: String,
) -> Result<SealedDownloadResult, String> {
    use farder_crypto::file_policy;

    let key_bytes = hex::decode(&key_hex).map_err(|_| "malformed attachment key".to_string())?;
    let key: [u8; 32] = key_bytes
        .as_slice()
        .try_into()
        .map_err(|_| "attachment key has the wrong length".to_string())?;

    let ciphertext = download_bytes_internal(&state, &server_id, file_id).await?;

    // 1. Open. A wrong key or tampered blob fails closed here, before anything
    //    touches a renderer.
    let data = match file_policy::open_file(&key, &ciphertext) {
        Ok(d) => d,
        Err(_) => {
            return Ok(SealedDownloadResult::Refused {
                reason: "This file could not be unscrambled — it may have been altered."
                    .to_string(),
            })
        }
    };

    // 2. The name, sanitized. Nothing has vetted `claimed_name`: it came from
    //    inside a message and no server sanitizer ever saw it.
    let file_name = match file_policy::safe_filename(&claimed_name) {
        Ok(n) => n,
        Err(e) => return Ok(SealedDownloadResult::Refused { reason: e.to_string() }),
    };

    // 3. The bytes, against the claim. This is the check the server would have
    //    done and cannot.
    let sniffed = match file_policy::check_contents(&data, &claimed_mime) {
        Ok(t) => t,
        Err(e) => return Ok(SealedDownloadResult::Refused { reason: e.to_string() }),
    };

    // 4. Only now may it be rendered or written. The MIME used is the SNIFFED
    //    one, not the claimed one — the sender does not get to choose how their
    //    bytes are interpreted.
    let mime_type = sniffed.mime.to_string();
    let inline = mime_type.starts_with("image/") || mime_type.starts_with("audio/");
    if inline {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
        Ok(SealedDownloadResult::Opened {
            data_url: Some(format!("data:{};base64,{}", mime_type, b64)),
            file_name,
            mime_type,
            saved_path: None,
        })
    } else {
        let save_path = crate::downloads::save(&file_name, &data)?;
        Ok(SealedDownloadResult::Opened {
            data_url: None,
            file_name,
            mime_type,
            saved_path: Some(save_path.to_string_lossy().to_string()),
        })
    }
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    #[test]
    fn only_the_known_powers_can_be_handed_out() {
        for c in ["invite", "kick", "ban", "garble"] {
            assert!(check_grantable(c).is_ok(), "{c}");
        }
        for c in ["", "Garble", "admin", "anything", "garble ", "ban,kick"] {
            assert!(check_grantable(c).is_err(), "{c:?} must be refused");
        }
    }
}

#[cfg(test)]
mod popup_style_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_default_is_the_themed_popup() {
        assert_eq!(popup_style_from(None), "skinned");
        assert_eq!(popup_style_from(Some(&json!({}))), "skinned");
        assert_eq!(popup_style_from(Some(&json!({ "popupStyle": 5 }))), "skinned");
        assert_eq!(popup_style_from(Some(&json!({ "popupStyle": "nonsense" }))), "skinned");
    }

    #[test]
    fn system_and_off_are_recognised_exactly() {
        assert_eq!(popup_style_from(Some(&json!({ "popupStyle": "system" }))), "system");
        assert_eq!(popup_style_from(Some(&json!({ "popupStyle": "off" }))), "off");
        // Not case-folded or trimmed: only the exact words the settings screen writes.
        assert_eq!(popup_style_from(Some(&json!({ "popupStyle": "OFF" }))), "skinned");
    }
}

#[cfg(test)]
mod host_term_fencing_tests {
    use super::verified_term;
    use farder_crypto::host_term::HostTerm;
    use farder_crypto::identity::Keypair;

    fn term(owner: &Keypair, sid: &str, n: u64) -> HostTerm {
        HostTerm::sign(owner, sid.to_string(), n, [7u8; 32], vec!["10.0.0.2:4433".into()], "head".into(), 1)
    }

    #[test]
    fn only_an_owner_signed_term_for_this_server_is_trusted() {
        let owner = Keypair::generate();
        let other = Keypair::generate();
        let good = term(&owner, "sid", 1);
        assert_eq!(verified_term(Some(good.clone()), Some(&owner.public_key()), Some("sid")), Some(good));
        // Signed by someone else: a copy cannot invent its own promotion.
        assert_eq!(verified_term(Some(term(&other, "sid", 1)), Some(&owner.public_key()), Some("sid")), None);
        // For another server.
        assert_eq!(verified_term(Some(term(&owner, "other-sid", 1)), Some(&owner.public_key()), Some("sid")), None);
        // Tampered after signing.
        let mut t = term(&owner, "sid", 1);
        t.term = 9;
        assert_eq!(verified_term(Some(t), Some(&owner.public_key()), Some("sid")), None);
        // Unknown owner: nothing can be trusted.
        assert_eq!(verified_term(Some(term(&owner, "sid", 1)), None, Some("sid")), None);
        assert_eq!(verified_term(None, Some(&owner.public_key()), Some("sid")), None);
    }

    #[test]
    fn a_server_here_stops_only_when_its_own_history_names_another_host() {
        let owner = Keypair::generate();
        let report = |t: Option<HostTerm>| crate::server_manager::CopyReport {
            history_id: "sid".into(), events: 3, term: t.map(|t| hex::encode(t.to_bytes())), files: vec![],
        };
        let (new_id, old_id) = (Some([1u8; 32]), Some([2u8; 32]));
        assert_eq!(super::replaced_by(&report(None), &[new_id, old_id]), None, "whoever answered: this one was never replaced");
        assert_eq!(super::replaced_by(&report(Some(term(&owner, "sid", 1))), &[new_id, old_id]), Some([7u8; 32]));
        assert_eq!(super::replaced_by(&report(Some(term(&owner, "sid", 1))), &[Some([7u8; 32]), old_id]), None, "it is the host itself");
    }
}

#[cfg(test)]
mod auto_web_name_tests {
    use super::get_auto_web_name;

    #[test]
    fn only_servers_on_the_default_relay_have_a_web_name_of_their_own() {
        let id = "ab".repeat(32);
        assert_eq!(get_auto_web_name(format!("farder://relayd/{id}/code")).as_deref(), Some(id.as_str()));
        let (addr, fp) = crate::default_relay::default_relay().unwrap();
        assert_eq!(get_auto_web_name(format!("farder://relay/{addr}/{id}/{}/code", hex::encode(&fp))).as_deref(), Some(id.as_str()));
        // Another relay, or the same address with another certificate: the gateway does not go there.
        assert_eq!(get_auto_web_name(format!("farder://relay/10.0.0.1:4433/{id}/{}/code", hex::encode(&fp))), None);
        assert_eq!(get_auto_web_name(format!("farder://relay/{addr}/{id}/{}/code", "cd".repeat(32))), None);
        assert_eq!(get_auto_web_name("192.168.1.5:4435".into()), None);
    }
}

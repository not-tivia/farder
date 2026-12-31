//! "Keep a copy of this server on my computer" (docs/modules/copies.md).
//!
//! While the app is connected to a server whose switch is on, and the owner has allowed it, it fetches the server's
//! database over that same connection (so it works through a relay too), has the bundled `farder-server` check it, and
//! only then puts it in place of the copy before it. Then the attachments. When the host does not answer, the app opens
//! that copy read-only on this computer (`open_saved`).
//!
//! A folder has the layout of `farder-replica`: `latest.db`, `previous.db`, `latest.json`, `files/`.

use crate::bridge;
use crate::server_manager as sm;
use crate::state::{AppState, ServerConnection};
use farder_protocol::server::{CopyDoor, DownloadRequest, DownloadResponse, ServerRequest, ServerResponse, MIN_VERSION_FOR_COPIES, MIN_VERSION_FOR_DOORS, MIN_VERSION_FOR_SHARED_HELD};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{atomic::Ordering, Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

const PIECE: u32 = 256 * 1024;
/// How old a copy gets before the next one is fetched.
const EVERY: Duration = Duration::from_secs(30 * 60);
/// After a failure.
const AGAIN: Duration = Duration::from_secs(5 * 60);

/// What is kept next to a copy (`latest.json`).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Meta {
    pub name: String,
    pub taken_at: u64,
    pub size: u64,
    pub sha256: String,
    pub history_id: String,
    pub events: u64,
    /// Attachments the copy refers to, and how many of them are here.
    pub files: u64,
    pub files_here: u64,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct CopyView {
    /// The switch.
    pub on: bool,
    /// The server runs on this computer: there is nothing to copy.
    pub hosted_here: bool,
    /// The server knows about copies.
    pub supported: bool,
    pub allowed: bool,
    pub asked: bool,
    /// Who may keep a copy, as `vk_...` keys. Every member may know: the copies hold their messages too.
    pub holders: Vec<String>,
    pub copy: Option<Meta>,
    /// Being fetched right now: how far, 0 to 1.
    pub progress: Option<f32>,
    pub error: Option<String>,
    /// "Let the others use it while the host is off": the switch, and whether the server knows about it.
    pub open: bool,
    pub can_open: bool,
    /// Whose copies the members can read then, as `vk_...` keys, in the order the apps try them.
    pub doors: Vec<String>,
}

/// In `ServerConnection::on_fallback`, before the key of the member whose copy is being read.
pub(crate) const FRIEND: &str = "copy:";
/// More copies than this are not asked: each one that is off costs time.
const MOST_DOORS: usize = 5;

/// What an app needs to read another member's copy, as the host told it last.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Friends {
    pub owner: String,
    /// The id of the signed history.
    pub history: String,
    /// Holder (`vk_...`) and relay id (hex), in the order everybody tries them. This person's own is in it too.
    pub doors: Vec<(String, String)>,
}

impl Friends {
    /// Holder and address of each copy worth trying for the server at `address`.
    pub(crate) fn addresses(&self, address: &str) -> Vec<(String, String)> {
        self.doors.iter().take(MOST_DOORS).filter_map(|(who, id)| Some((who.clone(), door_address(address, &hex::decode(id).ok().filter(|i| i.len() == 32)?)))).collect()
    }

    pub(crate) fn same_server(&self, owner: Option<&farder_crypto::identity::PublicKey>, history: Option<&str>) -> bool {
        !self.owner.is_empty() && !self.history.is_empty() && owner.is_some_and(|o| o.to_string() == self.owner) && history == Some(&self.history)
    }
}

/// A copy is at the relay of the server itself, else at Farder's own: never at an address of the holder's choosing, which would
/// show them where everybody is.
fn door_relay(address: &str) -> Option<crate::connection::RelayTarget> {
    crate::connection::parse_relay_target(address).or_else(|| crate::connection::parse_relay_target(&crate::connection::build_compact_relay_link(&[0; 32], "")))
}

fn door_address(address: &str, id: &[u8]) -> String {
    match door_relay(address) {
        Some(t) => crate::connection::build_relay_link(&crate::connection::RelayTarget { server_id: id.to_vec(), ..t }, ""),
        None => String::new(),
    }
}

#[derive(Default)]
struct Live { keeping: bool, now: bool, moving: bool, progress: Option<f32>, error: Option<String> }

static LIVE: Mutex<Option<HashMap<String, Live>>> = Mutex::new(None);
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// Copies opened on this computer because the host did not answer (`open_saved`).
static OPEN: Mutex<Option<HashMap<PathBuf, sm::CopyServer>>> = Mutex::new(None);

fn live<T>(address: &str, f: impl FnOnce(&mut Live) -> T) -> T {
    f(LIVE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).entry(address.to_string()).or_default())
}

pub(crate) fn changed(app: &AppHandle, address: &str) {
    let _ = app.emit("copy:changed", serde_json::json!({ "server_id": address }));
}

fn root() -> PathBuf { crate::commands::farder_data_dir().join("copies") }

/// The folder of a server's copy. Named by a hash: an address is long and holds characters a folder may not.
pub(crate) fn folder(address: &str) -> PathBuf {
    root().join(&hex::encode(Sha256::digest(address.as_bytes()))[..32])
}

pub(crate) fn exists(address: &str) -> bool { folder(address).join("latest.db").exists() }

fn meta(dir: &Path) -> Option<Meta> {
    if !dir.join("latest.db").exists() { return None; }
    Some(std::fs::read(dir.join("latest.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default())
}

fn save_meta(dir: &Path, m: &Meta) -> Result<(), String> {
    std::fs::write(dir.join("latest.json"), serde_json::to_vec_pretty(m).unwrap()).map_err(|e| e.to_string())
}

fn now_secs() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

/// Tests of the real app cannot wait half an hour.
fn every() -> Duration {
    std::env::var("FARDER_COPY_EVERY").ok().and_then(|s| s.parse().ok()).map(Duration::from_secs).unwrap_or(EVERY)
}

/// How long a copy of this size stays before the next one. Each is the whole database again, so a big one is taken less often: about 4 GB
/// a day at most, up to 83 MB every half hour, 1 GB every six hours, and at least once a day. Without this a big server would wear out
/// the disks of everybody who keeps a copy of it, and the host's.
fn stays(size: u64) -> Duration { every().max(Duration::from_secs((size / (4_000_000_000 / 86_400)).min(86_400))) }

// --- commands -----------------------------------------------------------------------------------

/// How things stand with the copy of a saved server. Works without a connection too.
#[tauri::command]
pub async fn get_server_copy(state: State<'_, Arc<AppState>>, server_id: String) -> Result<CopyView, String> {
    let entry = crate::commands::server_entry(&server_id);
    let conn = state.get_server(&server_id).ok().filter(|c| c.connection.close_reason().is_none());
    // Not while a copy is being read, or a host that was replaced: neither can change anything.
    let supported = conn.as_ref().is_some_and(|c| c.server_version.load(Ordering::Relaxed) >= MIN_VERSION_FOR_COPIES && c.on_fallback.lock().unwrap().is_none() && c.moved_to.lock().unwrap().is_none());
    let Status { allowed, asked, holders, doors } = if supported { status(&state, &server_id, ServerRequest::GetCopyStatus).await? } else { Status::default() };
    let (progress, error) = live(&server_id, |l| (l.progress, l.error.clone()));
    Ok(CopyView {
        on: entry.as_ref().is_some_and(|e| e.keep_copy),
        hosted_here: entry.as_ref().is_some_and(|e| e.local.is_some()),
        supported, allowed, asked, holders: holders.iter().map(|m| m.to_string()).collect(), copy: meta(&folder(&server_id)), progress, error,
        open: entry.as_ref().is_some_and(|e| e.copy_open),
        can_open: supported && conn.is_some_and(|c| c.server_version.load(Ordering::Relaxed) >= MIN_VERSION_FOR_DOORS),
        doors: doors.iter().map(|d| d.holder.to_string()).collect(),
    })
}

#[derive(Default)]
struct Status { allowed: bool, asked: bool, holders: Vec<farder_crypto::identity::PublicKey>, doors: Vec<CopyDoor> }

async fn status(state: &AppState, server_id: &str, ask: ServerRequest) -> Result<Status, String> {
    match bridge::send_request(state, server_id, ask).await.map_err(|e| e.to_string())? {
        ServerResponse::CopyStatus { allowed, asked, holders, doors } => Ok(Status { allowed, asked, holders, doors }),
        ServerResponse::Error { reason } => Err(reason),
        other => Err(format!("unexpected response: {other:?}")),
    }
}

/// The switch. On: the owner is asked (the owner's own app is allowed at once), and nothing is copied before the yes.
/// Off: nothing more is copied, and the permission is given back; the copy itself stays until `delete_server_copy`.
#[tauri::command]
pub async fn set_keep_copy(app: AppHandle, state: State<'_, Arc<AppState>>, server_id: String, on: bool) -> Result<(), String> {
    if !on {
        // Works with the host off too (it may never come back). Then the permission is given back at the next connection.
        let told = status(&state, &server_id, ServerRequest::AskForCopy { wanted: false }).await.is_ok();
        crate::commands::change_server_entry(&server_id, |e| { e.keep_copy = false; e.copy_open = false; e.copy_leave_to_return = !told; })?;
        live(&server_id, |l| { l.now = false; l.error = None; });
        WAKE.notify_waiters();
        changed(&app, &server_id);
        return Ok(());
    }
    let conn = state.get_server(&server_id)?;
    if conn.server_version.load(Ordering::Relaxed) < MIN_VERSION_FOR_COPIES {
        return Err("This server is older than the app: it has to be updated before it can be copied.".into());
    }
    if crate::commands::server_entry(&server_id).is_some_and(|e| e.local.is_some()) {
        return Err("This server runs on this computer already.".into());
    }
    status(&state, &server_id, ServerRequest::AskForCopy { wanted: true }).await?;
    crate::commands::change_server_entry(&server_id, |e| { e.keep_copy = true; e.copy_leave_to_return = false; })?;
    live(&server_id, |l| { l.now = true; l.error = None; });
    start_keeping(app.clone(), Arc::clone(state.inner()), server_id.clone(), conn);
    WAKE.notify_waiters();
    changed(&app, &server_id);
    Ok(())
}

/// "Let the others use it while the host is off." On needs the host: it tells the others where. Off counts at once.
#[tauri::command]
pub async fn set_copy_open(app: AppHandle, state: State<'_, Arc<AppState>>, server_id: String, on: bool) -> Result<(), String> {
    if on {
        let conn = state.get_server(&server_id)?;
        if conn.server_version.load(Ordering::Relaxed) < MIN_VERSION_FOR_DOORS { return Err("This server is older than the app: it has to be updated first.".into()); }
        if !crate::commands::server_entry(&server_id).is_some_and(|e| e.keep_copy) { return Err("Keep a copy first.".into()); }
        if conn.on_fallback.lock().unwrap().is_some() { return Err("The others can only be told while the host is there.".into()); }
    }
    crate::commands::change_server_entry(&server_id, |e| e.copy_open = on)?;
    let told = settle_door(&state, &server_id).await;
    if on {
        if let Err(e) = told {
            let _ = crate::commands::change_server_entry(&server_id, |e| e.copy_open = false);
            return Err(e);
        }
    } else {
        // Anybody reading it right now is out. This person's own app opens it again, for itself.
        close_saved(&server_id);
    }
    changed(&app, &server_id);
    Ok(())
}

/// Make the host's list say what the switch says (it may have been changed while the host was off), and remember the others' doors.
async fn settle_door(state: &AppState, address: &str) -> Result<(), String> {
    let conn = state.get_server(address)?;
    if conn.server_version.load(Ordering::Relaxed) < MIN_VERSION_FOR_DOORS || conn.on_fallback.lock().unwrap().is_some() || conn.only_reads().is_some() { return Ok(()); }
    let me = *state.signing_key_bytes.lock().unwrap();
    let me = farder_crypto::identity::Keypair::from_signing_key_bytes(me.as_ref().ok_or("unlock your identity first")?).public_key();
    let mut s = status(state, address, ServerRequest::GetCopyStatus).await?;
    let wanted = crate::commands::server_entry(address).is_some_and(|e| e.keep_copy && e.copy_open && e.local.is_none()) && s.allowed;
    let door = if wanted { Some(sm::server_id(&sm::reader_dir(&folder(address)).to_string_lossy())?) } else { None };
    if s.doors.iter().find(|d| d.holder == me).map(|d| d.id) != door {
        s = status(state, address, ServerRequest::OfferCopy { door }).await?;
    }
    remember_doors(address, &s.doors);
    Ok(())
}

/// After connecting to the host.
pub(crate) fn settle_door_soon(state: Arc<AppState>, address: String) {
    tokio::spawn(async move { if let Err(e) = settle_door(&state, &address).await { eprintln!("[copies] {address}: {e}"); } });
}

fn remember_doors(address: &str, doors: &[CopyDoor]) {
    let doors: Vec<_> = doors.iter().map(|d| (d.holder.to_string(), hex::encode(d.id))).collect();
    if crate::commands::server_entry(address).is_some_and(|e| e.friends.doors != doors) {
        let _ = crate::commands::change_server_entry(address, |e| e.friends.doors = doors);
    }
}

/// Which server this is, as its host says: another member's copy has to be of the same one.
pub(crate) fn remember(address: &str, owner: Option<&farder_crypto::identity::PublicKey>, history: Option<&str>) {
    let (owner, history) = (owner.map(|o| o.to_string()).unwrap_or_default(), history.unwrap_or_default().to_string());
    if crate::commands::server_entry(address).is_some_and(|e| e.friends.owner != owner || e.friends.history != history) {
        let _ = crate::commands::change_server_entry(address, |e| { e.friends.owner = owner; e.friends.history = history; });
    }
}

/// The host's list changed (`CopyDoors`). Only the host may say so.
pub(crate) fn doors_changed(app: &AppHandle, state: &AppState, address: &str, doors: &[CopyDoor]) {
    let Ok(conn) = state.get_server(address) else { return };
    if conn.on_fallback.lock().unwrap().is_some() || conn.only_reads().is_some() { return; }
    remember_doors(address, doors);
    changed(app, address);
}

/// This member is not on the server any more.
pub(crate) fn forget_door(address: &str, who: &farder_crypto::identity::PublicKey) {
    let who = who.to_string();
    if crate::commands::server_entry(address).is_some_and(|e| e.friends.doors.iter().any(|d| d.0 == who)) {
        let _ = crate::commands::change_server_entry(address, |e| e.friends.doors.retain(|d| d.0 != who));
    }
}

#[derive(serde::Serialize)]
pub struct SavedCopy {
    /// Its folder's name, for `delete_saved_copy`.
    pub id: String,
    /// The server is in the list, so its own settings have the switch.
    pub in_list: bool,
    pub copy: Meta,
}

/// Every copy of a server on this computer, also of servers that are not in the list any more.
#[tauri::command]
pub fn list_saved_copies() -> Vec<SavedCopy> {
    let known: HashSet<PathBuf> = crate::commands::get_saved_servers().iter().map(|e| folder(&e.id)).collect();
    let mut all: Vec<SavedCopy> = std::fs::read_dir(root()).into_iter().flatten().flatten().filter_map(|e| {
        Some(SavedCopy { id: e.file_name().into_string().ok()?, in_list: known.contains(&e.path()), copy: meta(&e.path())? })
    }).collect();
    all.sort_by(|a, b| a.copy.name.cmp(&b.copy.name));
    all
}

/// Delete the copy of a server that is not in the list any more.
#[tauri::command]
pub fn delete_saved_copy(id: String) -> Result<(), String> {
    let Some(c) = list_saved_copies().into_iter().find(|c| c.id == id) else { return Err("there is no such copy".into()) };
    if c.in_list { return Err("this server is still in your list: switch its copy off in its settings".into()); }
    std::fs::remove_dir_all(root().join(id)).map_err(|e| format!("could not delete the copy: {e}"))
}

/// Fetch a fresh copy now instead of waiting for the next one.
#[tauri::command]
pub fn save_server_copy_now(server_id: String) {
    live(&server_id, |l| l.now = true);
    WAKE.notify_waiters();
}

/// Delete the copy from this computer. Only while the switch is off.
#[tauri::command]
pub fn delete_server_copy(app: AppHandle, server_id: String) -> Result<(), String> {
    if crate::commands::server_entry(&server_id).is_some_and(|e| e.keep_copy) { return Err("switch it off first".into()); }
    if live(&server_id, |l| l.progress.is_some()) { return Err("the copy is being fetched right now; try again in a moment".into()); }
    let dir = folder(&server_id);
    close_saved(&server_id);
    if dir.exists() { std::fs::remove_dir_all(&dir).map_err(|e| format!("could not delete the copy: {e}"))?; }
    changed(&app, &server_id);
    Ok(())
}

/// At a connection: the switch was put off while the host was away, so the server still thinks this person keeps a copy.
pub(crate) async fn return_leave(state: &AppState, address: &str) {
    if status(state, address, ServerRequest::AskForCopy { wanted: false }).await.is_ok() {
        let _ = crate::commands::change_server_entry(address, |e| e.copy_leave_to_return = false);
    }
}

// --- keeping ------------------------------------------------------------------------------------

/// The owner answered (`CopyAnswered`).
pub(crate) fn answered(app: &AppHandle, address: &str, allowed: bool) {
    live(address, |l| { l.now = allowed; l.error = None; });
    WAKE.notify_waiters();
    changed(app, address);
}

/// Keep the copy fresh for as long as this connection lasts. Once per server.
pub(crate) fn start_keeping(app: AppHandle, state: Arc<AppState>, address: String, conn: Arc<ServerConnection>) {
    if live(&address, |l| std::mem::replace(&mut l.keeping, true)) { return; }
    tokio::spawn(async move {
        let dir = folder(&address);
        let mut wait = Duration::ZERO;
        loop {
            // Waits for the wake-up from before looking, or one in between would be missed.
            let woken = WAKE.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            let on = crate::commands::server_entry(&address).is_some_and(|e| e.keep_copy);
            if !on || conn.connection.close_reason().is_some() || conn.moved_to.lock().unwrap().is_some() { break; }
            let asked_now = live(&address, |l| std::mem::take(&mut l.now));
            let age = meta(&dir).map(|m| Duration::from_secs(now_secs().saturating_sub(m.taken_at)));
            if asked_now || (wait.is_zero() && age.is_none_or(|a| a >= stays(meta(&dir).map_or(0, |m| m.size)))) {
                wait = match status(&state, &address, ServerRequest::GetCopyStatus).await {
                    Ok(s) if s.allowed => {
                        live(&address, |l| { l.progress = Some(0.0); l.error = None; });
                        changed(&app, &address);
                        let done = fetch(&app, &state, &address, &conn, &dir).await;
                        live(&address, |l| { l.progress = None; l.error = done.clone().err(); });
                        if let Err(e) = &done { eprintln!("[copies] {address}: {e}"); }
                        changed(&app, &address);
                        if done.is_ok() { Duration::ZERO } else { AGAIN }
                    }
                    // Not allowed (yet): the owner's answer wakes this up.
                    Ok(_) => Duration::from_secs(60 * 60),
                    Err(_) => AGAIN,
                };
            }
            let next = if wait.is_zero() { meta(&dir).map_or(every(), |m| stays(m.size).saturating_sub(Duration::from_secs(now_secs().saturating_sub(m.taken_at)))).max(Duration::from_secs(1)) } else { wait };
            tokio::select! {
                _ = &mut woken => {}
                _ = conn.connection.closed() => break,
                _ = tokio::time::sleep(next) => { wait = Duration::ZERO; }
            }
        }
        live(&address, |l| { l.keeping = false; l.progress = None; });
        // Switched on again (or connected again) while this was ending.
        if crate::commands::server_entry(&address).is_some_and(|e| e.keep_copy) {
            if let Some(c) = state.get_server(&address).ok().filter(|c| c.connection.close_reason().is_none() && c.on_fallback.lock().unwrap().is_none() && c.moved_to.lock().unwrap().is_none()) {
                start_keeping(app, state, address, c);
            }
        }
    });
}

/// One round: the database, checked and put in place, then the attachments.
async fn fetch(app: &AppHandle, state: &AppState, address: &str, conn: &Arc<ServerConnection>, dir: &Path) -> Result<(), String> {
    close_saved(address);
    std::fs::create_dir_all(dir).map_err(|e| format!("could not make the folder for the copy: {e}"))?;
    let latest = dir.join("latest.db");
    if latest.exists() && !may_replace(state, address, &latest).await? { return Err("this copy (or another machine) is the host now, so it is not overwritten".into()); }
    let server = match bridge::send_request(state, address, ServerRequest::GetServerInfo).await.map_err(|e| e.to_string())? {
        ServerResponse::ServerInfo { name, server_id: Some(id), .. } => (name, id),
        _ => return Err("this server has no signed history yet, so a copy of it cannot be checked".into()),
    };
    let partial = dir.join("incoming.db.partial");
    let got = pull(app, state, address, &partial).await;
    let checked = match got {
        Ok((size, sha)) => check(&partial).await.map(|r| (size, sha, r)),
        Err(e) => Err(e),
    };
    let (size, sha256, report) = match checked {
        Ok((_, _, r)) if r.history_id != server.1 => Err("the copy is of another server".to_string()),
        other => other,
    }.inspect_err(|_| { let _ = std::fs::remove_file(&partial); })?;
    if latest.exists() { std::fs::rename(&latest, dir.join("previous.db")).map_err(|e| format!("could not set the older copy aside: {e}"))?; }
    std::fs::rename(&partial, &latest).map_err(|e| format!("could not save the copy: {e}"))?;
    let mut m = Meta { name: server.0, taken_at: now_secs(), size, sha256, history_id: report.history_id.clone(), events: report.events, files: report.files.len() as u64, files_here: 0 };
    save_meta(dir, &m)?;
    m.files_here = attachments(app, address, conn, dir, &report.files).await?;
    save_meta(dir, &m)
}

/// `HostTerm::copy_may_follow`: a copy that became the host holds things nobody else has. A copy that cannot be read holds nothing.
async fn may_replace(state: &AppState, address: &str, latest: &Path) -> Result<bool, String> {
    use farder_crypto::host_term::HostTerm;
    if latest.with_extension("host").exists() { return Ok(false); } // `farder_server::copy_check::mark_as_host`
    let Some(held) = check(latest).await.ok().and_then(|r| r.term).and_then(|h| HostTerm::from_bytes(&hex::decode(h).ok()?).ok()) else { return Ok(true) };
    let ask = |r| async move { bridge::send_request(state, address, r).await.map_err(|e| e.to_string()) };
    let host_term = match ask(ServerRequest::GetHostTerm).await? { ServerResponse::HostTerm { term } => term, _ => None };
    let ServerResponse::PromotionInfo { host_key, .. } = ask(ServerRequest::GetPromotionInfo).await? else { return Ok(false) };
    let key: Option<[u8; 32]> = hex::decode(host_key).ok().and_then(|b| b.try_into().ok());
    Ok(key.is_some_and(|k| HostTerm::copy_may_follow(Some(&held), host_term.as_ref(), &k)))
}

async fn check(path: &Path) -> Result<sm::CopyReport, String> {
    let p = path.to_path_buf();
    tokio::task::spawn_blocking(move || sm::check_copy(&p)).await.map_err(|e| e.to_string())?
}

fn show(app: &AppHandle, address: &str, progress: f32) {
    // Only whole percents are worth telling.
    let old = live(address, |l| l.progress.replace(progress));
    if old.is_none_or(|o| (o * 100.0) as u32 != (progress * 100.0) as u32) { changed(app, address); }
}

/// The database in pieces into `to`. Returns its size and SHA-256, which is the one the server announced.
async fn pull(app: &AppHandle, state: &AppState, address: &str, to: &Path) -> Result<(u64, String), String> {
    let ask = |r| async move { bridge::send_request(state, address, r).await.map_err(|e| e.to_string()) };
    let (id, size, sha) = match ask(ServerRequest::SnapshotBegin).await? {
        ServerResponse::SnapshotInfo { id, size, sha256 } => (id, size, sha256),
        ServerResponse::Error { reason } => return Err(reason),
        other => return Err(format!("unexpected response: {other:?}")),
    };
    let full = |e: std::io::Error| format!("could not write the copy (is the disk full?): {e}");
    let mut f = std::fs::File::create(to).map_err(full)?;
    let (mut hash, mut got) = (Sha256::new(), 0u64);
    while got < size {
        match ask(ServerRequest::SnapshotChunk { id, offset: got, len: PIECE }).await? {
            ServerResponse::SnapshotData { data } if !data.is_empty() && data.len() as u64 <= size - got => {
                hash.update(&data);
                f.write_all(&data).map_err(full)?;
                got += data.len() as u64;
            }
            ServerResponse::Error { reason } => return Err(reason),
            _ => return Err("the server sent an empty or unexpected piece".into()),
        }
        show(app, address, 0.5 * got as f32 / size.max(1) as f32);
    }
    f.sync_all().map_err(full)?;
    if hex::encode(hash.finalize()) != sha { return Err("the copy does not match the checksum the server gave".into()); }
    Ok((size, sha))
}

/// Where the server keeps an attachment (`farder_server::attachments::content_path`).
fn content_path(files: &Path, hash: &str) -> PathBuf { files.join(&hash[..2]).join(&hash[2..4]).join(hash) }

/// `files/` gets exactly the attachments the copy refers to. Returns how many are there.
async fn attachments(app: &AppHandle, address: &str, conn: &Arc<ServerConnection>, dir: &Path, wanted: &[(u64, String)]) -> Result<u64, String> {
    let files = dir.join("files");
    let mut keep = HashSet::new();
    let mut here = 0;
    for (n, (id, hash)) in wanted.iter().enumerate() {
        let path = content_path(&files, hash);
        keep.insert(path.clone());
        // Checked when it was fetched; its name is its hash.
        if path.exists() || download(conn, *id, hash, &path).await? { here += 1; }
        show(app, address, 0.5 + 0.5 * (n + 1) as f32 / wanted.len() as f32);
    }
    // What the server deleted goes here too.
    let mut look = vec![files];
    while let Some(d) = look.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() { look.push(p); } else if !keep.contains(&p) { let _ = std::fs::remove_file(&p); }
        }
    }
    Ok(here)
}

/// `false`: the server does not have it any more.
async fn download(conn: &Arc<ServerConnection>, file_id: u64, hash: &str, to: &Path) -> Result<bool, String> {
    let s = |e: &dyn std::fmt::Display| format!("an attachment did not arrive: {e}");
    let (mut send, mut recv) = conn.connection.open_bi().await.map_err(|e| s(&e))?;
    crate::commands::write_relay_session_marker(&mut send, conn).await?;
    let ask = farder_protocol::codec::encode(&DownloadRequest { file_id }).map_err(|e| s(&e))?;
    crate::connection::write_frame(&mut send, &ask).await.map_err(|e| s(&e))?;
    let _ = send.finish();
    let answer = crate::connection::read_frame(&mut recv).await.map_err(|e| s(&e))?;
    let DownloadResponse::Start { file_size, .. } = farder_protocol::codec::decode(&answer).map_err(|e| s(&e))? else { return Ok(false) };
    std::fs::create_dir_all(to.parent().unwrap()).map_err(|e| s(&e))?;
    let partial = to.with_extension("partial");
    let got: Result<(), String> = async {
        let mut f = std::fs::File::create(&partial).map_err(|e| s(&e))?;
        let (mut sum, mut left, mut buf) = (Sha256::new(), file_size, vec![0u8; 64 * 1024]);
        while left > 0 {
            let want = left.min(buf.len() as u64) as usize;
            let n = tokio::time::timeout(bridge::REQUEST_TIMEOUT, recv.read(&mut buf[..want])).await.map_err(|e| s(&e))?.map_err(|e| s(&e))?.unwrap_or(0);
            if n == 0 { return Err(s(&"the connection ended")); }
            sum.update(&buf[..n]);
            f.write_all(&buf[..n]).map_err(|e| s(&e))?;
            left -= n as u64;
        }
        if hex::encode(sum.finalize()) != hash { return Err(s(&"it is not what the copy says it is")); }
        Ok(())
    }.await;
    if let Err(e) = got { let _ = std::fs::remove_file(&partial); return Err(e); }
    std::fs::rename(&partial, to).map_err(|e| s(&e))?;
    Ok(true)
}

// --- reading it while the host is off --------------------------------------------------------------

/// Start a read-only server on this computer that shows the copy, and return its address here. The others reach it over the relay,
/// if this person lets them.
pub(crate) fn open_saved(address: &str) -> Result<String, String> {
    let dir = folder(address);
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    // Asked while `OPEN` is held: `move_out` closes the copy after saying so, and it must not come back.
    if live(address, |l| l.moving) || crate::commands::server_entry(address).is_some_and(|e| e.local.is_some()) {
        return Err("this server runs on this computer now; its old copy is not used any more".into());
    }
    let open = open.get_or_insert_with(HashMap::new);
    if let Some(s) = open.get_mut(&dir) { if s.running() { return Ok(s.address()); } }
    let door = if crate::commands::server_entry(address).is_some_and(|e| e.keep_copy && e.copy_open) { door_relay(address).map(|t| t.relay_addrs()).unwrap_or_default() } else { vec![] };
    let s = sm::serve_copy(&dir, &door, &kept(address))?;
    let at = s.address();
    open.insert(dir, s);
    Ok(at)
}

/// The messages people wrote on this copy, for the host. Next to the folder: they outlive the copy they were written on.
fn kept(address: &str) -> PathBuf { folder(address).with_extension("held") }

/// Give the host what people wrote on this computer's copy while it was off. It says yes or no to each; an author whose message
/// it does not take hears that from their own app (`outbox.rs`).
pub(crate) async fn hand_over(conn: &ServerConnection, address: &str) {
    let path = kept(address);
    let events = farder_crypto::held::read(&path).unwrap_or_default();
    for event in &events {
        match bridge::send_on(conn, address, ServerRequest::SubmitEvent { event: event.clone() }).await {
            Ok(ServerResponse::EventAccepted { .. }) => {}
            Ok(ServerResponse::Error { reason }) => eprintln!("[copies] {address}: the host does not take a message that was kept for it: {reason}"),
            other => { eprintln!("[copies] {address}: the kept messages wait: {other:?}"); return; }
        }
    }
    if !events.is_empty() { eprintln!("[copies] {address}: {} kept messages handed to the host", events.len()); }
    let _ = std::fs::remove_file(path);
}

/// While this app is at another member's copy and keeps one itself: that one gets what was written here, and this one what is written
/// there. When either computer goes off, the other still has all of it, also from people who are not online any more.
pub(crate) async fn share_held(state: Arc<AppState>, conn: Arc<ServerConnection>, address: String, log: String) {
    let friend = conn.on_fallback.lock().unwrap().as_ref().is_some_and(|f| f.starts_with(FRIEND));
    let keeps = || crate::commands::server_entry(&address).is_some_and(|e| e.keep_copy);
    if !friend || !keeps() || conn.server_version.load(Ordering::Relaxed) < MIN_VERSION_FOR_SHARED_HELD { return; }
    for event in farder_crypto::held::read(&kept(&address)).unwrap_or_default() {
        // It says no to one it cannot place; the host gets it from here all the same.
        if bridge::send_on(&conn, &address, ServerRequest::SubmitEvent { event }).await.is_err() { return; }
    }
    let mut from = 0;
    let still_here = || state.get_server(&address).is_ok_and(|c| Arc::ptr_eq(&c, &conn));
    while keeps() && still_here() {
        match bridge::send_on(&conn, &address, ServerRequest::FetchHeld { from }).await {
            Ok(ServerResponse::HeldEvents { events, next }) if !events.is_empty() && next > from => {
                if !still_here() { return; } // the host may be getting that file by now
                if let Err(e) = keep_too(&address, &log, events) { eprintln!("[copies] {address}: not kept here too: {e}"); return; }
                from = next;
            }
            Ok(ServerResponse::HeldEvents { .. }) => tokio::time::sleep(Duration::from_secs(10)).await,
            _ => return, // the line broke, or this person may not
        }
    }
}

/// How much another copy can put into this one's file.
const MOST_KEPT: u64 = 64 << 20;

/// Messages another copy took, into this one's file. Whether they are genuine is checked where they are used: by the server of this copy when
/// it opens, and by the host.
fn keep_too(address: &str, log: &str, mut events: Vec<farder_crypto::event_log::Event>) -> Result<(), String> {
    use farder_crypto::{event_log::EventPayload, held};
    events.retain(|e| e.core.server_id == log && matches!(e.core.payload, EventPayload::MessagePosted { .. }));
    // Held to the end: a server that runs on this file knows where it ends and would write over ours.
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    if open.as_mut().and_then(|o| o.get_mut(&folder(address))).is_some_and(|s| s.running()) { return Err("this copy is in use itself".into()); }
    let path = kept(address);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MOST_KEPT) { return Err("too much is waiting for the host already".into()); }
    let old = held::read(&path).map_err(|e| e.to_string())?;
    let count = old.len();
    let all = held::together(old.clone(), events);
    if all.len() == count { return Ok(()); }
    // Nearly always they simply follow: then only they are written, not the whole file again.
    if all.len() - count <= 50 && all.iter().zip(&old).all(|(a, b)| a.hash() == b.hash()) {
        let end = held::end(&path).map_err(|e| e.to_string())?;
        return all[count..].iter().try_fold(end, |at, e| held::append_at(&path, at, e)).map(|_| ()).map_err(|e| e.to_string());
    }
    held::replace(&path, &all).map_err(|e| e.to_string())
}

/// The host answers again (or the copy is about to change).
pub(crate) fn close_saved(address: &str) {
    let s = OPEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.remove(&folder(address)));
    drop(s);
}

/// While this lives nobody opens the copy: its files are moving into the server that runs here from now on. Without it the app,
/// which reconnects as soon as the copy closes, opens it again before the new server answers, and Windows keeps the files locked.
pub(crate) struct Moving(String);

pub(crate) fn move_out(address: &str) -> Moving {
    live(address, |l| l.moving = true);
    close_saved(address);
    Moving(address.to_string())
}

impl Drop for Moving {
    fn drop(&mut self) { live(&self.0, |l| l.moving = false); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_big_copy_is_taken_less_often() {
        let _env = crate::test_env::lock();
        assert_eq!(stays(20_000_000), EVERY);
        assert_eq!(stays(1_000_000_000).as_secs() / 3600, 6);
        assert_eq!(stays(u64::MAX).as_secs(), 86_400);
    }

    #[test]
    fn every_server_has_a_folder_of_its_own_with_a_plain_name() {
        let _env = crate::test_env::lock();
        let (a, b) = (folder("farder://relayd/aa/"), folder("127.0.0.1:4435"));
        assert_ne!(a, b);
        assert!(a.file_name().unwrap().to_str().unwrap().bytes().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn a_copy_that_is_moving_out_is_not_opened_again() {
        let _env = crate::test_env::lock();
        // Where the server program lies beside the tests, the copy (an empty one) really opens once it may.
        let refused = || matches!(open_saved("farder://relay/moving/"), Err(e) if e.contains("runs on this computer now"));
        let moving = move_out("farder://relay/moving/");
        assert!(refused());
        drop(moving);
        assert!(!refused());
        OPEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|o| o.remove(&folder("farder://relay/moving/")));
        let _ = std::fs::remove_dir_all(folder("farder://relay/moving/"));
    }

    #[test]
    fn a_friends_copy_is_only_looked_for_at_the_servers_own_relay_and_has_to_be_the_same_server() {
        use farder_crypto::identity::Keypair;
        let (relay, id) = (format!("farder://relay/10.0.0.9:4433/{}/{}/", "aa".repeat(32), "bb".repeat(32)), "cc".repeat(32));
        let owner = Keypair::generate().public_key();
        let mut f = Friends { owner: owner.to_string(), history: "h".into(), doors: vec![("vk_x".into(), id.clone()), ("vk_y".into(), "10.0.0.1:1".into())] };
        assert_eq!(f.addresses(&relay), [("vk_x".to_string(), format!("farder://relay/10.0.0.9:4433/{id}/{}/", "bb".repeat(32)))], "an address in the place of an id is nothing");
        f.doors = vec![("vk_x".into(), id); 9];
        assert_eq!(f.addresses(&relay).len(), MOST_DOORS);
        assert!(f.same_server(Some(&owner), Some("h")));
        assert!(!f.same_server(Some(&Keypair::generate().public_key()), Some("h")) && !f.same_server(Some(&owner), None) && !Friends::default().same_server(None, Some("")));
    }

    #[test]
    fn a_copy_without_its_note_still_counts() {
        let dir = std::env::temp_dir().join(format!("farder-copies-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(meta(&dir), None);
        std::fs::write(dir.join("latest.db"), b"x").unwrap();
        assert_eq!(meta(&dir), Some(Meta::default()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

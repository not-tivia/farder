//! Getting an account back with an authenticator app (docs/account-recovery-design.md), the app's side.
//!
//! Setting up: this app makes everything (the name, the authenticator secret, the recovery words), locks a copy of
//! the account key with the words and gives name + secret + locked copy to ONE server. The words never leave this
//! computer. Coming back: that server hands the copy to whoever shows a code; it is opened here.

use crate::identity::{IdentityError, IdentityStore};
use crate::state::AppState;
use farder_crypto::{identity::Keypair, recovery};
use farder_protocol::server::{AccountBackupInfo, ClientFrame, Hidden, ServerFrame, ServerRequest, ServerResponse};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::State;

struct Draft { server_id: String, name: String, secret: [u8; 20], blob: Vec<u8> }
struct Fetched { opened: Opened, blob: Vec<u8> }

/// Between two steps of a dialog. In memory only; the screen never sees the locked copy.
#[derive(Default)]
pub struct Drafts { setup: Mutex<Option<Draft>>, fetched: Mutex<Option<Fetched>> }

#[derive(Serialize)]
pub struct BackupSetup {
    /// As the person reads it: `K7QF2-M9PXT`.
    pub recovery_name: String,
    pub words: String,
    /// The authenticator secret as text, for typing it in.
    pub secret: String,
    /// The square code, one string of 0 and 1 per row.
    pub qr: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Seen { pub recovery_id: String, pub created_at: u64, pub last_opened: Option<u64> }
impl From<&AccountBackupInfo> for Seen {
    fn from(i: &AccountBackupInfo) -> Self { Seen { recovery_id: i.recovery_id.clone(), created_at: i.created_at, last_opened: i.last_opened } }
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Warning {
    /// The locked copy was handed out and it was not this computer that asked.
    Opened,
    /// The server no longer has it.
    Missing,
    /// It is not the one this computer knows.
    Changed,
}

#[derive(Serialize)]
pub struct BackupStatus {
    pub recovery_name: Option<String>,
    pub created_at: Option<u64>,
    pub last_opened: Option<u64>,
    pub warning: Option<Warning>,
}

pub fn shown_name(id: &str) -> String {
    if id.len() == recovery::BACKUP_NAME_LEN { format!("{}-{}", &id[..5], &id[5..]) } else { id.to_string() }
}

/// What this computer remembers against what the server says. `mine` = the opening this computer did itself.
pub fn compare(seen: Option<&Seen>, now: Option<&Seen>, mine: Option<&Opened>) -> Option<Warning> {
    let by_me = |n: &Seen| mine.is_some_and(|m| m.recovery_id == n.recovery_id && Some(m.at) == n.last_opened);
    match (seen, now) {
        (None, None) => None,
        (Some(_), None) => Some(Warning::Missing),
        (Some(s), Some(n)) if s.recovery_id != n.recovery_id || s.created_at != n.created_at => Some(Warning::Changed),
        (Some(s), Some(n)) => (n.last_opened != s.last_opened && !by_me(n)).then_some(Warning::Opened),
        (None, Some(n)) => (n.last_opened.is_some() && !by_me(n)).then_some(Warning::Opened),
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Opened { pub recovery_id: String, pub at: u64 }

/// What this computer remembers for ONE account.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Memory {
    seen: HashMap<String, Seen>,
    /// The copy this computer was restored from, and when it was handed out.
    restored: Option<Opened>,
    /// A save that was sent; its answer may have been lost.
    sent: HashMap<String, String>,
    /// Servers that were asked, and whether they answered. One that never did may be too old and hang up on the
    /// question, so it is not asked by itself again.
    asked: HashMap<String, bool>,
}

const MEMORY: &str = "account_backup";
const SERVER_IDS: &str = "server_history_ids";
static MEMORY_LOCK: Mutex<()> = Mutex::new(());

fn whose(state: &AppState) -> Result<String, String> {
    let key = (*state.signing_key_bytes.lock().unwrap()).ok_or("your account is locked")?;
    Ok(Keypair::from_signing_key_bytes(&key).public_key().to_string())
}

/// Read, change and write back what is remembered for `account`, one at a time: several servers connect at once.
fn memory<T>(account: &str, change: impl FnOnce(&mut Memory) -> T) -> Result<T, String> {
    let _one = MEMORY_LOCK.lock().unwrap();
    let mut all: HashMap<String, Memory> = crate::commands::settings_get(MEMORY).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let before = serde_json::json!(all);
    let out = change(all.entry(account.to_string()).or_default());
    let after = serde_json::json!(all);
    if after != before { crate::commands::settings_set(MEMORY, after)?; }
    Ok(out)
}

fn server_ids() -> HashMap<String, String> {
    crate::commands::settings_get(SERVER_IDS).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

/// Remember which server (the id of its signed history) is behind an address, the first time it is seen there.
pub fn note_server_id(address: &str, id: Option<&str>) {
    let Some(id) = id.filter(|i| !i.is_empty()) else { return };
    let _one = MEMORY_LOCK.lock().unwrap();
    let mut all = server_ids();
    if all.contains_key(address) { return; }
    all.insert(address.to_string(), id.to_string());
    let _ = crate::commands::settings_set(SERVER_IDS, serde_json::json!(all));
}

/// The person removed the server from their list; adding it again starts fresh.
pub fn forget_server_id(address: &str) {
    let _one = MEMORY_LOCK.lock().unwrap();
    let mut all = server_ids();
    if all.remove(address).is_some() { let _ = crate::commands::settings_set(SERVER_IDS, serde_json::json!(all)); }
}

/// The id a signed order may name. The server says it itself, so a hostile one could name ANOTHER server of this
/// person and pass the order on to it: refuse an id that changed, or that a second address in the list also claims.
fn checked_id(address: &str, claimed: &str, known: &HashMap<String, String>) -> Result<(), String> {
    if claimed.is_empty() { return Err("This server has no signed history yet, so it cannot keep a copy of your account.".into()); }
    if known.get(address).is_some_and(|k| k != claimed) {
        return Err("This is not the server it was when you joined. If its host started it over, remove it from your list and join again.".into());
    }
    if known.iter().any(|(a, k)| a != address && k == claimed) {
        return Err("Another server in your list says it is this same server. If they really are one server, remove one of the two; if not, one of them is pretending, so do not do this here.".into());
    }
    Ok(())
}

fn base32(bytes: &[u8]) -> String {
    const A: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let bits: String = bytes.iter().map(|b| format!("{b:08b}")).collect();
    bits.as_bytes().chunks(5).map(|c| {
        let n = c.iter().fold(0usize, |n, b| n * 2 + (b - b'0') as usize) << (5 - c.len());
        A[n] as char
    }).collect()
}

/// The server's name is chosen by its host: encoded, so nothing in it can change the rest of the address.
fn otpauth(name: &str, secret: &[u8], server_name: &str) -> String {
    let short: String = server_name.chars().take(40).collect();
    format!("otpauth://totp/Farder:{}?secret={}&issuer=Farder", urlencoding::encode(&format!("{} on {short}", shown_name(name))), base32(secret))
}

pub(crate) fn qr(text: &str) -> Result<Vec<String>, String> {
    let q = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).map_err(|e| e.to_string())?;
    Ok((0..q.size()).map(|y| (0..q.size()).map(|x| if q.get_module(x, y) { '1' } else { '0' }).collect()).collect())
}

/// The PIN again, checked against the key file: somebody at an unlocked app must not get this far.
async fn key_with_pin(pin: String) -> Result<[u8; 32], String> {
    tauri::async_runtime::spawn_blocking(move || IdentityStore::default_location().unlock(&pin))
        .await
        .map_err(|e| e.to_string())?
        .map(|u| u.key_bytes)
        .map_err(|e| match e { IdentityError::IncorrectPin | IdentityError::BadPin => "That PIN is not right.".to_string(), other => format!("{other:?}") })
}

/// (the server's name, the id a signed order for it names), checked.
async fn server_facts(state: &AppState, address: &str) -> Result<(String, String), String> {
    match crate::bridge::send_request(state, address, ServerRequest::GetServerInfo).await.map_err(|e| e.to_string())? {
        ServerResponse::ServerInfo { name, server_id, .. } => {
            let id = server_id.unwrap_or_default();
            checked_id(address, &id, &server_ids())?;
            note_server_id(address, Some(&id));
            Ok((name, id))
        }
        _ => Err("the server did not answer".to_string()),
    }
}

async fn ask(state: &AppState, server_id: &str, request: ServerRequest) -> Result<Option<AccountBackupInfo>, String> {
    match crate::bridge::send_request(state, server_id, request).await.map_err(|e| format!("{e} (this server may be too old for account recovery)"))? {
        ServerResponse::AccountBackupStatus { info } => Ok(info),
        ServerResponse::Error { reason } => Err(reason),
        _ => Err("the server did not understand; it may be too old for account recovery".to_string()),
    }
}

fn status_of(account: &str, server_id: &str, info: Option<AccountBackupInfo>) -> Result<BackupStatus, String> {
    let now = info.as_ref().map(Seen::from);
    let warning = memory(account, |m| {
        m.asked.insert(server_id.to_string(), true);
        // A save whose answer got lost did arrive: this computer made this change.
        if let Some(n) = now.as_ref().filter(|n| m.sent.get(server_id) == Some(&n.recovery_id)) {
            m.seen.insert(server_id.to_string(), Seen { last_opened: m.seen.get(server_id).and_then(|s| s.last_opened), ..n.clone() });
            m.sent.remove(server_id);
        }
        let warning = compare(m.seen.get(server_id), now.as_ref(), m.restored.as_ref());
        // Nothing odd: this is what later looks are compared with.
        if let (None, Some(n)) = (warning, &now) { m.seen.insert(server_id.to_string(), n.clone()); }
        warning
    })?;
    Ok(BackupStatus {
        recovery_name: info.as_ref().map(|i| shown_name(&i.recovery_id)),
        created_at: info.as_ref().map(|i| i.created_at),
        last_opened: info.as_ref().and_then(|i| i.last_opened),
        warning,
    })
}

fn remember(account: &str, server_id: &str, info: Option<Seen>) -> Result<(), String> {
    memory(account, |m| {
        m.sent.remove(server_id);
        match info { Some(i) => { m.seen.insert(server_id.to_string(), i); } None => { m.seen.remove(server_id); } }
    })
}

/// The 24 words again, for somebody who did not keep them. Needs the PIN.
#[tauri::command]
pub async fn show_recovery_phrase(pin: String) -> Result<String, String> {
    recovery::phrase_from_key(&key_with_pin(pin).await?).map_err(|e| e.to_string())
}

/// May the app ask this server by itself, right after connecting? Yes, except for one that was asked before and
/// never answered: an old server hangs up on a question it does not know, and would do so at every connect.
#[tauri::command]
pub fn account_backup_may_ask(state: State<'_, Arc<AppState>>, server_id: String) -> Result<bool, String> {
    memory(&whose(&state)?, |m| m.asked.get(&server_id) != Some(&false))
}

#[tauri::command]
pub async fn account_backup_status(state: State<'_, Arc<AppState>>, server_id: String) -> Result<BackupStatus, String> {
    let me = whose(&state)?;
    memory(&me, |m| { m.asked.entry(server_id.clone()).or_insert(false); })?;
    let info = ask(&state, &server_id, ServerRequest::GetAccountBackup).await?;
    status_of(&me, &server_id, info)
}

/// The person read the warning: from now on compare with how it is today.
#[tauri::command]
pub async fn account_backup_acknowledge(state: State<'_, Arc<AppState>>, server_id: String) -> Result<BackupStatus, String> {
    let info = ask(&state, &server_id, ServerRequest::GetAccountBackup).await?;
    let me = whose(&state)?;
    remember(&me, &server_id, info.as_ref().map(Seen::from))?;
    status_of(&me, &server_id, info)
}

/// Step 1 of setting up: make the name, the secret and the words. Nothing is sent yet.
#[tauri::command]
pub async fn account_backup_prepare(state: State<'_, Arc<AppState>>, drafts: State<'_, Drafts>, server_id: String, pin: String) -> Result<BackupSetup, String> {
    let key = key_with_pin(pin).await?;
    let (server_name, _) = server_facts(&state, &server_id).await?;
    let (name, words) = (recovery::new_backup_name(), recovery::new_backup_words());
    let secret: [u8; 20] = rand::random();
    let (n, w) = (name.clone(), words.clone());
    let blob = tauri::async_runtime::spawn_blocking(move || recovery::seal_backup(&key, &w, &n)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    let setup = BackupSetup { recovery_name: shown_name(&name), words, secret: base32(&secret), qr: qr(&otpauth(&name, &secret, &server_name))? };
    *drafts.setup.lock().unwrap() = Some(Draft { server_id, name, secret, blob });
    Ok(setup)
}

/// Step 2: the person's authenticator app shows `code`; only now does the server get the locked copy.
#[tauri::command]
pub async fn account_backup_save(state: State<'_, Arc<AppState>>, drafts: State<'_, Drafts>, server_id: String, code: String) -> Result<BackupStatus, String> {
    let (name, secret, blob) = {
        let d = drafts.setup.lock().unwrap();
        let d = d.as_ref().filter(|d| d.server_id == server_id).ok_or("start again: this setup is no longer open")?;
        (d.name.clone(), d.secret, d.blob.clone())
    };
    let (_, history) = server_facts(&state, &server_id).await?;
    let time = crate::commands::unix_now();
    let signature = sign(&state, &recovery::backup_order_bytes(&history, &name, Some((&secret, &blob)), time))?;
    memory(&whose(&state)?, |m| { m.sent.insert(server_id.clone(), name.clone()); })?;
    let info = ask(&state, &server_id, ServerRequest::SetAccountBackup {
        recovery_id: name, secret: Hidden(secret.to_vec()), blob: Hidden(blob), code: Hidden(code), time, signature,
    }).await?;
    *drafts.setup.lock().unwrap() = None;
    let me = whose(&state)?;
    remember(&me, &server_id, info.as_ref().map(Seen::from))?;
    status_of(&me, &server_id, info)
}

#[tauri::command]
pub async fn account_backup_remove(state: State<'_, Arc<AppState>>, server_id: String, pin: String) -> Result<BackupStatus, String> {
    key_with_pin(pin).await?;
    let info = ask(&state, &server_id, ServerRequest::GetAccountBackup).await?.ok_or("there is no backup on this server")?;
    let me = whose(&state)?;
    // Never sign away a name this computer does not know from here: it could be the backup on another server.
    if memory(&me, |m| m.seen.get(&server_id).map(|s| s.recovery_id.clone()))?.is_some_and(|known| known != info.recovery_id) {
        return Err("The server names another backup than the one you made here. Read the warning above first.".to_string());
    }
    let (_, history) = server_facts(&state, &server_id).await?;
    let time = crate::commands::unix_now();
    let signature = sign(&state, &recovery::backup_order_bytes(&history, &info.recovery_id, None, time))?;
    ask(&state, &server_id, ServerRequest::RemoveAccountBackup { recovery_id: info.recovery_id, time, signature }).await?;
    remember(&me, &server_id, None)?;
    status_of(&me, &server_id, None)
}

fn sign(state: &AppState, order: &[u8]) -> Result<Vec<u8>, String> {
    let key = (*state.signing_key_bytes.lock().unwrap()).ok_or("your account is locked")?;
    Ok(Keypair::from_signing_key_bytes(&key).sign(order))
}

/// Coming back, step 1: ask the server for the locked copy. Kept in memory, so a mistyped word does not need a new code.
#[tauri::command]
pub async fn account_backup_fetch(drafts: State<'_, Drafts>, link: String, recovery_name: String, code: String) -> Result<(), String> {
    let name = recovery::clean_backup_name(&recovery_name).ok_or("A recovery name is 10 letters and numbers, like K7QF2-M9PXT. Your authenticator app shows it.")?;
    let frame = ClientFrame::FetchAccountBackup { recovery_id: name.clone(), code: Hidden(code) };
    let answer = tokio::time::timeout(std::time::Duration::from_secs(20), crate::connection::ask_before_login(&link, &frame))
        .await
        .map_err(|_| "The server did not answer in time.".to_string())?
        .map_err(|e| format!("Could not reach the server: {e}"))?;
    match answer {
        ServerFrame::AccountBackup { blob, at } => {
            *drafts.fetched.lock().unwrap() = Some(Fetched { opened: Opened { recovery_id: name, at }, blob: blob.0 });
            Ok(())
        }
        _ => Err("The server said no. Check the recovery name, and type the digits your authenticator app shows right now (each code works once). After 10 wrong tries it waits an hour.".to_string()),
    }
}

/// Coming back, step 2: open the copy with the recovery words and lock the key on this computer with a new PIN.
#[tauri::command]
pub async fn account_backup_restore(state: State<'_, Arc<AppState>>, drafts: State<'_, Drafts>, words: String, pin: String) -> Result<String, String> {
    let (opened, blob) = drafts.fetched.lock().unwrap().as_ref().map(|f| (f.opened.clone(), f.blob.clone())).ok_or("start again with a new code")?;
    recovery::clean_backup_words(&words).map_err(|e| e.to_string())?;
    let n = opened.recovery_id.clone();
    let unlocked = tauri::async_runtime::spawn_blocking(move || {
        let key = recovery::open_backup(&blob, &words, &n).map_err(|e| e.to_string())?;
        IdentityStore::default_location().adopt(&key, &pin).map_err(|e| match e { IdentityError::BadPin => "The new PIN must be 4 digits.".to_string(), other => format!("{other:?}") })
    }).await.map_err(|e| e.to_string())??;
    memory(&unlocked.public_key, |m| m.restored = Some(opened))?;
    *drafts.fetched.lock().unwrap() = None;
    crate::identity::store_key(state.inner(), unlocked.key_bytes).map_err(|e| format!("{e:?}"))?;
    Ok(unlocked.public_key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(id: &str, made: u64, opened: Option<u64>) -> Seen { Seen { recovery_id: id.into(), created_at: made, last_opened: opened } }

    #[test]
    fn any_change_this_computer_did_not_make_is_a_warning() {
        let a = seen("A", 1, None);
        assert_eq!(compare(Some(&a), Some(&a), None), None);
        assert_eq!(compare(Some(&a), Some(&seen("A", 1, Some(9))), None), Some(Warning::Opened));
        assert_eq!(compare(Some(&a), None, None), Some(Warning::Missing));
        assert_eq!(compare(Some(&a), Some(&seen("B", 5, None)), None), Some(Warning::Changed));
        // The opening this computer did itself is no news; any other one is, also on the first look.
        let me = Opened { recovery_id: "A".into(), at: 9 };
        assert_eq!(compare(None, Some(&seen("A", 1, Some(9))), Some(&me)), None);
        assert_eq!(compare(None, Some(&seen("A", 1, Some(12))), Some(&me)), Some(Warning::Opened));
        assert_eq!(compare(None, Some(&seen("A", 1, Some(9))), None), Some(Warning::Opened));
        assert_eq!(compare(None, None, None), None);
    }

    #[test]
    fn a_server_cannot_get_an_order_signed_for_another_one() {
        let known: HashMap<String, String> = [("good", "id1"), ("bad", "id2")].map(|(a, b)| (a.to_string(), b.to_string())).into();
        assert!(checked_id("good", "id1", &known).is_ok());
        assert!(checked_id("bad", "id1", &known).is_err(), "it changed its id to the other's");
        assert!(checked_id("new", "id1", &known).is_err(), "a new one claiming a known id");
        assert!(checked_id("new", "", &known).is_err());
        assert!(checked_id("new", "id3", &known).is_ok());
    }

    #[test]
    fn the_address_in_the_square_code_cannot_be_changed_by_a_servers_name() {
        let u = otpauth("K7QF2M9PXT", b"12345678901234567890", "Evil&secret=AAAA?x=#1");
        assert!(u.starts_with("otpauth://totp/Farder:K7QF2-M9PXT%20on%20Evil%26secret%3D"), "{u}");
        assert_eq!(u.matches("secret=").count(), 1);
        assert!(u.contains("?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Farder"), "RFC test secret in base32");
        let rows = qr(&u).unwrap();
        assert!(rows.len() >= 21 && rows.iter().all(|r| r.len() == rows.len()));
        assert!(rows[0].starts_with("11111110"), "the corner square every reader looks for");
    }
}

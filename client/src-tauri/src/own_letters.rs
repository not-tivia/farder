//! Letters between the devices of one account (docs/modules/phone-notes.md): what other apps on the phone show as a notification, shown
//! here too. They go through a server both devices are connected to, sealed with a key only the account itself has; it keeps none of them.

use crate::state::AppState;
use farder_crypto::encryption;
use farder_protocol::server::{ServerRequest, ServerResponse, MAX_OWN_LETTER, MIN_VERSION_FOR_OWN_LETTERS};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::sync::{atomic::Ordering, Arc, Mutex};

/// Older than this (or from a clock that far ahead) and it is not shown: a server could hold letters back and hand them out later.
const FRESH_MS: u64 = 10 * 60 * 1000;
const REMEMBERED: usize = 500;

/// Maps with names, so that a later Farder can add to it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "what")]
enum Letter {
    /// From the phone: another app there told its person something.
    Note { id: [u8; 16], at: u64, app: String, title: String, text: String },
}

fn key(my_sk: &[u8; 32]) -> [u8; 32] { Sha256::new().chain_update(b"farder own devices 1").chain_update(my_sk).finalize().into() }

fn seal(my_sk: &[u8; 32], l: &Letter) -> Result<Vec<u8>, String> {
    encryption::encrypt(&key(my_sk), &serde_json::to_vec(l).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }

/// Ours, new, and not seen before. Anything else is nothing.
fn read(my_sk: &[u8; 32], sealed: &[u8], now: u64, seen: &mut VecDeque<[u8; 16]>) -> Option<Letter> {
    if sealed.len() > MAX_OWN_LETTER { return None; }
    let l: Letter = serde_json::from_slice(&encryption::decrypt(&key(my_sk), sealed).ok()?).ok()?;
    let Letter::Note { id, at, .. } = &l;
    if now.abs_diff(*at) > FRESH_MS || seen.contains(id) { return None; }
    if seen.len() >= REMEMBERED { seen.pop_front(); }
    seen.push_back(*id);
    Some(l)
}

/// One line without control characters, at most `most` characters.
fn short(s: &str, most: usize) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).filter(|c| !matches!(c, '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ").chars().take(most).collect()
}

/// What the pop-up says, as far as pop-ups may say anything (`popupContent`).
fn words(mode: &str, app: &str, title: &str, text: &str) -> (String, String) {
    let app = if app.is_empty() { "An app" } else { app };
    match mode {
        "hidden" => ("Your phone".into(), "New notification".into()),
        "sender" => (format!("{app} on your phone"), title.into()),
        _ if title.is_empty() => (format!("{app} on your phone"), text.into()),
        _ => (format!("{title} ({app}, phone)"), text.into()),
    }
}

/// On the phone: hands a notification of another app to this account's other devices. Goes to one server after the other until one says that
/// another device is there, so the others do not even learn that there was a letter. Returns how many devices got it.
#[tauri::command]
pub async fn send_phone_note(state: tauri::State<'_, Arc<AppState>>, app_name: String, title: String, text: String) -> Result<u32, String> {
    let my_sk = state.signing_key_bytes.lock().unwrap().ok_or("unlock your identity first")?;
    let note = Letter::Note { id: rand::random(), at: now(), app: short(&app_name, 60), title: short(&title, 120), text: short(&text, 1000) };
    let sealed = seal(&my_sk, &note)?;
    let mut servers: Vec<String> = state.servers.lock().unwrap().iter()
        .filter(|(_, c)| c.server_version.load(Ordering::Relaxed) >= MIN_VERSION_FOR_OWN_LETTERS).map(|(id, _)| id.clone()).collect();
    if servers.is_empty() { return Err("no server here can pass it on".into()); }
    servers.sort();
    let mut last = None;
    for id in servers {
        match crate::bridge::send_request(&state, &id, ServerRequest::OwnLetter { sealed: sealed.clone() }).await {
            Ok(ServerResponse::OwnLetterPassed { devices: 0 }) => {}
            Ok(ServerResponse::OwnLetterPassed { devices }) => return Ok(devices),
            Ok(ServerResponse::Error { reason }) => last = Some(reason),
            Ok(_) => last = Some("unexpected answer".into()),
            Err(e) => last = Some(e.to_string()),
        }
    }
    last.map_or(Ok(0), Err)
}

/// One arrived. Shown only where the person switched that on, and only in Farder's own pop-up: the system's keep a history.
pub fn on_letter(app: &tauri::AppHandle, state: &AppState, sealed: Vec<u8>) {
    static SEEN: Mutex<VecDeque<[u8; 16]>> = Mutex::new(VecDeque::new());
    if cfg!(any(target_os = "android", target_os = "ios")) { return; }
    let prefs = crate::commands::notification_prefs();
    let pref = |k: &str| prefs.as_ref().and_then(|p| p.get(k)).cloned();
    if pref("phoneNotes").and_then(|v| v.as_bool()) != Some(true) { return; }
    let Some(my_sk) = *state.signing_key_bytes.lock().unwrap() else { return };
    let Some(Letter::Note { app: from, title, text, .. }) = read(&my_sk, &sealed, now(), &mut SEEN.lock().unwrap()) else { return };
    if crate::commands::notification_popup_style() == "off" || crate::presence::availability::busy() { return; }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if crate::popup_place::desktop::now(app) == crate::popup_place::InGame::Nothing { return; }
    let mode = pref("popupContent").and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
    // The other device may be newer or somebody else's work: cut here as well.
    let (title, text) = words(&mode, &short(&from, 60), &short(&title, 120), &short(&text, 1000));
    if let Err(e) = crate::notify_popup::push(app, title, text, None, None, None) { eprintln!("[phone-notes] no pop-up: {e}"); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(at: u64) -> Letter { Letter::Note { id: rand::random(), at, app: "Bank".into(), title: "Ann".into(), text: "secret words".into() } }

    #[test]
    fn only_the_account_itself_reads_it_once_and_soon() {
        let (me, other, t) = ([1; 32], [2; 32], 1_000_000_000);
        let mut seen = VecDeque::new();
        let sealed = seal(&me, &note(t)).unwrap();
        for open in [&b"secret"[..], b"Ann", b"Bank"] { assert!(!sealed.windows(open.len()).any(|w| w == open), "readable on the way"); }
        assert_eq!(read(&other, &sealed, t, &mut seen), None, "another account");
        let mut bent = sealed.clone(); bent[20] ^= 1;
        assert_eq!(read(&me, &bent, t, &mut seen), None, "changed on the way");
        assert!(read(&me, &sealed, t + 1000, &mut seen).is_some());
        assert_eq!(read(&me, &sealed, t + 2000, &mut seen), None, "handed out twice");
        let old = seal(&me, &note(t)).unwrap();
        assert_eq!(read(&me, &old, t + FRESH_MS + 1, &mut seen), None, "held back");
    }

    #[test]
    fn the_longest_one_fits_and_says_no_more_than_allowed() {
        let long = "\u{1F600}".repeat(2000);
        let l = Letter::Note { id: [9; 16], at: 1, app: short(&long, 60), title: short(&long, 120), text: short(&long, 1000) };
        assert!(seal(&[1; 32], &l).unwrap().len() <= MAX_OWN_LETTER);
        assert_eq!(short(" a\n\tb \u{202e}c ", 9), "a b c");
        assert_eq!(words("hidden", "Bank", "Ann", "x"), ("Your phone".into(), "New notification".into()));
        assert_eq!(words("sender", "Bank", "Ann", "x"), ("Bank on your phone".into(), "Ann".into()));
        assert_eq!(words("full", "Bank", "Ann", "x"), ("Ann (Bank, phone)".into(), "x".into()));
    }
}

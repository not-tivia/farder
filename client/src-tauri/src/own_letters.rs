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
const MAX_ANSWER: usize = 1000;

/// Maps with names, so that a later Farder can add to it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "what")]
enum Letter {
    /// From the phone: another app there told its person something.
    Note { id: [u8; 16], at: u64, app: String, title: String, text: String,
        /// What an answer has to name, if the app there takes one and the phone's person allows it.
        #[serde(default)] answer: Option<String> },
    /// To the phone: write this to whoever that notification was from.
    Answer { id: [u8; 16], at: u64, to: String, text: String },
    /// From the phone: what became of the answer with this id.
    Answered { id: [u8; 16], at: u64, to: [u8; 16], why: Option<String> },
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
    let (Letter::Note { id, at, .. } | Letter::Answer { id, at, .. } | Letter::Answered { id, at, .. }) = &l;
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

/// How a pop-up names a notification of the phone as the place its answer goes to (`ReplyTarget::server_id`; `lib/phoneApps.ts`).
const ON_PHONE: &str = "phone:";
const NO_WORD: &str = "Your phone did not say whether it was sent. Look there before you try again.";
/// Answers on their way, until the phone says what became of them.
static WAITING: Mutex<Vec<([u8; 16], tokio::sync::oneshot::Sender<Option<String>>)>> = Mutex::new(Vec::new());

/// On the phone: hands a notification of another app to this account's other devices. Returns how many got it.
#[tauri::command]
pub async fn send_phone_note(state: tauri::State<'_, Arc<AppState>>, app_name: String, title: String, text: String, answer: Option<String>) -> Result<u32, String> {
    let note = Letter::Note { id: rand::random(), at: now(), app: short(&app_name, 60), title: short(&title, 120), text: short(&text, 1000), answer: answer.filter(|a| a.len() <= 64) };
    send(&state, &note).await
}

/// On the computer: an answer typed into the pop-up of a phone's notification. Only what the phone says counts as sent.
#[tauri::command]
pub async fn answer_phone_note(state: tauri::State<'_, Arc<AppState>>, to: String, text: String) -> Result<(), String> {
    let text = short(&text, MAX_ANSWER + 1);
    if text.is_empty() { return Err("Nothing to send.".into()); }
    if text.chars().count() > MAX_ANSWER { return Err(format!("Too long (at most {MAX_ANSWER} characters).")); }
    let id: [u8; 16] = rand::random();
    let (tx, rx) = tokio::sync::oneshot::channel();
    WAITING.lock().unwrap().push((id, tx));
    let way = async {
        if send(&state, &Letter::Answer { id, at: now(), to, text }).await? == 0 { return Err("Your phone is not connected.".to_string()); }
        match rx.await { Ok(None) => Ok(()), Ok(Some(why)) => Err(short(&why, 200)), Err(_) => Err(NO_WORD.into()) }
    };
    // All of it, sending too: the pop-up itself gives up after 10 seconds (`useReplySender`), and a person who is told wrongly that it failed sends it twice.
    let said = tokio::time::timeout(std::time::Duration::from_secs(8), way).await.unwrap_or_else(|_| Err(NO_WORD.into()));
    WAITING.lock().unwrap().retain(|(w, _)| *w != id);
    said
}

/// On the phone: what became of an answer.
#[tauri::command]
pub async fn phone_note_answered(state: tauri::State<'_, Arc<AppState>>, id: String, why: Option<String>) -> Result<(), String> {
    let to: [u8; 16] = hex::decode(&id).ok().and_then(|b| b.try_into().ok()).ok_or("not the id of an answer")?;
    send(&state, &Letter::Answered { id: rand::random(), at: now(), to, why: why.map(|w| short(&w, 200)) }).await.map(|_| ())
}

/// Goes to one server after the other until one says that another device is there, so the others do not even learn that there was a letter.
async fn send(state: &AppState, letter: &Letter) -> Result<u32, String> {
    let my_sk = state.signing_key_bytes.lock().unwrap().ok_or("unlock your identity first")?;
    let sealed = seal(&my_sk, letter)?;
    let mut servers: Vec<String> = state.servers.lock().unwrap().iter()
        .filter(|(_, c)| c.server_version.load(Ordering::Relaxed) >= MIN_VERSION_FOR_OWN_LETTERS).map(|(id, _)| id.clone()).collect();
    if servers.is_empty() { return Err("no server here can pass it on".into()); }
    servers.sort();
    let mut last = None;
    for id in servers {
        match crate::bridge::send_request(state, &id, ServerRequest::OwnLetter { sealed: sealed.clone() }).await {
            Ok(ServerResponse::OwnLetterPassed { devices: 0 }) => {}
            Ok(ServerResponse::OwnLetterPassed { devices }) => return Ok(devices),
            Ok(ServerResponse::Error { reason }) => last = Some(reason),
            Ok(_) => last = Some("unexpected answer".into()),
            Err(e) => last = Some(e.to_string()),
        }
    }
    last.map_or(Ok(0), Err)
}

/// One arrived.
pub fn on_letter(app: &tauri::AppHandle, state: &AppState, sealed: Vec<u8>) {
    static SEEN: Mutex<VecDeque<[u8; 16]>> = Mutex::new(VecDeque::new());
    let Some(my_sk) = *state.signing_key_bytes.lock().unwrap() else { return };
    let Some(letter) = read(&my_sk, &sealed, now(), &mut SEEN.lock().unwrap()) else { return };
    let phone = cfg!(any(target_os = "android", target_os = "ios"));
    match letter {
        Letter::Note { app: from, title, text, answer, .. } if !phone => show(app, &from, &title, &text, answer),
        // The page asks `Hearing.kt`, which has the notification; it says so when its person does not allow answers.
        Letter::Answer { id, to, text, .. } if phone => {
            use tauri::Emitter;
            let _ = app.emit("own:answer", serde_json::json!({ "id": hex::encode(id), "to": to, "text": short(&text, MAX_ANSWER) }));
        }
        Letter::Answered { to, why, .. } if !phone => {
            let mut all = WAITING.lock().unwrap();
            if let Some(i) = all.iter().position(|(id, _)| *id == to) { let _ = all.swap_remove(i).1.send(why); }
        }
        _ => {}
    }
}

/// Shown only where the person switched that on, and only in Farder's own pop-up: the system's keep a history.
fn show(app: &tauri::AppHandle, from: &str, title: &str, text: &str, answer: Option<String>) {
    let prefs = crate::commands::notification_prefs();
    let pref = |k: &str| prefs.as_ref().and_then(|p| p.get(k)).cloned();
    if pref("phoneNotes").and_then(|v| v.as_bool()) != Some(true) { return; }
    if crate::commands::notification_popup_style() == "off" || crate::presence::availability::busy() { return; }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if crate::popup_place::desktop::now(app) == crate::popup_place::InGame::Nothing { return; }
    let mode = pref("popupContent").and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
    // The other device may be newer or somebody else's work: cut here as well.
    let (title, text) = words(&mode, &short(from, 60), &short(title, 120), &short(text, 1000));
    // As for every pop-up: no answering what does not say who it is from.
    let reply = answer.filter(|a| a.len() <= 64 && mode != "hidden" && pref("popupReply").and_then(|v| v.as_bool()) != Some(false))
        .map(|a| crate::notify_popup::ReplyTarget { server_id: format!("{ON_PHONE}{a}"), channel_id: 0 });
    if let Err(e) = crate::notify_popup::push(app, title, text, None, reply, None) { eprintln!("[phone-notes] no pop-up: {e}"); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(at: u64) -> Letter { Letter::Note { id: rand::random(), at, app: "Bank".into(), title: "Ann".into(), text: "secret words".into(), answer: None } }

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
        let l = Letter::Note { id: [9; 16], at: 1, app: short(&long, 60), title: short(&long, 120), text: short(&long, 1000), answer: Some("x".repeat(64)) };
        assert!(seal(&[1; 32], &l).unwrap().len() <= MAX_OWN_LETTER);
        let l = Letter::Answer { id: [9; 16], at: 1, to: "x".repeat(64), text: short(&long, MAX_ANSWER) };
        assert!(seal(&[1; 32], &l).unwrap().len() <= MAX_OWN_LETTER);
        // One of a phone that knows no answers.
        let old = br#"{"what":"Note","id":[0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0],"at":1,"app":"a","title":"b","text":"c"}"#;
        assert!(matches!(serde_json::from_slice(old), Ok(Letter::Note { answer: None, .. })));
        assert_eq!(short(" a\n\tb \u{202e}c ", 9), "a b c");
        assert_eq!(words("hidden", "Bank", "Ann", "x"), ("Your phone".into(), "New notification".into()));
        assert_eq!(words("sender", "Bank", "Ann", "x"), ("Bank on your phone".into(), "Ann".into()));
        assert_eq!(words("full", "Bank", "Ann", "x"), ("Ann (Bank, phone)".into(), "x".into()));
    }
}

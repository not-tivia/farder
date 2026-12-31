//! Signal in Farder. Signal has no website, so there is no page to show: Farder becomes a linked device of the person's
//! phone, the way Signal's own computer program is, and the chats open in Farder's own chat windows (`lib/connectors/signal.ts`).
//!
//! The Signal part is done by signal-cli (GPL-3, github.com/AsamK/signal-cli), a separate program that Farder downloads, checks
//! against a fixed fingerprint and talks to over its input and output (JSON-RPC, one line per message). It is not Signal's own.
//! Its keys lie in this account's Farder folder (`signal/account`); messages are kept in memory only.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

const KEY: &str = "signal";
const CHANGED: &str = "signal:changed";
/// Asks the main window to open the chat window of this chat.
const OPEN: &str = "signal:open";
const KEEP: usize = 200;
const MAX_CHATS: usize = 2000;
/// Quiet people beyond the newest this many are only found by the search, as with the other services.
const RECENT: usize = 5;

/// (address, SHA-256, size at most)
const ENGINE: [(&str, &str, u64); 2] = [
    ("https://github.com/AsamK/signal-cli/releases/download/v0.14.11/signal-cli-0.14.11.tar.gz", "8653c5eb2b6ca7ba7561a198142b5534b7aa082460e4080afa2968948d969c77", 130_684_494),
    #[cfg(not(target_os = "linux"))]
    ("https://github.com/adoptium/temurin25-binaries/releases/download/jdk-25.0.5.1%2B2/OpenJDK25U-jre_x64_windows_hotspot_25.0.5.1_2.zip", "3260a1b9899f30ac80d737daafc053042c525249f52d066101fbf81d78d73f25", 58_599_439),
    #[cfg(target_os = "linux")]
    ("https://github.com/adoptium/temurin25-binaries/releases/download/jdk-25.0.5.1%2B2/OpenJDK25U-jre_x64_linux_hotspot_25.0.5.1_2.tar.gz", "2edef9e4f81ec5ee426d023336d4cfbd7b4644e99884e7a73a6a867b70b17acf", 61_751_939),
];
/// signal-cli's arguments after its folder.
const REST: [&str; 7] = ["-o", "json", "jsonRpc", "--ignore-attachments", "--ignore-stories", "--ignore-avatars", "--ignore-stickers"];
const ENGINE_NAME: &str = "engine-0.14.11";

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
struct Saved {
    enabled: bool,
    /// Chat id and when something was last written there: the order of the list after a restart. No words, no names.
    recent: Vec<(String, u64)>,
}

#[derive(Serialize, Clone, Default, Debug, PartialEq)]
pub struct SignalState {
    pub enabled: bool,
    /// `off`, `getting` (the download), `starting`, `unlinked`, `linking` (`qr` waits to be scanned), `ready`, `trouble`.
    pub phase: &'static str,
    pub percent: u8,
    /// The square code, one string of 0 and 1 per row.
    pub qr: Option<Vec<String>>,
    pub number: Option<String>,
    pub error: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Line {
    pub id: u64,
    pub author: String,
    pub mine: bool,
    /// Unix seconds.
    pub time: u64,
    pub text: String,
    /// The sender's own time in milliseconds: how Signal names a message.
    #[serde(skip)]
    stamp: u64,
    #[serde(skip)]
    gone_after: u64,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Chat {
    /// The person's Signal id, or `g:` and the group's.
    pub id: String,
    pub title: String,
    pub messages: Vec<Line>,
    pub last: u64,
    pub read: u64,
    pub quiet: bool,
}

/// All chats, and what one message from Signal does to them. Knows nothing of windows or programs.
#[derive(Default)]
struct Book {
    chats: Vec<Chat>,
    next: u64,
    me: String,
}

#[derive(Debug, PartialEq)]
struct News { chat: String, line: u64, who: String, text: String }

fn text<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }

fn name_of(c: &Value) -> String {
    let two = |v: &Value| format!("{} {}", text(v, "givenName"), text(v, "familyName")).trim().to_string();
    for n in [text(c, "nickName").to_string(), text(c, "name").to_string(), two(c), two(&c["profile"]), text(c, "number").to_string()] {
        let n: String = n.chars().filter(|c| !c.is_control()).take(60).collect();
        if !n.trim().is_empty() { return n.trim().to_string(); }
    }
    "Somebody on Signal".into()
}

/// The words of a message, or what stands in for a picture and the like. None: nothing to show (a reaction, a typing sign).
fn words(d: &Value) -> Option<String> {
    if d["viewOnce"] == true { return Some("[a view-once picture: look on your phone]".into()); }
    let mut parts: Vec<String> = Vec::new();
    for a in d["attachments"].as_array().into_iter().flatten() {
        let kind = text(a, "contentType");
        parts.push(if a["isVoiceNote"] == true { "[voice message]".into() } else if kind.starts_with("image/") { "[picture]".into() } else if kind.starts_with("video/") { "[video]".into() }
            else { format!("[file {}]", text(a, "filename").chars().filter(|c| !c.is_control()).take(80).collect::<String>()) });
    }
    if d["sticker"].is_object() { parts.push("[sticker]".into()); }
    if d["pollCreate"].is_object() { parts.push("[poll]".into()); }
    if d["contacts"].as_array().is_some_and(|c| !c.is_empty()) { parts.push("[contact]".into()); }
    let said: String = text(d, "message").chars().take(8000).collect();
    if !said.trim().is_empty() { parts.push(said); }
    (!parts.is_empty()).then(|| parts.join(" "))
}

impl Book {
    fn chat(&mut self, id: &str, title: &str) -> &mut Chat {
        let at = match self.chats.iter().position(|c| c.id == id) {
            Some(i) => i,
            None => { self.chats.push(Chat { id: id.into(), title: title.into(), ..Default::default() }); self.chats.len() - 1 }
        };
        let c = &mut self.chats[at];
        if c.title.is_empty() { c.title = title.into(); }
        c
    }

    /// The person's contacts and groups. A chat that is already there only gets its name.
    fn know(&mut self, contacts: &Value, groups: &Value, recent: &[(String, u64)]) {
        let mut found: Vec<(String, String)> = Vec::new();
        for c in contacts.as_array().into_iter().flatten() {
            let id = if text(c, "uuid").is_empty() { text(c, "number") } else { text(c, "uuid") };
            if id.is_empty() || c["isBlocked"] == true || c["isHidden"] == true { continue; }
            found.push((id.into(), if id == self.me { "Note to Self".into() } else { name_of(c) }));
        }
        for g in groups.as_array().into_iter().flatten() {
            if g["isMember"] == false || g["isBlocked"] == true || text(g, "id").is_empty() { continue; }
            let n = text(g, "name");
            found.push((format!("g:{}", text(g, "id")), if n.is_empty() { "Group".into() } else { n.chars().filter(|c| !c.is_control()).take(60).collect() }));
        }
        for (id, name) in found.into_iter().take(MAX_CHATS) {
            let last = recent.iter().find(|r| r.0 == id).map_or(0, |r| r.1);
            let c = self.chat(&id, &name);
            c.title = name;
            c.last = c.last.max(last);
        }
        self.order();
    }

    fn order(&mut self) {
        self.chats.sort_by(|a, b| b.last.cmp(&a.last));
        for (i, c) in self.chats.iter_mut().enumerate() {
            let new = c.messages.iter().any(|m| !m.mine && m.id > c.read);
            c.quiet = !new && (i >= RECENT || c.last == 0);
        }
    }

    fn add(&mut self, chat: &str, title: &str, author: &str, mine: bool, stamp: u64, text: String, expires: u64, now: u64) -> Option<u64> {
        let id = { self.next += 1; self.next };
        let c = self.chat(chat, title);
        if c.messages.iter().any(|m| m.stamp == stamp && m.mine == mine && m.author == author) { return None; }
        c.messages.push(Line { id, author: author.into(), mine, time: stamp / 1000, text, stamp, gone_after: if expires > 0 { now + expires } else { 0 } });
        let extra = c.messages.len().saturating_sub(KEEP);
        c.messages.drain(..extra);
        c.last = c.last.max(stamp / 1000);
        // Answered, here or on the phone: what came before has been read.
        if mine { c.read = id; }
        self.order();
        Some(id)
    }

    /// Disappearing messages: at the latest their time after they came.
    fn forget(&mut self, now: u64) -> bool {
        let mut any = false;
        for c in &mut self.chats { let n = c.messages.len(); c.messages.retain(|m| m.gone_after == 0 || m.gone_after > now); any |= c.messages.len() != n; }
        any
    }

    /// One envelope. Says whether anything changed, and who wrote, if it was somebody else.
    fn take(&mut self, e: &Value, now: u64) -> (bool, Option<News>) {
        let from = if text(e, "sourceUuid").is_empty() { text(e, "sourceNumber") } else { text(e, "sourceUuid") };
        if from.is_empty() { return (false, None); }
        let sent = &e["syncMessage"]["sentMessage"];
        let mine = sent.is_object();
        if !mine && from == self.me { return (false, None); }
        let who = if mine { "You".to_string() } else {
            let known = self.chats.iter().find(|c| c.id == from).map(|c| c.title.clone()).filter(|t| !t.is_empty());
            known.unwrap_or_else(|| name_of(&json!({ "name": e["sourceName"], "number": e["sourceNumber"] })))
        };
        let body = if mine { sent } else { &e["dataMessage"] };
        let edit = if body["editMessage"].is_object() { &body["editMessage"] } else { &e["editMessage"] };
        let d = if edit.is_object() { &edit["dataMessage"] } else { body };
        let group = text(&d["groupInfo"], "groupId");
        let (chat, title) = if !group.is_empty() {
            let n = text(&d["groupInfo"], "groupName");
            (format!("g:{group}"), if n.is_empty() { "Group".to_string() } else { n.to_string() })
        } else if mine {
            let to = if text(sent, "destinationUuid").is_empty() { text(sent, "destinationNumber") } else { text(sent, "destinationUuid") };
            (to.to_string(), if to == self.me { "Note to Self".into() } else { text(sent, "destinationNumber").to_string() })
        } else { (from.to_string(), who.clone()) };
        if e["callMessage"]["offerMessage"].is_object() {
            let t = "[is calling you: answer on your phone]".to_string();
            let line = self.add(from, &who, &who, false, e["timestamp"].as_u64().unwrap_or(0), t.clone(), 0, now);
            return (line.is_some(), line.map(|line| News { chat: from.into(), line, who, text: t }));
        }
        if !d.is_object() || chat.is_empty() { return (false, None); }
        // Only the writer may change or take back a message: the same author, by its time.
        let own = |m: &&mut Line, stamp: u64| m.stamp == stamp && m.mine == mine && (mine || m.author == who);
        if edit.is_object() {
            let at = edit["targetSentTimestamp"].as_u64().unwrap_or(0);
            let Some(new) = words(d) else { return (false, None) };
            let hit = self.chats.iter_mut().find(|c| c.id == chat).and_then(|c| c.messages.iter_mut().find(|m| own(m, at)));
            return match hit { Some(m) => { m.text = format!("{new} (edited)"); (true, None) } None => (false, None) };
        }
        if let Some(at) = d["remoteDelete"]["targetTimestamp"].as_u64().or(d["remoteDelete"]["timestamp"].as_u64()) {
            let hit = self.chats.iter_mut().find(|c| c.id == chat).and_then(|c| c.messages.iter_mut().find(|m| own(m, at)));
            return match hit { Some(m) => { m.text = "[deleted]".into(); (true, None) } None => (false, None) };
        }
        let Some(said) = words(d) else { return (false, None) };
        let stamp = d["timestamp"].as_u64().or(e["timestamp"].as_u64()).unwrap_or(0);
        let line = self.add(&chat, &title, &who, mine, stamp, said.clone(), d["expiresInSeconds"].as_u64().unwrap_or(0), now);
        let shown = if group.is_empty() { who } else { format!("{who} in {}", self.chat(&chat, &title).title) };
        (line.is_some(), line.filter(|_| !mine).map(|line| News { chat, line, who: shown, text: said }))
    }
}

struct Live {
    state: Mutex<SignalState>,
    book: Mutex<Book>,
    /// To the running program; none while it does not run.
    say: Mutex<Option<mpsc::UnboundedSender<String>>>,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>,
    /// The newest code on screen: an older one that runs out must not take it away.
    code: Mutex<String>,
    running: AtomicBool,
    /// Ends the program that runs now; it starts again if Signal is still switched on.
    stop: tokio::sync::Notify,
}
static LIVE: std::sync::LazyLock<Live> = std::sync::LazyLock::new(|| Live {
    state: Default::default(), book: Default::default(), say: Default::default(), waiting: Default::default(), code: Default::default(), running: AtomicBool::new(false), stop: tokio::sync::Notify::new(),
});

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }
fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
fn dir() -> PathBuf { crate::commands::farder_data_dir().join("signal") }
fn saved() -> Saved { crate::commands::settings_get(KEY).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default() }
fn save(f: impl FnOnce(&mut Saved)) -> Result<(), String> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = held(&ONE);
    let mut s = saved();
    f(&mut s);
    crate::commands::settings_set(KEY, serde_json::to_value(s).map_err(|e| e.to_string())?)
}

fn told(app: &AppHandle) { let _ = app.emit_to(tauri::EventTarget::webview_window("main"), CHANGED, ()); }

fn phase(app: &AppHandle, p: &'static str, f: impl FnOnce(&mut SignalState)) {
    { let mut s = held(&LIVE.state); s.phase = p; s.qr = None; s.error = None; f(&mut s); }
    told(app);
}

fn trouble(app: &AppHandle, e: String) { eprintln!("[signal] {e}"); phase(app, "trouble", |s| s.error = Some(e)); }

/// Self-test: a stand-in for signal-cli on this computer, run by node. Never in a released app.
fn stand_in() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if crate::test_window::on() { return std::env::var_os("FARDER_TEST_SIGNAL").map(PathBuf::from); }
    None
}

fn find(dir: &Path, start: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(start)))
}

/// The program and what comes before signal-cli's own arguments. None: not downloaded yet.
fn engine() -> Option<(PathBuf, Vec<String>)> {
    if let Some(js) = stand_in() { return Some(("node".into(), vec![js.to_string_lossy().into_owned()])); }
    let e = dir().join(ENGINE_NAME);
    let java = find(&e, "jdk-")?.join("bin").join(if cfg!(windows) { "java.exe" } else { "java" });
    let lib = find(&e, "signal-cli-")?.join("lib").join("*");
    java.exists().then(|| (java, ["-Xmx256m", "-XX:+UseSerialGC", "-XX:TieredStopAtLevel=1", "--enable-native-access=ALL-UNNAMED", "-Dfile.encoding=UTF-8", "-Dstdin.encoding=UTF-8", "-Dstdout.encoding=UTF-8", "-cp"]
        .into_iter().map(String::from).chain([lib.to_string_lossy().into_owned(), "org.asamk.signal.Main".into()]).collect()))
}

/// Download, check and unpack. `tell` hears how far it is and says whether to go on. Everything happens in a folder of its own that gets its real name only at the end.
#[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
async fn get_engine(tell: impl Fn(u8) -> bool) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let half = dir().join("getting");
    let _ = std::fs::remove_dir_all(&half);
    std::fs::create_dir_all(half.join("out")).map_err(|e| e.to_string())?;
    let all: u64 = ENGINE.iter().map(|e| e.2).sum();
    let mut done = 0u64;
    let net = reqwest::Client::builder().connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
    for (i, (from, print, most)) in ENGINE.iter().enumerate() {
        let to = half.join(format!("{i}.pack"));
        let mut r = net.get(*from).send().await.and_then(|r| r.error_for_status()).map_err(|e| format!("The download did not work: {e}"))?;
        let mut f = std::fs::File::create(&to).map_err(|e| e.to_string())?;
        let (mut hash, mut size) = (Sha256::new(), 0u64);
        while let Some(b) = r.chunk().await.map_err(|e| format!("The download broke off: {e}"))? {
            size += b.len() as u64;
            if size > *most { return Err("The download is not the file it should be.".into()); }
            hash.update(&b);
            f.write_all(&b).map_err(|e| format!("Could not save the download: {e}"))?;
            let p = ((done + size) * 100 / all) as u8;
            if !tell(p) { return Err("Stopped.".into()); }
        }
        done += size;
        drop(f);
        if hash.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>() != *print { return Err("The download is not the file it should be.".into()); }
        let (out, half) = (half.join("out"), half.clone());
        tauri::async_runtime::spawn_blocking(move || {
            // The computer's own unpacker, on Windows by its full path. It reads both kinds.
            #[cfg(windows)]
            let mut tar = std::process::Command::new(PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("System32").join("tar.exe"));
            #[cfg(windows)]
            std::os::windows::process::CommandExt::creation_flags(&mut tar, 0x0800_0000);
            #[cfg(not(windows))]
            let mut tar = std::process::Command::new("tar");
            let r = tar.arg("-xf").arg(&to).arg("-C").arg(&out).current_dir(&half).output().map_err(|e| e.to_string())?;
            let _ = std::fs::remove_file(&to);
            if r.status.success() { Ok(()) } else { Err(format!("Could not unpack it: {}", String::from_utf8_lossy(&r.stderr))) }
        }).await.map_err(|e| e.to_string())??;
    }
    let _ = std::fs::remove_dir_all(dir().join(ENGINE_NAME));
    std::fs::rename(half.join("out"), dir().join(ENGINE_NAME)).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&half);
    Ok(())
}

#[cfg(not(all(any(windows, target_os = "linux"), target_arch = "x86_64")))]
async fn get_engine(_tell: impl Fn(u8) -> bool) -> Result<(), String> {
    let _ = ENGINE;
    Err("Signal in Farder does not work on this computer yet.".into())
}

/// A question to the program. `wait`: how long an answer may take.
async fn ask(method: &str, params: Value, wait: u64) -> Result<Value, String> {
    static NUMBER: AtomicU64 = AtomicU64::new(1);
    let id = NUMBER.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    held(&LIVE.waiting).insert(id, tx);
    let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
    let sent = held(&LIVE.say).as_ref().is_some_and(|s| s.send(line).is_ok());
    let got = if sent { tokio::time::timeout(Duration::from_secs(wait), rx).await } else { Ok(Ok(Err("Signal is not running.".into()))) };
    held(&LIVE.waiting).remove(&id);
    match got { Ok(Ok(r)) => r, Ok(Err(_)) => Err("Signal stopped.".into()), Err(_) => Err("Signal did not answer in time.".into()) }
}

fn heard(app: &AppHandle, line: &str) {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    if let Some(id) = v["id"].as_u64() {
        let Some(tx) = held(&LIVE.waiting).remove(&id) else { return };
        let e = &v["error"];
        let _ = tx.send(if e.is_object() { Err(text(e, "message").to_string()) } else { Ok(v["result"].clone()) });
        return;
    }
    if text(&v, "method") != "receive" { return; }
    let p = if v["params"]["result"].is_object() { &v["params"]["result"] } else { &v["params"] };
    if text(&p["envelope"]["syncMessage"], "type") == "CONTACTS_SYNC" {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { let n = held(&LIVE.state).number.clone(); if let Some(n) = n { learn(&app, &n).await; } });
        return;
    }
    let (changed, news) = held(&LIVE.book).take(&p["envelope"], now());
    if !changed { return; }
    remember();
    told(app);
    if let Some(n) = news {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            // An open chat window says within a moment that the line is on screen: then there is nothing to tell.
            tokio::time::sleep(Duration::from_millis(1200)).await;
            if held(&LIVE.book).chats.iter().any(|c| c.id == n.chat && c.read >= n.line) { return; }
            card(&app, &n);
        });
    }
}

fn card(app: &AppHandle, n: &News) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let (t, b) = crate::web_chats::card_text("Signal", &crate::commands::notification_popup_content(), &n.who, &n.text);
        let web = crate::notify_popup::WebTarget { service: KEY.into(), person: Some(n.chat.clone()) };
        if let Err(e) = crate::commands::deliver_notification(app, t, b, None, None, Some(web)) { eprintln!("[signal] no pop-up: {e}"); }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = (app, n);
}

/// The order of the list for the next start.
fn remember() {
    let new: Vec<(String, u64)> = held(&LIVE.book).chats.iter().filter(|c| c.last > 0).take(100).map(|c| (c.id.clone(), c.last)).collect();
    if saved().recent != new { if let Err(e) = save(|s| s.recent = new) { eprintln!("[signal] could not save the order: {e}"); } }
}

async fn learn(app: &AppHandle, account: &str) {
    let contacts = ask("listContacts", json!({ "account": account }), 60).await;
    let groups = ask("listGroups", json!({ "account": account }), 60).await;
    match (&contacts, &groups) { (Err(e), _) | (_, Err(e)) => eprintln!("[signal] could not read the contacts or groups: {e}"), _ => {} }
    held(&LIVE.book).know(&contacts.unwrap_or_default(), &groups.unwrap_or_default(), &saved().recent);
    told(app);
}

/// Is somebody linked? Then their chats; otherwise wait for `signal_link`.
async fn settle(app: &AppHandle) {
    match ask("listAccounts", json!({}), 60).await {
        Err(e) => trouble(app, e),
        Ok(v) => match v.as_array().and_then(|a| a.first()) {
            None => phase(app, "unlinked", |s| s.number = None),
            Some(a) => {
                let n = text(a, "number").to_string();
                { let mut b = held(&LIVE.book); b.me = text(a, "aci").to_string(); }
                phase(app, "ready", |s| s.number = Some(n.clone()));
                learn(app, &n).await;
            }
        },
    }
}

/// Keeps the program running for as long as Signal is switched on. One at most.
fn run(app: &AppHandle) {
    if !saved().enabled || LIVE.running.swap(true, Ordering::AcqRel) { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut wait = 5;
        while saved().enabled {
            if engine().is_none() {
                phase(&app, "getting", |s| s.percent = 0);
                if let Err(e) = get_engine(|p| {
                    if held(&LIVE.state).percent != p { phase(&app, "getting", |s| s.percent = p); }
                    saved().enabled
                }).await {
                    let _ = std::fs::remove_dir_all(dir().join("getting"));
                    trouble(&app, e);
                    break;
                }
                continue;
            }
            phase(&app, "starting", |_| {});
            let began = std::time::Instant::now();
            if let Err(e) = once(&app).await { trouble(&app, e); }
            *held(&LIVE.say) = None;
            held(&LIVE.waiting).clear();
            if !saved().enabled { break; }
            if began.elapsed().as_secs() > 60 { wait = 5; }
            tokio::select! { _ = tokio::time::sleep(Duration::from_secs(wait)) => {} _ = LIVE.stop.notified() => {} }
            wait = (wait * 2).min(300);
        }
        LIVE.running.store(false, Ordering::Release);
        if !saved().enabled {
            *held(&LIVE.book) = Book::default();
            phase(&app, "off", |s| s.number = None);
        }
    });
}

/// The program, from its start to its end.
async fn once(app: &AppHandle) -> Result<(), String> {
    let (program, mut args) = engine().ok_or("Signal's helper program is missing.")?;
    let account = dir().join("account");
    std::fs::create_dir_all(&account).map_err(|e| e.to_string())?;
    args.extend(["--config".into(), account.to_string_lossy().into_owned()]);
    args.extend(REST.map(String::from));
    let mut c = tokio::process::Command::new(program);
    c.args(args).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    let mut child = c.spawn().map_err(|e| format!("Signal's helper program did not start: {e}"))?;
    let (mut to, from, err) = (child.stdin.take().ok_or("no input")?, child.stdout.take().ok_or("no output")?, child.stderr.take().ok_or("no output")?);
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    *held(&LIVE.say) = Some(tx);
    // Its own log may hold names and numbers: only what kind of trouble it was is kept.
    let quiet = tauri::async_runtime::spawn(async move { let mut l = BufReader::new(err).lines(); let mut last = String::new(); while let Ok(Some(s)) = l.next_line().await { if s.contains("ERROR") || s.contains("Exception") { last = s; } } last });
    let start = tauri::async_runtime::spawn({ let app = app.clone(); async move { settle(&app).await } });
    let mut lines = BufReader::new(from).lines();
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    let end = loop {
        tokio::select! {
            l = lines.next_line() => match l { Ok(Some(l)) => heard(app, &l), _ => break Err("Signal's helper program ended.".to_string()) },
            Some(q) = rx.recv() => if to.write_all(format!("{q}\n").as_bytes()).await.is_err() || to.flush().await.is_err() { break Err("Signal's helper program ended.".to_string()) },
            _ = tick.tick() => if held(&LIVE.book).forget(now()) { told(app) },
            _ = LIVE.stop.notified() => break Ok(()),
        }
    };
    start.abort();
    // Closing its input ends it in good order; it gets a moment for that.
    drop(to);
    if tokio::time::timeout(Duration::from_secs(5), child.wait()).await.is_err() { let _ = child.kill().await; }
    if end.is_err() { if let Ok(Ok(l)) = tokio::time::timeout(Duration::from_secs(1), quiet).await { if l.contains("NotRegistered") || l.contains("AuthorizationFailed") { return Err("Signal does not accept this link any more. Unlink it and link again.".into()); } } }
    end
}

pub fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { tokio::time::sleep(Duration::from_secs(6)).await; run(&app); });
}

/// A click on a pop-up.
pub fn open(app: &AppHandle, chat: Option<String>) { let _ = app.emit_to(tauri::EventTarget::webview_window("main"), OPEN, chat); }

#[tauri::command]
pub fn signal_state() -> SignalState {
    let mut s = held(&LIVE.state).clone();
    s.enabled = saved().enabled;
    if s.phase.is_empty() { s.phase = if s.enabled { "starting" } else { "off" }; }
    s
}

#[tauri::command]
pub fn signal_chats() -> Vec<Chat> { held(&LIVE.book).chats.clone() }

#[tauri::command]
pub fn signal_set_enabled(app: AppHandle, enabled: bool) -> Result<(), String> {
    save(|s| s.enabled = enabled)?;
    if enabled { run(&app); } else { LIVE.stop.notify_waiters(); }
    told(&app);
    Ok(())
}

/// Show the square code, and wait (in the background) until the phone has scanned it.
#[tauri::command]
pub async fn signal_link(app: AppHandle) -> Result<(), String> {
    if !matches!(held(&LIVE.state).phase, "unlinked" | "linking") { return Err("Not possible right now.".into()); }
    let got = ask("startLink", json!({}), 30).await?;
    let uri = text(&got, "deviceLinkUri").to_string();
    if !uri.starts_with("sgnl://linkdevice?") { return Err("Signal gave no code to scan.".into()); }
    let qr = crate::account_backup::qr(&uri)?;
    *held(&LIVE.code) = uri.clone();
    phase(&app, "linking", |s| s.qr = Some(qr));
    tauri::async_runtime::spawn(async move {
        match ask("finishLink", json!({ "deviceLinkUri": &uri, "deviceName": "Farder" }), 600).await {
            // From the start again: only then does it receive for the new account.
            Ok(_) => { phase(&app, "starting", |_| {}); LIVE.stop.notify_waiters(); tokio::time::sleep(Duration::from_secs(1)).await; LIVE.stop.notify_waiters(); }
            Err(e) => {
                if held(&LIVE.state).phase != "linking" || *held(&LIVE.code) != uri { return; }
                eprintln!("[signal] not linked: {e}");
                phase(&app, "unlinked", |s| s.error = Some("The code was not scanned in time, or your phone said no. Try again.".into()));
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn signal_send(app: AppHandle, chat: String, message: String) -> Result<(), String> {
    let (account, me) = (held(&LIVE.state).number.clone().ok_or("Signal is not linked.")?, held(&LIVE.book).me.clone());
    let title = held(&LIVE.book).chats.iter().find(|c| c.id == chat).map(|c| c.title.clone()).ok_or("That chat is not there any more.")?;
    let mut p = json!({ "account": account, "message": message });
    if let Some(g) = chat.strip_prefix("g:") { p["groupId"] = json!([g]); } else if chat == me { p["noteToSelf"] = json!(true); } else { p["recipient"] = json!([chat]); }
    let r = ask("send", p, 60).await.map_err(|e| if e.contains("untrusted") { "Not sent: their safety number changed, maybe a new phone. Check it in Signal on your phone.".to_string() } else { format!("Not sent: {e}") })?;
    held(&LIVE.book).add(&chat, &title, "You", true, r["timestamp"].as_u64().unwrap_or(now() * 1000), message, 0, now());
    remember();
    told(&app);
    Ok(())
}

/// The person has this chat on screen up to this line. The phone and the other person are not told.
#[tauri::command]
pub fn signal_read(app: AppHandle, chat: String, line: u64) {
    { let mut b = held(&LIVE.book); if let Some(c) = b.chats.iter_mut().find(|c| c.id == chat) { c.read = c.read.max(line); } b.order(); }
    told(&app);
}

/// Forget the link: the keys on this computer go. The phone still lists the device until it is removed there.
#[tauri::command]
pub async fn signal_unlink(app: AppHandle) -> Result<(), String> {
    save(|s| { s.enabled = false; s.recent.clear(); })?;
    LIVE.stop.notify_waiters();
    for _ in 0..60 { if !LIVE.running.load(Ordering::Acquire) { break; } LIVE.stop.notify_waiters(); tokio::time::sleep(Duration::from_millis(200)).await; }
    let account = dir().join("account");
    if account.exists() { std::fs::remove_dir_all(&account).map_err(|e| format!("Could not delete Signal's keys from this computer: {e}"))?; }
    told(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const ANN: &str = "aaaaaaaa-0000-4000-8000-000000000001";
    const ME: &str = "eeeeeeee-0000-4000-8000-000000000009";

    fn book() -> Book {
        let mut b = Book { me: ME.into(), ..Default::default() };
        b.know(&json!([{ "uuid": ANN, "name": "", "profile": { "givenName": "Ann", "familyName": "S" } }, { "uuid": ME, "name": "x" }, { "uuid": "b", "name": "Blocked", "isBlocked": true }, { "number": "+49123", "name": null }]),
            &json!([{ "id": "G1==", "name": "Hikers", "isMember": true }, { "id": "G2==", "name": "Old", "isMember": false }]), &[(ANN.into(), 5)]);
        b
    }
    fn from(who: &str, stamp: u64, d: Value) -> Value {
        let mut d = d;
        d["timestamp"] = json!(stamp);
        json!({ "sourceUuid": who, "sourceNumber": "+1", "sourceName": "Ann S", "timestamp": stamp, "dataMessage": d })
    }

    #[test]
    fn people_and_groups_by_name_the_last_one_first() {
        let b = book();
        assert_eq!(b.chats.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Ann S", "Note to Self", "+49123", "Hikers"]);
        assert_eq!(b.chats.iter().map(|c| c.quiet).collect::<Vec<_>>(), [false, true, true, true], "only who was written with stands in the list");
    }

    #[test]
    fn a_message_an_edit_and_a_deletion() {
        let mut b = book();
        let (changed, news) = b.take(&from(ANN, 7000, json!({ "message": "hi" })), 7);
        assert_eq!((changed, news), (true, Some(News { chat: ANN.into(), line: 1, who: "Ann S".into(), text: "hi".into() })));
        assert_eq!(b.take(&from(ANN, 7000, json!({ "message": "hi" })), 7), (false, None), "the same one again");
        assert!(b.take(&from(ANN, 7001, json!({ "reaction": { "emoji": "x" } })), 7) == (false, None));
        let edit = json!({ "sourceUuid": ANN, "sourceName": "Ann S", "timestamp": 8000, "editMessage": { "targetSentTimestamp": 7000, "dataMessage": { "timestamp": 8000, "message": "ho" } } });
        assert_eq!(b.take(&edit, 8), (true, None));
        assert_eq!(b.chats[0].messages[0].text, "ho (edited)");
        // Somebody else cannot take it back.
        b.take(&from("bbbb", 1, json!({ "message": "x" })), 8);
        assert_eq!(b.take(&from("bbbb", 9000, json!({ "remoteDelete": { "targetTimestamp": 7000 } })), 9), (false, None));
        assert_eq!(b.take(&from(ANN, 9000, json!({ "remoteDelete": { "timestamp": 7000 } })), 9), (true, None));
        assert_eq!(b.chats.iter().find(|c| c.id == ANN).unwrap().messages[0].text, "[deleted]");
    }

    #[test]
    fn groups_own_messages_from_the_phone_and_pictures() {
        let mut b = book();
        let n = b.take(&from(ANN, 7000, json!({ "message": "up?", "groupInfo": { "groupId": "G1==", "groupName": "Hikers" } })), 7).1.unwrap();
        assert_eq!((n.chat.as_str(), n.who.as_str()), ("g:G1==", "Ann S in Hikers"));
        assert_eq!(b.chats[0].title, "Hikers", "newest first");
        let phone = json!({ "sourceUuid": ME, "timestamp": 9000, "syncMessage": { "sentMessage": { "destinationUuid": ANN, "destinationNumber": "+1", "timestamp": 9000, "message": "from my phone" } } });
        assert_eq!(b.take(&phone, 9), (true, None), "nothing to tell about one's own");
        let c = &b.chats[0];
        assert!(c.id == ANN && c.messages[0].mine && c.messages[0].author == "You");
        let p = b.take(&from(ANN, 9500, json!({ "message": "look", "attachments": [{ "contentType": "image/jpeg" }, { "contentType": "application/pdf", "filename": "a.pdf" }] })), 9).1.unwrap();
        assert_eq!(p.text, "[picture] [file a.pdf] look");
        let call = json!({ "sourceUuid": ANN, "timestamp": 9600, "callMessage": { "offerMessage": { "id": 1 } } });
        assert!(b.take(&call, 9).1.unwrap().text.contains("calling"));
        for nothing in [json!({}), json!({ "sourceUuid": ANN, "typingMessage": {} }), json!({ "sourceUuid": ANN, "receiptMessage": {} }), json!(null)] { assert_eq!(b.take(&nothing, 9), (false, None)); }
    }

    #[test]
    fn disappearing_messages_disappear_and_read_ones_are_quiet() {
        let mut b = book();
        b.take(&from(ANN, 7000, json!({ "message": "psst", "expiresInSeconds": 30 })), 100);
        assert!(!b.forget(129) && b.forget(130) && b.chats[0].messages.is_empty());
        for i in 0..8 { b.take(&from(&format!("p{i}"), 10_000 + i * 1000, json!({ "message": "x" })), 9); }
        assert!(b.chats.iter().take(8).all(|c| !c.quiet), "something new is always shown");
        for c in &mut b.chats { c.read = 1000; }
        b.order();
        assert_eq!(b.chats.iter().filter(|c| !c.quiet).count(), RECENT);
        for i in 0..KEEP as u64 + 50 { b.take(&from(ANN, 50_000 + i, json!({ "message": "x" })), 9); }
        assert_eq!(b.chats[0].messages.len(), KEEP);
    }

    /// The real program from the real address: 190 MB, so only when asked for. Nobody is linked.
    /// `cargo test --lib signal::tests::the_real_helper -- --ignored`, with FARDER_DATA at an empty folder.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    #[ignore]
    fn the_real_helper_downloads_starts_and_gives_a_code_to_scan() {
        assert!(std::env::var_os("FARDER_DATA").is_some());
        tauri::async_runtime::block_on(async {
            if engine().is_none() { get_engine(|_| true).await.unwrap(); }
            let (program, args) = engine().expect("the program is where it should be");
            let account = dir().join("account");
            std::fs::create_dir_all(&account).unwrap();
            let mut c = tokio::process::Command::new(program);
            #[cfg(windows)]
            c.creation_flags(0x0800_0000);
            let mut c = c.args(args).arg("--config").arg(&account).args(REST)
                .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true).spawn().unwrap();
            let mut to = c.stdin.take().unwrap();
            to.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"listAccounts\",\"params\":{}}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"startLink\",\"params\":{}}\n").await.unwrap();
            let mut lines = BufReader::new(c.stdout.take().unwrap()).lines();
            let (mut nobody, mut code) = (false, false);
            while !(nobody && code) {
                let l = tokio::time::timeout(Duration::from_secs(60), lines.next_line()).await.unwrap().unwrap().expect("it goes on");
                let v: Value = serde_json::from_str(&l).unwrap();
                if v["id"] == 1 { nobody = v["result"] == json!([]); assert!(nobody, "{v}"); }
                if v["id"] == 2 { code = crate::account_backup::qr(text(&v["result"], "deviceLinkUri")).is_ok() && text(&v["result"], "deviceLinkUri").starts_with("sgnl://linkdevice?"); assert!(code); }
            }
            drop(to);
            assert!(tokio::time::timeout(Duration::from_secs(20), c.wait()).await.unwrap().unwrap().success(), "it ends by itself when Farder does");
        });
    }

    #[test]
    fn the_download_is_fixed() {
        for (from, print, _) in ENGINE { assert!(from.starts_with("https://github.com/") && print.len() == 64); }
    }
}

//! Keys that work while a game is in front: hold to talk, mute, deafen.
//!
//! Only during a call, and only the keys the person chose: a hundred times a second Windows is asked "is this
//! one down now?". No keyboard hook, nothing inside the game, no other key is ever looked at, and the key still reaches
//! the game. Every failure of that question reads as "not down", so a failure closes the microphone.
//! See docs/modules/voice-keys.md.

use super::VoiceController;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// The microphone stays open this long after the key is let go, or the end of the last word is cut off.
const TAIL: Duration = Duration::from_millis(200);
const EVERY: Duration = Duration::from_millis(10);
/// Questions about the window in front are rarer; this many times in a row before anything is said about it.
const LOOK_EVERY: Duration = Duration::from_secs(1);
const LOOKS: u32 = 4;

/// Do the keys work while another program is in front? Elsewhere the talk key is only heard in Farder's own window. On Linux that
/// depends on the desktop: Wayland does not tell a program about keys that are pressed in another one.
pub fn everywhere() -> bool {
    #[cfg(target_os = "linux")]
    { crate::x11::real() }
    #[cfg(not(target_os = "linux"))]
    { cfg!(windows) }
}

/// The chosen keys: `KeyboardEvent.code` names, or `Mouse3` to `Mouse5`, with `Ctrl+`, `Shift+`, `Alt+` before them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Keys {
    pub talk: Option<String>,
    pub mute: Option<String>,
    pub deafen: Option<String>,
}

static KEYS: LazyLock<Mutex<Keys>> = LazyLock::new(Default::default);
/// The windows in which the talk button is held down (or, outside Windows, the key).
static BUTTON: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
/// Farder's own windows with the cursor in a text box: there a letter is a letter.
static TYPING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

pub fn set(keys: Keys) { *KEYS.lock().unwrap() = keys; }
fn put(set: &Mutex<HashSet<String>>, window: &str, on: bool) {
    let mut s = set.lock().unwrap();
    if on { s.insert(window.to_string()); } else { s.remove(window); }
}
pub fn hold_button(window: &str, on: bool) { put(&BUTTON, window, on); }
pub fn typing(window: &str, on: bool) { put(&TYPING, window, on); }
/// This window is gone; nothing is held or typed in it any more.
pub fn window_gone(window: &str) { put(&BUTTON, window, false); put(&TYPING, window, false); }

const MODS: [(&str, u8, i32); 3] = [("Ctrl", 1, 0x11), ("Shift", 2, 0x10), ("Alt", 4, 0x12)];

fn parse(binding: &str) -> Option<(u8, &str)> {
    let mut parts: Vec<&str> = binding.split('+').collect();
    let key = parts.pop()?;
    let mut mods = 0;
    for p in parts { mods |= MODS.iter().find(|m| m.0 == p)?.1; }
    known(key).then_some((mods, key))
}

pub fn valid(binding: &str) -> bool { parse(binding).is_some() }

/// Keys whose meaning does not depend on the keyboard's language.
fn fixed(key: &str) -> Option<i32> {
    let n = |s: &str| s.parse::<i32>().ok().filter(|n| n.to_string() == s);
    if let Some(n) = key.strip_prefix("Numpad").and_then(n).filter(|n| *n <= 9) { return Some(0x60 + n); }
    if let Some(n) = key.strip_prefix('F').and_then(n).filter(|n| (1..=24).contains(n)) { return Some(0x6F + n); }
    Some(match key {
        "Mouse3" => 0x04, "Mouse4" => 0x05, "Mouse5" => 0x06,
        "Backspace" => 0x08, "Tab" => 0x09, "Enter" => 0x0D, "Pause" => 0x13, "CapsLock" => 0x14, "Space" => 0x20,
        "PageUp" => 0x21, "PageDown" => 0x22, "End" => 0x23, "Home" => 0x24,
        "ArrowLeft" => 0x25, "ArrowUp" => 0x26, "ArrowRight" => 0x27, "ArrowDown" => 0x28,
        "Insert" => 0x2D, "Delete" => 0x2E, "NumLock" => 0x90, "ScrollLock" => 0x91,
        "NumpadMultiply" => 0x6A, "NumpadAdd" => 0x6B, "NumpadSubtract" => 0x6D, "NumpadDecimal" => 0x6E, "NumpadDivide" => 0x6F,
        "ShiftLeft" => 0xA0, "ShiftRight" => 0xA1, "ControlLeft" => 0xA2, "ControlRight" => 0xA3, "AltLeft" => 0xA4, "AltRight" => 0xA5,
        _ => return None,
    })
}

/// Keys that write something, by their place on the keyboard. Which key code that is depends on the language.
fn place(key: &str) -> Option<u32> {
    const ROWS: [(&str, u32); 4] = [("1234567890", 0x02), ("QWERTYUIOP", 0x10), ("ASDFGHJKL", 0x1E), ("ZXCVBNM", 0x2C)];
    if let Some(c) = key.strip_prefix("Key").or(key.strip_prefix("Digit")).filter(|c| c.len() == 1) {
        let want_digit = key.starts_with('D');
        return ROWS.iter().enumerate().find_map(|(i, (row, first))| row.find(c).filter(|_| (i == 0) == want_digit).map(|n| first + n as u32));
    }
    Some(match key {
        "Minus" => 0x0C, "Equal" => 0x0D, "BracketLeft" => 0x1A, "BracketRight" => 0x1B, "Semicolon" => 0x27, "Quote" => 0x28,
        "Backquote" => 0x29, "Backslash" => 0x2B, "Comma" => 0x33, "Period" => 0x34, "Slash" => 0x35, "IntlBackslash" => 0x56,
        _ => return None,
    })
}

/// The number the Linux kernel gives a key; for keys that write it is their place.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn kernel_code(key: &str) -> Option<u8> {
    let n = |s: &str| s.parse::<u8>().ok();
    if let Some(n) = key.strip_prefix("Numpad").and_then(n).filter(|n| *n <= 9) { return Some([82, 79, 80, 81, 75, 76, 77, 71, 72, 73][n as usize]); }
    if let Some(n) = key.strip_prefix('F').and_then(n) { return match n { 1..=10 => Some(58 + n), 11 | 12 => Some(76 + n), 13..=24 => Some(170 + n), _ => None }; }
    Some(match key {
        "Backspace" => 14, "Tab" => 15, "Enter" => 28, "Pause" => 119, "CapsLock" => 58, "Space" => 57,
        "PageUp" => 104, "PageDown" => 109, "End" => 107, "Home" => 102,
        "ArrowLeft" => 105, "ArrowUp" => 103, "ArrowRight" => 106, "ArrowDown" => 108,
        "Insert" => 110, "Delete" => 111, "NumLock" => 69, "ScrollLock" => 70,
        "NumpadMultiply" => 55, "NumpadAdd" => 78, "NumpadSubtract" => 74, "NumpadDecimal" => 83, "NumpadDivide" => 98,
        "ShiftLeft" => 42, "ShiftRight" => 54, "ControlLeft" => 29, "ControlRight" => 97, "AltLeft" => 56, "AltRight" => 100,
        _ => return place(key).map(|p| p as u8),
    })
}

fn known(key: &str) -> bool { fixed(key).is_some() || place(key).is_some() }

/// Would this write (or erase) something in a text box?
fn writes(mods: u8, key: &str) -> bool {
    mods & 0b101 == 0 && (place(key).is_some() || key.starts_with("Numpad") || ["Space", "Enter", "Backspace", "Delete", "Tab"].contains(&key))
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Held { talk: bool, mute: bool, deafen: bool }

impl Held {
    fn now(keys: &Keys, typing: bool, down: &dyn Fn(&str) -> bool) -> Self {
        let one = |b: &Option<String>| b.as_deref().and_then(parse).is_some_and(|(mods, key)| {
            !(typing && writes(mods, key)) && down(key) && MODS.iter().all(|m| mods & m.1 == 0 || down(m.0))
        });
        Held { talk: one(&keys.talk), mute: one(&keys.mute), deafen: one(&keys.deafen) }
    }
}

/// What the keys mean. Talking follows the key as it IS, so a missed moment repairs itself; the other two act when pressed.
struct Meaning { open_until: Option<Instant>, was: Held }

#[derive(Debug, Default, PartialEq)]
struct Act { talking: bool, mute: bool, deafen: bool }

impl Meaning {
    /// A key already down when the call starts was not pressed for it.
    fn new() -> Self { Meaning { open_until: None, was: Held { talk: false, mute: true, deafen: true } } }

    fn step(&mut self, now: Instant, push_to_talk: bool, held: Held) -> Act {
        if held.talk { self.open_until = Some(now + TAIL); }
        let act = Act {
            talking: push_to_talk && self.open_until.is_some_and(|t| now < t),
            mute: held.mute && !self.was.mute,
            deafen: held.deafen && !self.was.deafen,
        };
        self.was = held;
        act
    }
}

/// Runs as long as the app; between calls it sleeps and looks at nothing.
pub async fn run(voice: Arc<VoiceController>) {
    let mut in_call = voice.in_call();
    loop {
        if in_call.wait_for(|on| *on).await.is_err() { return; }
        let (mut meaning, mut looks, mut look_at, mut named) = (Meaning::new(), 0, Instant::now() + LOOK_EVERY, false);
        let mut tick = tokio::time::interval(EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        while *in_call.borrow() {
            tick.tick().await;
            let keys = KEYS.lock().unwrap().clone();
            let typing = !TYPING.lock().unwrap().is_empty() && farder_in_front();
            let pretended = pretended();
            let mut held = Held::now(&keys, typing, &|k| match &pretended { Some(p) => p.split_whitespace().any(|x| x == k), None => is_down(k) });
            // A key that is seen is not hidden, whatever Windows says about the program.
            if held != Held::default() { looks = 0; if named { named = false; voice.keys_blocked(None).await; } }
            held.talk |= !BUTTON.lock().unwrap().is_empty();
            let ptt = voice.push_to_talk();
            let act = meaning.step(Instant::now(), ptt, held);
            voice.set_transmitting(act.talking).await;
            if act.mute { voice.key_mute().await; }
            if act.deafen { voice.key_deafen().await; }
            if Instant::now() < look_at || !((ptt && keys.talk.is_some()) || keys.mute.is_some() || keys.deafen.is_some()) { continue; }
            look_at = Instant::now() + LOOK_EVERY;
            match hidden_from_us() {
                Some(name) => { looks += 1; if looks == LOOKS { named = true; voice.keys_blocked(Some(name)).await; } }
                None => looks = 0,
            }
        }
        BUTTON.lock().unwrap().clear();
    }
}

/// The self-test never presses real keys and never reads them: a file in its data folder names the ones that are "down".
fn pretended() -> Option<String> {
    crate::test_window::on().then(|| std::fs::read_to_string(crate::commands::shared_data_dir().join("held-keys.txt")).unwrap_or_default())
}

fn is_down(key: &str) -> bool {
    #[cfg(windows)]
    { windows_keys::is_down(key) }
    #[cfg(target_os = "linux")]
    {
        // The middle button and the two on the side, as X11 counts them.
        if let Some(b) = [("Mouse3", 2), ("Mouse4", 8), ("Mouse5", 9)].iter().find(|b| b.0 == key) { return crate::x11::button_down(b.1); }
        let either: &[&str] = match key { "Ctrl" => &["ControlLeft", "ControlRight"], "Shift" => &["ShiftLeft", "ShiftRight"], "Alt" => &["AltLeft", "AltRight"], _ => &[key] };
        either.iter().filter_map(|k| kernel_code(k)).any(crate::x11::key_down)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    { let _ = key; false }
}

/// The cursor stays in a text box when another program comes to the front; there the keys count again.
fn farder_in_front() -> bool {
    #[cfg(windows)]
    if !crate::test_window::on() { return windows_keys::farder_in_front(); }
    #[cfg(target_os = "linux")]
    if crate::x11::real() { return crate::x11::program_in_front() == Some(std::process::id()); }
    true
}

/// The program in front, if Windows hides the keys from Farder while it is there (it runs as administrator, Farder does not).
fn hidden_from_us() -> Option<String> {
    #[cfg(windows)]
    if !crate::test_window::on() { return windows_keys::hidden_from_us(); }
    None
}

#[cfg(windows)]
mod windows_keys {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcessId, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, MapVirtualKeyW, MAPVK_VSC_TO_VK_EX};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    pub fn is_down(key: &str) -> bool {
        let vk = super::MODS.iter().find(|m| m.0 == key).map(|m| m.2).or_else(|| super::fixed(key))
            .or_else(|| super::place(key).map(|s| unsafe { MapVirtualKeyW(s, MAPVK_VSC_TO_VK_EX) } as i32));
        // Only the top bit: "down now". The low one ("pressed since") is not reliable.
        vk.is_some_and(|vk| vk != 0 && unsafe { GetAsyncKeyState(vk) } < 0)
    }

    struct Handle(HANDLE);
    impl Drop for Handle { fn drop(&mut self) { let _ = unsafe { CloseHandle(self.0) }; } }

    /// Does the program run as administrator? `None`: Windows does not say.
    pub fn as_administrator(pid: u32) -> Option<(bool, String)> {
        unsafe {
            let process = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
            let mut path = [0u16; 1024];
            let mut n = path.len() as u32;
            let name = match QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut n) {
                Ok(()) => { let p = String::from_utf16_lossy(&path[..n as usize]); let f = p.rsplit('\\').next().unwrap_or(""); f.strip_suffix(".exe").unwrap_or(f).to_string() }
                Err(_) => String::new(),
            };
            let mut token = HANDLE::default();
            if let Err(e) = OpenProcessToken(process.0, TOKEN_QUERY, &mut token) {
                // An ordinary program of the same person may always be asked; one that stands above us may not.
                return (e.code() == E_ACCESSDENIED).then_some((true, name));
            }
            let token = Handle(token);
            let (mut up, mut got) = (TOKEN_ELEVATION::default(), 0);
            GetTokenInformation(token.0, TokenElevation, Some(&mut up as *mut _ as *mut _), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut got).ok()?;
            Some((up.TokenIsElevated != 0, name))
        }
    }

    fn in_front() -> u32 {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
        pid
    }

    pub fn farder_in_front() -> bool { in_front() == unsafe { GetCurrentProcessId() } }

    pub fn hidden_from_us() -> Option<String> {
        let pid = in_front();
        if pid == 0 || as_administrator(unsafe { GetCurrentProcessId() })?.0 { return None; }
        as_administrator(pid).filter(|p| p.0).map(|p| p.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_that_can_be_chosen_has_a_place_on_linux_and_no_two_share_one() {
        let mut all: Vec<String> = ["Backspace", "Tab", "Enter", "Pause", "CapsLock", "Space", "PageUp", "PageDown", "End", "Home", "ArrowLeft", "ArrowUp", "ArrowRight", "ArrowDown",
            "Insert", "Delete", "NumLock", "ScrollLock", "NumpadMultiply", "NumpadAdd", "NumpadSubtract", "NumpadDecimal", "NumpadDivide", "ShiftLeft", "ShiftRight", "ControlLeft",
            "ControlRight", "AltLeft", "AltRight", "Minus", "Equal", "BracketLeft", "BracketRight", "Semicolon", "Quote", "Backquote", "Backslash", "Comma", "Period", "Slash",
            "IntlBackslash"].map(String::from).to_vec();
        all.extend((0..=9).flat_map(|n| [format!("Numpad{n}"), format!("Digit{n}")]));
        all.extend((1..=24).map(|n| format!("F{n}")));
        all.extend(('A'..='Z').map(|c| format!("Key{c}")));
        let mut seen = std::collections::HashSet::new();
        for k in &all { assert!(known(k), "{k}"); assert!(seen.insert(kernel_code(k).unwrap_or_else(|| panic!("{k}"))), "{k}"); }
        assert_eq!((kernel_code("KeyM"), kernel_code("Backquote"), kernel_code("F12"), kernel_code("F13")), (Some(50), Some(41), Some(88), Some(183)));
    }


    fn keys(talk: &str, mute: &str) -> Keys { Keys { talk: Some(talk.into()), mute: Some(mute.into()), deafen: None } }

    #[test]
    fn the_microphone_is_open_while_the_key_is_held_and_a_moment_after() {
        let (mut m, t) = (Meaning::new(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        let (down, up) = (Held { talk: true, ..Held::default() }, Held::default());
        assert!(!m.step(at(0), true, up).talking);
        assert!(m.step(at(10), true, down).talking);
        assert!(m.step(at(5000), true, down).talking, "held for long");
        assert!(m.step(at(5100), true, up).talking, "the end of the word");
        assert!(!m.step(at(5201), true, up).talking, "and then closed");
        assert!(!m.step(at(6000), false, down).talking, "Open Mic has no key");
    }

    #[test]
    fn mute_acts_once_per_press() {
        let (mut m, t) = (Meaning::new(), Instant::now());
        let (down, up) = (Held { mute: true, ..Held::default() }, Held::default());
        assert!(!m.step(t, false, down).mute, "it was down before the call");
        assert!(!m.step(t, false, up).mute);
        assert!(m.step(t, false, down).mute);
        assert!(!m.step(t, false, down).mute, "still the same press");
        assert!(!m.step(t, false, up).mute);
        assert!(m.step(t, false, down).mute);
    }

    #[test]
    fn combinations_need_all_their_keys_and_do_not_mind_others() {
        let k = keys("KeyV", "Ctrl+Shift+KeyM");
        let held = |d: &[&str], typing| { let d: Vec<String> = d.iter().map(|s| s.to_string()).collect(); Held::now(&k, typing, &move |x| d.iter().any(|y| y == x)) };
        assert!(held(&["KeyV", "Shift"], false).talk, "running with Shift while talking");
        assert!(!held(&["KeyM", "Ctrl"], false).mute);
        assert!(held(&["KeyM", "Ctrl", "Shift"], false).mute);
        assert!(!held(&["KeyV"], true).talk, "typing a v in Farder is not talking");
        assert!(held(&["KeyM", "Ctrl", "Shift"], true).mute, "but this writes nothing");
        assert_eq!(held(&[], false), Held::default());
    }

    #[test]
    fn only_keys_that_can_be_read_are_accepted() {
        for ok in ["Backquote", "KeyV", "Digit0", "F13", "Mouse4", "CapsLock", "Numpad5", "ControlRight", "Alt+F1", "Ctrl+Alt+Shift+Slash"] { assert!(valid(ok), "{ok}"); }
        for no in ["", "+", "Key", "KeyVV", "Key1", "DigitA", "F0", "F25", "F+1", "Mouse1", "Escape", "Meta+KeyA", "Ctrl+", "Numpad10"] { assert!(!valid(no), "{no}"); }
        assert_eq!((place("KeyQ"), place("KeyM"), place("Digit1"), place("Digit0"), fixed("F1"), fixed("Numpad0")), (Some(0x10), Some(0x32), Some(2), Some(0x0B), Some(0x70), Some(0x60)));
    }
}

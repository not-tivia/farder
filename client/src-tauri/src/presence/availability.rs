//! Online, away or busy, as the person chose in the menu on their own name. Kept in memory only: Farder starts as "online",
//! so nobody forgets for days that they are "busy" and misses every pop-up.

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::time::Duration;

static CHOSEN: AtomicU8 = AtomicU8::new(0);
/// Away by itself after this long without mouse or keyboard, if the person switched that on.
pub const IDLE: Duration = Duration::from_secs(10 * 60);

const NAMES: [&str; 3] = ["online", "away", "busy"];

pub fn choose(name: &str) -> Result<(), String> {
    let n = NAMES.iter().position(|x| *x == name).ok_or("the status must be online, away or busy")?;
    CHOSEN.store(n as u8, Relaxed);
    super::PRESENCE_WAKE.notify_one();
    Ok(())
}

/// "Busy" also keeps this computer quiet (`commands::deliver_notification`).
pub fn busy() -> bool { CHOSEN.load(Relaxed) == 2 }

pub fn read_auto_away() -> bool {
    crate::commands::settings_get("auto_away").and_then(|v| v.as_bool()).unwrap_or(false)
}

/// What others see now.
pub fn shown() -> &'static str {
    let idle = if CHOSEN.load(Relaxed) == 0 && read_auto_away() { idle_for() } else { None };
    shown_for(CHOSEN.load(Relaxed), idle)
}

fn shown_for(chosen: u8, idle: Option<Duration>) -> &'static str {
    if chosen == 0 && idle.is_some_and(|i| i >= IDLE) { return "away"; }
    NAMES[chosen.min(2) as usize]
}

/// On the wire "online" is said by saying nothing.
pub fn on_the_wire(shown: &str) -> Option<String> { (shown != "online").then(|| shown.to_string()) }

/// Since the last mouse or key anywhere on this computer. Only the time is read, never what was done.
#[cfg(windows)]
fn idle_for() -> Option<Duration> {
    use windows::Win32::{System::SystemInformation::GetTickCount, UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO}};
    let mut last = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if !GetLastInputInfo(&mut last).as_bool() { return None; }
        // The counter starts over every 49 days, so the difference has to wrap too.
        Some(Duration::from_millis(GetTickCount().wrapping_sub(last.dwTime) as u64))
    }
}
#[cfg(target_os = "linux")]
fn idle_for() -> Option<Duration> { crate::x11::idle().or_else(crate::wayland::idle) }
#[cfg(not(any(windows, target_os = "linux")))]
fn idle_for() -> Option<Duration> { None }

/// Does this computer say how long nobody touched it?
pub fn idle_known() -> bool { idle_for().is_some() }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_makes_away_only_of_plain_online() {
        let long = Some(IDLE);
        assert_eq!(shown_for(0, None), "online");
        assert_eq!(shown_for(0, Some(IDLE - Duration::from_secs(1))), "online");
        assert_eq!(shown_for(0, long), "away");
        assert_eq!(shown_for(1, None), "away");
        assert_eq!(shown_for(2, long), "busy");
        assert_eq!(on_the_wire("online"), None);
        assert_eq!(on_the_wire("busy").as_deref(), Some("busy"));
        assert!(choose("invisible").is_err());
    }
}

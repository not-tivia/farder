//! Presence manager: abstracts activity sources, gates them through settings,
//! and pushes the computed presence to every connected server with per-server
//! dedup so unchanged values are never re-sent.

pub mod availability;
#[cfg(windows)]
pub mod music_windows;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use farder_protocol::server::{Presence, ServerRequest, ServerResponse};

use crate::state::AppState;

// ---------------------------------------------------------------------------
// Source trait
// ---------------------------------------------------------------------------

/// A producer of the local user's current activity. The music source is the
/// only implementation today; a game source (foreground-app + allowlist) can
/// plug in later by implementing this trait.
pub trait PresenceSource: Send + Sync {
    /// The current activity, or `None` if nothing to report right now.
    fn current(&self) -> Option<Presence>;
}

// ---------------------------------------------------------------------------
// Manager
// ---------------------------------------------------------------------------

/// Wakes the presence poller when a presence setting changes.
///
/// The poller used to wake every 5 s forever, re-reading the settings file each
/// time, even with the feature off (its default). A messenger left open all day
/// should cost nothing while idle, so with presence off the poller now PARKS on
/// this and wakes only when someone flips a switch.
pub static PRESENCE_WAKE: std::sync::LazyLock<tokio::sync::Notify> =
    std::sync::LazyLock::new(tokio::sync::Notify::new);

/// Whether the poller has anything to do: presence on AND the music source on
/// (the only source that exists today; a game source will add its own gate).
pub fn polling_wanted() -> bool {
    crate::commands::read_presence_enabled() && crate::commands::read_presence_music()
}

/// Holds all registered sources and computes the presence that should be sent
/// to servers, honoring the two settings gates (presence_enabled, presence_music).
pub struct PresenceManager {
    pub sources: Vec<Box<dyn PresenceSource>>,
}

impl PresenceManager {
    pub fn new(sources: Vec<Box<dyn PresenceSource>>) -> Self {
        Self { sources }
    }

    /// Compute the current presence, honouring the settings gates.
    ///
    /// Returns `None` when:
    /// - presence is disabled globally (`presence_enabled = false`), OR
    /// - the music gate is off (`presence_music = false`) — the only source
    ///   type that exists today; when a game source is added it gets its own gate.
    pub fn compute(&self) -> Option<Presence> {
        if !crate::commands::read_presence_enabled() {
            return None;
        }
        // Only the music source exists today; gate it individually.
        // When a game source arrives, check its own flag here too.
        if !crate::commands::read_presence_music() {
            return None;
        }
        for s in &self.sources {
            if let Some(p) = s.current() {
                return Some(p);
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------
// Platform source factory
// ---------------------------------------------------------------------------

/// Build the set of presence sources for the current platform.
///
/// On Windows the GSMTC music source is included; on other platforms the list
/// is empty (presence manager always returns `None`).
pub fn default_sources() -> Vec<Box<dyn PresenceSource>> {
    #[cfg(windows)]
    {
        vec![Box::new(crate::presence::music_windows::MusicSource)]
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// Per-server dedup state
// ---------------------------------------------------------------------------

/// What a server is told: the activity, and "away" or "busy" (nothing: online).
type Told = (Option<Presence>, Option<String>);

// In-memory map: server_id -> (connection, what was last pushed on it). The server forgets it all when a connection
// ends, so a new connection (another session token) starts from nothing.
static PUSHED: std::sync::OnceLock<Mutex<HashMap<String, (Vec<u8>, Told)>>> = std::sync::OnceLock::new();

fn pushed_map() -> &'static Mutex<HashMap<String, (Vec<u8>, Told)>> {
    PUSHED.get_or_init(|| Mutex::new(HashMap::new()))
}

fn last_pushed(server_id: &str, connection: &[u8]) -> Told {
    pushed_map().lock().unwrap().get(server_id).filter(|(c, _)| c == connection).map(|(_, t)| t.clone()).unwrap_or_default()
}

fn record_pushed(server_id: &str, connection: &[u8], told: Told) {
    pushed_map().lock().unwrap().insert(server_id.to_string(), (connection.to_vec(), told));
}

// ---------------------------------------------------------------------------
// Give-up guard (mirrors profile_sync.rs)
// ---------------------------------------------------------------------------

// Servers whose connection DROPPED while we pushed presence, and how often in a row. A pre-presence
// server cannot decode UpdatePresence and closes the WHOLE connection; pushing again after every
// reconnect would lock the app into a disconnect/reconnect loop (the same class of bug as the
// profile-sync "disco-ball"). Twice in a row and we stop pushing to that server for the rest of the
// session. (Once can be an ordinary lost connection.)
static DROPPED: std::sync::OnceLock<Mutex<HashMap<String, u8>>> = std::sync::OnceLock::new();

fn is_suppressed(server_id: &str) -> bool {
    DROPPED.get_or_init(Default::default).lock().is_ok_and(|d| d.get(server_id).is_some_and(|n| *n >= 2))
}

fn note_dropped(server_id: &str, dropped: bool) {
    if let Ok(mut d) = DROPPED.get_or_init(Default::default).lock() {
        if dropped { *d.entry(server_id.to_string()).or_default() += 1; } else { d.remove(server_id); }
    }
}

// ---------------------------------------------------------------------------
// Push
// ---------------------------------------------------------------------------

/// Push activity and availability to every connected server that has not been told yet on its present
/// connection. Returns whether anything was sent (the server takes two a second and drops the rest
/// silently, so the caller pauses after a push).
///
/// Each push runs by itself, so a server that hangs does not hold up the others. It is never cut
/// short: half a message on the wire would garble that connection. It counts as told once it is on its
/// way; saying it again would not help if that connection is gone or the server refuses it.
pub fn push_presence_everywhere(state: &Arc<AppState>, presence: Option<Presence>, availability: Option<String>) -> bool {
    let told: Told = (presence, availability);
    let servers: Vec<_> = state.servers.lock().unwrap().iter().map(|(id, c)| (id.clone(), c.clone())).collect();
    let mut sent = false;
    for (id, conn) in servers {
        if is_suppressed(&id) || last_pushed(&id, &conn.session_token) == told { continue; }
        // A host that has been replaced is only read from.
        if conn.moved_to.lock().unwrap().is_some() { continue; }
        record_pushed(&id, &conn.session_token, told.clone());
        sent = true;
        let request = ServerRequest::UpdatePresence { presence: told.0.clone(), availability: told.1.clone() };
        let (state, told) = (state.clone(), told.clone());
        tauri::async_runtime::spawn(async move {
            match crate::bridge::send_request(&state, &id, request).await {
                Ok(ServerResponse::Ok) => note_dropped(&id, false),
                Ok(other) => eprintln!("[presence] push to {} rejected: {:?}", id, other),
                Err(e) => {
                    if conn.connection.close_reason().is_some() {
                        note_dropped(&id, true);
                    } else if last_pushed(&id, &conn.session_token) == told {
                        // No answer, but still connected: said again the next time something wakes the loop.
                        pushed_map().lock().unwrap().remove(&id);
                    }
                    eprintln!("[presence] push to {} failed ({})", id, e);
                }
            }
        });
    }
    sent
}

/// Tells the servers what this person does and whether they are away or busy, and Farder's own windows
/// the latter. Sleeps until a setting, a choice or a new connection wakes it; only while something has
/// to be watched (a song, an idle computer) does it look every 5 s.
pub async fn run(app: tauri::AppHandle, state: Arc<AppState>) {
    let mgr = PresenceManager::new(default_sources());
    let mut shown = "online";
    loop {
        let now = availability::shown();
        if now != shown {
            shown = now;
            let _ = tauri::Emitter::emit(&app, "my-status", now);
        }
        let sent = push_presence_everywhere(&state, mgr.compute(), availability::on_the_wire(now));
        if sent { tokio::time::sleep(std::time::Duration::from_millis(600)).await; }
        if polling_wanted() || availability::read_auto_away() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), PRESENCE_WAKE.notified()).await;
        } else {
            PRESENCE_WAKE.notified().await;
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use farder_protocol::server::PresenceKind;

    struct Mock(Option<Presence>);
    impl PresenceSource for Mock {
        fn current(&self) -> Option<Presence> {
            self.0.clone()
        }
    }

    #[test]
    fn compute_returns_first_some() {
        // Tests source-merge order directly (bypasses settings-on-disk so it
        // works in CI without a settings file present).
        let p = Presence {
            kind: PresenceKind::Music,
            details: "Track Title".into(),
            state: Some("Artist Name".into()),
        };
        let manager = PresenceManager::new(vec![
            Box::new(Mock(None)),
            Box::new(Mock(Some(p.clone()))),
        ]);
        // Verify the source-merge logic: first Some wins.
        let first = manager.sources.iter().find_map(|s| s.current());
        assert_eq!(first, Some(p));
    }

    #[test]
    fn presence_equality_for_dedup() {
        // Verify Presence PartialEq works correctly — the dedup relies on this.
        let p1 = Presence { kind: PresenceKind::Music, details: "A".into(), state: None };
        let p2 = Presence { kind: PresenceKind::Music, details: "A".into(), state: None };
        let p3 = Presence { kind: PresenceKind::Music, details: "B".into(), state: None };
        assert_eq!(p1, p2);
        assert_ne!(p1, p3);
        // Option equality (None == None, Some != different Some).
        assert_eq!(Some(p1.clone()), Some(p2));
        assert_ne!(Some(p1), Some(p3));
        let none: Option<Presence> = None;
        assert_eq!(none, None);
    }

    #[test]
    fn a_new_connection_has_been_told_nothing() {
        // (PUSHED is global; a server id of its own keeps other tests out.)
        let (sid, busy) = ("test-dedup-server-1", (None, Some("busy".to_string())));
        assert_eq!(last_pushed(sid, b"one"), (None, None));
        record_pushed(sid, b"one", busy.clone());
        assert_eq!(last_pushed(sid, b"one"), busy);
        assert_eq!(last_pushed(sid, b"two"), (None, None), "the server forgot it with the old connection");
    }

    #[test]
    fn gives_up_on_a_server_only_after_two_drops_in_a_row() {
        let sid = "test-suppress-server-1";
        note_dropped(sid, true);
        assert!(!is_suppressed(sid));
        note_dropped(sid, false);
        note_dropped(sid, true);
        assert!(!is_suppressed(sid), "it worked in between");
        note_dropped(sid, true);
        assert!(is_suppressed(sid));
    }
}

#[cfg(test)]
mod wake_tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn a_parked_poller_stays_asleep_until_a_setting_changes() {
        let wake = tokio::sync::Notify::new();
        // Nothing changed: it must NOT wake by itself (that is the whole point).
        let idle = tokio::time::timeout(Duration::from_millis(150), wake.notified()).await;
        assert!(idle.is_err(), "a parked poller must not wake on its own");
        // A switch is flipped: it wakes at once.
        wake.notify_one();
        let woken = tokio::time::timeout(Duration::from_millis(500), wake.notified()).await;
        assert!(woken.is_ok(), "flipping a setting wakes it");
    }

    #[tokio::test]
    async fn a_change_made_just_before_parking_is_not_lost() {
        // notify_one stores a permit, so flipping the switch between "decided to
        // park" and "started waiting" cannot strand the poller asleep.
        let wake = tokio::sync::Notify::new();
        wake.notify_one();
        let woken = tokio::time::timeout(Duration::from_millis(500), wake.notified()).await;
        assert!(woken.is_ok());
    }
}

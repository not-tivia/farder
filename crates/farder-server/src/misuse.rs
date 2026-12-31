//! A timeout by itself for somebody whose messages the server keeps stopping: by the word filter, or as a flood
//! (docs/modules/server-safety.md). Set in Server Settings, Helpers; off until somebody sets it.
use crate::{events::{BroadcastEvent, EventTarget}, handlers, helpers, members, permissions, state::ServerState};
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::ServerEvent;
use rusqlite::Connection;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

/// One burst of too many messages counts once: an app may send what is left of it again and again.
const ONE_FLOOD_MS: u64 = 10_000;
const LONGEST_MS: u64 = 1440 * 60_000;

/// What was stopped, and when (Unix ms), per person. In memory: a restart forgets it.
#[derive(Default)]
pub struct Stopped(Mutex<HashMap<[u8; 32], Times>>);

#[derive(Default)]
struct Times { all: VecDeque<u64>, flood: u64 }

impl Stopped {
    /// One more; how many there are within `span_ms`. At `most` it starts again from none.
    fn count(&self, who: [u8; 32], flood: bool, most: u32, span_ms: u64, now: u64) -> u32 {
        let mut map = self.0.lock().unwrap();
        if map.len() > 10_000 { map.retain(|_, t| t.all.back().is_some_and(|b| now.saturating_sub(*b) < LONGEST_MS)); }
        let t = map.entry(who).or_default();
        if flood {
            let same = t.flood != 0 && now.saturating_sub(t.flood) < ONE_FLOOD_MS;
            t.flood = now;
            if same { return 0; }
        }
        t.all.push_back(now);
        while t.all.front().is_some_and(|f| now.saturating_sub(*f) >= span_ms) { t.all.pop_front(); }
        let n = t.all.len() as u32;
        if n >= most { t.all.clear(); }
        n
    }
}

/// A message by `who` was just refused; `owner`: of the server, for the audit log. The events say so to everybody if that was one too many. Never the owner, nor who moderates.
pub fn stopped(conn: &Connection, state: &ServerState, who: &PublicKey, is_owner: bool, flood: bool, now: u64, owner: Option<PublicKey>) -> Result<Vec<BroadcastEvent>> {
    let set = helpers::get(conn)?.misuse;
    if set.most == 0 || is_owner { return Ok(vec![]); }
    let may = handlers::resolve_base_perms(conn, who, false)?;
    if [permissions::MANAGE_SERVER, permissions::MANAGE_MESSAGES, permissions::TIMEOUT_MEMBERS].iter().any(|p| permissions::has(may, *p)) { return Ok(vec![]); }
    let n = state.misuse.count(*who.as_bytes(), flood, set.most, set.minutes as u64 * 60_000, now);
    if n < set.most { return Ok(vec![]); }
    let (until, reason) = (now + set.timeout_minutes as u64 * 60_000, "By the server itself: too many messages that are not allowed here");
    members::set_timeout(conn, who, until, Some(reason))?;
    // Somebody in a temporary session is no member and cannot have one.
    if members::is_timed_out(conn, who, now)?.is_none() { return Ok(vec![]); }
    let mut events = vec![BroadcastEvent { target: EventTarget::All, event: ServerEvent::MemberTimeoutChanged { public_key: who.clone(), until_ms: Some(until), reason: Some(reason.into()) } }];
    // Nobody did it: the row is by the owner, like other things the server does for them.
    if let Some(o) = owner {
        events.extend(handlers::audit_emit(conn, &o, Some(who), "auto_timeout", serde_json::json!({ "messages": n, "minutes": set.minutes, "timeout_minutes": set.timeout_minutes })));
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    const MIN: u64 = 60_000;

    #[test]
    fn counts_within_the_time_and_starts_again_after_a_timeout() {
        let (s, at) = (Stopped::default(), 1_800_000_000_000);
        assert_eq!([0, 1, 2].map(|m| s.count([1; 32], false, 3, 5 * MIN, at + m * MIN)), [1, 2, 3]);
        assert_eq!(s.count([1; 32], false, 3, 5 * MIN, at + 3 * MIN), 1, "from none after a timeout");
        assert_eq!(s.count([2; 32], false, 3, 5 * MIN, at + 3 * MIN), 1, "each person alone");
        assert_eq!(s.count([1; 32], false, 3, 5 * MIN, at + 8 * MIN), 1, "the old one is too long ago");
    }

    #[test]
    fn one_burst_counts_once_however_often_the_app_tries_again() {
        let (s, at) = (Stopped::default(), 1_800_000_000_000);
        let tries: Vec<u32> = (0..30).map(|i| s.count([1; 32], true, 3, 5 * MIN, at + i * 1000)).collect();
        assert_eq!(tries.iter().filter(|n| **n > 0).count(), 1);
        assert_eq!(s.count([1; 32], true, 3, 5 * MIN, at + 60_000), 2, "a new burst later is another one");
    }
}

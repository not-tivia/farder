//! How fast one person may write: a limit on floods everywhere, and slow mode where a channel has it.
//!
//! Counted by the server's own clock and only for what was accepted, in memory: a restart forgets it. It needs no look into a
//! message, so it holds in encrypted channels and private chats too.
//!
//! What somebody wrote on a copy while the host was off comes in all at once when the host is back (`outbox.rs` in the app). Such a
//! message is late: its own time is well in the past. It may also go by the times it was written at, as long as those keep to the
//! same limits and come after the last message this person wrote here by the clock. So nobody gets to write more than they could have
//! in the time that passed. Not more than `LATE_MOST` an hour either.
use crate::state::{RateLimiter, ServerState};
use crate::{channels, messages, permissions};
use farder_protocol::server::{SLOW_MODE, TOO_MANY};
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use rusqlite::Connection;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Instant;

/// So many messages in `WINDOW`, over all channels together. Nobody types faster.
pub const MOST: usize = 10;
const WINDOW: u64 = 10_000;
/// The longest wait slow mode can ask for: 6 hours.
pub const MAX_SLOW: u32 = 6 * 3600;

/// Older than this when it arrives: written while the host was off.
const LATE_SECS: u64 = 60;
const LATE_MOST: usize = 200;

type Who = [u8; 32];

pub struct Pace { start: Instant, by_clock: Mutex<Times>, as_written: Mutex<Times>, late: RateLimiter, wrote_here: Mutex<HashMap<Who, u64>> }

impl Default for Pace {
    fn default() -> Self { Pace { start: Instant::now(), by_clock: Default::default(), as_written: Default::default(), late: RateLimiter::new(LATE_MOST, 3600), wrote_here: Default::default() } }
}

/// Times are in milliseconds, of one clock or the other.
#[derive(Default)]
struct Times {
    recent: HashMap<Who, VecDeque<u64>>,
    last: HashMap<(Who, u64), u64>,
}

/// Leave to write one message. `wrote` once it is accepted.
pub struct Leave { who: Who, channel: u64, as_written: Option<u64> }

impl Times {
    fn check(&mut self, who: Who, slow: Option<(u64, u32)>, now: u64) -> Option<String> {
        let secs = |until: u64| (until - now).div_ceil(1000).max(1);
        let recent = self.recent.entry(who).or_default();
        while recent.front().is_some_and(|f| now.saturating_sub(*f) >= WINDOW) { recent.pop_front(); }
        if recent.len() >= MOST { return Some(format!("{TOO_MANY}{} s.", secs((recent[0] + WINDOW).max(now)))); }
        let (channel, wait) = slow?;
        let next = *self.last.get(&(who, channel))? + wait.min(MAX_SLOW) as u64 * 1000;
        (now < next).then(|| format!("{SLOW_MODE}{} s.", secs(next)))
    }

    fn record(&mut self, who: Who, channel: u64, now: u64) {
        self.recent.entry(who).or_default().push_back(now);
        self.last.insert((who, channel), now);
        // Nobody's times are kept longer than they can matter.
        if self.last.len() > 20_000 {
            self.last.retain(|_, at| now.saturating_sub(*at) < MAX_SLOW as u64 * 1000);
            self.recent.retain(|_, q| q.back().is_some_and(|b| now.saturating_sub(*b) < WINDOW));
        }
    }
}

impl Pace {
    fn now(&self) -> u64 { self.start.elapsed().as_millis() as u64 }

    /// `written`: the time a late message says it was written at, in milliseconds.
    fn check(&self, who: Who, channel: u64, slow: Option<u32>, written: Option<u64>, now: u64) -> Result<Leave, String> {
        let slow = slow.map(|s| (channel, s));
        if let Some(t) = written {
            let after = self.wrote_here.lock().unwrap().get(&who).is_none_or(|here| t > *here);
            if after && self.as_written.lock().unwrap().check(who, slow, t).is_none() && self.late.allow(&who) {
                return Ok(Leave { who, channel, as_written: written });
            }
        }
        match self.by_clock.lock().unwrap().check(who, slow, now) { Some(no) => Err(no), None => Ok(Leave { who, channel, as_written: None }) }
    }

    /// `today`: the time of day, in milliseconds.
    fn record(&self, leave: Leave, now: u64, today: u64) {
        if leave.as_written.is_none() { self.wrote_here.lock().unwrap().insert(leave.who, today); }
        let (times, at) = match leave.as_written { Some(t) => (&self.as_written, t), None => (&self.by_clock, now) };
        times.lock().unwrap().record(leave.who, leave.channel, at);
    }

    pub fn wrote(&self, leave: Option<Leave>) { if let Some(l) = leave { self.record(l, self.now(), crate::db::now() * 1000); } }
}

/// The channel whose slow mode counts for this one: a thread belongs to the channel it was started in.
fn counted(conn: &Connection, channel_id: u64) -> Result<Option<farder_protocol::server::ChannelInfo>> {
    let Some(c) = channels::get_channel(conn, channel_id)? else { return Ok(None) };
    let parent: Option<u64> = match c.thread_parent_message_id { Some(m) => messages::channel_of(conn, m)?, None => None };
    Ok(match parent { Some(p) => channels::get_channel(conn, p)?, None => Some(c) })
}

/// May this person write in this channel now? `Err`: no, and why. The owner is never held up (`Ok(None)`: nothing to count);
/// whoever moderates the channel is not held up by its slow mode. `written`: the time a signed message carries, in seconds.
pub fn may(conn: &Connection, state: &ServerState, who: &PublicKey, is_owner: bool, channel_id: u64, written: Option<u64>) -> Result<std::result::Result<Option<Leave>, String>> {
    if is_owner { return Ok(Ok(None)); }
    let Some(c) = counted(conn, channel_id)? else { return Ok(Ok(None)) };
    let slow = if c.slow_mode_secs > 0 {
        let may = crate::handlers::resolve_member_perms_pub(conn, who, c.id, false)?;
        let moderates = permissions::has(may, permissions::MANAGE_MESSAGES) || permissions::has(may, permissions::MANAGE_CHANNEL);
        (!moderates).then_some(c.slow_mode_secs)
    } else { None };
    let late = written.filter(|t| t.saturating_add(LATE_SECS) < crate::db::now()).map(|t| t.saturating_mul(1000));
    Ok(state.pace.check(*who.as_bytes(), c.id, slow, late, state.pace.now()).map(Some))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: u64 = 1_700_000_000_000;

    fn try_at(p: &Pace, who: u8, channel: u64, slow: Option<u32>, written: Option<u64>, now: u64) -> Result<(), String> {
        p.check([who; 32], channel, slow, written, now).map(|l| p.record(l, now, TODAY + now))
    }

    #[test]
    fn a_flood_is_stopped_and_ends_by_itself() {
        let p = Pace::default();
        for i in 0..MOST as u64 { try_at(&p, 1, i, None, None, i * 100).unwrap(); }
        assert_eq!(try_at(&p, 1, 99, None, None, 1000).unwrap_err(), format!("{TOO_MANY}9 s."), "over all channels together");
        try_at(&p, 2, 1, None, None, 1000).unwrap();
        try_at(&p, 1, 1, None, None, 10_000).unwrap();
    }

    #[test]
    fn slow_mode_counts_per_person_and_channel_and_a_refused_try_costs_nothing() {
        let p = Pace::default();
        let slow = Some(30);
        try_at(&p, 1, 7, slow, None, 0).unwrap();
        assert_eq!(try_at(&p, 1, 7, slow, None, 1000).unwrap_err(), format!("{SLOW_MODE}29 s."));
        assert_eq!(try_at(&p, 1, 7, slow, None, 29_500).unwrap_err(), format!("{SLOW_MODE}1 s."));
        try_at(&p, 1, 8, slow, None, 1000).unwrap();
        try_at(&p, 2, 7, slow, None, 1000).unwrap();
        try_at(&p, 1, 7, slow, None, 30_000).unwrap();
        try_at(&p, 1, 7, None, None, 30_001).unwrap();
    }

    #[test]
    fn late_messages_go_by_the_times_they_were_written_at_and_only_so_many() {
        let p = Pace::default();
        // Slow mode was kept to when they were written: all at once is fine.
        for i in 0..50 { try_at(&p, 1, 7, Some(30), Some(1_000_000 + i * 30_000), 0).unwrap(); }
        // Not kept to: the first goes by the clock, the next has to wait.
        try_at(&p, 1, 7, Some(30), Some(1_000_000 + 49 * 30_000 + 1000), 0).unwrap();
        assert!(try_at(&p, 1, 7, Some(30), Some(1_000_000 + 49 * 30_000 + 2000), 0).is_err());
        // Made up, from before the last one written here by the clock: no way around it.
        try_at(&p, 2, 7, Some(30), None, 0).unwrap();
        assert!(try_at(&p, 2, 7, Some(30), Some(TODAY - 500_000), 0).is_err());
        try_at(&p, 2, 7, Some(30), Some(TODAY + 31_000), 0).unwrap();
        // Made-up times: after so many it is the clock again.
        let mut taken = 0;
        for i in 0..1000 { if try_at(&p, 3, 7, None, Some(1_000_000 + i * 30_000), 0).is_ok() { taken += 1; } }
        assert_eq!(taken, LATE_MOST + MOST);
    }
}

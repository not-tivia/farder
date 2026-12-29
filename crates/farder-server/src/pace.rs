//! How fast one person may write: a limit on floods everywhere, and slow mode where a channel has it.
//!
//! Counted by the server's own clock and only for what was accepted, in memory: a restart forgets it. It needs no look into a
//! message, so it holds in encrypted channels and private chats too.
use crate::{channels, messages, permissions, state::ServerState};
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use rusqlite::Connection;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// So many messages in `WINDOW`, over all channels together. Nobody types faster.
pub const MOST: usize = 10;
pub const WINDOW: Duration = Duration::from_secs(10);
/// The longest wait slow mode can ask for: 6 hours.
pub const MAX_SLOW: u32 = 6 * 3600;

type Who = [u8; 32];

#[derive(Default)]
pub struct Pace(Mutex<Times>);

#[derive(Default)]
struct Times {
    recent: HashMap<Who, VecDeque<Instant>>,
    last: HashMap<(Who, u64), Instant>,
}

/// Whole seconds, never "0 seconds".
fn wait(until: Instant, now: Instant) -> u64 { until.saturating_duration_since(now).as_millis().div_ceil(1000).max(1) as u64 }

impl Pace {
    fn check(&self, who: Who, slow: Option<(u64, u32)>, now: Instant) -> Option<String> {
        let mut t = self.0.lock().unwrap();
        let recent = t.recent.entry(who).or_default();
        while recent.front().is_some_and(|f| now.duration_since(*f) >= WINDOW) { recent.pop_front(); }
        if recent.len() >= MOST {
            return Some(format!("slow down: that was {MOST} messages in a few seconds. You can write again in {} s.", wait(recent[0] + WINDOW, now)));
        }
        let (channel, secs) = slow?;
        let next = *t.last.get(&(who, channel))? + Duration::from_secs(secs.min(MAX_SLOW) as u64);
        (now < next).then(|| format!("slow mode is on in this channel: you can write again in {} s.", wait(next, now)))
    }

    fn record(&self, who: Who, channel: u64, now: Instant) {
        let mut t = self.0.lock().unwrap();
        t.recent.entry(who).or_default().push_back(now);
        t.last.insert((who, channel), now);
        // Nobody's times are kept longer than they can matter.
        if t.last.len() > 20_000 {
            t.last.retain(|_, at| now.duration_since(*at) < Duration::from_secs(MAX_SLOW as u64));
            t.recent.retain(|_, q| q.back().is_some_and(|b| now.duration_since(*b) < WINDOW));
        }
    }
}

/// The channel whose slow mode counts for this one: a thread belongs to the channel it was started in.
fn counted(conn: &Connection, channel_id: u64) -> Result<Option<farder_protocol::server::ChannelInfo>> {
    let Some(c) = channels::get_channel(conn, channel_id)? else { return Ok(None) };
    let parent: Option<u64> = match c.thread_parent_message_id { Some(m) => messages::channel_of(conn, m)?, None => None };
    Ok(match parent { Some(p) => channels::get_channel(conn, p)?, None => Some(c) })
}

/// May this person write in this channel now? `Some`: no, and why. The owner is never held up; whoever moderates the channel is
/// not held up by its slow mode.
pub fn too_fast(conn: &Connection, state: &ServerState, who: &PublicKey, is_owner: bool, channel_id: u64) -> Result<Option<String>> {
    if is_owner { return Ok(None); }
    let slow = match counted(conn, channel_id)? {
        Some(c) if c.slow_mode_secs > 0 => {
            let may = crate::handlers::resolve_member_perms_pub(conn, who, c.id, false)?;
            let moderates = permissions::has(may, permissions::MANAGE_MESSAGES) || permissions::has(may, permissions::MANAGE_CHANNEL);
            (!moderates).then_some((c.id, c.slow_mode_secs))
        }
        _ => None,
    };
    Ok(state.pace.check(*who.as_bytes(), slow, Instant::now()))
}

/// It was accepted.
pub fn wrote(conn: &Connection, state: &ServerState, who: &PublicKey, channel_id: u64) -> Result<()> {
    let channel = counted(conn, channel_id)?.map_or(channel_id, |c| c.id);
    state.pace.record(*who.as_bytes(), channel, Instant::now());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flood_is_stopped_and_ends_by_itself() {
        let (p, t) = (Pace::default(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        for i in 0..MOST as u64 { assert_eq!(p.check([1; 32], None, at(i * 100)), None); p.record([1; 32], i, at(i * 100)); }
        assert!(p.check([1; 32], None, at(1000)).unwrap().contains("in 9 s"), "over all channels together");
        assert_eq!(p.check([2; 32], None, at(1000)), None, "somebody else is not held up");
        assert_eq!(p.check([1; 32], None, at(10_000)), None);
    }

    #[test]
    fn slow_mode_counts_per_person_and_channel_and_a_refused_try_costs_nothing() {
        let (p, t) = (Pace::default(), Instant::now());
        let at = |s| t + Duration::from_secs(s);
        let slow = Some((7, 30));
        assert_eq!(p.check([1; 32], slow, at(0)), None);
        p.record([1; 32], 7, at(0));
        assert!(p.check([1; 32], slow, at(1)).unwrap().contains("in 29 s"));
        assert!(p.check([1; 32], slow, at(29)).unwrap().contains("in 1 s"));
        assert_eq!(p.check([1; 32], Some((8, 30)), at(1)), None);
        assert_eq!(p.check([2; 32], slow, at(1)), None);
        assert_eq!(p.check([1; 32], None, at(1)), None, "switched off again");
        assert_eq!(p.check([1; 32], slow, at(30)), None);
    }
}

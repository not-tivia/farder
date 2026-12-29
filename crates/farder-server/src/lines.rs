//! Who is connected, and with how many devices: somebody may be on with a computer and a phone at once.
//!
//! A LINE is one open connection, known by a random id of its own (not the session token: that one is a secret). What belongs to a
//! device is kept per line: its events, the channels it watches, the protocol version it speaks, its sound, what it says about its
//! person. What belongs to the person is not: they are online while any line is open, and a kick closes all of them.
//! See `docs/modules/server-connection.md`.

use std::collections::HashMap;

use farder_crypto::identity::PublicKey;
use farder_protocol::server::{Presence, ServerEvent};

use crate::state::ServerState;

/// One connection. Unit tests that have none use the member's own key (`handlers::handle_request`).
pub type LineId = [u8; 32];

/// More devices than anybody has. The line opened first is closed for the newest, so lines that hang cannot lock their person out.
pub const MOST_LINES: usize = 8;

pub fn new_id() -> LineId { rand::random() }

struct Line {
    id: LineId,
    presence: Option<Presence>,
    availability: Option<String>,
}

#[derive(Default)]
pub struct Lines {
    /// Oldest line first. Somebody without a line is not in here.
    of: HashMap<[u8; 32], Vec<Line>>,
    /// The line somebody is in a call or voice channel with. One at a time: the last to join has it.
    call: HashMap<[u8; 32], LineId>,
}

impl Lines {
    pub fn is_online(&self, who: &[u8; 32]) -> bool { self.of.contains_key(who) }
    /// How many people are connected, not how many devices.
    pub fn people(&self) -> usize { self.of.len() }
    pub fn of(&self, who: &[u8; 32]) -> Vec<LineId> { self.of.get(who).into_iter().flatten().map(|l| l.id).collect() }

    /// A line opened. Returns the ones that are too many.
    pub fn open(&mut self, who: [u8; 32], id: LineId) -> Vec<LineId> {
        let lines = self.of.entry(who).or_default();
        lines.push(Line { id, presence: None, availability: None });
        lines[..lines.len().saturating_sub(MOST_LINES)].iter().map(|l| l.id).collect()
    }

    /// A line ended. Returns whether it was their last, and whether they were in a call with it.
    pub fn close(&mut self, who: &[u8; 32], id: &LineId) -> (bool, bool) {
        let in_call = self.leave_call(who, id);
        let Some(lines) = self.of.get_mut(who) else { return (false, in_call) };
        let before = lines.len();
        lines.retain(|l| &l.id != id);
        let last = lines.is_empty() && before > 0;
        if last { self.of.remove(who); }
        (last, in_call)
    }

    pub fn join_call(&mut self, who: &[u8; 32], id: &LineId) { self.call.insert(*who, *id); }
    pub fn leave_call(&mut self, who: &[u8; 32], id: &LineId) -> bool {
        let theirs = self.call.get(who) == Some(id);
        if theirs { self.call.remove(who); }
        theirs
    }
    /// Is `who` in a call with a line other than this one? Then that call is not this line's to end.
    pub fn in_call_elsewhere(&self, who: &[u8; 32], id: &LineId) -> bool { self.call.get(who).is_some_and(|c| c != id) }

    /// This line says what its person is doing. Returns what that makes of the person.
    pub fn say(&mut self, who: &[u8; 32], id: &LineId, presence: Option<Presence>, availability: Option<String>) -> (Option<Presence>, Option<String>) {
        match self.of.get_mut(who).and_then(|ls| ls.iter_mut().find(|l| &l.id == id)) {
            Some(line) => { line.presence = presence; line.availability = availability; self.mood(who) }
            None => (presence, availability),
        }
    }

    /// Busy when one device says so; away only when all of them do (the computer is left alone while the phone is in use); the song of
    /// the newest line that has one.
    fn mood(&self, who: &[u8; 32]) -> (Option<Presence>, Option<String>) {
        let Some(lines) = self.of.get(who) else { return (None, None) };
        let all = |what: &str| lines.iter().all(|l| l.availability.as_deref() == Some(what));
        let availability = if lines.iter().any(|l| l.availability.as_deref() == Some("busy")) { Some("busy") } else if all("away") { Some("away") } else { None };
        (lines.iter().rev().find_map(|l| l.presence.clone()), availability.map(str::to_string))
    }
}

/// A line of `who` came or went: works out again what they are doing. The event, when others see something else than is true now.
pub fn mood_changed(state: &ServerState, who: &PublicKey) -> Option<ServerEvent> {
    let key = who.as_bytes();
    let (presence, availability) = state.lines.read().unwrap().mood(key);
    let (mut songs, mut away) = (state.presences.write().unwrap(), state.availabilities.write().unwrap());
    if songs.get(key) == presence.as_ref() && away.get(key) == availability.as_ref() { return None; }
    match &presence { Some(p) => { songs.insert(*key, p.clone()); } None => { songs.remove(key); } }
    match &availability { Some(a) => { away.insert(*key, a.clone()); } None => { away.remove(key); } }
    Some(ServerEvent::MemberPresenceUpdated { public_key: who.clone(), presence, availability })
}

/// The newest protocol version any device of `who` speaks. For sending, ask the line itself (`connection::may_receive`).
pub fn best_version(state: &ServerState, who: &[u8; 32]) -> u32 {
    let (lines, versions) = (state.lines.read().unwrap().of(who), state.client_protocol.read().unwrap());
    // Unit tests have no line and note the version under the key itself.
    lines.iter().chain(lines.is_empty().then_some(who)).filter_map(|l| versions.get(l).copied()).max().unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHO: [u8; 32] = [1; 32];

    #[test]
    fn a_person_is_there_until_their_last_line_ends() {
        let mut l = Lines::default();
        assert!(l.open(WHO, [2; 32]).is_empty() && l.open(WHO, [3; 32]).is_empty());
        assert_eq!((l.people(), l.of(&WHO).len()), (1, 2));
        assert_eq!(l.close(&WHO, &[2; 32]), (false, false));
        assert!(l.is_online(&WHO));
        assert_eq!(l.close(&WHO, &[2; 32]), (false, false), "it is gone already");
        assert_eq!(l.close(&WHO, &[3; 32]), (true, false));
        assert_eq!(l.close(&WHO, &[3; 32]), (false, false), "they left once, not twice");
        assert!(!l.is_online(&WHO));
    }

    #[test]
    fn too_many_lines_end_the_oldest() {
        let mut l = Lines::default();
        for n in 0..MOST_LINES as u8 { assert!(l.open(WHO, [n; 32]).is_empty()); }
        assert_eq!(l.open(WHO, [99; 32]), [[0; 32]]);
    }

    #[test]
    fn a_call_belongs_to_the_line_that_joined_last() {
        let mut l = Lines::default();
        l.open(WHO, [2; 32]); l.open(WHO, [3; 32]);
        l.join_call(&WHO, &[2; 32]);
        assert!(l.in_call_elsewhere(&WHO, &[3; 32]) && !l.in_call_elsewhere(&WHO, &[2; 32]));
        assert_eq!(l.close(&WHO, &[3; 32]), (false, false), "the phone goes, the call stays");
        l.open(WHO, [4; 32]); l.join_call(&WHO, &[4; 32]);
        assert_eq!(l.close(&WHO, &[2; 32]), (false, false), "back on a new line before the old one was found dead");
        assert_eq!(l.close(&WHO, &[4; 32]), (true, true));
    }

    #[test]
    fn what_several_devices_say_about_one_person() {
        let mut l = Lines::default();
        let (pc, phone) = ([2; 32], [3; 32]);
        let mut say = |l: &mut Lines, id, a: Option<&str>| l.say(&WHO, id, None, a.map(str::to_string)).1;
        l.open(WHO, pc);
        assert_eq!(say(&mut l, &pc, Some("away")).as_deref(), Some("away"));
        l.open(WHO, phone);
        assert_eq!(l.mood(&WHO).1, None, "on the phone now");
        assert_eq!(say(&mut l, &phone, Some("away")).as_deref(), Some("away"));
        assert_eq!(say(&mut l, &phone, Some("busy")).as_deref(), Some("busy"));
        assert_eq!(say(&mut l, &pc, None).as_deref(), Some("busy"));
        l.close(&WHO, &phone);
        assert_eq!(l.mood(&WHO).1, None);
    }
}

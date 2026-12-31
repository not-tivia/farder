//! Standing in for the host (docs/modules/stand-in.md): a copy that also takes ordinary messages while the host is off.
//!
//! The copy itself never changes. The server runs on a second database made from it (`prepare`), and every message it takes is
//! also in a file of signed events (`farder_crypto::held`), which the app hands to the host later. The host decides then. This
//! only keeps out what is plainly wrong: the copy may be half an hour old, so it cannot know everybody's newest event.

use crate::state::ServerState;
use crate::{channels, event_ingest, handlers, messages};
use anyhow::{Context, Result};
use farder_crypto::event_log::{Event, EventPayload};
use farder_crypto::held;
use farder_crypto::identity::PublicKey;
use farder_protocol::server::{ChannelType, MessageInfo};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Messages kept here have ids from here on (they get their real ones from the host), far above any real id and still exact
/// in the app's page. Same number: `HELD_IDS` in `client/src/lib/heldMessages.ts`.
pub const HELD_IDS: u64 = 1 << 52;
/// What one person can leave here, and everybody together.
const MOST_OF_ONE: usize = 1000;
const MOST: usize = 20_000;

pub struct StandIn { path: PathBuf, kept: Mutex<Kept> }

#[derive(Default)]
struct Kept {
    /// Where the good part of the file ends.
    end: u64,
    hashes: HashSet<String>,
    /// The newest event of each device that is kept here.
    heads: HashMap<(PublicKey, String), Event>,
    of: HashMap<PublicKey, usize>,
}

/// The database to run on, made fresh from the copy at `latest`.
pub fn prepare(latest: &Path) -> Result<PathBuf> {
    let to = latest.with_file_name("stand-in.db");
    for f in ["stand-in.db", "stand-in.db-wal", "stand-in.db-shm"] {
        let f = latest.with_file_name(f);
        if f.exists() { std::fs::remove_file(&f).with_context(|| format!("remove {}", f.display()))?; }
    }
    let conn = Connection::open(latest)?;
    conn.execute("VACUUM INTO ?1", [to.to_string_lossy().as_ref()]).context("make the database to stand in with")?;
    Ok(to)
}

impl StandIn {
    /// Take in again what is in the file and not in the copy yet: this app was closed, or the copy is newer than the file.
    pub fn open(conn: &Connection, state: &ServerState, path: &Path) -> Result<Self> {
        conn.execute("DELETE FROM sqlite_sequence WHERE name = 'messages'", [])?;
        conn.execute("INSERT INTO sqlite_sequence (name, seq) VALUES ('messages', ?1)", [HELD_IDS as i64])?;
        let me = StandIn { path: path.to_path_buf(), kept: Mutex::new(Kept { end: held::end(path)?, ..Default::default() }) };
        for event in held::read(path)? {
            // One the copy does not take any more stays in the file: that is for the host to say.
            if let Err(why) = me.check(conn, state, &event).and_then(|new| if new { me.keep(conn, &event) } else { Ok(()) }) {
                tracing::info!("a kept message is not shown: {why:#}");
            }
        }
        Ok(me)
    }

    /// The newest event of this device that is kept here: newer than any in the copy.
    pub fn head(&self, author: &PublicKey, device: &str) -> Option<Event> {
        self.kept.lock().unwrap().heads.get(&(author.clone(), device.to_string())).cloned()
    }

    /// `Ok(true)`: new and fine. `Ok(false)`: known already.
    fn check(&self, conn: &Connection, state: &ServerState, event: &Event) -> Result<bool> {
        let hash = event.hash();
        let kept = self.kept.lock().unwrap();
        if kept.hashes.contains(&hash) || event_ingest::is_stored(conn, &hash)? { return Ok(false); }
        event_ingest::check_ingest_caps(event)?;
        let EventPayload::MessagePosted { channel_id, content, attachments, .. } = &event.core.payload else { anyhow::bail!("only messages can be sent until the host is back") };
        anyhow::ensure!(attachments.is_empty(), "files wait until the host is back");
        anyhow::ensure!(content.len() <= 8000, "message content too long (max 8000 characters)");
        anyhow::ensure!(channels::get_channel(conn, *channel_id)?.is_some_and(|c| c.channel_type != ChannelType::Dm), "only ordinary channels can be written in until the host is back");
        let author = &event.core.author;
        {
            let log = state.log_state.lock().unwrap();
            let log = log.as_ref().context("this server has no signed history, so nothing can be sent until the host is back")?;
            log.check_message_out_of_turn(event)?;
            if let Some((until, _)) = crate::members::is_timed_out(conn, author, crate::handlers::current_unix_ms())? { anyhow::bail!("timed out until {until}"); }
            if let Some(why) = handlers::may_write(conn, author, log.is_owner(author), *channel_id)? { anyhow::bail!(why); }
            if let Some(why) = crate::word_filter::not_allowed(conn, author, log.is_owner(author), *channel_id, content)? { anyhow::bail!(why); }
            // Said now rather than when the host is back. What else a rule does is the host's to do.
            if let Some(why) = crate::rules::heard(conn, crate::rules::Here { server: "", owner: Some(log.owner()) }, author, *channel_id, content, None).stops() { anyhow::bail!(why); }
        }
        // The copy may lack this device's newest events, so its first one here may leave a gap. After that there is none.
        let device = (author.clone(), event.core.device.to_string());
        let before = match kept.heads.get(&device) {
            Some(e) => Some((e.clone(), true)),
            None => event_ingest::load_chain_head(conn, author, &device.1)?.map(|e| (e, false)),
        };
        if let Some((last, kept_here)) = before {
            let next = last.core.seq + 1;
            anyhow::ensure!(event.core.seq == next || (event.core.seq > next && !kept_here), "non-contiguous seq (gap or fork)");
            anyhow::ensure!(event.core.seq > next || event.core.prev.as_deref() == Some(last.hash().as_str()), "prev does not link to the chain head");
        }
        anyhow::ensure!(kept.hashes.len() < MOST && kept.of.get(author).copied().unwrap_or(0) < MOST_OF_ONE, "too many messages are waiting for the host already");
        Ok(true)
    }

    fn keep(&self, conn: &Connection, event: &Event) -> Result<()> {
        event_ingest::derive_message_row(conn, event)?;
        let (mut kept, author) = (self.kept.lock().unwrap(), event.core.author.clone());
        kept.hashes.insert(event.hash());
        *kept.of.entry(author.clone()).or_default() += 1;
        kept.heads.insert((author, event.core.device.to_string()), event.clone());
        Ok(())
    }

    /// `FetchHeld`: what is in the file from there on.
    pub fn since(&self, from: u64) -> Result<(Vec<Event>, u64)> {
        let kept = self.kept.lock().unwrap(); // nothing is written meanwhile
        Ok(held::read_from(&self.path, from, kept.end, 1 << 20)?)
    }

    /// `SubmitEvent`. The answer to an event that is kept already is the same as the first time. Somebody who may keep a copy
    /// (`holder`) also brings what others wrote on theirs; who wrote it shows in the signature, which `check` looks at.
    pub fn take(&self, conn: &Connection, state: &ServerState, member: &PublicKey, holder: bool, event: &Event) -> Result<Option<MessageInfo>> {
        anyhow::ensure!(holder || event.core.author == *member, "somebody else's messages wait for the host");
        if !self.check(conn, state, event)? { return Ok(None); }
        let mut leave = None;
        if let (true, EventPayload::MessagePosted { channel_id, .. }) = (event.core.author == *member, &event.core.payload) {
            let owner = state.log_state.lock().unwrap().as_ref().is_some_and(|l| l.is_owner(member));
            leave = crate::pace::may(conn, state, member, owner, *channel_id, Some(event.core.timestamp))?.map_err(|why| anyhow::anyhow!(why))?;
        }
        {
            let mut kept = self.kept.lock().unwrap();
            kept.end = held::append_at(&self.path, kept.end, event).context("could not keep the message (is the disk full?)")?;
        }
        self.keep(conn, event)?;
        state.pace.wrote(leave);
        let id: i64 = conn.query_row("SELECT id FROM messages WHERE event_hash = ?1", [event.hash()], |r| r.get(0))?;
        messages::get_message(conn, id as u64, member)
    }
}

/// Prepare, open and set the state up to stand in. The database has to be the one from `prepare`.
pub fn start(state: &ServerState, path: &Path) -> Result<()> {
    let stand_in = StandIn::open(&state.db.lock().unwrap(), state, path)?;
    let _ = state.stand_in.set(stand_in);
    Ok(())
}

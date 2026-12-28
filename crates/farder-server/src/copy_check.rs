//! Checking a copy of a server before it is trusted (`farder-server --check-copy`, `farder-replica`, and the app's
//! "Keep a copy of this server on my computer").
//!
//! The file came over the network. It must pass SQLite's own integrity check, and the signed history inside it must
//! replay cleanly; the history's id is the hash of its first record, so a copy of another server is noticed.
use anyhow::{bail, Context, Result};
use farder_crypto::host_term::HostTerm;
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

/// What a sound copy holds.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CopyReport {
    /// The id of the signed history: it says which server this is.
    pub history_id: String,
    pub events: u64,
    /// The hosting term in it (`HostTerm::to_bytes`, hex): the host was promoted once, or this very copy was
    /// (`HostTerm::copy_may_follow` tells).
    pub term: Option<String>,
    /// The attachments the copy refers to (id on the server, SHA-256). Never one with a hash that is not plain hex: it
    /// becomes a path.
    pub files: Vec<(u64, String)>,
}

pub fn check(path: &Path) -> Result<CopyReport> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let ok: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if ok != "ok" { bail!("the copy is damaged: {ok}"); }
    let g = crate::event_ingest::load_genesis(&conn)?.context("the copy has no signed history")?;
    crate::event_ingest::build_log_state(&conn)?.context("the signed history in the copy does not replay cleanly")?;
    let events: i64 = conn.query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?;
    Ok(CopyReport { history_id: g.server_id(), events: events as u64, term: held_term(path).map(|t| hex::encode(t.to_bytes())), files: files(&conn)? })
}

/// The hosting term a copy's database holds, or `None` before any promotion. Unreadable or absent counts as `None`.
pub fn held_term(db: &Path) -> Option<HostTerm> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    crate::promotion::stored_term(&conn).ok()?
}

fn mark(db: &Path) -> std::path::PathBuf { db.with_extension("host") }

/// Written when a copy becomes the host: this very file is the server now, so no copy may be put in its place any more.
pub fn mark_as_host(db: &Path) -> std::io::Result<()> { std::fs::write(mark(db), b"This copy became the host of its server. Do not replace it.\n") }

pub fn is_host(db: &Path) -> bool { mark(db).exists() }

/// See [`CopyReport::files`]. Files the host redacted are left out.
pub fn files(conn: &Connection) -> Result<Vec<(u64, String)>> {
    let redactable = conn.prepare("SELECT 1 FROM pragma_table_info('files') WHERE name = 'redacted_by'")?.exists([])?;
    let sql = if redactable { "SELECT id, hash FROM files WHERE redacted_by IS NULL ORDER BY id" } else { "SELECT id, hash FROM files ORDER BY id" };
    let all = conn.prepare(sql)?.query_map([], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(all.into_iter().filter(|(_, h)| h.len() == 64 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).collect())
}

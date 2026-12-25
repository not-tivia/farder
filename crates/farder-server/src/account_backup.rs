//! A locked copy of a member's account key, kept for them and handed out to whoever shows a code of their
//! authenticator app (docs/account-recovery-design.md).
//!
//! The server can neither open the copy nor make a new one: it is locked with recovery words it never sees, and
//! storing or removing one needs a signature of the account key. What the code adds is that nobody ELSE gets the
//! copy. The host itself (and a relay in between) can read what is stored here; the words are what protects the key.

use anyhow::Result;
use farder_crypto::identity::PublicKey;
use farder_crypto::recovery::{backup_order_bytes, clean_backup_name, BACKUP_BLOB_LEN};
use farder_protocol::server::AccountBackupInfo;
use rusqlite::{params, Connection, OptionalExtension};

const SECRET_LEN: usize = 20;
/// Seconds one code is shown.
const STEP: u64 = 30;
/// How far a signed order's time may be off.
const ORDER_WINDOW: u64 = 5 * 60;
/// This many wrong codes in a row lock the name for `LOCK_SECS`. About one chance in 1,400 a day for somebody who
/// already knows the name, and what they would get is still locked.
const MAX_FAILS: u32 = 10;
const LOCK_SECS: u64 = 3600;

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The six digits an authenticator app shows in time step `step` (RFC 6238: HMAC-SHA1).
fn code_at(secret: &[u8], step: u64) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = ring::hmac::sign(&key, &step.to_be_bytes());
    let h = tag.as_ref();
    let at = (h[19] & 15) as usize;
    let n = u32::from_be_bytes([h[at] & 0x7f, h[at + 1], h[at + 2], h[at + 3]]) % 1_000_000;
    format!("{n:06}")
}

/// The time step `code` is for: the one before, this one or the next (clocks differ). Always does all three.
fn step_of(secret: &[u8], code: &str, now: u64) -> Option<u64> {
    let digits: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let here = now / STEP;
    let mut found = None;
    for step in [here.saturating_sub(1), here, here + 1] {
        if ring::constant_time::verify_slices_are_equal(code_at(secret, step).as_bytes(), digits.as_bytes()).is_ok() { found = Some(step); }
    }
    found
}

pub struct New<'a> {
    pub recovery_id: &'a str,
    pub secret: &'a [u8],
    pub blob: &'a [u8],
    pub code: &'a str,
    pub time: u64,
    pub signature: &'a [u8],
}

type Refusal = &'static str;

/// An order was carried out; it and older ones are no good any more, also after a removal.
fn note_order(conn: &Connection, member: &PublicKey, time: u64) -> Result<()> {
    conn.execute("INSERT INTO account_backup_orders (member, signed_at) VALUES (?1, ?2) ON CONFLICT(member) DO UPDATE SET signed_at = ?2", params![member.as_bytes().as_slice(), time as i64])?;
    Ok(())
}

fn check_order(conn: &Connection, member: &PublicKey, server: &str, order: &[u8], time: u64, signature: &[u8], now: u64) -> Result<std::result::Result<(), Refusal>> {
    // Without an id the order would be good on every other server without one.
    if server.is_empty() { return Ok(Err("this server has no signed history yet, so it cannot keep account backups")); }
    if time.abs_diff(now) > ORDER_WINDOW {
        return Ok(Err("the clock of this computer and the server's are more than 5 minutes apart; set it and try again"));
    }
    if member.verify(order, signature).is_err() {
        return Ok(Err("that was not signed by your account"));
    }
    let last: Option<i64> = conn.query_row("SELECT signed_at FROM account_backup_orders WHERE member = ?1", params![member.as_bytes().as_slice()], |r| r.get(0)).optional()?;
    Ok(if last.is_some_and(|l| time <= l as u64) { Err("that request was already used; try again") } else { Ok(()) })
}

/// Store (or replace) the caller's backup.
pub fn set(conn: &Connection, member: &PublicKey, server: &str, new: New, now: u64) -> Result<std::result::Result<AccountBackupInfo, Refusal>> {
    if new.secret.len() != SECRET_LEN || new.blob.len() != BACKUP_BLOB_LEN || clean_backup_name(new.recovery_id).as_deref() != Some(new.recovery_id) {
        return Ok(Err("that is not an account backup"));
    }
    if crate::members::guest_expiry(conn, member).is_some() || crate::sessions::has_mark(conn, member) {
        return Ok(Err("a temporary member cannot keep an account backup here"));
    }
    let order = backup_order_bytes(server, new.recovery_id, Some((new.secret, new.blob)), new.time);
    if let Err(why) = check_order(conn, member, server, &order, new.time, new.signature, now)? { return Ok(Err(why)); }
    let Some(step) = step_of(new.secret, new.code, now) else {
        return Ok(Err("that code is not right; type the six digits your authenticator app shows now"));
    };
    let pk = member.as_bytes().as_slice();
    // Somebody else's name is refused, never replaced: with "INSERT OR REPLACE" a member could delete another's.
    let taken: i64 = conn.query_row("SELECT COUNT(*) FROM account_backups WHERE recovery_id = ?1 AND member != ?2", params![new.recovery_id, pk], |r| r.get(0))?;
    if taken > 0 { return Ok(Err("that recovery name is taken; start again")); }
    let tx = conn.unchecked_transaction()?;
    note_order(&tx, member, new.time)?;
    tx.execute(
        "INSERT INTO account_backups (member, recovery_id, secret, blob, last_step, created_at) VALUES (?1,?2,?3,?4,?5,?6)
         ON CONFLICT(member) DO UPDATE SET recovery_id = ?2, secret = ?3, blob = ?4, last_step = ?5, created_at = ?6, fails = 0, locked_until = 0",
        params![pk, new.recovery_id, new.secret, new.blob, step as i64, now as i64],
    )?;
    tx.commit()?;
    Ok(status(conn, member)?.ok_or("the backup was not stored"))
}

pub fn status(conn: &Connection, member: &PublicKey) -> Result<Option<AccountBackupInfo>> {
    Ok(conn
        .query_row("SELECT recovery_id, created_at, last_opened FROM account_backups WHERE member = ?1", params![member.as_bytes().as_slice()], |r| {
            Ok(AccountBackupInfo { recovery_id: r.get(0)?, created_at: r.get::<_, i64>(1)? as u64, last_opened: r.get::<_, Option<i64>>(2)?.map(|v| v as u64) })
        })
        .optional()?)
}

pub fn remove(conn: &Connection, member: &PublicKey, server: &str, recovery_id: &str, time: u64, signature: &[u8], now: u64) -> Result<std::result::Result<(), Refusal>> {
    if let Err(why) = check_order(conn, member, server, &backup_order_bytes(server, recovery_id, None, time), time, signature, now)? { return Ok(Err(why)); }
    let tx = conn.unchecked_transaction()?;
    let n = tx.execute("DELETE FROM account_backups WHERE member = ?1 AND recovery_id = ?2", params![member.as_bytes().as_slice(), recovery_id])?;
    if n == 1 { note_order(&tx, member, time)?; }
    tx.commit()?;
    Ok(if n == 1 { Ok(()) } else { Err("there is no such backup of yours here") })
}

/// The member left, was kicked or banned, or asked to be forgotten.
pub fn forget(conn: &Connection, member: &PublicKey) -> Result<()> {
    conn.execute("DELETE FROM account_backups WHERE member = ?1", params![member.as_bytes().as_slice()])?;
    Ok(())
}

/// Hand out a locked copy: (whose, the copy, when). `None` for every refusal, a failed write included: a code that
/// could not be marked as used must not open anything. Call with the database lock held, so a code works once.
pub fn fetch(conn: &Connection, recovery_id: &str, code: &str, now: u64) -> Option<(PublicKey, Vec<u8>, u64)> {
    fetch_inner(conn, recovery_id, code, now).unwrap_or_else(|e| {
        tracing::warn!("account backup request failed: {e:#}");
        None
    })
}

fn fetch_inner(conn: &Connection, recovery_id: &str, code: &str, now: u64) -> Result<Option<(PublicKey, Vec<u8>, u64)>> {
    let name = clean_backup_name(recovery_id).unwrap_or_default();
    let row = conn
        .query_row(
            "SELECT b.member, b.secret, b.blob, b.last_step, b.fails, b.locked_until FROM account_backups b
             JOIN members m ON m.public_key = b.member WHERE b.recovery_id = ?1 AND m.banned = 0 AND m.revoked = 0",
            params![name],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, i64>(3)? as u64, r.get::<_, u32>(4)?, r.get::<_, i64>(5)? as u64)),
        )
        .optional()?;
    let Some((member, secret, blob, last_step, fails, locked_until)) = row else {
        // The same work as for a wrong code, so the time it takes does not tell whether the name exists.
        let _ = step_of(&[0; SECRET_LEN], code, now);
        conn.execute("INSERT INTO account_backup_misses (id, n) VALUES (1, 1) ON CONFLICT(id) DO UPDATE SET n = n + 1", [])?;
        return Ok(None);
    };
    let step = step_of(&secret, code, now);
    // While locked nothing counts, not even a right code, and trying does not make the lock longer.
    if now < locked_until {
        conn.execute("UPDATE account_backups SET locked_until = ?2 WHERE recovery_id = ?1", params![name, locked_until as i64])?; // the same work again
        return Ok(None);
    }
    let fails = if locked_until > 0 { 0 } else { fails };
    match step {
        Some(step) if step > last_step => {
            let n = conn.execute(
                "UPDATE account_backups SET last_step = ?2, fails = 0, locked_until = 0, last_opened = ?3 WHERE recovery_id = ?1 AND last_step < ?2",
                params![name, step as i64, now as i64],
            )?;
            if n != 1 { return Ok(None); }
            let key: [u8; 32] = member.as_slice().try_into()?;
            Ok(Some((PublicKey::from_bytes(key), blob, now)))
        }
        _ => {
            let fails = fails + 1;
            let until = if fails >= MAX_FAILS { now + LOCK_SECS } else { 0 };
            conn.execute("UPDATE account_backups SET fails = ?2, locked_until = ?3 WHERE recovery_id = ?1", params![name, fails, until as i64])?;
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farder_crypto::identity::Keypair;

    const T: u64 = 1_800_000_000;
    const S1: [u8; 20] = [1; 20];
    const S2: [u8; 20] = [2; 20];

    fn db(members: &[&Keypair]) -> Connection {
        let c = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&c).unwrap();
        for m in members { crate::members::register_member(&c, &m.public_key(), "x").unwrap(); }
        c
    }
    fn put(c: &Connection, k: &Keypair, name: &str, secret: &[u8; 20], at: u64) -> std::result::Result<AccountBackupInfo, Refusal> {
        let blob = [secret[0]; BACKUP_BLOB_LEN];
        let signature = k.sign(&backup_order_bytes("srv", name, Some((secret, &blob)), at));
        set(c, &k.public_key(), "srv", New { recovery_id: name, secret, blob: &blob, code: &code_at(secret, at / STEP), time: at, signature: &signature }, at).unwrap()
    }

    #[test]
    fn codes_match_the_standard() {
        // RFC 6238, appendix B (SHA-1), last six digits.
        for (time, code) in [(59u64, "287082"), (1111111109, "081804"), (1234567890, "005924"), (20000000000, "353130")] {
            assert_eq!(code_at(b"12345678901234567890", time / 30), code);
        }
    }

    #[test]
    fn a_code_opens_the_copy_once_and_the_owner_can_see_it() {
        let a = Keypair::generate();
        let c = db(&[&a]);
        put(&c, &a, "AAAAABBBBB", &S1, T).unwrap();
        assert!(fetch(&c, "AAAAABBBBB", &code_at(&S1, T / STEP), T + 1).is_none(), "the code typed while setting up is used up");
        let later = T + 60;
        let code = code_at(&S1, later / STEP);
        let (who, blob, _) = fetch(&c, "aaaaa-bbbbb", &code, later).expect("a fresh code opens it");
        assert_eq!((who, blob), (a.public_key(), vec![1; BACKUP_BLOB_LEN]));
        assert!(fetch(&c, "AAAAABBBBB", &code, later).is_none(), "not twice");
        assert_eq!(status(&c, &a.public_key()).unwrap().unwrap().last_opened, Some(later));
        // Replacing the backup does not wipe that trace.
        assert_eq!(put(&c, &a, "CCCCCDDDDD", &S2, later + 1).unwrap().last_opened, Some(later));
        assert!(fetch(&c, "AAAAABBBBB", &code_at(&S1, later / STEP + 1), later + 30).is_none(), "the old name is gone");
    }

    #[test]
    fn ten_wrong_codes_lock_for_an_hour_and_trying_on_does_not_make_it_longer() {
        let a = Keypair::generate();
        let c = db(&[&a]);
        put(&c, &a, "AAAAABBBBB", &S1, T).unwrap();
        let t = T + 300;
        let wrong = (0..).map(|n| format!("{n:06}")).find(|w| step_of(&S1, w, t).is_none()).unwrap();
        for _ in 0..10 { assert!(fetch(&c, "AAAAABBBBB", &wrong, t).is_none()); }
        assert!(fetch(&c, "AAAAABBBBB", &code_at(&S1, t / STEP), t).is_none(), "locked, even for the right code");
        for m in 1..60 { assert!(fetch(&c, "AAAAABBBBB", "000000", t + m * 60).is_none()); }
        let after = t + LOCK_SECS;
        assert!(fetch(&c, "AAAAABBBBB", &code_at(&S1, after / STEP), after).is_some());
    }

    #[test]
    fn nobody_can_replace_or_remove_somebody_elses() {
        let (a, b) = (Keypair::generate(), Keypair::generate());
        let c = db(&[&a, &b]);
        put(&c, &a, "AAAAABBBBB", &S1, T).unwrap();
        assert!(put(&c, &b, "AAAAABBBBB", &S2, T).is_err(), "a taken name");
        let forged = b.sign(&backup_order_bytes("srv", "AAAAABBBBB", None, T + 5));
        assert!(remove(&c, &b.public_key(), "srv", "AAAAABBBBB", T + 5, &forged, T + 5).unwrap().is_err());
        assert!(remove(&c, &a.public_key(), "srv", "AAAAABBBBB", T + 5, &forged, T + 5).unwrap().is_err(), "being signed in is not enough: the key has to sign");
        assert!(status(&c, &a.public_key()).unwrap().is_some());
        let elsewhere = a.sign(&backup_order_bytes("other", "AAAAABBBBB", None, T + 5));
        assert!(remove(&c, &a.public_key(), "srv", "AAAAABBBBB", T + 5, &elsewhere, T + 5).unwrap().is_err(), "signed for another server");
        let mine = a.sign(&backup_order_bytes("srv", "AAAAABBBBB", None, T + 5));
        assert!(remove(&c, &a.public_key(), "srv", "AAAAABBBBB", T + 5, &mine, T + 1000).unwrap().is_err(), "too old");
        assert!(remove(&c, &a.public_key(), "srv", "AAAAABBBBB", T + 5, &mine, T + 5).unwrap().is_ok());
        assert!(status(&c, &a.public_key()).unwrap().is_none());
        // A relay that saw the first order cannot put the copy back.
        let blob = [S1[0]; BACKUP_BLOB_LEN];
        let first = a.sign(&backup_order_bytes("srv", "AAAAABBBBB", Some((&S1, &blob)), T));
        let again = New { recovery_id: "AAAAABBBBB", secret: &S1, blob: &blob, code: &code_at(&S1, T / STEP + 1), time: T, signature: &first };
        assert!(set(&c, &a.public_key(), "srv", again, T + 30).unwrap().is_err());
        let nowhere = a.sign(&backup_order_bytes("", "AAAAABBBBB", Some((&S1, &blob)), T + 40));
        let none = New { recovery_id: "AAAAABBBBB", secret: &S1, blob: &blob, code: &code_at(&S1, T / STEP + 1), time: T + 40, signature: &nowhere };
        assert!(set(&c, &a.public_key(), "", none, T + 40).unwrap().is_err(), "no id, no order");
    }

    #[test]
    fn leaving_or_a_ban_ends_it_and_a_failed_write_opens_nothing() {
        let (a, b) = (Keypair::generate(), Keypair::generate());
        let c = db(&[&a, &b]);
        put(&c, &a, "AAAAABBBBB", &S1, T).unwrap();
        put(&c, &b, "CCCCCDDDDD", &S2, T).unwrap();
        let t = T + 90;
        c.execute_batch("PRAGMA query_only = 1").unwrap();
        assert!(fetch(&c, "AAAAABBBBB", &code_at(&S1, t / STEP), t).is_none(), "cannot mark the code as used");
        c.execute_batch("PRAGMA query_only = 0").unwrap();
        crate::members::ban_member(&c, &a.public_key(), None).unwrap();
        crate::members::remove_member(&c, &b.public_key()).unwrap();
        assert!(fetch(&c, "AAAAABBBBB", &code_at(&S1, t / STEP), t).is_none());
        assert!(fetch(&c, "CCCCCDDDDD", &code_at(&S2, t / STEP), t).is_none());
        assert_eq!(c.query_row("SELECT COUNT(*) FROM account_backups", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn a_wrong_code_or_shape_stores_nothing_and_secrets_stay_out_of_logs() {
        let a = Keypair::generate();
        let c = db(&[&a]);
        let blob = [1; BACKUP_BLOB_LEN];
        let signature = a.sign(&backup_order_bytes("srv", "AAAAABBBBB", Some((&S1, &blob)), T));
        let wrong = if step_of(&S1, "000000", T).is_none() { "000000" } else { "000001" };
        assert!(set(&c, &a.public_key(), "srv", New { recovery_id: "AAAAABBBBB", secret: &S1, blob: &blob, code: wrong, time: T, signature: &signature }, T).unwrap().is_err());
        assert!(set(&c, &a.public_key(), "srv", New { recovery_id: "AAAAABBBBB", secret: &S1, blob: &[1; 300], code: wrong, time: T, signature: &signature }, T).unwrap().is_err());
        assert!(status(&c, &a.public_key()).unwrap().is_none());
        let shown = format!("{:?}", farder_protocol::server::Hidden("123456".to_string()));
        assert!(!shown.contains("123456"));
    }
}

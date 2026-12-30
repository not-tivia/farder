//! When too many people join at once, nobody new comes in for a while (docs/modules/server-safety.md). Set in Server Settings, Helpers.
use anyhow::Result;
use farder_crypto::identity::PublicKey;
use rusqlite::{params, Connection};

use crate::{handlers, helpers, members, permissions};

/// People who are told about it.
const TOLD: usize = 20;

/// Why nobody new may come in now, if that is so. For who is no member yet.
pub fn shut(conn: &Connection, now: u64) -> Result<Option<String>> {
    let until = helpers::get(conn)?.crowd.closed_until;
    if until <= now { return Ok(None); }
    let minutes = (until - now).div_ceil(60);
    let wait = match minutes { 1 => "a minute".to_string(), 2..=119 => format!("{minutes} minutes"), _ => format!("{} hours", minutes.div_ceil(60)) };
    Ok(Some(format!("this server lets nobody new in at the moment. Try the same invite again in {wait}")))
}

/// Somebody new came in. Closes the door if that was one too many, and tells those who run the server.
pub fn came_in(conn: &Connection, owner: Option<&PublicKey>, now: u64) -> Result<()> {
    let crowd = helpers::get(conn)?.crowd;
    if crowd.most == 0 || crowd.closed_until > now { return Ok(()); }
    let since = now.saturating_sub(crowd.minutes as u64 * 60).max(crowd.counted_from);
    let came: u32 = conn.query_row("SELECT COUNT(*) FROM members WHERE is_bot = 0 AND joined_at >= ?1", params![since as i64], |r| r.get(0))?;
    if came < crowd.most { return Ok(()); }
    helpers::shut_door(conn, crowd.close_minutes, now)?;
    let text = format!("{came} new people joined within {} minutes, so nobody new can join for the next {} minutes. They are in the member list. You can open the door again, or keep it shut for longer, \
        in Server Settings, Helpers, \"When too many people join at once\".", crowd.minutes, crowd.close_minutes);
    let mut told = 0;
    for m in members::list_members(conn)? {
        if told == TOLD { break; }
        let runs = owner == Some(&m.public_key) || !m.is_bot && permissions::has(handlers::resolve_base_perms(conn, &m.public_key, false)?, permissions::MANAGE_SERVER);
        if runs { helpers::tell(conn, &m.public_key, &text)?; told += 1; }
    }
    // Nobody did it: the row is by the owner, like other things the server does for them.
    if let Some(o) = owner { crate::audit::insert(conn, o, None, "too_many_joined", serde_json::json!({ "people": came, "minutes": crowd.minutes, "closed_minutes": crowd.close_minutes }))?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use farder_crypto::identity::Keypair;
    use farder_protocol::server::HelperChange;

    fn come(conn: &Connection, at: u64, owner: &PublicKey) -> bool {
        if shut(conn, at).unwrap().is_some() { return false; }
        let k = Keypair::generate().public_key();
        members::register_member(conn, &k, "New").unwrap();
        conn.execute("UPDATE members SET joined_at = ?2 WHERE public_key = ?1", params![k.as_bytes().as_slice(), at as i64]).unwrap();
        came_in(conn, Some(owner), at).unwrap();
        true
    }

    #[test]
    fn too_many_at_once_shut_the_door_until_it_is_time_or_somebody_opens_it() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let owner = Keypair::generate().public_key();
        members::register_member(&conn, &owner, "Owner").unwrap();
        conn.execute("UPDATE members SET joined_at = 0", []).unwrap();
        for n in 0..50 { assert!(come(&conn, 1_000 + n, &owner), "off until somebody sets it"); }

        let set = |c, now| helpers::set_at(&conn, &owner, true, c, now).unwrap();
        for bad in [(1, 10, 60), (5, 0, 60), (5, 10, 0), (5, 2000, 60)] { assert!(set(HelperChange::Crowd { most: bad.0, minutes: bad.1, close_minutes: bad.2 }, 10_000).is_err(), "{bad:?}"); }
        set(HelperChange::Crowd { most: 3, minutes: 10, close_minutes: 30 }, 10_000).unwrap();
        // Slowly is fine: never three within ten minutes.
        for n in 0..6 { assert!(come(&conn, 20_000 + n * 400, &owner)); }
        // At once is not: the third is still in, the fourth is not.
        for n in 0..3 { assert!(come(&conn, 50_000 + n, &owner)); }
        assert!(!come(&conn, 50_003, &owner));
        assert!(shut(&conn, 50_003).unwrap().unwrap().contains("30 minutes"));
        let told = helpers::take_outbox(&conn).unwrap();
        assert!(told.len() == 1 && told[0].0 == owner && told[0].1.contains("3 new people"), "{told:?}");
        assert!(!come(&conn, 50_002 + 1799, &owner));
        assert!(come(&conn, 50_002 + 1800, &owner), "the time is over");

        for n in 0..3 { come(&conn, 90_000 + n, &owner); }
        assert!(!come(&conn, 90_010, &owner));
        set(HelperChange::Door { closed_minutes: 0 }, 90_020).unwrap();
        assert!(come(&conn, 90_021, &owner), "those before are not counted again");
        assert!(come(&conn, 90_022, &owner));
        // By hand, without any limit set.
        set(HelperChange::Crowd { most: 0, minutes: 10, close_minutes: 30 }, 90_030).unwrap();
        set(HelperChange::Door { closed_minutes: 180 }, 90_040).unwrap();
        assert!(shut(&conn, 90_041).unwrap().unwrap().contains("3 hours"));
    }
}

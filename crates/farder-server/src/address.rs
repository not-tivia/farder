//! This server's right to its relay address, also after a copy took over (`farder_crypto::address_claim`). Kept in the
//! database (`server_settings.address_claim`), so every copy has it.

use crate::state::ServerState;
use anyhow::{Context, Result};
use farder_crypto::{address_claim::AddressClaim, identity::Keypair};
use rusqlite::Connection;

const SETTING: &str = "address_claim";

pub fn stored(conn: &Connection) -> Result<Option<AddressClaim>> {
    crate::db::get_setting(conn, SETTING)?.map(|h| AddressClaim::from_bytes(&hex::decode(h)?)).transpose()
}

fn save(conn: &Connection, claim: &AddressClaim) -> Result<()> {
    crate::db::set_setting(conn, SETTING, &hex::encode(claim.to_bytes()))
}

/// The claim as it should be now: made the first time, and said again when the owner changed. A read-only copy only passes on
/// what it has. `None`: no signed history, so nobody could ever take over.
pub fn renew(conn: &Connection, state: &ServerState) -> Result<Option<AddressClaim>> {
    let held = stored(conn)?;
    let Some(key) = state.server_key.get().filter(|_| !state.is_read_only()) else { return Ok(held) };
    let Some((history, owner)) = state.log_state.lock().unwrap().as_ref().map(|l| (l.server_id().clone(), l.owner().clone())) else { return Ok(held) };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mine = *key.public_key().as_bytes();
    let next = match &held {
        Some(c) if c.address().is_some_and(|a| c.check(&a).is_ok_and(|h| h.host == mine)) => c.with_owner(key, &owner, now),
        // A host that was promoted without a claim (its copy is older than claims) has no right to the first host's address.
        // Anything else is a server that moved to a new folder without its key: a new address.
        _ if crate::promotion::stored_term(conn)?.is_some() => return Ok(held),
        _ => AddressClaim::first(key, history, owner, now),
    };
    if held.as_ref() != Some(&next) { save(conn, &next)?; }
    Ok(Some(next))
}

/// This copy was just made the host by `term` (already checked): its claim says so from now on.
pub fn take_over(conn: &Connection, term: &farder_crypto::host_term::HostTerm) -> Result<()> {
    let claim = stored(conn)?.context("this copy is from before addresses could move")?;
    save(conn, &claim.with_term(term.clone())?)
}

/// The address that a term signed by the owner would bring to this copy.
pub fn movable(conn: &Connection, state: &ServerState) -> Option<[u8; 32]> {
    let owner = state.log_state.lock().unwrap().as_ref()?.owner().clone();
    let claim = stored(conn).ok()??;
    claim.steps.iter().any(|s| s.statement.owner == owner).then(|| claim.address())?
}

/// The address of the first host, once this machine is the host in its place.
pub fn taken_over(conn: &Connection, state: &ServerState) -> Result<Option<[u8; 32]>> {
    let Some(key) = state.server_key.get().filter(|_| !state.is_read_only()) else { return Ok(None) };
    let mine = *key.public_key().as_bytes();
    let Some(claim) = stored(conn)? else { return Ok(None) };
    let Some(address) = claim.address().filter(|a| a != &mine) else { return Ok(None) };
    Ok((claim.check(&address)?.host == mine).then_some(address))
}

/// A relay refused this server its address and showed why. If the owner really did make another machine the host, this one
/// goes read-only.
pub fn newer_host(conn: &Connection, state: &ServerState, address: &[u8; 32], claim: &[u8]) -> Result<(), String> {
    let claim = AddressClaim::from_bytes(claim).map_err(|e| e.to_string())?;
    claim.check(address).map_err(|e| e.to_string())?;
    let term = claim.term().ok_or("it names no other host")?;
    if crate::promotion::stored_term(conn).ok().flatten().is_some_and(|t| t.term >= term.term) { return Ok(()); }
    crate::promotion::notify(conn, state, term.clone())
}

/// What to show a relay for `address`: the claim, or `None` for this machine's own key alone.
pub fn claim_for(conn: &Connection, state: &ServerState, server_key: &Keypair, address: &[u8; 32]) -> Result<Option<AddressClaim>> {
    let mine = server_key.public_key();
    Ok(renew(conn, state)?.filter(|c| c.address() == Some(*address) && c.check(address).is_ok_and(|h| &h.host == mine.as_bytes())))
}

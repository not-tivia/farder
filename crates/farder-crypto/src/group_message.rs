//! Messages of a group chat, locked for each member separately.
//!
//! Every message gets a key of its own. That key is wrapped once per member with the secret the writer shares with that
//! member (the one direct messages use, kept apart by a label of its own). So whoever joins later cannot read what was written before,
//! and there is no group key that must change when somebody leaves.
//!
//! The wrapped part also carries a fingerprint of the channel and the locked text. Only the writer can make it for a given reader,
//! so another member, who does know the message key, cannot put other words in the writer's mouth, and the server cannot move a
//! message into another group.
//!
//! Text form: `g1.` + hex of `count (1) | count * (first 8 bytes of the member's key | wrapped (92)) | locked text`.

use anyhow::{bail, Result};
use sha2::{Digest, Sha256};

use crate::encryption::{decrypt, encrypt};
use crate::key_exchange::derive_dm_shared_secret;

/// The most people in a group. (Ten until 2026-12-29: an older app cannot read a message locked for more.)
pub const GROUP_MAX: usize = 25;
const MARK: &str = "g1.";
const WRAPPED: usize = 12 + 64 + 16;
const SLOT: usize = 8 + WRAPPED;
/// How many letters of a locked message the keys for a full group take.
pub const KEYS_MAX: usize = 3 + 2 * (1 + GROUP_MAX * SLOT);

fn pair_key(our_sk: &[u8; 32], their_pk: &[u8; 32]) -> Result<[u8; 32]> {
    let shared = derive_dm_shared_secret(our_sk, their_pk).map_err(|e| anyhow::anyhow!(e))?;
    Ok(Sha256::new().chain_update(b"farder group message key v1").chain_update(shared).finalize().into())
}

fn fingerprint(channel_id: u64, locked: &[u8]) -> [u8; 32] {
    Sha256::new().chain_update(b"farder group message v1").chain_update(channel_id.to_be_bytes()).chain_update(locked).finalize().into()
}

/// Locks `text` for `members` (which includes the writer, who wants to read it again).
pub fn seal(our_sk: &[u8; 32], channel_id: u64, members: &[[u8; 32]], text: &str) -> Result<String> {
    if members.is_empty() || members.len() > GROUP_MAX {
        bail!("a group has 1 to {GROUP_MAX} people");
    }
    let key: [u8; 32] = rand::random();
    let locked = encrypt(&key, text.as_bytes())?;
    let inside = [key, fingerprint(channel_id, &locked)].concat();
    let mut out = vec![members.len() as u8];
    for pk in members {
        out.extend_from_slice(&pk[..8]);
        out.extend_from_slice(&encrypt(&pair_key(our_sk, pk)?, &inside)?);
    }
    out.extend_from_slice(&locked);
    Ok(format!("{MARK}{}", hex::encode(out)))
}

/// Whom a message is locked for: the first 8 bytes of each key. `None`: not a group message. Anybody can see this much.
pub fn readers(sealed: &str) -> Option<Vec<[u8; 8]>> {
    let data = hex::decode(sealed.strip_prefix(MARK)?).ok()?;
    let count = *data.first()? as usize;
    if count == 0 || count > GROUP_MAX || data.len() < 1 + count * SLOT { return None; }
    Some(data[1..1 + count * SLOT].chunks(SLOT).map(|s| s[..8].try_into().unwrap()).collect())
}

/// Opens a message by `author`. An error: not for us (written before we joined), changed on the way, or not a group message.
pub fn open(our_sk: &[u8; 32], our_pk: &[u8; 32], channel_id: u64, author: &[u8; 32], sealed: &str) -> Result<String> {
    let Some(data) = sealed.strip_prefix(MARK) else { bail!("not a group message") };
    let data = hex::decode(data)?;
    let count = *data.first().unwrap_or(&0) as usize;
    if count == 0 || count > GROUP_MAX || data.len() < 1 + count * SLOT {
        bail!("not a group message");
    }
    let (slots, locked) = data[1..].split_at(count * SLOT);
    let pair = pair_key(our_sk, author)?;
    let inside = slots.chunks(SLOT).filter(|s| s[..8] == our_pk[..8]).find_map(|s| decrypt(&pair, &s[8..]).ok());
    let Some(inside) = inside.filter(|i| i.len() == 64) else { bail!("not written for us") };
    if inside[32..] != fingerprint(channel_id, locked) {
        bail!("changed on the way");
    }
    Ok(String::from_utf8(decrypt(inside[..32].try_into()?, locked)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    fn person() -> ([u8; 32], [u8; 32]) {
        let sk = SigningKey::generate(&mut rand::rngs::OsRng);
        (sk.to_bytes(), sk.verifying_key().to_bytes())
    }

    #[test]
    fn every_member_reads_it_and_nobody_else() {
        let (a, b, c, late) = (person(), person(), person(), person());
        let sealed = seal(&a.0, 7, &[a.1, b.1, c.1], "hello \u{1F44B}").unwrap();
        for who in [a, b, c] {
            assert_eq!(open(&who.0, &who.1, 7, &a.1, &sealed).unwrap(), "hello \u{1F44B}");
        }
        assert!(open(&late.0, &late.1, 7, &a.1, &sealed).is_err());
        // Put under somebody else's name, or into another group.
        assert!(open(&b.0, &b.1, 7, &c.1, &sealed).is_err());
        assert!(open(&b.0, &b.1, 8, &a.1, &sealed).is_err());
    }

    #[test]
    fn a_full_group_reads_a_long_line_that_fits_the_server() {
        let all: Vec<_> = (0..GROUP_MAX).map(|_| person()).collect();
        let keys: Vec<_> = all.iter().map(|p| p.1).collect();
        let words = "x".repeat(3900);
        let sealed = seal(&all[0].0, 7, &keys, &words).unwrap();
        assert!(sealed.len() <= 8000 + KEYS_MAX, "{}", sealed.len());
        for who in &all { assert_eq!(open(&who.0, &who.1, 7, &all[0].1, &sealed).unwrap(), words); }
    }

    #[test]
    fn a_member_cannot_change_the_words_of_another() {
        let (a, b, c) = (person(), person(), person());
        let sealed = seal(&a.0, 7, &[a.1, b.1, c.1], "meet at 8").unwrap();
        // B knows the key of the message, and puts other words behind the same wrapped keys.
        let data = hex::decode(&sealed[3..]).unwrap();
        let slot = &data[1 + SLOT..1 + 2 * SLOT];
        let inside = decrypt(&pair_key(&b.0, &a.1).unwrap(), &slot[8..]).unwrap();
        let mut forged = data[..1 + 3 * SLOT].to_vec();
        forged.extend(encrypt(inside[..32].try_into().unwrap(), b"meet at 9").unwrap());
        assert!(open(&c.0, &c.1, 7, &a.1, &format!("g1.{}", hex::encode(forged))).is_err());
    }

    #[test]
    fn rubbish_is_refused_without_a_panic() {
        let a = person();
        for s in ["", "g1.", "g1.zz", "g1.00", "g1.ff", "g1.01", "g1.0a00", "hello"] {
            assert!(open(&a.0, &a.1, 1, &a.1, s).is_err(), "{s}");
        }
        assert!(seal(&a.0, 1, &[], "x").is_err());
        assert!(seal(&a.0, 1, &[a.1; GROUP_MAX + 1], "x").is_err());
    }
}

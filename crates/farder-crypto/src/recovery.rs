//! Human-writable recovery phrase for the identity key (BIP39, 24 words).
//!
//! The 32-byte Ed25519 signing key is used directly as BIP39 entropy, so the
//! phrase encodes the key itself and is as sensitive as the key. The BIP39
//! checksum catches typos when the user restores.

use anyhow::{anyhow, Result};
use bip39::Mnemonic;
use aes_gcm::{aead::{Aead, KeyInit, Payload}, Aes256Gcm, Nonce};
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

// ---------------------------------------------------------------------------
// The locked copy of the key that a server keeps (docs/account-recovery-design.md)
// ---------------------------------------------------------------------------

/// version (1) + salt (16) + nonce (12) + key (32) + tag (16)
pub const BACKUP_BLOB_LEN: usize = 77;
const BACKUP_VERSION: u8 = 1;
/// 11 bits a word: 66 bits, and Argon2id on top. Whoever has the copy may guess for ever, so the words are
/// always generated, never chosen by the person.
pub const BACKUP_WORDS: usize = 6;
/// No 0/O, 1/I/L, U: read off a small screen and typed.
const NAME_ALPHABET: &[u8; 30] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
pub const BACKUP_NAME_LEN: usize = 10;

/// New random recovery words.
pub fn new_backup_words() -> String {
    use rand::seq::SliceRandom;
    let list = bip39::Language::English.word_list();
    let mut rng = rand::rngs::OsRng;
    (0..BACKUP_WORDS).map(|_| *list.choose(&mut rng).expect("the list has words")).collect::<Vec<_>>().join(" ")
}

/// What the person typed, in the one form that is hashed; an error names the first word that is not in the list.
pub fn clean_backup_words(typed: &str) -> Result<String> {
    let words: Vec<String> = typed.split_whitespace().map(|w| w.to_lowercase()).collect();
    if let Some(bad) = words.iter().find(|w| bip39::Language::English.find_word(w).is_none()) {
        return Err(anyhow!("\"{bad}\" is not one of the recovery words; check the spelling"));
    }
    if words.len() != BACKUP_WORDS {
        return Err(anyhow!("there are {BACKUP_WORDS} recovery words, not {}", words.len()));
    }
    Ok(words.join(" "))
}

/// A new random recovery name (about 49 bits), without the dash it is shown with.
pub fn new_backup_name() -> String {
    use rand::seq::SliceRandom;
    let mut rng = rand::rngs::OsRng;
    (0..BACKUP_NAME_LEN).map(|_| *NAME_ALPHABET.choose(&mut rng).expect("not empty") as char).collect()
}

/// What the person typed -> the stored form, or `None` if it cannot be a recovery name.
pub fn clean_backup_name(typed: &str) -> Option<String> {
    let s: String = typed.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_uppercase()).collect();
    (s.len() == BACKUP_NAME_LEN && s.bytes().all(|b| NAME_ALPHABET.contains(&b))).then_some(s)
}

fn backup_key(words: &str, salt: &[u8]) -> Result<[u8; 32]> {
    // 256 MiB, 4 passes: fixed by the version byte, never read from the copy.
    let params = argon2::Params::new(256 * 1024, 4, 1, Some(32)).map_err(|e| anyhow!("argon2: {e}"))?;
    let mut key = [0u8; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into(words.as_bytes(), salt, &mut key)
        .map_err(|e| anyhow!("argon2: {e}"))?;
    Ok(key)
}

fn backup_aad(name: &str) -> Vec<u8> {
    [b"farder account backup v1|".as_slice(), name.as_bytes()].concat()
}

/// Lock `key` with the recovery words, for the backup called `name`. Slow on purpose.
pub fn seal_backup(key: &[u8; 32], words: &str, name: &str) -> Result<Vec<u8>> {
    let salt: [u8; 16] = rand::random();
    let nonce: [u8; 12] = rand::random();
    let mut k = backup_key(&clean_backup_words(words)?, &salt)?;
    let sealed = Aes256Gcm::new_from_slice(&k)
        .map_err(|e| anyhow!("cipher: {e}"))?
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: key, aad: &backup_aad(name) })
        .map_err(|_| anyhow!("could not lock the copy"))?;
    k.zeroize();
    Ok([&[BACKUP_VERSION][..], &salt, &nonce, &sealed].concat())
}

/// Open a locked copy. The shape is checked before the slow part.
pub fn open_backup(blob: &[u8], words: &str, name: &str) -> Result<[u8; 32]> {
    if blob.len() != BACKUP_BLOB_LEN || blob[0] != BACKUP_VERSION {
        return Err(anyhow!("this is not a backup this version of Farder can open"));
    }
    let mut k = backup_key(&clean_backup_words(words)?, &blob[1..17])?;
    let opened = Aes256Gcm::new_from_slice(&k)
        .map_err(|e| anyhow!("cipher: {e}"))?
        .decrypt(Nonce::from_slice(&blob[17..29]), Payload { msg: &blob[29..], aad: &backup_aad(name) });
    k.zeroize();
    opened.map_err(|_| anyhow!("those recovery words do not open this backup"))?.try_into().map_err(|_| anyhow!("the backup holds something else"))
}

/// What the account key signs to store (`secret` and `blob` given) or remove a backup. The login alone is not
/// enough: this signature needs the key itself and names the server it is for. It is longer than
/// 32 bytes, so it can never be passed off as the answer to a login challenge, nor the other way round.
pub fn backup_order_bytes(server: &str, name: &str, content: Option<(&[u8], &[u8])>, time: u64) -> Vec<u8> {
    let mut h = Sha256::new();
    if let Some((secret, blob)) = content {
        h.update((secret.len() as u64).to_be_bytes());
        h.update(secret);
        h.update(blob);
    }
    let what: &[u8] = if content.is_some() { b"set" } else { b"remove" };
    let mut out = b"farder account backup order v1".to_vec();
    for part in [what, server.as_bytes(), name.as_bytes(), h.finalize().as_slice(), &time.to_be_bytes()] {
        out.extend((part.len() as u32).to_be_bytes());
        out.extend(part);
    }
    out
}

/// Encode a 32-byte key as a 24-word BIP39 phrase.
pub fn phrase_from_key(key: &[u8; 32]) -> Result<String> {
    let mnemonic =
        Mnemonic::from_entropy(key).map_err(|e| anyhow!("failed to build recovery phrase: {e}"))?;
    Ok(mnemonic.to_string())
}

/// Decode a 24-word BIP39 phrase back to a 32-byte key. Fails on a bad
/// checksum, unknown words, or wrong length.
pub fn key_from_phrase(phrase: &str) -> Result<[u8; 32]> {
    let mnemonic =
        Mnemonic::parse(phrase.trim()).map_err(|e| anyhow!("invalid recovery phrase: {e}"))?;
    let entropy = mnemonic.to_entropy();
    let key: [u8; 32] = entropy
        .as_slice()
        .try_into()
        .map_err(|_| anyhow!("recovery phrase does not encode a 32-byte key"))?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrase_roundtrips_to_the_same_key() {
        let key: [u8; 32] = [
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
            25, 26, 27, 28, 29, 30, 31, 32,
        ];
        let phrase = phrase_from_key(&key).expect("encode");
        assert_eq!(phrase.split_whitespace().count(), 24);
        let back = key_from_phrase(&phrase).expect("decode");
        assert_eq!(back, key);
    }

    #[test]
    fn tampered_phrase_fails_checksum() {
        let key = [7u8; 32];
        let phrase = phrase_from_key(&key).expect("encode");
        // Swap the first word for another valid word -> checksum breaks.
        let mut words: Vec<&str> = phrase.split_whitespace().collect();
        words[0] = if words[0] == "zoo" { "abandon" } else { "zoo" };
        let tampered = words.join(" ");
        assert!(key_from_phrase(&tampered).is_err());
    }

    #[test]
    fn a_locked_copy_opens_only_with_its_words_and_name() {
        let key = [9u8; 32];
        let (words, name) = (new_backup_words(), new_backup_name());
        let blob = seal_backup(&key, &words, &name).unwrap();
        assert_eq!(blob.len(), BACKUP_BLOB_LEN);
        // A phone that capitalises and doubles spaces does not lock anybody out.
        let typed = format!("  {}  ", words.to_uppercase().replace(' ', "   "));
        assert_eq!(open_backup(&blob, &typed, &name).unwrap(), key);
        assert!(open_backup(&blob, &words, "2222222222").is_err(), "another name");
        let other = loop { let w = new_backup_words(); if w != words { break w } };
        assert!(open_backup(&blob, &other, &name).is_err(), "other words");
        let mut bad = blob.clone(); bad[40] ^= 1;
        assert!(open_backup(&bad, &words, &name).is_err());
        assert!(open_backup(&blob[1..], &words, &name).is_err());
        assert!(!blob.windows(32).any(|w| w == key));
    }

    #[test]
    fn names_and_words_are_forgiving_about_typing_only() {
        let n = new_backup_name();
        assert_eq!(clean_backup_name(&format!("{}-{} ", &n[..5].to_lowercase(), &n[5..])), Some(n));
        assert_eq!(clean_backup_name("short"), None);
        assert_eq!(clean_backup_name("OOOOOOOOOO"), None);
        assert!(clean_backup_words("abandon abandon abandon").unwrap_err().to_string().contains("not 3"));
        assert!(clean_backup_words("abandon xqzt abandon abandon abandon abandon").unwrap_err().to_string().contains("xqzt"));
        assert_ne!(new_backup_words(), new_backup_words());
    }

    #[test]
    fn an_order_covers_the_server_the_name_the_content_and_the_time() {
        let base = backup_order_bytes("s", "n", Some((b"a", b"bc")), 5);
        for other in [backup_order_bytes("t", "n", Some((b"a", b"bc")), 5), backup_order_bytes("s", "m", Some((b"a", b"bc")), 5),
            backup_order_bytes("s", "n", Some((b"ab", b"c")), 5), backup_order_bytes("s", "n", None, 5), backup_order_bytes("s", "n", Some((b"a", b"bc")), 6)] {
            assert_ne!(base, other);
        }
        assert!(base.len() > 32, "never the size of a login challenge");
    }

    #[test]
    fn garbage_phrase_fails() {
        assert!(key_from_phrase("not a real recovery phrase at all").is_err());
    }
}

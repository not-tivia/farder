//! A server machine's own key, in its data folder. The public half is the server's id: relay links name it, and a hosting
//! term names it as the host. The private half never leaves the folder (its backups include it, copies of the server do not).

use crate::identity::Keypair;
use anyhow::{Context, Result};
use std::path::Path;

/// The private key (32 bytes, readable by its owner only).
pub const KEY_FILE: &str = "server_key";
/// The public half, for people and scripts. Servers from before keys had a random number here.
pub const ID_FILE: &str = "server_id";
/// That random number, kept when a server gets its key: a hosting term may name it.
pub const OLD_ID_FILE: &str = "server_id.old";

/// This folder's key, made the first time. A damaged key file is an error: a new key would silently be a new server.
pub fn load_or_create(data_dir: &Path) -> Result<Keypair> {
    std::fs::create_dir_all(data_dir)?;
    let at = data_dir.join(KEY_FILE);
    let key = match std::fs::read(&at) {
        Ok(bytes) => {
            let bytes: [u8; 32] = bytes.try_into().map_err(|_| anyhow::anyhow!("{} is damaged: restore it from a backup", at.display()))?;
            Keypair::from_signing_key_bytes(&bytes)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(old) = read_id(data_dir, ID_FILE) { std::fs::write(data_dir.join(OLD_ID_FILE), old)?; }
            let key = Keypair::generate();
            let part = data_dir.join("server_key.part");
            let _ = std::fs::remove_file(&part);
            let mut how = std::fs::OpenOptions::new();
            how.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
            let mut f = how.open(&part).with_context(|| format!("make {}", part.display()))?;
            std::io::Write::write_all(&mut f, key.signing_key_bytes())?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(&part, &at)?;
            key
        }
        Err(e) => return Err(e).with_context(|| format!("read {}", at.display())),
    };
    let id = *key.public_key().as_bytes();
    if read_id(data_dir, ID_FILE) != Some(id) { std::fs::write(data_dir.join(ID_FILE), id)?; }
    Ok(key)
}

fn read_id(data_dir: &Path, name: &str) -> Option<[u8; 32]> {
    std::fs::read(data_dir.join(name)).ok()?.try_into().ok()
}

/// The id this server had before it got its key, if it is that old.
pub fn old_id(data_dir: &Path) -> Option<[u8; 32]> { read_id(data_dir, OLD_ID_FILE) }

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("farder-server-key-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn the_key_stays_the_same_and_the_id_is_its_public_half() {
        let d = dir("same");
        let a = load_or_create(&d).unwrap().public_key();
        assert_eq!(a, load_or_create(&d).unwrap().public_key());
        assert_eq!(std::fs::read(d.join(ID_FILE)).unwrap(), a.as_bytes());
        assert_eq!(old_id(&d), None);
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(d.join(KEY_FILE)).unwrap().permissions()) & 0o777, 0o600);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_server_from_before_keys_gets_one_and_remembers_its_old_id() {
        let d = dir("old");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(ID_FILE), [9u8; 32]).unwrap();
        let id = *load_or_create(&d).unwrap().public_key().as_bytes();
        assert_ne!(id, [9; 32]);
        load_or_create(&d).unwrap();
        assert_eq!(old_id(&d), Some([9; 32]));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_damaged_key_is_an_error_and_is_left_alone() {
        let d = dir("bad");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(KEY_FILE), b"short").unwrap();
        assert!(load_or_create(&d).is_err());
        assert_eq!(std::fs::read(d.join(KEY_FILE)).unwrap(), b"short");
        std::fs::remove_dir_all(&d).unwrap();
    }
}

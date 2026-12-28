//! The newest claim to every address this relay has seen (`farder_crypto::address_claim`), one small file each in the data folder,
//! so that a restart forgets nothing. They hold no secrets.

use farder_crypto::address_claim::{AddressClaim, Holder};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use tracing::warn;

/// Above this many, claims of servers still on their first machine are dropped, those that were away for the longest time first,
/// and never one that is registered now. A claim of a server that moved holds somebody back, so it stays until there are more than
/// `MOST_CHANGED` files (the disk must not be filled).
const MOST: usize = 100_000;
const MOST_CHANGED: usize = 1_000_000;
/// How many new ones may come before the number is looked at again.
const LOOK_EVERY: usize = 1000;

pub struct Claims { dir: PathBuf, written: AtomicUsize }

impl Claims {
    pub fn in_dir(data_dir: &Path) -> Self {
        let c = Self { dir: data_dir.join("claims"), written: AtomicUsize::new(0) };
        if let Err(e) = std::fs::create_dir_all(&c.dir) { warn!("cannot keep claims in {}: {e}", c.dir.display()); }
        c.trim(MOST, MOST_CHANGED, |_| false);
        c
    }

    /// `address` must be a checked server id (32 bytes): it becomes a file name.
    fn file(&self, address: &[u8]) -> PathBuf { self.dir.join(hex::encode(address)) }

    pub fn newest(&self, address: &[u8]) -> Option<(Vec<u8>, Holder)> {
        let claim = std::fs::read(self.file(address)).ok()?;
        let holder = AddressClaim::from_bytes(&claim).and_then(|c| c.check(address)).inspect_err(|e| warn!("a kept claim is damaged: {e:#}")).ok()?;
        Some((claim, holder))
    }

    /// `here`: is this address registered at the moment?
    pub fn remember(&self, address: &[u8], claim: &[u8], here: impl Fn(&[u8]) -> bool) {
        let (file, part) = (self.file(address), self.dir.join(format!("{}.part", hex::encode(address))));
        if let Err(e) = std::fs::write(&part, claim).and_then(|_| std::fs::rename(&part, &file)) { warn!("could not keep a claim: {e}"); }
        if self.written.fetch_add(1, Ordering::Relaxed) % LOOK_EVERY == LOOK_EVERY - 1 { self.trim(MOST, MOST_CHANGED, here); }
    }

    /// The host of `address` came again, or left just now.
    pub fn still_there(&self, address: &[u8]) {
        let r = std::fs::File::options().append(true).open(self.file(address)).and_then(|f| f.set_modified(std::time::SystemTime::now()));
        if let Err(e) = r { if e.kind() != std::io::ErrorKind::NotFound { warn!("could not renew a claim: {e}"); } }
    }

    fn trim(&self, most: usize, most_changed: usize, here: impl Fn(&[u8]) -> bool) {
        let mut all: Vec<_> = std::fs::read_dir(&self.dir).into_iter().flatten().flatten()
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
        let mut over = all.len().saturating_sub(most);
        if over == 0 { return; }
        all.sort();
        let mut changed = Vec::new();
        for (_, old) in &all {
            if over == 0 { break; }
            if old.file_name().and_then(|n| hex::decode(n.to_str()?).ok()).is_some_and(|a| here(&a)) { continue; }
            if std::fs::read(old).ok().and_then(|c| AddressClaim::from_bytes(&c).ok()).is_some_and(|c| c.steps.len() > 1 || c.term().is_some()) { changed.push(old); }
            else if std::fs::remove_file(old).is_ok() { over -= 1; }
        }
        for old in &changed[..changed.len().saturating_sub(most_changed)] { let _ = std::fs::remove_file(old); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farder_crypto::identity::Keypair;

    #[test]
    fn a_claim_outlives_a_restart_and_a_damaged_one_counts_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let (host, owner) = (Keypair::generate(), Keypair::generate());
        let id = *host.public_key().as_bytes();
        let claim = AddressClaim::first(&host, "h".into(), owner.public_key(), 5).to_bytes();
        Claims::in_dir(dir.path()).remember(&id, &claim, |_| false);
        let again = Claims::in_dir(dir.path());
        assert_eq!(again.newest(&id).unwrap().0, claim);
        assert!(again.newest(&[7; 32]).is_none());
        std::fs::write(again.file(&id), b"junk").unwrap();
        assert!(again.newest(&id).is_none());
    }

    #[test]
    fn a_flood_of_new_addresses_never_makes_it_forget_a_server_that_moved() {
        let dir = tempfile::tempdir().unwrap();
        let c = Claims::in_dir(dir.path());
        let (host, owner) = (Keypair::generate(), Keypair::generate());
        let id = *host.public_key().as_bytes();
        let first = AddressClaim::first(&host, "h".into(), owner.public_key(), 5);
        let term = farder_crypto::host_term::HostTerm::sign(&owner, "h".into(), 1, [9; 32], vec![], "e".into(), 6);
        c.remember(&id, &first.with_term(term).unwrap().to_bytes(), |_| false); // the oldest file of all
        for n in 0..5u8 { std::thread::sleep(std::time::Duration::from_millis(15)); c.remember(&[n; 32], &first.to_bytes(), |_| false); }
        c.trim(4, 100, |a| a == [0; 32]);
        let left: Vec<bool> = (0..5u8).map(|n| c.file(&[n; 32]).exists()).collect();
        assert_eq!(left, [true, false, false, true, true], "the first is registered now");
        assert!(c.newest(&id).is_some());
        // Shown again is in use: then the oldest is another one.
        std::thread::sleep(std::time::Duration::from_millis(15));
        c.still_there(&[3; 32]);
        c.trim(2, 100, |_| false);
        assert!(c.file(&[3; 32]).exists() && !c.file(&[4; 32]).exists() && c.newest(&id).is_some());
    }
}

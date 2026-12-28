//! The newest claim to every address this relay has seen (`farder_crypto::address_claim`), one small file each in the data folder,
//! so that a restart forgets nothing. They hold no secrets.

use farder_crypto::address_claim::{AddressClaim, Holder};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use tracing::warn;

/// More are not kept: those not seen for the longest time go first.
const MOST: usize = 100_000;
/// How many new ones may come before the number is looked at again.
const LOOK_EVERY: usize = 1000;

pub struct Claims { dir: PathBuf, written: AtomicUsize }

impl Claims {
    pub fn in_dir(data_dir: &Path) -> Self {
        let c = Self { dir: data_dir.join("claims"), written: AtomicUsize::new(0) };
        if let Err(e) = std::fs::create_dir_all(&c.dir) { warn!("cannot keep claims in {}: {e}", c.dir.display()); }
        c.trim(MOST);
        c
    }

    /// `address` must be a checked server id (32 bytes): it becomes a file name.
    fn file(&self, address: &[u8]) -> PathBuf { self.dir.join(hex::encode(address)) }

    pub fn newest(&self, address: &[u8]) -> Option<(Vec<u8>, Holder)> {
        let claim = std::fs::read(self.file(address)).ok()?;
        let holder = AddressClaim::from_bytes(&claim).and_then(|c| c.check(address)).inspect_err(|e| warn!("a kept claim is damaged: {e:#}")).ok()?;
        Some((claim, holder))
    }

    pub fn remember(&self, address: &[u8], claim: &[u8]) {
        let (file, part) = (self.file(address), self.dir.join(format!("{}.part", hex::encode(address))));
        if let Err(e) = std::fs::write(&part, claim).and_then(|_| std::fs::rename(&part, &file)) { warn!("could not keep a claim: {e}"); }
        if self.written.fetch_add(1, Ordering::Relaxed) % LOOK_EVERY == LOOK_EVERY - 1 { self.trim(MOST); }
    }

    fn trim(&self, most: usize) {
        let mut all: Vec<_> = std::fs::read_dir(&self.dir).into_iter().flatten().flatten()
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
        if all.len() <= most { return; }
        all.sort();
        for (_, old) in &all[..all.len() - most] { let _ = std::fs::remove_file(old); }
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
        Claims::in_dir(dir.path()).remember(&id, &claim);
        let again = Claims::in_dir(dir.path());
        assert_eq!(again.newest(&id).unwrap().0, claim);
        assert!(again.newest(&[7; 32]).is_none());
        std::fs::write(again.file(&id), b"junk").unwrap();
        assert!(again.newest(&id).is_none());
    }

    #[test]
    fn only_so_many_are_kept_and_the_oldest_go() {
        let dir = tempfile::tempdir().unwrap();
        let c = Claims::in_dir(dir.path());
        for n in 0..5u8 { c.remember(&[n; 32], b"x"); std::thread::sleep(std::time::Duration::from_millis(15)); }
        c.trim(2);
        let left: Vec<bool> = (0..5u8).map(|n| c.file(&[n; 32]).exists()).collect();
        assert_eq!(left, [false, false, false, true, true]);
    }
}

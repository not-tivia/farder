//! Who may answer under a server's relay address when the machine that made the address is gone.
//!
//! The address (the relay id in every invite link) is the public key of the first host, and that key never leaves it. So
//! while it is alive the first host signs a [`Statement`]: "this address belongs to the server with this signed history, and
//! this is its owner". Every copy carries it. When the owner makes a copy the host, their [`HostTerm`] completes it: address
//! key -> owner -> new host key. Anybody can check that chain; a relay does, and lets the newest host have the address.
//! When the owner changes, the host of that moment says so in a newer statement.
//!
//! All signed bytes are positional (`rmp_serde::to_vec`), like the terms.

use crate::host_term::HostTerm;
use crate::identity::{Keypair, PublicKey};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

/// More than this many changes of owner after a takeover is not a server, it is an attempt to keep a relay busy.
pub const MAX_STEPS: usize = 8;
/// The largest claim (in bytes) anybody has to look at.
pub const MAX_BYTES: usize = 16 * 1024;

/// Signed by the host: whose server the address belongs to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Statement {
    /// The relay id: the first host's public key.
    pub address: [u8; 32],
    /// The signed history's id (`Genesis::server_id`), so an owner's term for one server cannot move another's address.
    pub history: String,
    pub owner: PublicKey,
    /// Unix seconds, always later than the host's statement before it: of two statements the later one counts.
    pub issued_at: u64,
    pub signature: Vec<u8>,
}

impl Statement {
    fn sign(host: &Keypair, address: [u8; 32], history: String, owner: PublicKey, issued_at: u64) -> Self {
        let mut s = Self { address, history, owner, issued_at, signature: Vec::new() };
        s.signature = host.sign(&s.signed_bytes());
        s
    }

    fn signed_bytes(&self) -> Vec<u8> {
        rmp_serde::to_vec(&("farder-address-statement-v1", self.address, &self.history, &self.owner, self.issued_at)).expect("a statement can be written")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub statement: Statement,
    /// The owner's word that another machine is the host now. `None` only in the last step: whoever signed the statement is.
    pub term: Option<HostTerm>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AddressClaim {
    pub steps: Vec<Step>,
}

/// How new a claim is: of two claims to an address the greater one is right. Per step the time of the statement, then the term.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rank(Vec<(u64, u64)>);

/// What a claim comes down to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holder {
    pub host: [u8; 32],
    pub rank: Rank,
}

impl AddressClaim {
    /// The first host's claim to its own address.
    pub fn first(host: &Keypair, history: String, owner: PublicKey, now: u64) -> Self {
        let address = *host.public_key().as_bytes();
        Self { steps: vec![Step { statement: Statement::sign(host, address, history, owner, now), term: None }] }
    }

    pub fn address(&self) -> Option<[u8; 32]> { self.steps.first().map(|s| s.statement.address) }

    /// The machine this claim names as the host, unchecked.
    fn host(&self) -> Option<[u8; 32]> {
        self.steps.iter().rev().find_map(|s| s.term.as_ref()).map(|t| t.host_key).or(self.address())
    }

    /// Check every signature. `address` = the relay id somebody wants with it.
    pub fn check(&self, address: &[u8]) -> Result<Holder> {
        ensure!(!self.steps.is_empty() && self.steps.len() <= MAX_STEPS, "a claim has 1 to {MAX_STEPS} steps");
        let first = &self.steps[0].statement;
        ensure!(first.address == address, "that claim is for another address");
        let (mut host, mut rank) = (first.address, Vec::new());
        for (n, step) in self.steps.iter().enumerate() {
            let s = &step.statement;
            ensure!(s.address == first.address && s.history == first.history, "the steps are not about the same server");
            PublicKey::from_bytes(host).verify(&s.signed_bytes(), &s.signature).context("a statement is not signed by the host")?;
            match &step.term {
                Some(t) => {
                    ensure!(t.server_id == s.history, "a term is for another server");
                    t.verify(&s.owner)?;
                    host = t.host_key;
                    rank.push((s.issued_at, t.term));
                }
                None if n + 1 == self.steps.len() => rank.push((s.issued_at, 0)),
                None => bail!("a step in the middle names no new host"),
            }
        }
        Ok(Holder { host, rank: Rank(rank) })
    }

    /// The same claim after the owner may have changed. `host` = the machine this claim names; for another one nothing changes.
    pub fn with_owner(&self, host: &Keypair, owner: &PublicKey, now: u64) -> Self {
        let mut c = self.clone();
        let Some(last) = c.steps.last_mut() else { return c };
        let s = &last.statement;
        if &s.owner == owner || self.host() != Some(*host.public_key().as_bytes()) { return c; }
        let new = |after: u64| Statement::sign(host, s.address, s.history.clone(), owner.clone(), now.max(after));
        if last.term.is_some() {
            let statement = new(0);
            c.steps.push(Step { statement, term: None });
        } else {
            last.statement = new(s.issued_at + 1);
        }
        c
    }

    /// The claim of the machine a term makes the host. `Err` if no statement in it names the person who signed the term.
    pub fn with_term(&self, term: HostTerm) -> Result<Self> {
        let mut c = self.clone();
        let at = c.steps.iter().rposition(|s| term.verify(&s.statement.owner).is_ok()).context("the first host never said that this person owns the address")?;
        c.steps.truncate(at + 1);
        c.steps[at].term = Some(term);
        Ok(c)
    }

    /// The newest hosting term in it.
    pub fn term(&self) -> Option<&HostTerm> { self.steps.iter().rev().find_map(|s| s.term.as_ref()) }

    pub fn to_bytes(&self) -> Vec<u8> { rmp_serde::to_vec(self).expect("a claim can be written") }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= MAX_BYTES, "that claim is too large");
        rmp_serde::from_slice(bytes).context("that is not a claim to an address")
    }
}

fn proof_text(claim: &[u8], relay: &[u8; 32], nonce: &[u8; 32]) -> Vec<u8> {
    use sha2::Digest;
    let claim: [u8; 32] = sha2::Sha256::digest(claim).into();
    [b"farder-relay-claim-v1:".as_slice(), &claim, relay, nonce].concat()
}

/// The host's answer to a relay's question when it registers with a claim: it names the claim (as bytes) and the relay.
pub fn sign_proof(host: &Keypair, claim: &[u8], relay: &[u8; 32], nonce: &[u8; 32]) -> Vec<u8> {
    host.sign(&proof_text(claim, relay, nonce))
}

/// The relay's side: the claim is good for `address`, and the machine it names signed the answer.
pub fn verify_proof(address: &[u8], claim: &[u8], relay: &[u8; 32], nonce: &[u8; 32], signature: &[u8]) -> Result<Holder> {
    let holder = AddressClaim::from_bytes(claim)?.check(address)?;
    PublicKey::from_bytes(holder.host).verify(&proof_text(claim, relay, nonce), signature).context("not signed by the host the claim names")?;
    Ok(holder)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(k: &Keypair) -> [u8; 32] { *k.public_key().as_bytes() }
    fn term(owner: &Keypair, n: u64, host: &Keypair) -> HostTerm { HostTerm::sign(owner, "h".into(), n, id(host), vec![], "e".into(), 0) }
    fn first(host: &Keypair, owner: &Keypair) -> AddressClaim { AddressClaim::first(host, "h".into(), owner.public_key(), 100) }

    #[test]
    fn the_first_host_then_a_promoted_copy_then_another() {
        let (k0, k1, k2, owner) = (Keypair::generate(), Keypair::generate(), Keypair::generate(), Keypair::generate());
        let a = first(&k0, &owner);
        let b = a.with_term(term(&owner, 1, &k1)).unwrap();
        let c = b.with_term(term(&owner, 2, &k2)).unwrap();
        let [ra, rb, rc] = [&a, &b, &c].map(|x| x.check(&id(&k0)).unwrap());
        assert_eq!((ra.host, rb.host, rc.host), (id(&k0), id(&k1), id(&k2)));
        assert!(ra.rank < rb.rank && rb.rank < rc.rank);
        assert_eq!(AddressClaim::from_bytes(&c.to_bytes()).unwrap(), c);
        assert!(b.check(&id(&k1)).is_err(), "it gives no right to another address");
    }

    #[test]
    fn only_the_owner_the_host_named_can_move_the_address() {
        let (k0, k1, owner, stranger) = (Keypair::generate(), Keypair::generate(), Keypair::generate(), Keypair::generate());
        let a = first(&k0, &owner);
        assert!(a.with_term(term(&stranger, 1, &k1)).is_err());
        let mut forged = a.clone();
        forged.steps[0].term = Some(term(&stranger, 1, &k1));
        assert!(forged.check(&id(&k0)).is_err(), "a stranger's term");
        assert!(first(&k1, &stranger).check(&id(&k0)).is_err(), "a stranger's own statement");
        let mut own = first(&k1, &stranger);
        own.steps[0].statement.address = id(&k0);
        assert!(own.check(&id(&k0)).is_err(), "or one that says it is about this address");
        let other = AddressClaim { steps: vec![Step { statement: a.steps[0].statement.clone(), term: Some(HostTerm::sign(&owner, "other server".into(), 1, id(&k1), vec![], "".into(), 0)) }] };
        assert!(other.check(&id(&k0)).is_err(), "the owner's term for another server of theirs");
    }

    #[test]
    fn after_a_change_of_owner_the_old_owner_cannot_take_the_address() {
        let (k0, k1, k2, old, new) = (Keypair::generate(), Keypair::generate(), Keypair::generate(), Keypair::generate(), Keypair::generate());
        let before = first(&k0, &old);
        let after = before.with_owner(&k0, &new.public_key(), 50); // even with a clock that is behind
        let rank = |c: &AddressClaim| c.check(&id(&k0)).unwrap().rank;
        let theft = before.with_term(term(&old, 99, &k1)).unwrap();
        assert!(rank(&theft) < rank(&after));
        assert!(after.with_term(term(&old, 100, &k1)).is_err());
        assert_eq!(after.with_owner(&k0, &new.public_key(), 500), after, "said once");
        // The owner changes after a takeover: the new host says so, and the new owner can move on.
        let b = before.with_term(term(&old, 1, &k1)).unwrap();
        assert_eq!(b.with_owner(&k0, &new.public_key(), 200), b, "a replaced host has no say");
        let b2 = b.with_owner(&k1, &new.public_key(), 200);
        let c = b2.with_term(term(&new, 2, &k2)).unwrap();
        assert!(rank(&b) < rank(&b2) && rank(&b2) < rank(&c));
        assert_eq!((c.check(&id(&k0)).unwrap().host, c.steps.len()), (id(&k2), 2));
    }

    #[test]
    fn the_proof_is_good_for_one_claim_at_one_relay_once() {
        let (k0, k1, owner) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        let old = first(&k0, &owner);
        let claim = old.with_term(term(&owner, 1, &k1)).unwrap().to_bytes();
        let sig = sign_proof(&k1, &claim, &[3; 32], &[4; 32]);
        let ok = |c: &[u8], relay, nonce, sig: &[u8]| verify_proof(&id(&k0), c, relay, nonce, sig).is_ok();
        assert!(ok(&claim, &[3; 32], &[4; 32], &sig));
        assert!(!ok(&claim, &[5; 32], &[4; 32], &sig), "another relay");
        assert!(!ok(&claim, &[3; 32], &[5; 32], &sig), "another moment");
        assert!(!ok(&old.to_bytes(), &[3; 32], &[4; 32], &sig), "another claim");
        assert!(!ok(&claim, &[3; 32], &[4; 32], &sign_proof(&k0, &claim, &[3; 32], &[4; 32])), "the replaced host");
        assert!(AddressClaim::from_bytes(&vec![0; MAX_BYTES + 1]).is_err());
    }
}

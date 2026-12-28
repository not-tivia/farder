//! What a person signs to log in to a server, and what a server signs to register at a relay.
//!
//! A login signature names the server it is for, as the APP knows it: the id it asked the relay for, or the certificate it
//! sees on a direct connection. Never anything the server said about itself. So a signature given to one server is worth
//! nothing at another. Every signed text starts with its own label, so it can never be mistaken for anything else these keys sign.

use crate::identity::{Keypair, PublicKey};
use anyhow::Result;

/// The server a login is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginTo {
    /// Reached through a relay under this id (the server's public key).
    Relayed([u8; 32]),
    /// Reached directly: the SHA-256 of the certificate on this connection.
    Direct([u8; 32]),
}

impl LoginTo {
    /// A relayed server by the id in a link (32 bytes).
    pub fn relayed(id: &[u8]) -> Result<Self> {
        Ok(Self::Relayed(id.try_into().map_err(|_| anyhow::anyhow!("that is not a server id"))?))
    }

    fn text(&self, nonce: &[u8; 32]) -> Vec<u8> {
        let (how, name) = match self { Self::Relayed(n) => (b"relayed:", n), Self::Direct(n) => (b"direct::", n) };
        [b"farder-login-v2:".as_slice(), how, name, nonce].concat()
    }

    pub fn sign(&self, person: &Keypair, nonce: &[u8; 32]) -> Vec<u8> {
        person.sign(&self.text(nonce))
    }

    pub fn verify(&self, person: &PublicKey, nonce: &[u8; 32], signature: &[u8]) -> Result<()> {
        person.verify(&self.text(nonce), signature)
    }
}

/// A server's proof to a relay that the id it registers under is its own: the id IS the public key. It names the relay (its
/// certificate's SHA-256), so one relay cannot pass it on to another.
pub fn sign_registration(server: &Keypair, relay: &[u8; 32], nonce: &[u8; 32]) -> Vec<u8> {
    server.sign(&registration_text(server.public_key().as_bytes(), relay, nonce))
}

pub fn verify_registration(server_id: &[u8], relay: &[u8; 32], nonce: &[u8; 32], signature: &[u8]) -> Result<()> {
    let id: [u8; 32] = server_id.try_into().map_err(|_| anyhow::anyhow!("that is not a server id"))?;
    PublicKey::from_bytes(id).verify(&registration_text(&id, relay, nonce), signature)
}

fn registration_text(id: &[u8; 32], relay: &[u8; 32], nonce: &[u8; 32]) -> Vec<u8> {
    [b"farder-relay-registration-v1:".as_slice(), id, relay, nonce].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_is_good_for_the_server_it_names_and_no_other() {
        let me = Keypair::generate();
        let (pk, nonce) = (me.public_key(), [7u8; 32]);
        let to = LoginTo::Relayed([1; 32]);
        let sig = to.sign(&me, &nonce);
        assert!(to.verify(&pk, &nonce, &sig).is_ok());
        assert!(LoginTo::Relayed([2; 32]).verify(&pk, &nonce, &sig).is_err(), "another server");
        assert!(LoginTo::Direct([1; 32]).verify(&pk, &nonce, &sig).is_err(), "another way of reaching it");
        assert!(to.verify(&pk, &[8; 32], &sig).is_err(), "another moment");
        assert!(to.verify(&Keypair::generate().public_key(), &nonce, &sig).is_err(), "another person");
        assert!(pk.verify(&nonce, &sig).is_err(), "never a signature over the bare number");
        assert!(LoginTo::relayed(&[1; 31]).is_err());
    }

    #[test]
    fn a_registration_is_good_for_one_id_at_one_relay() {
        let server = Keypair::generate();
        let id = server.public_key();
        let sig = sign_registration(&server, &[3; 32], &[4; 32]);
        assert!(verify_registration(id.as_bytes(), &[3; 32], &[4; 32], &sig).is_ok());
        assert!(verify_registration(id.as_bytes(), &[5; 32], &[4; 32], &sig).is_err(), "another relay");
        assert!(verify_registration(id.as_bytes(), &[3; 32], &[5; 32], &sig).is_err(), "another moment");
        assert!(verify_registration(Keypair::generate().public_key().as_bytes(), &[3; 32], &[4; 32], &sig).is_err(), "another id");
        assert!(verify_registration(&[9; 16], &[3; 32], &[4; 32], &sig).is_err());
    }
}

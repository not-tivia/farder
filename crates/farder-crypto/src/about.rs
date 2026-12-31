//! What somebody says about themselves on their profile card: a longer text and the colour of the card. Signed by them, so a server can leave it
//! out but not write it. Apart from `SignedProfile`, whose fields older apps and servers count.

use crate::identity::{Keypair, PublicKey};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

/// Characters in the text.
pub const MOST_TEXT: usize = 1000;
/// Bytes of the whole signed thing.
pub const MOST_BYTES: usize = 8 * 1024;
/// Goes before what is signed, so that the signature is good for nothing else.
const MARK: &[u8] = b"farder about 1";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct About {
    pub public_key: PublicKey,
    pub text: String,
    /// "#rrggbb", or empty: the colour made from the key.
    pub colour: String,
    /// When it was written (Unix seconds): the newest wins, whichever device it was written on.
    pub at: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignedAbout {
    pub about: About,
    signature: Vec<u8>,
}

fn signed_bytes(a: &About) -> Vec<u8> {
    [MARK, &rmp_serde::to_vec(a).expect("this always encodes")].concat()
}

pub fn is_colour(s: &str) -> bool {
    s.is_empty() || s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

impl SignedAbout {
    pub fn new(me: &Keypair, text: String, colour: String, at: u64) -> Self {
        let about = About { public_key: me.public_key(), text, colour, at };
        SignedAbout { signature: me.sign(&signed_bytes(&about)), about }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        rmp_serde::to_vec(self).expect("this always encodes")
    }

    /// Reads one that `who` signed; anything else is an error.
    pub fn read(bytes: &[u8], who: &PublicKey) -> Result<About> {
        ensure!(bytes.len() <= MOST_BYTES, "too large");
        let s: SignedAbout = rmp_serde::from_slice(bytes).context("cannot be read")?;
        ensure!(&s.about.public_key == who, "it is about somebody else");
        who.verify(&signed_bytes(&s.about), &s.signature).context("the signature is wrong")?;
        ensure!(s.about.text.chars().count() <= MOST_TEXT, "too long (max {MOST_TEXT} characters)");
        ensure!(is_colour(&s.about.colour), "that is no colour");
        Ok(s.about)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_person_signed_is_read() {
        let (me, other) = (Keypair::generate(), Keypair::generate());
        let good = SignedAbout::new(&me, "I like tea".into(), "#a0B1c2".into(), 5);
        let about = SignedAbout::read(&good.to_bytes(), &me.public_key()).unwrap();
        assert_eq!((about.text.as_str(), about.colour.as_str(), about.at), ("I like tea", "#a0B1c2", 5));
        assert!(SignedAbout::read(&good.to_bytes(), &other.public_key()).is_err(), "somebody else's");
        let mut changed = good.clone();
        changed.about.text = "I hate tea".into();
        assert!(SignedAbout::read(&changed.to_bytes(), &me.public_key()).is_err());
        let mut moved = good.clone();
        moved.about.public_key = other.public_key();
        assert!(SignedAbout::read(&moved.to_bytes(), &other.public_key()).is_err());
        assert!(SignedAbout::read(b"nonsense", &me.public_key()).is_err());
    }

    #[test]
    fn too_long_or_no_colour_is_refused_even_when_signed() {
        let me = Keypair::generate();
        let read = |text: String, colour: &str| SignedAbout::read(&SignedAbout::new(&me, text, colour.into(), 1).to_bytes(), &me.public_key()).is_ok();
        assert!(read("\u{1f3ac}".repeat(MOST_TEXT), ""));
        assert!(!read("x".repeat(MOST_TEXT + 1), ""));
        for c in ["red", "#fff", "#12345g", "url(x)", "#1234567", "#1é345"] { assert!(!read(String::new(), c), "{c}"); }
    }
}

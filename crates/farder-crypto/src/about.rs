//! What somebody says about themselves on their profile card: a longer text, how to speak of them, and the colour and picture of the card. Signed by them, so a server can leave it
//! out but not write it. Apart from `SignedProfile`, whose fields older apps and servers count.

use crate::identity::{Keypair, PublicKey};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

/// Characters in the text.
pub const MOST_TEXT: usize = 1000;
/// Characters in `pronouns`.
pub const MOST_PRONOUNS: usize = 40;
/// Bytes of the picture, and how large it may be in points. The app makes it fit.
pub const MOST_BANNER: usize = 100 * 1024;
pub const BANNER: (u32, u32) = (600, 240);
/// Bytes of the whole signed thing.
pub const MOST_BYTES: usize = 8 * 1024 + MOST_BANNER;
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
    pub pronouns: String,
    /// A JPEG in place of the colour, or empty.
    #[serde(with = "serde_bytes")]
    pub banner: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignedAbout {
    pub about: About,
    signature: Vec<u8>,
}

/// Width and height of a JPEG, from its head; nothing is unpacked. None: it is none.
fn jpeg_size(d: &[u8]) -> Option<(u32, u32)> {
    if !d.starts_with(&[0xFF, 0xD8, 0xFF]) { return None; }
    let (mut at, mut size) = (2, None);
    loop {
        if *d.get(at)? != 0xFF { return None; }
        let kind = *d.get(at + 1)?;
        if kind == 0xFF { at += 1; continue; }
        let long = u16::from_be_bytes([*d.get(at + 2)?, *d.get(at + 3)?]) as usize;
        match kind {
            // The picture begins: its size came before.
            0xDA => return size,
            0xC4 | 0xC8 | 0xCC => {}
            // A second size would be for a reader that takes another one than we did.
            0xC0..=0xCF => {
                if size.is_some() { return None; }
                size = Some((u16::from_be_bytes([*d.get(at + 7)?, *d.get(at + 8)?]) as u32, u16::from_be_bytes([*d.get(at + 5)?, *d.get(at + 6)?]) as u32));
            }
            0x00 | 0x01 | 0xD0..=0xD9 => return None,
            _ => {}
        }
        at += 2 + long.max(2);
    }
}

/// Good for a card: empty, or a JPEG that is small enough.
pub fn is_banner(d: &[u8]) -> bool {
    d.is_empty() || d.len() <= MOST_BANNER && jpeg_size(d).is_some_and(|(w, h)| (1..=BANNER.0).contains(&w) && (1..=BANNER.1).contains(&h))
}

fn signed_bytes(a: &About) -> Vec<u8> {
    [MARK, &rmp_serde::to_vec(a).expect("this always encodes")].concat()
}

pub fn is_colour(s: &str) -> bool {
    s.is_empty() || s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

impl SignedAbout {
    pub fn new(me: &Keypair, text: String, colour: String, at: u64) -> Self { Self::sign(me, About { public_key: me.public_key(), text, colour, at, pronouns: String::new(), banner: vec![] }) }

    pub fn sign(me: &Keypair, about: About) -> Self {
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
        ensure!(s.about.pronouns.chars().count() <= MOST_PRONOUNS && !s.about.pronouns.chars().any(char::is_control), "the pronouns are too long (max {MOST_PRONOUNS} characters)");
        ensure!(is_banner(&s.about.banner), "that picture does not fit");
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

    /// The head of a JPEG of this size, and nothing of its picture.
    fn head(w: u16, h: u16) -> Vec<u8> {
        let mut d = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 1, 2, 0xFF, 0xC0, 0, 11, 8];
        d.extend(h.to_be_bytes()); d.extend(w.to_be_bytes()); d.extend([1, 1, 0x11, 0, 0xFF, 0xDA, 0, 2, 9, 9]);
        d
    }

    #[test]
    fn a_banner_is_a_small_jpeg_or_nothing() {
        let me = Keypair::generate();
        let read = |banner: Vec<u8>, pronouns: &str| SignedAbout::read(&SignedAbout::sign(&me, About { public_key: me.public_key(), text: String::new(), colour: String::new(), at: 1, pronouns: pronouns.into(), banner }).to_bytes(), &me.public_key());
        assert_eq!(read(head(600, 240), "they/them").unwrap().pronouns, "they/them");
        let mut full = head(600, 240); full.resize(MOST_BANNER, 7);
        assert_eq!(read(full.clone(), "").unwrap().banner, full);
        full.push(7);
        assert!(read(full, "").is_err());
        for (w, h) in [(601, 240), (600, 241), (0, 10), (65_535, 65_535)] { assert!(read(head(w, h), "").is_err(), "{w}x{h}"); }
        let twice = [&head(10, 10)[..19], &head(60_000, 60_000)[8..]].concat();
        assert!(read(twice, "").is_err(), "two sizes");
        for bad in [&b"\x89PNG\r\n\x1a\n aaaaaaaaaaaa"[..], b"<svg onload=x>", &[0xFF, 0xD8, 0xFF], &head(10, 10)[..16]] { assert!(read(bad.to_vec(), "").is_err()); }
        assert!(read(vec![], &"x".repeat(MOST_PRONOUNS + 1)).is_err());
        assert!(read(vec![], "a\nb").is_err());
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

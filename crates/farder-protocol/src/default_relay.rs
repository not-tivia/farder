//! The relays Farder comes with: where `farder://relayd/...` links lead. Everything that reads such links takes them from here.
//!
//! A server registers at all of them, and an app tries them in this order, so the servers stay reachable while at least one
//! relay is up. **Add a relay at the end, never in front**: webhook addresses and the web page belong to the first one.

use std::net::SocketAddr;

/// `(a literal IP:port, SHA-256 of the relay's certificate DER in hex)`.
pub const RELAYS: &[(&str, &str)] = &[
    ("45.61.136.29:4433", "cbe837a3b1858c7f2246d290761101aa3e53157ca52c3cfb6128a010bd1d9bf0"),
];

/// For the self-tests, in debug builds only: `FARDER_RELAYS=ip:port/fingerprint,...` takes their place in this program.
const OTHERS: &str = "FARDER_RELAYS";

fn parse(addr: &str, fp: &str) -> Option<(SocketAddr, Vec<u8>)> {
    let fp: Option<Vec<u8>> = (fp.len() == 64 && fp.is_ascii()).then(|| (0..64).step_by(2).map(|i| u8::from_str_radix(&fp[i..i + 2], 16).ok()).collect())?;
    Some((addr.parse().ok()?, fp?))
}

pub fn relays() -> Vec<(SocketAddr, Vec<u8>)> {
    if let (true, Ok(list)) = (cfg!(debug_assertions), std::env::var(OTHERS)) {
        return list.split(',').filter_map(|r| r.trim().split_once('/')).filter_map(|(a, f)| parse(a, f)).collect();
    }
    RELAYS.iter().filter_map(|(a, f)| parse(a, f)).collect()
}

/// This relay, and after it the others that serve the same servers (none for a relay of somebody's own).
pub fn with_spares(addr: SocketAddr, cert_fp: &[u8]) -> Vec<(SocketAddr, Vec<u8>)> {
    spares(relays(), addr, cert_fp)
}

fn spares(all: Vec<(SocketAddr, Vec<u8>)>, addr: SocketAddr, cert_fp: &[u8]) -> Vec<(SocketAddr, Vec<u8>)> {
    let this = (addr, cert_fp.to_vec());
    let rest: Vec<_> = if all.contains(&this) { all.into_iter().filter(|r| r != &this).collect() } else { vec![] };
    [this].into_iter().chain(rest).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_relay_can_be_read() {
        assert!(!RELAYS.is_empty());
        for (a, f) in RELAYS { assert!(parse(a, f).is_some(), "{a}"); }
        assert!(parse("relay.example:4433", &"ab".repeat(32)).is_none(), "names are not resolved");
        assert!(parse("1.2.3.4:5", "abcd").is_none());
    }

    #[test]
    fn only_the_relays_that_belong_together_stand_in_for_each_other() {
        let r = |n: u8| (format!("203.0.113.{n}:4433").parse::<SocketAddr>().unwrap(), vec![n; 32]);
        assert_eq!(spares(vec![r(1), r(2), r(3)], r(2).0, &r(2).1), [r(2), r(1), r(3)]);
        assert_eq!(spares(vec![r(1), r(2)], r(9).0, &r(9).1), [r(9)], "somebody's own relay");
        assert_eq!(spares(vec![r(1), r(2)], r(1).0, &r(9).1), [(r(1).0, r(9).1)], "or one that only has the address");
    }
}

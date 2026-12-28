//! The relay Farder comes with: where `farder://relayd/...` links lead. Everything that reads such links takes it from here.

/// A literal `IP:port`: nothing here resolves names.
pub const ADDR: &str = "45.61.136.29:4433";
/// SHA-256 of the relay's certificate DER, hex.
pub const CERT_FP_HEX: &str = "cbe837a3b1858c7f2246d290761101aa3e53157ca52c3cfb6128a010bd1d9bf0";

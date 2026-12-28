//! The relays this app uses when nothing else is said (`farder_protocol::default_relay` has the list), and one-off connections
//! to them for previews, embeds and pictures.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The TCP port the relay serves incoming-webhook HTTP on -- farder-relay's
/// `--webhook-bind` default (`0.0.0.0:8080`). Change both together.
pub const DEFAULT_RELAY_WEBHOOK_PORT: u16 = 8080;

/// The first of them: the one named in links, for webhooks and the web page.
pub fn default_relay() -> Option<(SocketAddr, Vec<u8>)> { farder_protocol::default_relay::relays().into_iter().next() }

/// How long one relay gets to answer when there is another to try.
pub const TRY_NEXT: std::time::Duration = std::time::Duration::from_secs(3);

/// The relay that answered last (its place in the list), so that one that is down is not waited for each time.
static LAST_GOOD: AtomicUsize = AtomicUsize::new(0);

/// A connection to the first of `relays` that answers. Keep the endpoint as long as the connection.
pub async fn connect_any(relays: Vec<(SocketAddr, Vec<u8>)>) -> Result<(quinn::Endpoint, quinn::Connection), String> {
    let n = relays.len();
    let mut last = "no relay is configured".to_string();
    for i in 0..n {
        let at = (LAST_GOOD.load(Ordering::Relaxed) + i) % n;
        let (addr, fp) = relays[at].clone();
        let attempt = async {
            let ep = crate::tls::make_pinned_relay_endpoint(fp).map_err(|e| e.to_string())?;
            let conn = ep.connect(addr, "farder-relay").map_err(|e| e.to_string())?.await.map_err(|e| e.to_string())?;
            Ok::<_, String>((ep, conn))
        };
        let got = if i + 1 < n { tokio::time::timeout(TRY_NEXT, attempt).await.unwrap_or_else(|_| Err(format!("{addr} did not answer"))) } else { attempt.await };
        match got {
            Ok(c) => { if n > 1 { LAST_GOOD.store(at, Ordering::Relaxed); } return Ok(c); }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The same with the relays Farder comes with.
pub async fn connect_default() -> Result<(quinn::Endpoint, quinn::Connection), String> { connect_any(farder_protocol::default_relay::relays()).await }

/// The base URL an external service POSTs incoming webhooks to, e.g.
/// `http://203.0.113.42:8080` -- the relay's IP with the webhook port. `None`
/// when this build has no default relay (webhooks need the relay's inbound HTTP).
pub fn default_relay_webhook_base() -> Option<String> {
    let (addr, _) = default_relay()?;
    Some(format!(
        "http://{}",
        SocketAddr::new(addr.ip(), DEFAULT_RELAY_WEBHOOK_PORT)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_relay_is_configured() {
        assert!(default_relay().is_some());
    }

    #[test]
    fn webhook_base_is_the_relay_ip_on_the_webhook_port() {
        let base = default_relay_webhook_base().expect("default relay configured");
        let (addr, _) = default_relay().expect("default relay configured");
        assert_eq!(base, format!("http://{}:{}", addr.ip(), DEFAULT_RELAY_WEBHOOK_PORT));
        assert!(base.ends_with(":8080"), "the webhook port, not the QUIC port");
    }
}

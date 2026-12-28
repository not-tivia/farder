use anyhow::Result;
use quinn::Endpoint;
use std::sync::Arc;

/// Build a QUIC client endpoint for a DIRECT server. Its certificate is new at each start, so it is not known beforehand;
/// the login signature names the one on the connection (`farder_crypto::login::LoginTo::Direct`).
pub fn make_client_endpoint() -> Result<Endpoint> {
    let mut transport = quinn::TransportConfig::default();
    transport.keep_alive_interval(Some(std::time::Duration::from_secs(15)));
    // Enable QUIC datagrams (used by voice calls in v1).
    transport.datagram_receive_buffer_size(Some(1 << 20));
    transport.datagram_send_buffer_size(1 << 20);
    let mut client_config = farder_tls::client_config(None)?;
    client_config.transport_config(Arc::new(transport));
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?;
    endpoint.set_default_client_config(client_config);
    Ok(endpoint)
}

/// Build a QUIC client endpoint that pins the relay's cert by fingerprint.
pub fn make_pinned_relay_endpoint(expected_fp: Vec<u8>) -> Result<Endpoint> {
    let mut transport = quinn::TransportConfig::default();
    transport.keep_alive_interval(Some(std::time::Duration::from_secs(15)));
    // Voice (QUIC datagrams) over the relay (Phase 5b-client).
    transport.datagram_receive_buffer_size(Some(1 << 20));
    transport.datagram_send_buffer_size(1 << 20);
    let mut client_config = farder_tls::client_config(Some(expected_fp))?;
    client_config.transport_config(Arc::new(transport));
    let mut endpoint = Endpoint::client("0.0.0.0:0".parse()?)?;
    endpoint.set_default_client_config(client_config);
    Ok(endpoint)
}

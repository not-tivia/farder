//! How every Farder program checks the certificate at the other end of a connection.
//!
//! Farder's certificates are self-signed: a relay's is recognised by its fingerprint (the SHA-256 of the certificate, part of
//! the relay link), a direct server's is new at each start and recognised by nobody. In both cases the other end must PROVE
//! that it holds the certificate's private key. A certificate is public, so without that proof its fingerprint says nothing
//! about who is answering.

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::sync::Arc;

mod line;
pub use line::{calling, listening, transport, waiting, PICTURES_WAIT};

pub type Fingerprint = [u8; 32];

/// SHA-256 of a DER-encoded certificate.
pub fn fingerprint(cert_der: &[u8]) -> Fingerprint {
    Sha256::digest(cert_der).into()
}

/// The fingerprint of the certificate the other end of `conn` presented (and proved to hold the key of).
pub fn peer_fingerprint(conn: &quinn::Connection) -> Result<Fingerprint> {
    let certs = conn.peer_identity().and_then(|i| i.downcast::<Vec<rustls::pki_types::CertificateDer<'static>>>().ok()).context("the other end showed no certificate")?;
    Ok(fingerprint(certs.first().context("the other end showed no certificate")?))
}

#[derive(Debug)]
struct Check {
    pin: Option<Vec<u8>>,
    algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl rustls::client::danger::ServerCertVerifier for Check {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        match &self.pin {
            Some(pin) if fingerprint(end_entity).as_slice() != pin.as_slice() => Err(rustls::Error::General("the certificate does not match the pinned fingerprint".into())),
            _ => Ok(rustls::client::danger::ServerCertVerified::assertion()),
        }
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &rustls::pki_types::CertificateDer<'_>, dss: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &rustls::pki_types::CertificateDer<'_>, dss: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// The settings for calling a relay or a server. With `pin` only the certificate with that fingerprint is accepted; without,
/// any certificate is, as long as the other end holds its key.
pub fn client_config(pin: Option<Vec<u8>>) -> Result<quinn::ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let algorithms = provider.signature_verification_algorithms;
    let crypto = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Check { pin, algorithms }))
        .with_no_client_auth();
    let mut config = quinn::ClientConfig::new(Arc::new(quinn::crypto::rustls::QuicClientConfig::try_from(crypto)?));
    config.transport_config(Arc::new(transport()));
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};

    fn make() -> (CertificateDer<'static>, Vec<u8>) {
        let c = rcgen::generate_simple_self_signed(vec!["farder-relay".to_string()]).unwrap();
        (CertificateDer::from(c.cert.der().to_vec()), c.key_pair.serialize_der())
    }

    /// Shows `cert` but signs with `key`, whether or not they belong together.
    #[derive(Debug)]
    struct Shows(Arc<rustls::sign::CertifiedKey>);
    impl rustls::server::ResolvesServerCert for Shows {
        fn resolve(&self, _: rustls::server::ClientHello<'_>) -> Option<Arc<rustls::sign::CertifiedKey>> { Some(self.0.clone()) }
    }

    async fn call(cert: CertificateDer<'static>, key: Vec<u8>, pin: Option<Vec<u8>>) -> Result<Fingerprint> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = rustls::crypto::ring::sign::any_supported_type(&PrivateKeyDer::try_from(key).unwrap()).unwrap();
        let crypto = rustls::ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap()
            .with_no_client_auth().with_cert_resolver(Arc::new(Shows(Arc::new(rustls::sign::CertifiedKey::new(vec![cert], key)))));
        let cfg = quinn::ServerConfig::with_crypto(Arc::new(quinn::crypto::rustls::QuicServerConfig::try_from(crypto).unwrap()));
        let server = quinn::Endpoint::server(cfg, "127.0.0.1:0".parse().unwrap()).unwrap();
        let at = server.local_addr().unwrap();
        let answering = tokio::spawn(async move { if let Some(i) = server.accept().await { if let Ok(c) = i.await { c.closed().await; } } });
        let mut ep = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        ep.set_default_client_config(client_config(pin)?);
        let r = async { peer_fingerprint(&ep.connect(at, "farder-relay")?.await?) }.await;
        answering.abort();
        r
    }

    #[tokio::test]
    async fn the_right_certificate_with_its_key_is_accepted() {
        let (cert, key) = make();
        let fp = fingerprint(&cert);
        assert_eq!(call(cert.clone(), key.clone(), Some(fp.to_vec())).await.unwrap(), fp);
        assert_eq!(call(cert, key, None).await.unwrap(), fp, "a direct server: no pin");
    }

    #[tokio::test]
    async fn another_certificate_is_refused() {
        let (cert, key) = make();
        assert!(call(cert, key, Some(vec![0; 32])).await.is_err());
    }

    /// Certificates are public: showing the right one is not enough.
    #[tokio::test]
    async fn the_right_certificate_without_its_key_is_refused() {
        let (cert, _) = make();
        let (_, other_key) = make();
        let fp = fingerprint(&cert).to_vec();
        assert!(call(cert.clone(), other_key.clone(), Some(fp)).await.is_err(), "pinned");
        assert!(call(cert, other_key, None).await.is_err(), "not pinned");
    }
}

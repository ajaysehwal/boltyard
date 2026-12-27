use std::{sync::Arc, time::Duration};

use boltyard_core::{Error, Result};
use rustls::{
    ClientConfig, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, ring, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};

/// Longer than anything a node is asked to do, so that only a node that hangs reaches it. Payments
/// through LND can take longer, and set their own.
const CALL_TIMEOUT: Duration = Duration::from_secs(90);

/// For calls that answer when something happens, however long that takes.
pub const ENDLESS: Duration = Duration::from_secs(10 * 365 * 24 * 60 * 60);

/// Accepts exactly one certificate, the one read out of the node's own container.
///
/// Nodes use self-signed certificates that rustls refuses as end-entity certificates. Pinning the
/// certificate keeps the connection authenticated, unlike turning verification off.
#[derive(Debug)]
struct Pinned {
    cert: CertificateDer<'static>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if *end_entity == self.cert {
            return Ok(ServerCertVerified::assertion());
        }
        Err(rustls::Error::General(
            "certificate does not match the node's".into(),
        ))
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// The first certificate of a PEM file, in DER form.
pub fn first_certificate(node: &str, pem: &[u8]) -> Result<CertificateDer<'static>> {
    let cert = rustls_pemfile::certs(&mut &*pem).next();
    cert.and_then(|c| c.ok())
        .ok_or_else(|| Error::node(node, "no TLS certificate in PEM file"))
}

/// An HTTP client that trusts only the given PEM certificate.
pub fn pinned_client(node: &str, cert_pem: &[u8]) -> Result<reqwest::Client> {
    let invalid =
        |e: &dyn std::fmt::Display| Error::node(node, format!("bad TLS certificate: {e}"));
    let cert = first_certificate(node, cert_pem)?;
    #[expect(
        deprecated,
        reason = "post-quantum key exchange is pointless on loopback"
    )]
    let provider = Arc::new(ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| invalid(&e))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned { cert, provider }))
        .with_no_client_auth();
    client(
        node,
        reqwest::Client::builder().use_preconfigured_tls(config),
    )
}

/// A client for unencrypted loopback connections.
pub fn plain_client(node: &str) -> Result<reqwest::Client> {
    client(node, reqwest::Client::builder())
}

fn client(node: &str, builder: reqwest::ClientBuilder) -> Result<reqwest::Client> {
    // A system proxy must never see traffic to a local node.
    builder
        .no_proxy()
        .timeout(CALL_TIMEOUT)
        .build()
        .map_err(|e| Error::node(node, e))
}

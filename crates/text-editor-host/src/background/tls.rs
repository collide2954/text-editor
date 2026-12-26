//! TLS for the connections of the plugins.

use std::io::{Error, ErrorKind};
use std::sync::{Arc, Mutex, PoisonError};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, SignatureScheme};
use rustls_platform_verifier::Verifier;
use text_editor_interface::Problem;
use text_editor_plugin::sha256;
use tokio::net::TcpStream;
use tokio::task::spawn_blocking;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use super::network::explain;

type Result<T> = std::result::Result<T, rustls::Error>;

/// Encrypts a connection. A certificate that the system does not trust is accepted only if it has the
/// SHA-256 `trusted`.
pub async fn start(
    stream: TcpStream,
    host: &str,
    trusted: Option<[u8; 32]>,
) -> std::result::Result<TlsStream<TcpStream>, Problem> {
    let failed = |error: Error| Problem::Failed(explain(&error));
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| Problem::Failed(format!("{host} is not the name of a server")))?;
    let provider = Arc::new(aws_lc_rs::default_provider());
    // The certificates of the system can change while the background host runs.
    let own = Arc::clone(&provider);
    let system = spawn_blocking(|| Verifier::new(own)).await;
    let system = system.map_err(|error| failed(Error::other(error)))?;
    let check = Arc::new(Check { system, provider, trusted, refused: Mutex::default() });
    let configuration = ClientConfig::builder_with_provider(Arc::clone(&check.provider))
        .with_safe_default_protocol_versions()
        .map_err(|error| failed(Error::other(error)))?
        // `Check` asks the system.
        .dangerous()
        .with_custom_certificate_verifier(Arc::clone(&check) as Arc<dyn ServerCertVerifier>)
        .with_no_client_auth();
    let started = TlsConnector::from(Arc::new(configuration)).connect(name, stream).await;
    started.map_err(|error| {
        let refused = check.refused.lock().unwrap_or_else(PoisonError::into_inner).take();
        match refused {
            Some((certificate, reason)) => Problem::Untrusted { certificate, reason },
            None if is_not_tls(&error) => {
                Problem::Failed("The server does not use TLS on this port".into())
            }
            None => failed(error),
        }
    })
}

fn is_not_tls(error: &Error) -> bool {
    let inner = error.get_ref().and_then(|inner| inner.downcast_ref());
    error.kind() == ErrorKind::InvalidData
        && matches!(inner, Some(rustls::Error::InvalidMessage(_)))
}

/// Accepts the certificates that the system trusts, and one other.
#[derive(Debug)]
struct Check {
    system: Result<Verifier>,
    provider: Arc<CryptoProvider>,
    trusted: Option<[u8; 32]>,
    /// The SHA-256 of a certificate that was not accepted, and the reason.
    refused: Mutex<Option<([u8; 32], String)>>,
}

impl ServerCertVerifier for Check {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        others: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified> {
        let hash = sha256(certificate);
        if self.trusted == Some(hash) {
            return Ok(ServerCertVerified::assertion());
        }
        let result = match &self.system {
            Ok(system) => system.verify_server_cert(certificate, others, name, ocsp, now),
            Err(error) => Err(error.clone()),
        };
        result.inspect_err(|error| {
            let mut refused = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
            *refused = Some((hash, reason(error)));
        })
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, certificate, signature, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signature, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// Returns the reason for the user.
fn reason(error: &rustls::Error) -> String {
    let rustls::Error::InvalidCertificate(error) = error else { return error.to_string() };
    match error {
        CertificateError::UnknownIssuer => "The system does not know the issuer of the certificate",
        CertificateError::Expired | CertificateError::ExpiredContext { .. } => {
            "The certificate has expired"
        }
        CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
            "The certificate is not valid yet"
        }
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
            "The certificate is for another server"
        }
        CertificateError::Revoked => "The certificate was revoked",
        // The text of these errors has only names from the code. The usual one is a certificate that
        // `openssl` has made without an issuer.
        CertificateError::Other(_) => "The certificate is not made for a server",
        _ => return format!("The certificate is not valid: {error}"),
    }
    .into()
}

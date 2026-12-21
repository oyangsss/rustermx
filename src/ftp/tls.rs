//! TLS configuration for FTPS.
//!
//! Certificates are verified against the operating system's trust store
//! (Windows certificate store, `/etc/ssl` on Linux) via
//! `rustls-native-certs`, and the host name is checked. Verification can be
//! turned off per session (shown as "NOT verified" in the UI); even then the
//! server must prove possession of its certificate's key, so only the trust
//! decision is skipped, never the cryptography.

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use std::sync::{Arc, OnceLock};

/// The ring provider (same crypto library as the SSH stack). rustls marks it
/// deprecated only because it has no post-quantum key exchange; the
/// aws-lc-rs alternative needs CMake and NASM to build on Windows.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Root certificates of this machine, loaded once.
fn native_roots() -> Result<Arc<RootCertStore>, String> {
    static ROOTS: OnceLock<Result<Arc<RootCertStore>, String>> = OnceLock::new();
    ROOTS
        .get_or_init(|| {
            let loaded = rustls_native_certs::load_native_certs();
            let mut store = RootCertStore::empty();
            let (added, _ignored) = store.add_parsable_certificates(loaded.certs);
            if added == 0 {
                let why = loaded
                    .errors
                    .first()
                    .map(|e| format!(": {e}"))
                    .unwrap_or_default();
                return Err(format!(
                    "no trusted root certificates were found on this system{why}"
                ));
            }
            tracing::debug!("loaded {added} trusted root certificates");
            Ok(Arc::new(store))
        })
        .clone()
}

/// Client configuration for FTPS. `extra_roots` are trusted in addition to
/// the system store (used by tests with a throwaway CA).
pub fn client_config(
    verify: bool,
    extra_roots: &[CertificateDer<'static>],
) -> anyhow::Result<Arc<ClientConfig>> {
    let provider = provider();
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?;
    let config = if verify {
        let mut roots = match native_roots() {
            Ok(r) => (*r).clone(),
            Err(e) if !extra_roots.is_empty() => {
                tracing::debug!("{e}");
                RootCertStore::empty()
            }
            Err(e) => anyhow::bail!(e),
        };
        roots.add_parsable_certificates(extra_roots.iter().cloned());
        builder.with_root_certificates(roots).with_no_client_auth()
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(TrustAnyCertificate(provider)))
            .with_no_client_auth()
    };
    Ok(Arc::new(config))
}

/// Accepts any certificate chain but still checks the handshake
/// signatures. Only used when the user turned verification off.
#[derive(Debug)]
struct TrustAnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for TrustAnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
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
            &self.0.signature_verification_algorithms,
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
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// Turns a TLS failure into a message a user can act on.
pub fn explain(error: &str) -> String {
    let lower = error.to_ascii_lowercase();
    if lower.contains("invalid peer certificate") || lower.contains("certificate") {
        let reason = if lower.contains("unknownissuer") {
            "it is not signed by an authority this computer trusts (self-signed or private CA)"
        } else if lower.contains("notvalidforname") {
            "it was issued for a different host name"
        } else if lower.contains("expired") {
            "it has expired"
        } else if lower.contains("notvalidyet") {
            "it is not valid yet"
        } else if lower.contains("revoked") {
            "it was revoked"
        } else {
            "it could not be verified"
        };
        format!(
            "the server's TLS certificate was rejected: {reason} ({error}). \
             If you trust this server, turn off certificate verification in the \
             session's settings."
        )
    } else {
        format!("TLS failed: {error}")
    }
}

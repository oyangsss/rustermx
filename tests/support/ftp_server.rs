//! In-process FTP / explicit-FTPS server for tests and the dev example,
//! built on libunftp with a local folder as storage and one account.
//! Certificates come from a throwaway CA generated per run.

#![allow(dead_code)]

use libunftp::options::FtpsRequired;
use libunftp::ServerBuilder;
use rustls::pki_types::CertificateDer;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use unftp_core::auth::{AuthenticationError, Authenticator, Credentials, Principal};
use unftp_sbe_fs::Filesystem;

pub const USER: &str = "tester";
pub const PASSWORD: &str = "secret";

#[derive(Debug)]
struct PasswordAuth;

#[async_trait::async_trait]
impl Authenticator for PasswordAuth {
    async fn authenticate(
        &self,
        username: &str,
        creds: &Credentials,
    ) -> Result<Principal, AuthenticationError> {
        if username != USER {
            return Err(AuthenticationError::BadUser);
        }
        if creds.password.as_deref() != Some(PASSWORD) {
            return Err(AuthenticationError::BadPassword);
        }
        Ok(Principal {
            username: username.to_string(),
        })
    }
}

/// A server certificate for `localhost` / `127.0.0.1`, signed by a
/// throwaway CA. Clients trust `ca` to verify it.
pub struct TestCerts {
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
    pub ca: CertificateDer<'static>,
}

pub fn make_certs(dir: &Path) -> TestCerts {
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "RustermX test CA");
    let ca = CertifiedIssuer::self_signed(ca_params, KeyPair::generate().unwrap()).unwrap();
    let leaf_key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec!["localhost".to_string(), "127.0.0.1".to_string()])
        .unwrap()
        .signed_by(&leaf_key, &ca)
        .unwrap();
    let cert_file = dir.join("server.crt");
    let key_file = dir.join("server.key");
    // Leaf first, then the CA, as a server would send its chain.
    std::fs::write(&cert_file, format!("{}{}", leaf.pem(), ca.pem())).unwrap();
    std::fs::write(&key_file, leaf_key.serialize_pem()).unwrap();
    TestCerts {
        cert_file,
        key_file,
        ca: ca.der().clone(),
    }
}

pub struct Options<'a> {
    pub tls: Option<&'a TestCerts>,
    /// Refuse clients that do not switch to TLS.
    pub require_tls: bool,
}

/// Starts a server on 127.0.0.1 (random port) serving `root`.
pub async fn start(root: PathBuf, opts: Options<'_>) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    start_on(listener, root, opts).await
}

pub async fn start_on(
    listener: tokio::net::TcpListener,
    root: PathBuf,
    opts: Options<'_>,
) -> SocketAddr {
    let addr = listener.local_addr().unwrap();
    let mut builder = ServerBuilder::with_authenticator(
        Box::new(move || Filesystem::new(root.clone()).unwrap()),
        Arc::new(PasswordAuth),
    )
    .greeting("RustermX test FTP server");
    if let Some(t) = opts.tls {
        builder = builder.ftps(t.cert_file.clone(), t.key_file.clone());
        if opts.require_tls {
            builder = builder.ftps_required(FtpsRequired::All, FtpsRequired::All);
        }
    }
    let server = builder.build().unwrap();
    tokio::spawn(async move {
        if let Err(e) = server.listen_with_listener(listener).await {
            eprintln!("test FTP server stopped: {e}");
        }
    });
    addr
}

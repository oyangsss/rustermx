//! A local FTP + explicit FTPS server for trying RustermX's FTP support by
//! hand.
//!
//! ```text
//! cargo run --example dev_ftp_server            # 127.0.0.1:2121 (FTP + explicit FTPS)
//! cargo run --example dev_ftp_server -- 2121 <folder>
//! ```
//!
//! Log in as `tester` / `secret`. The server offers TLS (AUTH TLS) with a
//! certificate from a throwaway CA generated at start, so an "FTPS
//! (explicit)" session connects only with "Verify server certificate" off —
//! which also demonstrates the certificate error with it on. A plain "FTP"
//! session works too.
//!
//! Serves a folder (default: `rustermx-dev-ftp` in the temp folder, seeded
//! with demo files). Loopback only; never expose it.

#[path = "../tests/support/ftp_server.rs"]
mod ftp_server;

use std::path::PathBuf;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let port: u16 = args.next().and_then(|p| p.parse().ok()).unwrap_or(2121);
    let root = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("rustermx-dev-ftp"));
    if !root.exists() {
        std::fs::create_dir_all(root.join("docs/nested")).unwrap();
        std::fs::write(
            root.join("readme.txt"),
            "Hello from the RustermX dev FTP server.\n",
        )
        .unwrap();
        std::fs::write(root.join("docs/notes.md"), "# Notes\n\nSome text.\n").unwrap();
        std::fs::write(root.join("docs/nested/data.bin"), vec![42u8; 2_000_000]).unwrap();
    }
    let certs_dir = std::env::temp_dir().join("rustermx-dev-ftp-certs");
    std::fs::create_dir_all(&certs_dir).unwrap();
    let certs = ftp_server::make_certs(&certs_dir);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .expect("port in use?");
    let addr = ftp_server::start_on(
        listener,
        root.clone(),
        ftp_server::Options {
            tls: Some(&certs),
            require_tls: false,
        },
    )
    .await;
    println!(
        "FTP / explicit FTPS on {addr}, serving {} — user {} / password {}",
        root.display(),
        ftp_server::USER,
        ftp_server::PASSWORD
    );
    println!("Press Ctrl+C to stop.");
    // Runs until the process is stopped (Ctrl+C).
    std::future::pending::<()>().await;
}

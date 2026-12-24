//! SSH engine (Phase 2): connection tasks, host-key verification, proxies.
//!
//! All network I/O runs on one shared Tokio runtime, created the first time
//! a connection is opened so that starting the app costs nothing extra.

pub mod client;
pub mod forward;
pub mod keys;
pub mod known_hosts;
pub mod proxy;
pub mod resume;
pub mod stream;

use std::sync::OnceLock;

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// The network runtime, if a connection has started it (diagnostics must
/// not start it just to count tasks).
pub fn runtime_if_started() -> Option<&'static tokio::runtime::Runtime> {
    RUNTIME.get()
}

/// The shared network runtime (two worker threads are plenty: the work is
/// I/O bound and every connection is a single lightweight task).
pub fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rustermx-net")
            .enable_all()
            .build()
            .expect("failed to start the network runtime")
    })
}

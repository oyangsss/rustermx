//! Timing of work on the UI thread. A [`span`] that takes longer than
//! [`SLOW`] is logged with its duration, so a stall can be traced to the
//! operation that caused it. Active in debug builds, and in release builds
//! when `RUSTERMX_PERF=1` is set.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Anything slower than this on the UI thread delays a frame noticeably.
pub const SLOW: Duration = Duration::from_millis(50);

pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        cfg!(debug_assertions) || std::env::var("RUSTERMX_PERF").is_ok_and(|v| v != "0")
    })
}

/// Logs on drop when the span took longer than [`SLOW`].
pub struct Span {
    label: &'static str,
    start: Option<Instant>,
}

#[must_use = "the span measures until it is dropped"]
pub fn span(label: &'static str) -> Span {
    Span {
        label,
        start: enabled().then(Instant::now),
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(start) = self.start {
            let took = start.elapsed();
            if took > SLOW {
                tracing::warn!("slow: {} took {} ms", self.label, took.as_millis());
            }
        }
    }
}

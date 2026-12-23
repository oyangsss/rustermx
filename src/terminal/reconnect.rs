//! Connecting again by itself after the network dropped a connection.
//!
//! Only interruptions are retried. A session that ended normally, a refused
//! login or a changed host key is left to the user: repeating a wrong login
//! can lock an account.

use std::time::{Duration, Instant};

/// Seconds before each attempt; the last one repeats.
const DELAYS: [u64; 7] = [1, 2, 5, 10, 20, 30, 60];

/// A connection that held this long starts again with the shortest delay.
const STABLE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq)]
pub struct Retry {
    /// 1 for the first attempt after the connection was lost.
    pub attempt: u32,
    /// When to try; `None` while an attempt is running.
    pub due: Option<Instant>,
    /// What went wrong last.
    pub error: String,
}

impl Retry {
    /// The attempt after `previous` ones, counted from `now`.
    pub fn after(previous: u32, error: String, now: Instant) -> Self {
        let i = (previous as usize).min(DELAYS.len() - 1);
        Self {
            attempt: previous.saturating_add(1),
            due: Some(now + Duration::from_secs(DELAYS[i])),
            error,
        }
    }
}

/// Attempts that count against a connection that was just lost after
/// `lasted`: one that drops again right away keeps the longer delays.
pub fn carried_over(attempts: u32, lasted: Duration) -> u32 {
    if lasted >= STABLE {
        0
    } else {
        attempts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_grow_and_then_stay() {
        let now = Instant::now();
        let wait = |n| {
            let r = Retry::after(n, String::new(), now);
            assert_eq!(r.attempt, n + 1);
            (r.due.unwrap() - now).as_secs()
        };
        let got: Vec<u64> = (0..9).map(wait).collect();
        assert_eq!(got, [1, 2, 5, 10, 20, 30, 60, 60, 60]);
    }

    #[test]
    fn a_connection_that_drops_at_once_does_not_start_over() {
        assert_eq!(carried_over(4, Duration::from_secs(2)), 4);
        assert_eq!(carried_over(4, Duration::from_secs(60)), 0);
    }
}

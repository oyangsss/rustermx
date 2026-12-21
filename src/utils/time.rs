//! Local-time formatting of Unix timestamps (file modification times).

use jiff::{tz::TimeZone, Timestamp};
use std::sync::OnceLock;

fn zone() -> &'static TimeZone {
    static ZONE: OnceLock<TimeZone> = OnceLock::new();
    ZONE.get_or_init(|| TimeZone::try_system().unwrap_or(TimeZone::UTC))
}

/// `2026-12-20 14:05` in the system time zone (empty if out of range).
pub fn format_local(secs: i64) -> String {
    Timestamp::from_second(secs)
        .map(|t| {
            t.to_zoned_datetime(zone().clone())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// `20261220-145501` in the system time zone, for file names.
pub fn file_stamp() -> String {
    Timestamp::now()
        .to_zoned_datetime(zone().clone())
        .strftime("%Y%m%d-%H%M%S")
        .to_string()
}

/// `14:05:09`: a Unix time as local wall-clock time, for terminal timestamps.
pub fn format_clock(secs: i64) -> String {
    Timestamp::from_second(secs)
        .map(|t| {
            t.to_zoned_datetime(zone().clone())
                .strftime("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

/// The current Unix time in seconds.
pub fn unix_now() -> i64 {
    Timestamp::now().as_second()
}

#[cfg(test)]
mod tests {
    #[test]
    fn formats_a_timestamp() {
        let s = super::format_local(1_800_000_000);
        assert_eq!(s.len(), 16, "{s}");
        assert!(s.starts_with("2027-01-1"), "{s}");
    }
}

//! Arrival times of terminal lines, for the optional timestamp gutter.
//!
//! Lines are numbered from the start of the session: scrollback lines plus
//! the screen row. When the cursor reaches a line number not seen before,
//! that line is stamped with the current time. The times are what the
//! client observed (not server-side times); full-screen programs on the
//! alternate screen are not stamped. Once the scrollback is full, old lines
//! drop off the top and the numbering stops growing, so times for lines
//! written after that point are approximate.
//!
//! Lines that arrive in the same second share one entry, so a fast `cat`
//! costs one entry per second, not one per line.

use std::collections::VecDeque;

#[derive(Default)]
pub struct LineClock {
    /// `(first line, unix seconds)`, ascending by line: every line from
    /// `first line` up to the next run's first line arrived at that time.
    runs: VecDeque<(i64, i64)>,
    newest: Option<i64>,
}

impl LineClock {
    /// Stamps every line up to `cursor_line` not stamped yet with `now`
    /// (unix seconds), and forgets lines before `keep_from`.
    pub fn observe(&mut self, cursor_line: i64, keep_from: i64, now: i64) {
        let start = self.newest.map_or(0, |n| n + 1).max(keep_from);
        if cursor_line >= start {
            if self.runs.back().is_none_or(|&(_, t)| t != now) {
                self.runs.push_back((start, now));
            }
            self.newest = Some(cursor_line);
        }
        // Drop runs entirely before `keep_from` (the next run starts at or
        // before it).
        while self.runs.len() > 1 && self.runs[1].0 <= keep_from {
            self.runs.pop_front();
        }
    }

    /// Arrival time of `line` in unix seconds.
    pub fn get(&self, line: i64) -> Option<i64> {
        if self.newest.is_none_or(|n| line > n) {
            return None;
        }
        let idx = self.runs.partition_point(|&(first, _)| first <= line);
        idx.checked_sub(1).map(|i| self.runs[i].1)
    }

    pub fn clear(&mut self) {
        self.runs.clear();
        self.newest = None;
    }
}

#[cfg(test)]
mod tests {
    use super::LineClock;

    #[test]
    fn stamps_new_lines_once_and_trims() {
        let mut c = LineClock::default();
        c.observe(2, 0, 100);
        c.observe(2, 0, 101);
        c.observe(4, 0, 102);
        assert_eq!(c.get(0), Some(100));
        assert_eq!(c.get(2), Some(100));
        assert_eq!(c.get(3), Some(102));
        assert_eq!(c.get(4), Some(102));
        assert_eq!(c.get(5), None, "not written yet");
        // The cursor moving back up (clear screen) stamps nothing new.
        c.observe(1, 0, 103);
        assert_eq!(c.get(1), Some(100));
        // Same second: no new entry.
        c.observe(6, 0, 102);
        assert_eq!(c.runs.len(), 2);
        c.observe(10_000, 9_990, 104);
        assert_eq!(c.get(9_995), Some(104));
        assert_eq!(c.runs.len(), 1);
    }
}

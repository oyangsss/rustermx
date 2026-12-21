//! Find in terminal output (scrollback included), plus the buffer-wide
//! operations of the terminal menu: clear and "save output".
//!
//! Matching uses alacritty_terminal's regex search, which follows wrapped
//! lines and wide characters. Plain-text queries are escaped first.

use super::emulator::SharedTerm;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point, Side};
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::term::Term;
use alacritty_terminal::vte::ansi::{ClearMode, Handler};

/// The find bar of one terminal tab.
pub struct TermSearch {
    pub query: String,
    pub match_case: bool,
    pub regex: bool,
    compiled: Option<RegexSearch>,
    /// Query and options the regex was built from.
    built_for: Option<(String, bool, bool)>,
    pub error: Option<String>,
    pub current: Option<Match>,
    /// The last search found nothing.
    pub not_found: bool,
    /// Give the query field keyboard focus on the next frame.
    pub focus: bool,
}

impl Default for TermSearch {
    fn default() -> Self {
        Self {
            query: String::new(),
            match_case: false,
            regex: false,
            compiled: None,
            built_for: None,
            error: None,
            current: None,
            not_found: false,
            focus: true,
        }
    }
}

/// Escapes regex metacharacters so `text` matches literally.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The pattern handed to the regex engine. alacritty's search is
/// "smart case" by default; an inline flag makes the choice explicit.
pub fn pattern(query: &str, match_case: bool, regex: bool) -> String {
    let body = if regex {
        query.to_string()
    } else {
        escape(query)
    };
    let flag = if match_case { "(?-i)" } else { "(?i)" };
    format!("{flag}{body}")
}

impl TermSearch {
    /// Rebuilds the regex if the query or options changed. Returns `false`
    /// when there is nothing (valid) to search for.
    fn prepare(&mut self) -> bool {
        let key = (self.query.clone(), self.match_case, self.regex);
        if self.built_for.as_ref() != Some(&key) {
            self.built_for = Some(key);
            self.compiled = None;
            self.error = None;
            if !self.query.is_empty() {
                match RegexSearch::new(&pattern(&self.query, self.match_case, self.regex)) {
                    Ok(r) => self.compiled = Some(r),
                    Err(e) => {
                        let msg = e.to_string();
                        self.error = Some(msg.lines().next().unwrap_or("invalid pattern").into());
                    }
                }
            }
        }
        self.compiled.is_some()
    }

    /// Call when the query or options were edited: searches again from the
    /// bottom of the screen, upwards (towards older output).
    pub fn restart<T: alacritty_terminal::event::EventListener>(&mut self, term: &mut Term<T>) {
        self.current = None;
        self.not_found = false;
        if !self.prepare() {
            return;
        }
        self.step(term, Direction::Left);
    }

    /// Finds the next match. `Direction::Left` goes towards older output
    /// (up), `Right` towards newer output (down); the search wraps around.
    pub fn step<T: alacritty_terminal::event::EventListener>(
        &mut self,
        term: &mut Term<T>,
        direction: Direction,
    ) {
        if !self.prepare() {
            return;
        }
        let Some(regex) = self.compiled.as_mut() else {
            return;
        };
        let origin = match (&self.current, direction) {
            (Some(m), Direction::Left) => {
                m.start()
                    .sub(term, alacritty_terminal::index::Boundary::None, 1)
            }
            (Some(m), Direction::Right) => {
                m.end()
                    .add(term, alacritty_terminal::index::Boundary::None, 1)
            }
            (None, Direction::Left) => Point::new(
                Line(term.screen_lines() as i32 - 1),
                Column(term.columns().saturating_sub(1)),
            ),
            (None, Direction::Right) => Point::new(term.topmost_line(), Column(0)),
        };
        let side = match direction {
            Direction::Left => Side::Right,
            Direction::Right => Side::Left,
        };
        match term.search_next(regex, origin, direction, side, None) {
            Some(m) => {
                term.scroll_to_point(*m.start());
                self.current = Some(m);
                self.not_found = false;
            }
            None => {
                self.current = None;
                self.not_found = true;
            }
        }
    }

    /// Matches in the visible part of the screen (for highlighting).
    pub fn visible_matches<T>(&mut self, term: &Term<T>) -> Vec<Match> {
        if self.query.is_empty() || !self.prepare() {
            return Vec::new();
        }
        let Some(regex) = self.compiled.as_mut() else {
            return Vec::new();
        };
        let offset = term.grid().display_offset() as i32;
        let start = Point::new(Line(-offset), Column(0));
        let end = Point::new(
            Line(term.screen_lines() as i32 - 1 - offset),
            Column(term.columns().saturating_sub(1)),
        );
        // Bounded: a screen of single characters is the worst case.
        RegexIter::new(start, end, Direction::Right, term, regex)
            .take(4096)
            .collect()
    }
}

/// Whole buffer (scrollback and screen) as text, trailing blank lines removed.
pub fn buffer_text(term: &SharedTerm) -> String {
    let t = term.lock();
    let start = Point::new(t.topmost_line(), Column(0));
    let end = Point::new(t.bottommost_line(), t.last_column());
    let text = t.bounds_to_string(start, end);
    let mut lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Clears the screen and the scrollback, and puts the cursor at the top.
pub fn clear_all<T: alacritty_terminal::event::EventListener>(term: &mut Term<T>) {
    // Clearing the screen moves its lines into the scrollback, so the
    // history is cleared afterwards.
    term.clear_screen(ClearMode::All);
    term.grid_mut().clear_history();
    term.goto(0, 0);
    term.scroll_display(Scroll::Bottom);
}

/// Clears only the scrollback above the screen.
pub fn clear_scrollback<T: alacritty_terminal::event::EventListener>(term: &mut Term<T>) {
    term.grid_mut().clear_history();
    term.scroll_display(Scroll::Bottom);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::emulator::{new_term, Feeder, GridSize, Listener};

    fn term_with(text: &str) -> SharedTerm {
        let (tx, _rx) = std::sync::mpsc::channel();
        let term = new_term(
            Listener::new(tx, None),
            GridSize {
                cols: 40,
                rows: 5,
                ..GridSize::DEFAULT
            },
            100,
        );
        Feeder::default().feed(&term, text.as_bytes());
        term
    }

    fn lines(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\r\n")).collect()
    }

    #[test]
    fn plain_queries_are_escaped() {
        assert_eq!(escape("a.b*(c)"), "a\\.b\\*\\(c\\)");
        assert_eq!(pattern("x", true, false), "(?-i)x");
        assert_eq!(pattern("a.c", false, true), "(?i)a.c");
    }

    #[test]
    fn finds_in_scrollback_and_wraps() {
        let term = term_with(&format!("{}ERROR one\r\n{}", lines(20), lines(20)));
        let mut s = TermSearch {
            query: "error".into(),
            ..Default::default()
        };
        let mut t = term.lock();
        s.restart(&mut t);
        let m = s.current.clone().expect("found in scrollback");
        // The match was scrolled into view.
        assert!(t.grid().display_offset() > 0);
        assert_eq!(t.bounds_to_string(*m.start(), *m.end()), "ERROR");

        // Case-sensitive search does not find it in lower case.
        s.match_case = true;
        s.restart(&mut t);
        assert!(s.not_found && s.current.is_none());

        // Next / previous with only one match lands on the same match.
        s.match_case = false;
        s.restart(&mut t);
        let first = s.current.clone();
        s.step(&mut t, Direction::Left);
        assert_eq!(s.current, first);
        s.step(&mut t, Direction::Right);
        assert_eq!(s.current, first);
    }

    #[test]
    fn steps_between_matches_in_order() {
        let term = term_with(&format!("hit A\r\n{}hit B\r\n{}", lines(10), lines(2)));
        let mut s = TermSearch {
            query: "hit .".into(),
            regex: true,
            ..Default::default()
        };
        let mut t = term.lock();
        s.restart(&mut t);
        let text = |t: &Term<_>, s: &TermSearch| {
            let m = s.current.clone().unwrap();
            t.bounds_to_string(*m.start(), *m.end())
        };
        assert_eq!(text(&t, &s), "hit B"); // nearest above the bottom
        s.step(&mut t, Direction::Left);
        assert_eq!(text(&t, &s), "hit A");
        s.step(&mut t, Direction::Right);
        assert_eq!(text(&t, &s), "hit B");
    }

    #[test]
    fn invalid_regex_reports_an_error() {
        let term = term_with("abc");
        let mut s = TermSearch {
            query: "(".into(),
            regex: true,
            ..Default::default()
        };
        s.restart(&mut term.lock());
        assert!(s.error.is_some());
        assert!(s.current.is_none());
    }

    #[test]
    fn visible_matches_cover_the_screen_only() {
        let term = term_with(&format!("{}xx\r\nab xx cd xx\r\n", lines(20)));
        let mut s = TermSearch {
            query: "xx".into(),
            ..Default::default()
        };
        let t = term.lock();
        assert_eq!(s.visible_matches(&t).len(), 3);
    }

    #[test]
    fn buffer_text_and_clearing() {
        let term = term_with(&lines(12));
        let text = buffer_text(&term);
        assert!(text.starts_with("line 1\n"));
        assert!(text.ends_with("line 12\n"));
        clear_all(&mut *term.lock());
        assert_eq!(buffer_text(&term), "\n");
        let t = term.lock();
        assert_eq!(t.grid().history_size(), 0);
    }
}

//! Finds what is under the pointer in terminal output: a web address, a
//! path or an IP address.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::Term;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `http://` or `https://` address.
    Url,
    /// Absolute path or one starting with `~/`.
    Path,
    Ip,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub kind: Kind,
    pub text: String,
    /// First and last cell.
    pub start: Point,
    pub end: Point,
}

/// Longest wrapped line looked at (rows up and down from the pointer).
const MAX_ROWS: i32 = 20;

/// The link at `at`, joining rows the terminal wrapped.
pub fn at<T: EventListener>(term: &Term<T>, at: Point) -> Option<Hit> {
    let grid = term.grid();
    let last = term.last_column();
    let wraps = |l: Line| grid[l][last].flags.contains(Flags::WRAPLINE);
    let (mut first, mut end) = (at.line, at.line);
    while first > term.topmost_line() && at.line - first < MAX_ROWS && wraps(first - 1) {
        first -= 1;
    }
    while end < term.bottommost_line() && end - at.line < MAX_ROWS && wraps(end) {
        end += 1;
    }
    let mut chars = Vec::new();
    let mut cells = Vec::new();
    let mut index = None;
    for l in first.0..=end.0 {
        for c in 0..term.columns() {
            let p = Point::new(Line(l), Column(c));
            if p == at {
                index = Some(chars.len());
            }
            let cell = &grid[p];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            chars.push(cell.c);
            cells.push(p);
        }
    }
    let (kind, a, b) = find(&chars, index?)?;
    Some(Hit {
        kind,
        text: chars[a..b].iter().collect(),
        start: cells[a],
        end: cells[b - 1],
    })
}

fn is_word(c: char) -> bool {
    !c.is_whitespace() && !c.is_control() && !"\"'`<>|│{}".contains(c)
}

/// The link covering index `i`: its kind and character range.
pub fn find(chars: &[char], i: usize) -> Option<(Kind, usize, usize)> {
    if i >= chars.len() || !is_word(chars[i]) {
        return None;
    }
    let mut a = i;
    while a > 0 && is_word(chars[a - 1]) {
        a -= 1;
    }
    let mut b = i + 1;
    while b < chars.len() && is_word(chars[b]) {
        b += 1;
    }
    let inside = |r: (Kind, usize, usize)| (r.1 <= i && i < r.2).then_some(r);

    // An address may start inside the word: "(see:https://…)".
    let word = &chars[a..b];
    for scheme in ["https://", "http://"] {
        let s: Vec<char> = scheme.chars().collect();
        let at = (0..word.len()).find(|&n| {
            word[n..]
                .iter()
                .zip(&s)
                .filter(|(x, y)| x.eq_ignore_ascii_case(y))
                .count()
                == s.len()
        });
        if let Some(n) = at {
            let end = trim_end(chars, a + n, b);
            if end > a + n + s.len() {
                return inside((Kind::Url, a + n, end));
            }
        }
    }

    // Leading brackets and "key=" / "key:" prefixes are not part of it.
    let mut a2 = a;
    while a2 < b && "([,;=:".contains(chars[a2]) {
        a2 += 1;
    }
    let text: String = chars[a2..b].iter().collect();
    if let Some((s, e)) = ip_in(&chars[a2..b], i.checked_sub(a2)?) {
        return inside((Kind::Ip, a2 + s, a2 + e));
    }
    let start = if text.starts_with('/') || text.starts_with("~/") {
        a2
    } else {
        // "file=/etc/hosts", "root:/var": from the first '/' after = or :
        let n = (a2 + 1..b).find(|&n| chars[n] == '/' && "=:".contains(chars[n - 1]))?;
        if chars.get(n + 1) == Some(&'/') {
            return None;
        }
        n
    };
    // "/etc/hosts:12:" is the file /etc/hosts.
    let mut e = (start..b).find(|&n| chars[n] == ':').unwrap_or(b);
    e = trim_end(chars, start, e);
    (e > start + 1).then_some(())?;
    inside((Kind::Path, start, e))
}

/// Without closing punctuation that belongs to the sentence around it.
fn trim_end(chars: &[char], start: usize, mut end: usize) -> usize {
    while end > start {
        let c = chars[end - 1];
        let count = |x: char| chars[start..end].iter().filter(|&&y| y == x).count();
        let drop = match c {
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            ')' => count('(') < count(')'),
            ']' => count('[') < count(']'),
            _ => false,
        };
        if !drop {
            break;
        }
        end -= 1;
    }
    end
}

/// The IPv4 or IPv6 address around index `i` of `word`.
fn ip_in(word: &[char], i: usize) -> Option<(usize, usize)> {
    let run = |ok: &dyn Fn(char) -> bool| -> Option<(usize, usize)> {
        if !ok(*word.get(i)?) {
            return None;
        }
        let a = (0..i).rev().find(|&n| !ok(word[n])).map_or(0, |n| n + 1);
        let b = (i..word.len())
            .find(|&n| !ok(word[n]))
            .unwrap_or(word.len());
        Some((a, b))
    };
    if let Some((a, b)) = run(&|c| c.is_ascii_digit() || c == '.') {
        let b = trim_end(word, a, b);
        let s: String = word[a..b].iter().collect();
        // "v1.2.3.4" and "1.2.3.4-rc" are versions.
        let before = a.checked_sub(1).map(|n| word[n]);
        let after = word.get(b);
        if s.parse::<std::net::Ipv4Addr>().is_ok()
            && !before.is_some_and(|c| c.is_alphanumeric() || c == '-')
            && !after.is_some_and(|c| c.is_alphanumeric() || *c == '-')
        {
            return Some((a, b));
        }
    }
    let (a, b) = run(&|c| c.is_ascii_hexdigit() || c == ':' || c == '.')?;
    let s: String = word[a..b].iter().collect();
    // Needs a few groups, so "12:30:" and "::" do not count.
    (s.matches(':').count() >= 2 && s.len() > 4 && s.parse::<std::net::Ipv6Addr>().is_ok())
        .then_some((a, b))
}

/// Only plain web addresses may be opened from terminal output.
pub fn is_safe_url(url: &str) -> bool {
    let l = url.to_ascii_lowercase();
    (l.starts_with("https://") || l.starts_with("http://"))
        && url.len() <= 4096
        && !url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "\"'`<>|".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(text: &str, needle: &str) -> Option<(Kind, String)> {
        let chars: Vec<char> = text.chars().collect();
        let i = text[..text.find(needle).unwrap()].chars().count();
        find(&chars, i).map(|(k, a, b)| (k, chars[a..b].iter().collect()))
    }

    #[test]
    fn urls() {
        let u = |s: &str| Some((Kind::Url, s.to_string()));
        assert_eq!(hit("see https://a.b/c?d=1.", "a.b"), u("https://a.b/c?d=1"));
        assert_eq!(hit("(https://a.b/x_(y))", "a.b"), u("https://a.b/x_(y)"));
        assert_eq!(hit("url:HTTP://A.b, next", "A.b"), u("HTTP://A.b"));
        assert_eq!(hit("plain words", "plain"), None);
        // Pointing before the address is not pointing at it.
        assert_eq!(hit("url:https://a.b", "url"), None);
    }

    #[test]
    fn paths() {
        let p = |s: &str| Some((Kind::Path, s.to_string()));
        assert_eq!(hit("cat /etc/hosts", "etc"), p("/etc/hosts"));
        assert_eq!(hit("/etc/hosts:12: bad", "etc"), p("/etc/hosts"));
        assert_eq!(hit("in ~/src/a.rs.", "src"), p("~/src/a.rs"));
        assert_eq!(hit("conf=/etc/x.conf", "etc"), p("/etc/x.conf"));
        assert_eq!(hit("and/or", "or"), None);
        assert_eq!(hit("ftp://host/x", "host"), None);
    }

    #[test]
    fn ips() {
        let ip = |s: &str| Some((Kind::Ip, s.to_string()));
        assert_eq!(hit("inet 10.0.0.12/24 brd", "0.0"), ip("10.0.0.12"));
        assert_eq!(hit("from 192.168.1.5:22", "168"), ip("192.168.1.5"));
        assert_eq!(
            hit("addr fe80::1ff:fe23:1 ok", "1ff"),
            ip("fe80::1ff:fe23:1")
        );
        assert_eq!(hit("nginx v1.2.3.4", "2.3"), None);
        assert_eq!(hit("300.1.1.1", "1.1"), None);
        assert_eq!(hit("at 12:30:45", "30"), None);
    }

    #[test]
    fn only_web_addresses_are_opened() {
        assert!(is_safe_url("https://example.com/a?b=c&d=%20"));
        for bad in [
            "file:///etc/passwd",
            "javascript:x",
            "https://a b",
            "https://a\"b",
        ] {
            assert!(!is_safe_url(bad), "{bad}");
        }
    }
}

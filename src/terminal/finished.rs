//! Noticing that a command has finished.
//!
//! Shells do not say so by themselves, and RustermX does not change the
//! server's shell setup. So it compares: when Enter is pressed, the line
//! with the cursor is remembered (prompt and command); once the cursor has
//! left it and then waits behind the same prompt again, the command is done.
//! Full-screen programs (and so everything inside tmux or screen) are left
//! alone.

use super::emulator::SharedTerm;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::TermMode;
use std::time::{Duration, Instant};

/// How long the prompt must stay before it counts (output may pass through
/// something that looks like one).
const SETTLE: Duration = Duration::from_millis(400);
/// A command this fast is not followed further.
const GIVE_UP: Duration = Duration::from_secs(2);
/// Longest logical line looked at, in rows.
const MAX_ROWS: i32 = 20;

/// The command running in a terminal.
pub struct CommandWatch {
    /// The line Enter was pressed on: prompt and command.
    entered: String,
    since: Instant,
    /// The cursor was seen somewhere else than behind the prompt.
    left: bool,
    /// The prompt is back since then.
    prompt_since: Option<Instant>,
}

/// What [`CommandWatch::check`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watch {
    Running,
    /// Look again after this time.
    Settling(Duration),
    /// The command ran this long.
    Finished(Duration),
    /// Not a command that can be followed.
    Dropped,
}

impl CommandWatch {
    /// Enter is about to be sent.
    pub fn start(term: &SharedTerm, now: Instant) -> Option<Self> {
        let (line, alt) = cursor_line(term, false);
        let entered = line.trim_end().to_string();
        (!alt && !entered.is_empty()).then_some(Self {
            entered,
            since: now,
            left: false,
            prompt_since: None,
        })
    }

    /// Has the program started doing something? Until then, typing belongs
    /// to the shell's own line.
    pub fn is_running(&self) -> bool {
        self.left && self.prompt_since.is_none()
    }

    pub fn check(&mut self, term: &SharedTerm, now: Instant) -> Watch {
        let (line, alt) = cursor_line(term, true);
        if alt {
            return Watch::Dropped;
        }
        if !is_prompt(&line, &self.entered) {
            self.left = true;
            self.prompt_since = None;
            return Watch::Running;
        }
        if !self.left {
            return match now.duration_since(self.since) {
                d if d >= GIVE_UP => Watch::Dropped,
                d => Watch::Settling(GIVE_UP - d),
            };
        }
        let back = *self.prompt_since.get_or_insert(now);
        match now.duration_since(back) {
            d if d >= SETTLE => Watch::Finished(back.duration_since(self.since)),
            d => Watch::Settling(SETTLE - d),
        }
    }
}

/// The logical line with the cursor (rows joined where it wrapped), up to
/// the cursor if asked; and whether a full-screen program is running.
fn cursor_line(term: &SharedTerm, to_cursor: bool) -> (String, bool) {
    let t = term.lock();
    if t.mode().contains(TermMode::ALT_SCREEN) {
        return (String::new(), true);
    }
    let grid = t.grid();
    let cursor = grid.cursor.point;
    let last = Column(grid.columns().saturating_sub(1));
    let mut first = cursor.line;
    while first > grid.topmost_line()
        && cursor.line.0 - first.0 < MAX_ROWS
        && grid[Line(first.0 - 1)][last]
            .flags
            .contains(Flags::WRAPLINE)
    {
        first -= 1;
    }
    let mut out = String::new();
    for row in first.0..=cursor.line.0 {
        let end = if to_cursor && row == cursor.line.0 {
            cursor.column.0
        } else {
            grid.columns()
        };
        for c in 0..end {
            let cell = &grid[Line(row)][Column(c)];
            if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                out.push(cell.c);
            }
        }
    }
    (out, false)
}

/// Characters prompts end with.
const PROMPT_ENDS: [char; 9] = ['$', '#', '%', '>', '❯', '➜', '»', 'λ', '›'];

/// Is `line` (up to the cursor) the prompt that `entered` starts with?
fn is_prompt(line: &str, entered: &str) -> bool {
    let line = line.trim_end();
    let Some(end) = line.chars().last().filter(|c| !c.is_alphanumeric()) else {
        return false;
    };
    // Prompts may show the time or the last exit code.
    let digits = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_ascii_digit() { '0' } else { c })
            .collect()
    };
    let (line, entered) = (digits(line), digits(entered));
    if entered.starts_with(&line) {
        return true;
    }
    // The folder in the prompt changed ("cd build && make").
    let same = line
        .chars()
        .zip(entered.chars())
        .take_while(|(a, b)| a == b)
        .count();
    PROMPT_ENDS.contains(&end) && entered.contains(&format!("{end} ")) && same >= 4
}

/// "45 s", "3 min 5 s", "2 h 10 min".
pub fn duration_text(d: Duration) -> String {
    let s = d.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::emulator::{new_term, Feeder, GridSize, Listener};

    struct Rig {
        term: SharedTerm,
        feeder: Feeder,
        start: Instant,
    }

    impl Rig {
        fn new(text: &str) -> Self {
            let listener = Listener::new(std::sync::mpsc::channel().0, None);
            let mut r = Self {
                term: new_term(listener, GridSize::DEFAULT, 50),
                feeder: Feeder::default(),
                start: Instant::now(),
            };
            r.feed(text);
            r
        }
        fn feed(&mut self, text: &str) {
            self.feeder.feed(&self.term, text.as_bytes());
        }
        fn watch(&self) -> CommandWatch {
            CommandWatch::start(&self.term, self.start).unwrap()
        }
        fn at(&self, w: &mut CommandWatch, ms: u64) -> Watch {
            w.check(&self.term, self.start + Duration::from_millis(ms))
        }
    }

    #[test]
    fn the_prompt_coming_back_ends_the_command() {
        let mut r = Rig::new("me@web:~$ make");
        let mut w = r.watch();
        assert!(matches!(r.at(&mut w, 10), Watch::Running));
        r.feed("\r\ncompiling\r\n");
        assert_eq!(r.at(&mut w, 100), Watch::Running);
        // More output than the scrollback holds.
        for i in 0..200 {
            r.feed(&format!("line {i}\r\n"));
        }
        assert_eq!(r.at(&mut w, 9_000), Watch::Running);
        r.feed("me@web:~$ ");
        assert!(matches!(r.at(&mut w, 20_000), Watch::Settling(_)));
        assert_eq!(
            r.at(&mut w, 20_500),
            Watch::Finished(Duration::from_secs(20))
        );
    }

    #[test]
    fn the_echo_may_arrive_after_enter() {
        // A snippet: Enter is sent before the text came back.
        let mut r = Rig::new("$ ");
        let mut w = r.watch();
        assert!(matches!(r.at(&mut w, 100), Watch::Settling(_)));
        r.feed("sleep 20\r\n");
        assert_eq!(r.at(&mut w, 300), Watch::Running);
        r.feed("$ ");
        r.at(&mut w, 20_300);
        assert!(matches!(r.at(&mut w, 20_800), Watch::Finished(_)));
    }

    #[test]
    fn a_question_or_another_prompt_is_not_the_end() {
        let mut r = Rig::new("me@web:~$ python3");
        let mut w = r.watch();
        for text in ["\r\n>>> ", "\r\nContinue? [y/N] ", "\r\nPassword: "] {
            r.feed(text);
            assert_eq!(r.at(&mut w, 100), Watch::Running, "{text}");
            assert_eq!(r.at(&mut w, 9_000), Watch::Running, "{text}");
        }
    }

    #[test]
    fn full_screen_programs_and_empty_commands_are_dropped() {
        let mut r = Rig::new("$ vim");
        let mut w = r.watch();
        r.feed("\r\n\x1b[?1049h");
        assert_eq!(r.at(&mut w, 100), Watch::Dropped);
        assert!(CommandWatch::start(&r.term, r.start).is_none());

        let r = Rig::new("$ ");
        let mut w = r.watch();
        assert_eq!(r.at(&mut w, 2_100), Watch::Dropped);
    }

    #[test]
    fn prompts_that_change_are_recognised() {
        assert!(is_prompt("[12:41:09] me$ ", "[12:40:58] me$ make"));
        assert!(is_prompt("me@web:~/b$ ", "me@web:~$ cd b && make"));
        assert!(is_prompt("PS C:\\Users> ", "PS C:\\Users> cargo test"));
        assert!(is_prompt("❯ ", "❯ make"));
        assert!(!is_prompt("", "$ make"));
        assert!(!is_prompt("me", "me@web:~$ make"));
        assert!(!is_prompt("[####    ] 40%", "me@web:~$ make"));
    }

    #[test]
    fn a_wrapped_command_line_is_one_line() {
        let mut r = Rig::new("");
        r.feed(&format!("$ echo {}", "x".repeat(300)));
        let mut w = r.watch();
        assert!(w.entered.starts_with("$ echo x"));
        r.feed("\r\n");
        assert_eq!(r.at(&mut w, 100), Watch::Running);
        r.feed("$ ");
        assert!(matches!(r.at(&mut w, 5_000), Watch::Settling(_)));
    }

    #[test]
    fn durations_read_well() {
        let t = |s| duration_text(Duration::from_secs(s));
        assert_eq!(
            (t(45), t(185), t(7_800)),
            ("45 s".into(), "3 min 5 s".into(), "2 h 10 min".into())
        );
    }
}

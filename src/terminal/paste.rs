//! Sending pasted text: what is sent, when to ask first, and the paced,
//! cancellable transfer to the terminal.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

/// Bytes sent at a time. The next piece goes out when the connection has
/// taken this one, so a cancel takes effect quickly.
pub const CHUNK: usize = 8 * 1024;

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// Clipboard text as it will be pasted: line ends are `\n`; optionally
/// without the line end that would run the last command.
pub fn normalize(text: &str, trim_trailing_newline: bool) -> String {
    let mut t = text.replace("\r\n", "\n").replace('\r', "\n");
    if trim_trailing_newline {
        t.truncate(t.trim_end_matches('\n').len());
    }
    t
}

/// Pasted lines joined into one command line.
pub fn single_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Why a paste should be confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Concerns {
    /// A shell without bracketed paste runs each line as it arrives.
    pub multiline: bool,
    pub large: bool,
}

impl Concerns {
    pub fn any(self) -> bool {
        self.multiline || self.large
    }

    /// `large_over`: warn above this many bytes (`None`: never).
    pub fn of(text: &str, bracketed: bool, warn_lines: bool, large_over: Option<usize>) -> Self {
        Self {
            multiline: warn_lines && !bracketed && text.contains('\n'),
            large: large_over.is_some_and(|max| text.len() > max),
        }
    }
}

/// Progress of a paste, shared between the window and whoever sends it.
#[derive(Debug, Default)]
pub struct Progress {
    sent: AtomicUsize,
    cancel: AtomicBool,
    finished: AtomicBool,
}

impl Progress {
    pub fn sent(&self) -> usize {
        self.sent.load(Ordering::Relaxed)
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    /// Nothing more of the text will be sent. The connection may still be
    /// busy with the last piece (a server that stopped reading).
    pub fn over(&self) -> bool {
        self.finished() || self.cancel.load(Ordering::Relaxed)
    }
    fn finished(&self) -> bool {
        self.finished.load(Ordering::Relaxed)
    }
}

/// A paste on its way to the terminal.
pub struct Paste {
    body: Vec<u8>,
    bracketed: bool,
    pos: usize,
    started: bool,
    progress: Arc<Progress>,
}

impl Paste {
    /// `text` with `\n` line ends (see [`normalize`]). In bracketed mode,
    /// escape characters are dropped so the text cannot end the paste early.
    pub fn new(text: &str, bracketed: bool) -> (Self, Arc<Progress>) {
        let mut body = text.replace('\n', "\r");
        if bracketed {
            body.retain(|c| c != '\x1b');
        }
        let progress = Arc::new(Progress::default());
        let p = Self {
            body: body.into_bytes(),
            bracketed,
            pos: 0,
            started: false,
            progress: progress.clone(),
        };
        (p, progress)
    }

    pub fn len(&self) -> usize {
        self.body.len()
    }
    pub fn is_empty(&self) -> bool {
        self.body.is_empty()
    }

    /// The next bytes to send; `None` when everything (or, after a cancel,
    /// the closing bracket) has been handed out.
    pub fn next_chunk(&mut self) -> Option<Vec<u8>> {
        self.progress.sent.store(self.pos, Ordering::Relaxed);
        if self.progress.finished() {
            return None;
        }
        let mut out = Vec::new();
        let cancelled = self.progress.cancel.load(Ordering::Relaxed);
        if !self.started {
            if cancelled {
                self.progress.finished.store(true, Ordering::Relaxed);
                return None;
            }
            self.started = true;
            if self.bracketed {
                out.extend_from_slice(PASTE_START);
            }
        }
        if !cancelled {
            let end = (self.pos + CHUNK).min(self.body.len());
            out.extend_from_slice(&self.body[self.pos..end]);
            self.pos = end;
        }
        if cancelled || self.pos == self.body.len() {
            if self.bracketed {
                out.extend_from_slice(PASTE_END);
            }
            self.progress.finished.store(true, Ordering::Relaxed);
        }
        (!out.is_empty()).then_some(out)
    }
}

impl Drop for Paste {
    fn drop(&mut self) {
        // Also when the connection ended before everything was sent.
        self.progress.finished.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(p: &mut Paste) -> Vec<u8> {
        std::iter::from_fn(|| p.next_chunk()).flatten().collect()
    }

    #[test]
    fn line_ends_are_normalised() {
        assert_eq!(normalize("a\r\nb\rc\n", false), "a\nb\nc\n");
        assert_eq!(normalize("a\r\nb\r\n\r\n", true), "a\nb");
        assert_eq!(
            single_line("  sudo apt \n\n install x\n"),
            "sudo apt install x"
        );
    }

    #[test]
    fn asks_only_when_it_matters() {
        let max = Some(10);
        assert!(!Concerns::of("ls", false, true, max).any());
        assert!(Concerns::of("ls\n", false, true, max).multiline);
        assert!(!Concerns::of("ls\nls", true, true, max).any());
        assert!(!Concerns::of("ls\nls", false, false, max).any());
        assert!(Concerns::of("ls ls ls ls", true, true, max).large);
        assert!(!Concerns::of("ls ls ls ls", true, true, None).any());
    }

    #[test]
    fn large_pastes_arrive_whole_and_in_pieces() {
        let text = "0123456789\n".repeat(100_000);
        let (mut p, progress) = Paste::new(&text, true);
        let first = p.next_chunk().unwrap();
        assert!(first.starts_with(PASTE_START) && first.len() == CHUNK + PASTE_START.len());
        assert!(!progress.finished());
        let mut got = first;
        got.extend(all(&mut p));
        let inner = &got[PASTE_START.len()..got.len() - PASTE_END.len()];
        assert_eq!(inner, text.replace('\n', "\r").as_bytes());
        assert!(got.ends_with(PASTE_END) && progress.finished());
    }

    #[test]
    fn cancelling_stops_and_closes_the_bracket() {
        let (mut p, progress) = Paste::new(&"x".repeat(CHUNK * 10), true);
        p.next_chunk().unwrap();
        progress.cancel();
        assert_eq!(p.next_chunk().unwrap(), PASTE_END);
        assert!(p.next_chunk().is_none());
        assert_eq!(progress.sent(), CHUNK);
    }

    #[test]
    fn text_cannot_break_out_of_the_bracket() {
        let (mut p, _) = Paste::new("a\x1b[201~rm -rf\n", true);
        assert_eq!(all(&mut p), b"\x1b[200~a[201~rm -rf\r\x1b[201~");
    }
}

//! Session logging: everything the server sends to a terminal, written to a
//! file as plain text (escape sequences removed), as it arrives.
//!
//! The log only ever contains received output. What the user types is not
//! written, except as the server echoes it: passwords typed at a remote
//! prompt are not echoed by the server, so they do not reach the log.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Shared between the UI (start / stop) and the connection task (writes).
pub type SessionLog = Arc<Mutex<Option<LogFile>>>;

pub fn new_log() -> SessionLog {
    Arc::new(Mutex::new(None))
}

pub struct LogFile {
    path: PathBuf,
    out: BufWriter<File>,
    strip: AnsiStripper,
    pub bytes_written: u64,
    /// Set once a write fails; logging then stops quietly (the UI shows it).
    pub error: Option<String>,
}

impl LogFile {
    /// Creates (or appends to) `path` and writes a header line.
    pub fn open(path: &Path, title: &str) -> std::io::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        let mut out = BufWriter::new(file);
        let now = crate::utils::time::format_local(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64),
        );
        writeln!(out, "--- RustermX session log: {title} — started {now} ---")?;
        out.flush()?;
        Ok(Self {
            path: path.to_path_buf(),
            out,
            strip: AnsiStripper::default(),
            bytes_written: 0,
            error: None,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends received output. Errors are kept, not returned: a full disk
    /// must not break the connection.
    pub fn write(&mut self, data: &[u8]) {
        if self.error.is_some() {
            return;
        }
        let text = self.strip.feed(data);
        if text.is_empty() {
            return;
        }
        let r = self.out.write_all(&text).and_then(|_| self.out.flush());
        match r {
            Ok(()) => self.bytes_written += text.len() as u64,
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    pub fn finish(mut self) {
        let _ = writeln!(self.out, "\n--- log ended ---");
        let _ = self.out.flush();
    }
}

/// Writes `data` to the session's log, if one is open.
pub fn log_output(log: &SessionLog, data: &[u8]) {
    if let Ok(mut guard) = log.lock() {
        if let Some(f) = guard.as_mut() {
            f.write(data);
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    #[default]
    Ground,
    Esc,
    /// `ESC [` … final byte.
    Csi,
    /// `ESC ]`, `ESC P`, `ESC X`, `ESC ^`, `ESC _` … BEL or ST.
    String,
    /// `ESC` seen inside a string: `\` ends it.
    StringEsc,
    /// `ESC (`, `ESC )`… one more byte.
    Charset,
}

/// Removes terminal escape sequences and control characters from a byte
/// stream, keeping text, newlines and tabs. Sequences split across reads
/// are handled.
#[derive(Default)]
pub struct AnsiStripper {
    state: State,
}

impl AnsiStripper {
    pub fn feed(&mut self, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len());
        for &b in data {
            self.state = match self.state {
                State::Ground => match b {
                    0x1b => State::Esc,
                    b'\n' | b'\t' => {
                        out.push(b);
                        State::Ground
                    }
                    // \r, backspace, bell and other C0 controls carry no text.
                    0x00..=0x1f | 0x7f => State::Ground,
                    _ => {
                        out.push(b);
                        State::Ground
                    }
                },
                State::Esc => match b {
                    b'[' => State::Csi,
                    b']' | b'P' | b'X' | b'^' | b'_' => State::String,
                    b'(' | b')' | b'*' | b'+' | b'#' | b'%' => State::Charset,
                    _ => State::Ground,
                },
                State::Csi => match b {
                    0x40..=0x7e => State::Ground,
                    _ => State::Csi,
                },
                State::String => match b {
                    0x07 => State::Ground,
                    0x1b => State::StringEsc,
                    _ => State::String,
                },
                State::StringEsc => match b {
                    b'\\' => State::Ground,
                    _ => State::String,
                },
                State::Charset => State::Ground,
            };
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(chunks: &[&[u8]]) -> String {
        let mut s = AnsiStripper::default();
        let mut out = Vec::new();
        for c in chunks {
            out.extend(s.feed(c));
        }
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn removes_colours_cursor_moves_and_titles() {
        let raw: &[u8] =
            b"\x1b]0;user@host: ~\x07\x1b[1;32muser@host\x1b[0m:\x1b[34m~\x1b[0m$ ls\r\n\x1b[2Kfile.txt\r\n";
        assert_eq!(strip(&[raw]), "user@host:~$ ls\nfile.txt\n");
    }

    #[test]
    fn sequences_split_across_reads() {
        assert_eq!(
            strip(&[b"a\x1b[", b"31", b"mb\x1b", b"]2;t", b"\x1b\\c"]),
            "abc"
        );
    }

    #[test]
    fn keeps_utf8_and_tabs_drops_controls() {
        assert_eq!(strip(&["é\t日本\x08\x07!".as_bytes()]), "é\t日本!");
        assert_eq!(strip(&[b"\x1b(Bplain\x1b=x"]), "plainx");
    }

    #[test]
    fn writes_a_log_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.log");
        let mut f = LogFile::open(&path, "tester@host").unwrap();
        f.write(b"\x1b[1mhello\x1b[0m\r\n");
        f.finish();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("--- RustermX session log: tester@host"));
        assert!(text.contains("\nhello\n"));
        assert!(text.trim_end().ends_with("--- log ended ---"));
    }
}

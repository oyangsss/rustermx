//! Coming back to the same shell after a lost connection.
//!
//! A shell belongs to its SSH connection, and Windows ends a connection the
//! moment the address it uses goes away (a VPN that disconnects); Linux keeps
//! it. No client can prevent that, so the shell itself has to outlive the
//! connection: it runs in `tmux` on the server, and the next connection of
//! the tab attaches to it.
//!
//! The tmux is RustermX's own (socket `rustermx`), apart from the user's
//! sessions and `~/.tmux.conf`, and set up to stay out of the way: no status
//! line, no prefix key, and output goes to RustermX's scrollback.

use russh::client::{Handle, Handler};
use russh::ChannelMsg;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Longest wait for the answer to a short command.
const ANSWER: Duration = Duration::from_secs(5);
/// The same when the tab is being closed.
const END: Duration = Duration::from_secs(2);

/// Where tmux may be although a non-interactive shell does not look there.
const PATHS: &str = "PATH=$PATH:/usr/local/bin:/opt/homebrew/bin:/opt/local/bin";

/// What the server can do for a shell that should survive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// The shell of the connection before is still there.
    Running,
    /// tmux is there, the shell is not (yet).
    New,
    /// No tmux, or not a server that runs such commands.
    Unavailable,
}

/// A new name for the shell of a tab.
pub fn new_name() -> String {
    format!("rustermx-{}", uuid::Uuid::new_v4().simple())
}

/// Wrapped in `sh`, because the login shell may be fish or csh. `script` is on
/// one line and has no single quotes.
fn sh(script: &str) -> String {
    debug_assert!(!script.contains(['\'', '\n']));
    format!("sh -c '{PATHS}; {script}'")
}

fn probe_command(name: &str) -> String {
    sh(&format!(
        "if ! command -v tmux >/dev/null 2>&1; then echo rustermx:none; \
         elif tmux -L rustermx has-session -t {name} 2>/dev/null; then echo rustermx:running; \
         else echo rustermx:new; fi"
    ))
}

/// Attaches to the shell, or starts it. `-D` detaches the lost connection,
/// which the server may still think is there. The shell does not see that it
/// runs in tmux, so that the user's own tmux can be started in it.
pub fn attach_command(name: &str) -> String {
    sh(&format!(
        "exec tmux -u -L rustermx -f /dev/null start-server \
         \\; set-option -gq status off \
         \\; set-option -gq prefix None \
         \\; set-option -sq escape-time 10 \
         \\; set-option -sq set-clipboard on \
         \\; set-option -gq focus-events on \
         \\; set-option -gq default-terminal screen-256color \
         \\; set-option -gq terminal-overrides \",*:smcup@:rmcup@:Tc\" \
         \\; new-session -A -D -s {name} \
         \"exec env -u TMUX -u TMUX_PANE \\\"\\$SHELL\\\" -l\""
    ))
}

fn end_command(name: &str) -> String {
    sh(&format!("tmux -L rustermx kill-session -t {name}"))
}

/// Runs a short command on its own channel; its output.
async fn output<H: Handler>(handle: &Handle<H>, command: String) -> Result<String, russh::Error> {
    let mut channel = handle.channel_open_session().await?;
    channel.exec(true, command).await?;
    let mut out = Vec::new();
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { data } if out.len() < 4096 => out.extend_from_slice(&data),
            ChannelMsg::Failure | ChannelMsg::Close => break,
            _ => {}
        }
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Looks for tmux and for the shell called `name`.
pub async fn look<H: Handler>(handle: &Handle<H>, name: &str) -> Found {
    let answer = tokio::time::timeout(ANSWER, output(handle, probe_command(name))).await;
    match answer {
        Ok(Ok(s)) if s.contains("rustermx:running") => Found::Running,
        Ok(Ok(s)) if s.contains("rustermx:new") => Found::New,
        _ => Found::Unavailable,
    }
}

/// Shells in tmux with a live connection.
static LIVE: AtomicUsize = AtomicUsize::new(0);

/// A connected shell in tmux. Closing the tab ends it, as it does any other
/// shell; losing the connection does not.
pub struct Shell(String);

impl Shell {
    pub fn new(name: String) -> Self {
        LIVE.fetch_add(1, Ordering::SeqCst);
        Self(name)
    }

    pub async fn end<H: Handler>(self, handle: &Handle<H>) {
        let done = tokio::time::timeout(END, output(handle, end_command(&self.0))).await;
        if !matches!(done, Ok(Ok(_))) {
            tracing::warn!("a shell may still run in tmux on the server");
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Waits, when RustermX quits, until the shells of the closed tabs have ended.
pub fn wait_until_ended() {
    let deadline = Instant::now() + END;
    while LIVE.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_one_quoted_line_for_any_login_shell() {
        let name = new_name();
        for c in [
            probe_command(&name),
            attach_command(&name),
            end_command(&name),
        ] {
            assert!(c.starts_with("sh -c '") && c.ends_with('\''), "{c}");
            assert_eq!(c.matches('\'').count(), 2, "{c}");
            assert!(!c.contains('\n') && c.contains(&name), "{c}");
        }
        assert_ne!(new_name(), name);
    }
}

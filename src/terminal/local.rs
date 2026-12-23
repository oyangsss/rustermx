//! Local shell in a pseudo-terminal: ConPTY on Windows, openpty on Unix.
//! The PTY I/O runs on alacritty's own event-loop thread, which feeds the
//! shared terminal directly.

use super::session::TerminalSession;
use alacritty_terminal::event_loop::EventLoop;
use alacritty_terminal::tty;
use std::collections::HashMap;

/// Starts the user's default shell (`$SHELL` / the passwd entry on Unix,
/// PowerShell on Windows) in the home directory.
pub fn start(session: &mut TerminalSession) -> anyhow::Result<()> {
    let mut env = HashMap::new();
    env.insert("TERM".to_string(), "xterm-256color".to_string());
    env.insert("COLORTERM".to_string(), "truecolor".to_string());
    // Programs started from the Finder have no locale; without one the shell
    // does not use UTF-8.
    if cfg!(target_os = "macos")
        && ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .all(|v| std::env::var_os(v).is_none())
    {
        env.insert("LC_CTYPE".to_string(), "UTF-8".to_string());
    }
    let options = tty::Options {
        shell: None,
        working_directory: directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf()),
        drain_on_exit: true,
        env,
        #[cfg(windows)]
        escape_args: true,
    };
    let pty = tty::new(&options, session.size.window_size(), 0)?;
    let event_loop = EventLoop::new(
        session.term.clone(),
        session.listener.clone(),
        pty,
        options.drain_on_exit,
        false,
    )?;
    let tx = event_loop.channel();
    // The thread ends by itself when the shell exits or on Shutdown.
    let _ = event_loop.spawn();
    session.attach_local(tx);
    Ok(())
}

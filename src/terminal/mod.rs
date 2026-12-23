//! Terminal emulation (alacritty_terminal), input encoding, the per-tab
//! terminal session and the local shell backend.

pub mod emulator;
pub mod finished;
pub mod input;
pub mod line_clock;
pub mod links;
pub mod local;
pub mod logging;
pub mod paste;
pub mod reconnect;
pub mod search;
pub mod session;

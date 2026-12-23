//! Domain models shared by every layer. Nothing in here touches the network
//! or draws pixels, which keeps it easy to test.

pub mod event;
pub mod forward;
pub mod session;
pub mod settings;
pub mod snippets;
pub mod state;
pub mod workspace;

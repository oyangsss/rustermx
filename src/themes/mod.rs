//! Terminal colour themes: palette model, built-in presets, custom themes.
//!
//! Resolution order for the theme of a terminal tab:
//! tab override → session override → global default (see
//! [`manager::ThemeManager::resolve`]). Changing any of them takes effect on
//! the next frame; no reconnect is involved because the theme is applied at
//! render time, never stored in the terminal grid.

pub mod manager;
pub mod palette;
pub mod presets;

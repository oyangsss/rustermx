//! egui views. Each view reads application state and pushes
//! [`actions::Action`]s; the app applies them at the end of the frame.

pub mod actions;
pub mod conn_prompt;
pub mod diagnostics;
pub mod dialogs;
pub mod file_manager;
pub mod fonts;
pub mod icon;
pub mod security_view;
pub mod session_editor;
pub mod session_tab;
pub mod settings_view;
pub mod sidebar;
pub mod statusbar;
pub mod style;
pub mod tabs;
pub mod term_glyphs;
pub mod terminal_preview;
pub mod terminal_view;
pub mod theme_view;
pub mod toasts;
pub mod toolbar;
pub mod welcome;
pub mod widgets;
pub mod windterm_import;

use crate::themes::palette::TerminalTheme;
use uuid::Uuid;

/// Transient (not persisted) view state.
#[derive(Default)]
pub struct ViewState {
    pub dialog: Option<dialogs::Dialog>,
    pub search: String,
    pub focus_search: bool,
    pub selected_session: Option<Uuid>,
    pub show_diagnostics: bool,
    /// Theme hovered in the toolbar picker: previewed live, not applied.
    pub hover_theme: Option<String>,
    pub gallery_selected: Option<String>,
    /// Working copy of the custom theme being edited in the gallery.
    pub theme_draft: Option<TerminalTheme>,
    pub settings_category: settings_view::Category,
    pub frame_cpu_ms: Option<f32>,
    /// A terminal has keyboard focus (set by the widget each frame).
    pub terminal_focused: bool,
    /// Text typed into the connection prompt (wiped after use).
    pub prompt_inputs: Vec<zeroize::Zeroizing<String>>,
    /// State of the prompt's "Remember" checkbox (`None` until shown).
    pub prompt_remember: Option<bool>,
    /// Master-password / unlock / encrypted-import dialog.
    pub vault_dialog: Option<security_view::VaultDialog>,
    /// Time from process start to the first frame.
    pub startup_time: Option<std::time::Duration>,
    /// Idle lock screen.
    pub lock: security_view::LockState,
    /// The user confirmed quitting with open connections.
    pub quit_confirmed: bool,
    /// Active tab of the previous frame (to focus a terminal on switch).
    pub last_active_tab: Option<u64>,
}

//! egui views. Each view reads application state and pushes
//! [`actions::Action`]s; the app applies them at the end of the frame.

pub mod actions;
pub mod background;
pub mod clipboard_ops;
pub mod command_palette;
pub mod conn_prompt;
pub mod diagnostics;
pub mod dialogs;
pub mod edits_view;
pub mod file_manager;
pub mod font_picker;
pub mod fonts;
pub mod icon;
pub mod icons;
pub mod key_dialog;
pub mod keys;
pub mod menu_bar;
pub mod motion;
pub mod security_view;
pub mod session_editor;
pub mod session_tab;
pub mod settings_view;
pub mod sidebar;
pub mod snippets_view;
pub mod statusbar;
pub mod style;
pub mod tab_dialogs;
pub mod tabs;
pub mod term_glyphs;
pub mod terminal_menu;
pub mod terminal_preview;
pub mod terminal_view;
pub mod theme_view;
pub mod titlebar;
pub mod toasts;
pub mod tokens;
pub mod toolbar;
pub mod transfers_view;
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
    /// Set by a theme picker while the pointer is on one of its themes;
    /// becomes `hover_theme` at the start of the next frame, so the chrome
    /// and the terminal both draw the preview.
    pub hover_theme_next: Option<String>,
    /// Terminal font previewed while a font picker entry is hovered (set by
    /// the picker each frame, like the theme preview).
    pub hover_font: Option<String>,
    pub hover_font_next: Option<String>,
    /// Screen-capture protection last applied to the window.
    pub capture_applied: Option<bool>,
    /// The Transfers window (status bar › Transfers).
    pub show_transfers: bool,
    /// The "Edited files" window.
    pub show_edits: bool,
    /// The window-decoration setting last sent to the window.
    pub decorations_applied: Option<bool>,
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
    /// A master password is being checked (off the UI thread).
    pub vault_busy: bool,
    pub vault_jobs: background::Background,
    /// File dialogs, exports and other work running off the UI thread.
    pub background: background::Background,
    /// Time from process start to the first frame.
    pub startup_time: Option<std::time::Duration>,
    /// Idle lock screen.
    pub lock: security_view::LockState,
    /// The user confirmed quitting with open connections.
    pub quit_confirmed: bool,
    /// Active tab of the previous frame (to focus a terminal on switch).
    pub last_active_tab: Option<u64>,
    /// View › Tabs › Manage hidden tabs (open when `Some`).
    pub hidden_tabs: Option<tab_dialogs::HiddenTabs>,
    /// The searchable tab switcher (Ctrl+Shift+P, tab overflow menu).
    pub tab_switcher: Option<command_palette::Palette>,
    /// "Terminal zoom: 16 px" shown briefly over a terminal (tab, size, when).
    pub zoom_flash: Option<(u64, f32, std::time::Instant)>,
    pub fullscreen: bool,
    /// "Copied" shown briefly over a terminal (tab, when).
    pub copied_flash: Option<(u64, std::time::Instant)>,
    /// A paste waiting for confirmation.
    pub paste_prompt: Option<clipboard_ops::PastePrompt>,
    /// The main window, for notifications of the operating system.
    pub window: Option<isize>,
    /// Creating or installing an SSH key.
    pub key_dialog: Option<key_dialog::KeyDialog>,
    /// The snippets window (open when `Some`).
    pub snippets: Option<snippets_view::Manager>,
    /// Placeholder values of a snippet being asked for.
    pub snippet_fill: Option<snippets_view::Fill>,
    /// Recording a shortcut in Settings › Keyboard.
    pub key_capture: clipboard_ops::KeyCapture,
    /// Opening and closing animations.
    pub popups: motion::Popups,
    /// Landing page: quick-connect text and session filter.
    pub landing: tab_dialogs::Landing,
}

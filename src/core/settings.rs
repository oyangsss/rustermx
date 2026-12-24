//! Application settings, persisted as TOML (`settings.toml`).
//!
//! Every struct uses `#[serde(default)]`, so a partial or older file loads
//! fine and missing keys fall back to defaults. [`AppSettings::sanitize`]
//! clamps values that would make the UI unusable.

use crate::core::session::AuthMethod;
use crate::themes::manager::{DEFAULT_LIGHT_THEME_ID, DEFAULT_THEME_ID};
use crate::themes::palette::Rgb;
use crate::utils::fs::{quarantine, read_optional, write_atomic};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SETTINGS_VERSION: u32 = 2;

macro_rules! simple_enum {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $variant:ident => $label:expr),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($(#[$vm])* $variant),+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];
            pub fn label(self) -> &'static str { match self { $($name::$variant => $label),+ } }
        }
    };
}

simple_enum!(StartupBehavior {
    #[default] Welcome => "Show the welcome page",
    RestoreTabs => "Restore previously open sessions",
    Blank => "Start with no tabs",
});

simple_enum!(CursorStyle {
    #[default] Block => "Block",
    Underline => "Underline",
    Beam => "Beam",
});

simple_enum!(FontWeight {
    #[default] Normal => "Normal",
    Bold => "Bold",
});

simple_enum!(UiMode {
    Dark => "Dark",
    Light => "Light",
    #[default] MatchTerminal => "Match terminal theme",
});

simple_enum!(
    /// How unknown host keys are handled. A *changed* key is always
    /// refused with a warning, whichever policy is chosen.
    HostKeyPolicy {
    #[default] Ask => "Ask before trusting new hosts",
    Strict => "Only connect to hosts already in known_hosts",
});

simple_enum!(PanelPosition {
    #[default] Right => "Beside the terminal",
    Bottom => "Below the terminal",
});

simple_enum!(
    /// What the New Tab button opens.
    NewTabBehavior {
    #[default] Landing => "A new tab page (local shell, saved session, quick connect)",
    LocalShell => "A local shell",
});

simple_enum!(
    /// Whether terminal zoom changes one tab or every terminal.
    ZoomScope {
    #[default] PerTab => "Only the terminal being zoomed",
    Global => "Every terminal tab (changes the default size)",
});

simple_enum!(
    /// Layout used by View › Workspace › Restore default layout.
    LayoutPreset {
    #[default] Single => "Single view",
    Vertical => "Split side by side",
    Horizontal => "Split stacked",
});

simple_enum!(FtpMode {
    #[default] Passive => "Passive",
    Active => "Active",
});

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppSettings {
    pub version: u32,
    pub general: GeneralSettings,
    pub terminal: TerminalSettings,
    pub ssh: SshSettings,
    pub sftp: SftpSettings,
    pub ftp: FtpSettings,
    pub appearance: AppearanceSettings,
    pub security: SecuritySettings,
    pub performance: PerformanceSettings,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    pub startup: StartupBehavior,
    pub language: String,
    /// Where downloads go (`None`: the system Downloads folder).
    pub default_download_dir: Option<PathBuf>,
    /// Ask for a folder on every download instead.
    pub ask_download_location: bool,
    pub confirm_close_with_connections: bool,
    pub new_tab: NewTabBehavior,
    /// Draw the operating system's title bar instead of RustermX's own.
    pub native_decorations: bool,
    /// Windows: keep the window out of screenshots, recordings and screen
    /// sharing (it shows as a black area).
    pub hide_from_capture: bool,
    /// Linux: run through XWayland on a Wayland desktop. Dropping files
    /// from the file manager only works there (the windowing library has no
    /// Wayland drag-and-drop yet). Applies on the next start.
    pub linux_x11: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            startup: StartupBehavior::Welcome,
            language: "en".into(),
            default_download_dir: None,
            ask_download_location: false,
            confirm_close_with_connections: true,
            new_tab: NewTabBehavior::Landing,
            native_decorations: false,
            hide_from_capture: false,
            linux_x11: true,
        }
    }
}

impl GeneralSettings {
    /// Whether the window has the system's title bar. Always on macOS, where
    /// a window without one cannot be tiled, zoomed or resized as usual.
    pub fn native_frame(&self) -> bool {
        cfg!(target_os = "macos") || self.native_decorations
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    /// Extra space between characters, in pixels (-1 to 2).
    pub letter_spacing: f32,
    /// Weight of ordinary text; bold text always uses the bold face.
    pub font_weight: FontWeight,
    /// Draw programming ligatures (`=>`, `!=`) of fonts that have them.
    pub ligatures: bool,
    pub cursor_style: CursorStyle,
    pub cursor_blink: bool,
    pub default_terminal_type: String,
    pub scrollback_lines: u32,
    pub copy_on_select: bool,
    pub right_click: RightClick,
    /// Ctrl+C copies when text is selected, otherwise it is sent as SIGINT.
    pub ctrl_c_copies: bool,
    /// Ctrl+V pastes instead of sending ^V.
    pub ctrl_v_pastes: bool,
    /// macOS: Option acts as Meta (sends ESC) instead of typing characters.
    pub option_is_meta: bool,
    /// Middle click pastes the primary selection (Linux).
    pub middle_click_paste: bool,
    /// Characters that end a word when double-clicking.
    pub word_separators: String,
    pub paste: PasteSettings,
    /// Shortcuts such as "Ctrl+Shift+C".
    pub copy_keys: Vec<String>,
    pub paste_keys: Vec<String>,
    /// Theme of tabs that inherit, in a dark interface (and "Match terminal").
    pub default_theme: String,
    /// Theme of tabs that inherit, in a light interface.
    pub default_light_theme: String,
    pub background_opacity: f32,
    pub encoding: String,
    pub zoom: ZoomSettings,
    /// Gutter left of the terminal with the time each line arrived.
    pub gutter_timestamps: bool,
    /// Gutter left of the terminal with line numbers.
    pub gutter_line_numbers: bool,
    /// Tell when a long command ended in a terminal that is not in view.
    pub notify_finished: bool,
    /// "Long" is at least this.
    pub notify_after_secs: u32,
}

/// The bundled terminal font (JetBrains Mono, SIL OFL).
pub const DEFAULT_TERMINAL_FONT: &str = "JetBrains Mono";
/// UI base text size (pixels); meta text is 1.5 px smaller, titles 1.5 px larger.
pub const DEFAULT_UI_FONT_SIZE: f32 = 12.5;
/// Custom accent when it is not taken from the terminal theme.
pub const DEFAULT_ACCENT: Rgb = Rgb::from_hex(0xc8a96a);

/// Stored as a default theme: use RustermX's own theme for the interface
/// mode (RustermX Dark or RustermX Light).
pub const FOLLOW_INTERFACE_THEME: &str = "follow-interface";

impl TerminalSettings {
    /// The theme a tab without its own (or its session's) theme uses: the
    /// light default in a light interface, the dark default otherwise, with
    /// [`FOLLOW_INTERFACE_THEME`] resolved.
    pub fn global_theme(&self, mode: UiMode) -> &str {
        match self.global_theme_setting(mode) {
            FOLLOW_INTERFACE_THEME if mode == UiMode::Light => DEFAULT_LIGHT_THEME_ID,
            FOLLOW_INTERFACE_THEME => DEFAULT_THEME_ID,
            id => id,
        }
    }

    /// The stored default for `mode`, possibly [`FOLLOW_INTERFACE_THEME`].
    pub fn global_theme_setting(&self, mode: UiMode) -> &str {
        match mode {
            UiMode::Light => &self.default_light_theme,
            _ => &self.default_theme,
        }
    }

    /// The setting [`Self::global_theme`] reads in `mode`.
    pub fn global_theme_mut(&mut self, mode: UiMode) -> &mut String {
        match mode {
            UiMode::Light => &mut self.default_light_theme,
            _ => &mut self.default_theme,
        }
    }
}

impl TerminalSettings {
    /// Scrollback length and word separators, applied to a terminal.
    pub fn apply_options(&self, term: &crate::terminal::emulator::SharedTerm) {
        term.lock().set_options(alacritty_terminal::term::Config {
            scrolling_history: self.scrollback_lines as usize,
            semantic_escape_chars: self.word_separators.clone(),
            ..Default::default()
        });
    }
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_family: DEFAULT_TERMINAL_FONT.into(),
            font_size: DEFAULT_FONT_SIZE,
            line_height: 1.25,
            letter_spacing: 0.0,
            font_weight: FontWeight::Normal,
            ligatures: false,
            cursor_style: CursorStyle::Block,
            cursor_blink: true,
            default_terminal_type: "xterm-256color".into(),
            scrollback_lines: 10_000,
            copy_on_select: false,
            right_click: RightClick::default(),
            ctrl_c_copies: false,
            ctrl_v_pastes: false,
            option_is_meta: false,
            middle_click_paste: true,
            word_separators: DEFAULT_WORD_SEPARATORS.into(),
            paste: PasteSettings::default(),
            copy_keys: DEFAULT_COPY_KEYS.map(String::from).to_vec(),
            paste_keys: DEFAULT_PASTE_KEYS.map(String::from).to_vec(),
            default_theme: DEFAULT_THEME_ID.into(),
            default_light_theme: DEFAULT_LIGHT_THEME_ID.into(),
            background_opacity: 1.0,
            encoding: "UTF-8".into(),
            zoom: ZoomSettings::default(),
            gutter_timestamps: false,
            gutter_line_numbers: false,
            notify_finished: true,
            notify_after_secs: 10,
        }
    }
}

simple_enum!(RightClick {
    #[default]
    Menu => "Context menu",
    Paste => "Paste",
    CopyOrPaste => "Copy if text is selected, else paste",
});

pub const DEFAULT_COPY_KEYS: [&str; 2] = ["Ctrl+Shift+C", "Ctrl+Insert"];
pub const DEFAULT_PASTE_KEYS: [&str; 2] = ["Ctrl+Shift+V", "Shift+Insert"];
/// Paths, host names and IP addresses contain none of these, so a double
/// click selects them whole.
pub const DEFAULT_WORD_SEPARATORS: &str = ",│`|:\"' ()[]{}<>\t";

/// Checks before text is pasted into a terminal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PasteSettings {
    /// Ask before pasting several lines into a program without bracketed
    /// paste, which would run each line as it arrives.
    pub confirm_multiline: bool,
    pub confirm_large: bool,
    /// "Large" is more than this many KB.
    pub large_kb: u32,
    /// Drop the line end at the end, so a pasted command does not run.
    pub trim_trailing_newline: bool,
}

impl Default for PasteSettings {
    fn default() -> Self {
        Self {
            confirm_multiline: true,
            confirm_large: true,
            large_kb: 5,
            trim_trailing_newline: false,
        }
    }
}

/// Hard limits for any terminal font size; the user's zoom range
/// ([`ZoomSettings`]) lies within them.
pub const MIN_FONT_SIZE: f32 = 8.0;
pub const MAX_FONT_SIZE: f32 = 40.0;
pub const DEFAULT_FONT_SIZE: f32 = 13.5;

/// Terminal zoom: Ctrl + mouse wheel, Ctrl+= / Ctrl+- / Ctrl+0, and the
/// zoom buttons in a terminal tab's header.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ZoomSettings {
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub mouse_wheel: bool,
    pub keyboard: bool,
    pub scope: ZoomScope,
    /// The [-] 14 px [+] controls in the terminal header.
    pub show_controls: bool,
}

impl Default for ZoomSettings {
    fn default() -> Self {
        Self {
            min: 8.0,
            max: 32.0,
            step: 1.0,
            mouse_wheel: true,
            keyboard: true,
            scope: ZoomScope::PerTab,
            show_controls: true,
        }
    }
}

impl ZoomSettings {
    pub fn clamp(&self, size: f32) -> f32 {
        if size.is_finite() {
            size.clamp(self.min, self.max)
        } else {
            DEFAULT_FONT_SIZE.clamp(self.min, self.max)
        }
    }

    /// `size` changed by `steps` zoom steps, landing on the step grid. From
    /// an off-grid size (13.5 with step 1) the first step goes to the nearest
    /// grid point in that direction (14 or 13).
    pub fn zoomed(&self, size: f32, steps: f32) -> f32 {
        let units = size / self.step;
        let base = if steps > 0.0 {
            (units + 1e-3).floor()
        } else if steps < 0.0 {
            (units - 1e-3).ceil()
        } else {
            units.round()
        };
        self.clamp((base + steps.round()) * self.step)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshSettings {
    pub connect_timeout_secs: u32,
    pub keepalive_secs: u32,
    /// Connect again when the network dropped a connection.
    pub auto_reconnect: bool,
    /// Run shells in tmux on the server, to come back to the same one.
    pub resume_shell: bool,
    pub default_port: u16,
    pub default_auth: AuthMethod,
    pub host_key_policy: HostKeyPolicy,
    pub default_username: String,
}

impl Default for SshSettings {
    fn default() -> Self {
        Self {
            connect_timeout_secs: 15,
            keepalive_secs: 30,
            auto_reconnect: true,
            resume_shell: false,
            default_port: 22,
            default_auth: AuthMethod::Password,
            host_key_policy: HostKeyPolicy::Ask,
            default_username: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SftpSettings {
    pub default_local_dir: Option<PathBuf>,
    pub default_remote_dir: String,
    pub max_concurrent_transfers: u32,
    pub confirm_overwrite: bool,
    pub confirm_delete: bool,
    pub show_hidden: bool,
    /// Open the file panel with every SSH session (off: Ctrl+Shift+E).
    pub open_with_ssh: bool,
    pub panel_position: PanelPosition,
    /// Program for editing files of the server (`None`: the system's text
    /// editor).
    pub editor: Option<PathBuf>,
}

impl Default for SftpSettings {
    fn default() -> Self {
        Self {
            default_local_dir: None,
            default_remote_dir: String::new(),
            max_concurrent_transfers: 3,
            confirm_overwrite: true,
            confirm_delete: true,
            show_hidden: false,
            open_with_ssh: false,
            panel_position: PanelPosition::Right,
            editor: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FtpSettings {
    pub default_mode: FtpMode,
    pub verify_tls: bool,
    pub connect_timeout_secs: u32,
}

impl Default for FtpSettings {
    fn default() -> Self {
        Self {
            default_mode: FtpMode::Passive,
            verify_tls: true,
            connect_timeout_secs: 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    pub mode: UiMode,
    /// Custom accent, used when `accent_from_theme` is off.
    pub accent: Rgb,
    /// Take the accent from the active terminal theme.
    pub accent_from_theme: bool,
    pub ui_scale: f32,
    pub ui_font_size: f32,
    /// Draw the whole UI in the mono face (WindTerm style).
    pub compact_mono_ui: bool,
    /// Second line with user@host:port under each saved session.
    pub sidebar_show_host: bool,
    /// Sidebar width in points, kept across restarts.
    pub sidebar_width: f32,
    /// Local and remote side by side instead of a Local | Remote switcher.
    pub file_panel_dual_pane: bool,
    /// Share of the tab taken by the file panel beside or below the terminal
    /// (drag the divider).
    pub file_panel_ratio: f32,
    /// Turn hover fades off.
    pub reduce_motion: bool,
    /// Animate although the system asks applications not to.
    pub animate_anyway: bool,
    pub show_sidebar: bool,
    pub show_toolbar: bool,
    pub show_status_bar: bool,
    pub compact_sidebar: bool,
    pub show_memory_in_status: bool,
    pub show_tab_bar: bool,
    /// The transfer list at the bottom of file managers.
    pub show_transfer_queue: bool,
    pub tab_drag_and_drop: bool,
    pub split_terminals: bool,
    pub default_layout: LayoutPreset,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            mode: UiMode::MatchTerminal,
            accent: DEFAULT_ACCENT,
            accent_from_theme: true,
            ui_scale: 1.0,
            ui_font_size: DEFAULT_UI_FONT_SIZE,
            compact_mono_ui: false,
            sidebar_show_host: false,
            sidebar_width: 240.0,
            file_panel_dual_pane: false,
            file_panel_ratio: 0.45,
            reduce_motion: false,
            animate_anyway: false,
            show_sidebar: true,
            show_toolbar: true,
            show_status_bar: true,
            compact_sidebar: false,
            show_memory_in_status: false,
            show_tab_bar: true,
            show_transfer_queue: true,
            tab_drag_and_drop: true,
            split_terminals: true,
            default_layout: LayoutPreset::Single,
        }
    }
}

/// Backend for saved passwords and passphrases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CredentialStorage {
    /// Windows Credential Manager / Linux Secret Service.
    #[default]
    OsStore,
    /// RustermX's own file, encrypted with the master password.
    Vault,
    /// Never save; always ask.
    Never,
}

impl CredentialStorage {
    pub const ALL: [CredentialStorage; 3] = [
        CredentialStorage::OsStore,
        CredentialStorage::Vault,
        CredentialStorage::Never,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CredentialStorage::OsStore => "OS credential store",
            CredentialStorage::Vault => "RustermX vault (master password)",
            CredentialStorage::Never => "Don't save, always ask",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecuritySettings {
    /// Where secrets go when "Remember" is ticked in a password prompt.
    pub credentials: CredentialStorage,
    pub lock_on_idle: bool,
    pub lock_timeout_minutes: u32,
    /// Lock when the operating system locks the screen or goes to sleep.
    pub lock_on_os_lock: bool,
    /// Lock when the window is minimised.
    pub lock_on_minimize: bool,
    /// Start locked: the master password is asked every time RustermX opens.
    pub lock_on_start: bool,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self {
            credentials: CredentialStorage::OsStore,
            lock_on_idle: false,
            lock_timeout_minutes: 15,
            lock_on_os_lock: false,
            lock_on_minimize: false,
            lock_on_start: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerformanceSettings {
    pub max_active_sessions: u32,
    /// Inactive terminal tabs keep receiving data but are not redrawn.
    pub redraw_inactive_tabs: bool,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self {
            max_active_sessions: 32,
            redraw_inactive_tabs: false,
        }
    }
}

impl AppSettings {
    /// Loads settings. A missing file yields defaults; an unparsable file is
    /// moved aside and defaults are used, with a warning for the user.
    pub fn load(path: &Path) -> (Self, Option<String>) {
        match read_optional(path) {
            Ok(None) => (Self::defaults(), None),
            Ok(Some(text)) => match toml::from_str::<AppSettings>(&text) {
                Ok(mut s) => {
                    s.sanitize();
                    (s, None)
                }
                Err(e) => {
                    tracing::warn!("settings file is invalid: {e}");
                    let backup = quarantine(path);
                    (
                        Self::defaults(),
                        Some(format!(
                            "Settings could not be read and were reset to defaults{}.",
                            backup
                                .map(|b| format!(" (old file kept as {})", b.display()))
                                .unwrap_or_default()
                        )),
                    )
                }
            },
            Err(e) => (
                Self::defaults(),
                Some(format!("Could not read settings: {e:#}")),
            ),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_atomic(path, self.to_text()?.as_bytes())
    }

    /// The content of the settings file.
    pub fn to_text(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }

    pub fn defaults() -> Self {
        Self {
            version: SETTINGS_VERSION,
            ..Default::default()
        }
    }

    /// Clamps numeric values into supported ranges.
    pub fn sanitize(&mut self) {
        if !self.appearance.file_panel_ratio.is_finite() {
            self.appearance.file_panel_ratio = 0.45;
        }
        self.appearance.file_panel_ratio = self.appearance.file_panel_ratio.clamp(0.15, 0.85);
        if self.version < 2 {
            // Version 2 brought the neutral design: bundled fonts and the
            // smaller UI text. Values the user never changed move along.
            if self.terminal.font_family == "Built-in monospace" {
                self.terminal.font_family = DEFAULT_TERMINAL_FONT.into();
            }
            if self.appearance.ui_font_size == 13.5 {
                self.appearance.ui_font_size = DEFAULT_UI_FONT_SIZE;
            }
            if self.appearance.accent == Rgb::from_hex(0x4c9aff) {
                self.appearance.accent = DEFAULT_ACCENT;
            }
            // The file panel now starts closed (Ctrl+Shift+E opens it).
            self.sftp.open_with_ssh = false;
        }
        self.version = SETTINGS_VERSION;
        let t = &mut self.terminal;
        t.notify_after_secs = t.notify_after_secs.clamp(1, 86_400);
        let z = &mut t.zoom;
        z.min = finite_or(z.min, 8.0).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        z.max = finite_or(z.max, 32.0).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        z.step = finite_or(z.step, 1.0).clamp(0.5, 8.0);
        t.font_size = finite_or(t.font_size, DEFAULT_FONT_SIZE).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        // A size saved before the zoom range existed widens the range rather
        // than being shrunk.
        z.min = z.min.min(t.font_size);
        z.max = z.max.max(t.font_size).max(z.min + 1.0);
        t.line_height = finite_or(t.line_height, 1.25).clamp(1.0, 2.0);
        t.letter_spacing = finite_or(t.letter_spacing, 0.0).clamp(-1.0, 2.0);
        t.scrollback_lines = t.scrollback_lines.clamp(100, 200_000);
        t.background_opacity = finite_or(t.background_opacity, 1.0).clamp(0.3, 1.0);
        if t.default_terminal_type.trim().is_empty() {
            t.default_terminal_type = "xterm-256color".into();
        }
        for id in [&mut t.default_theme, &mut t.default_light_theme] {
            *id = crate::themes::manager::current_id(id).to_string();
        }
        if t.default_theme.trim().is_empty() {
            t.default_theme = DEFAULT_THEME_ID.into();
        }
        if t.default_light_theme.trim().is_empty() {
            t.default_light_theme = DEFAULT_LIGHT_THEME_ID.into();
        }
        let s = &mut self.ssh;
        s.connect_timeout_secs = s.connect_timeout_secs.clamp(1, 300);
        s.keepalive_secs = s.keepalive_secs.min(3600);
        if s.default_port == 0 {
            s.default_port = 22;
        }
        self.sftp.max_concurrent_transfers = self.sftp.max_concurrent_transfers.clamp(1, 16);
        self.ftp.connect_timeout_secs = self.ftp.connect_timeout_secs.clamp(1, 300);
        let a = &mut self.appearance;
        a.ui_scale = finite_or(a.ui_scale, 1.0).clamp(0.75, 2.0);
        a.ui_font_size = finite_or(a.ui_font_size, DEFAULT_UI_FONT_SIZE).clamp(10.0, 20.0);
        a.sidebar_width = finite_or(a.sidebar_width, 240.0).clamp(160.0, 520.0);
        self.security.lock_timeout_minutes = self.security.lock_timeout_minutes.clamp(1, 24 * 60);
        self.performance.max_active_sessions = self.performance.max_active_sessions.clamp(1, 256);
    }
}

fn finite_or(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

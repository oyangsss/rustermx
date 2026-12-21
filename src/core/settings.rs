//! Application settings, persisted as TOML (`settings.toml`).
//!
//! Every struct uses `#[serde(default)]`, so a partial or older file loads
//! fine and missing keys fall back to defaults. [`AppSettings::sanitize`]
//! clamps values that would make the UI unusable.

use crate::core::session::AuthMethod;
use crate::themes::manager::DEFAULT_THEME_ID;
use crate::themes::palette::Rgb;
use crate::utils::fs::{quarantine, read_optional, write_atomic};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SETTINGS_VERSION: u32 = 1;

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

simple_enum!(UiMode {
    #[default] Dark => "Dark",
    Light => "Light",
    MatchTerminal => "Match terminal theme",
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
    pub default_download_dir: Option<PathBuf>,
    pub confirm_close_with_connections: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            startup: StartupBehavior::Welcome,
            language: "en".into(),
            default_download_dir: None,
            confirm_close_with_connections: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    pub cursor_style: CursorStyle,
    pub cursor_blink: bool,
    pub default_terminal_type: String,
    pub scrollback_lines: u32,
    pub copy_on_select: bool,
    pub paste_on_right_click: bool,
    /// Ctrl+C copies when text is selected, otherwise it is sent as SIGINT.
    pub smart_ctrl_c: bool,
    pub default_theme: String,
    pub background_opacity: f32,
    pub encoding: String,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_family: "Built-in monospace".into(),
            font_size: 14.0,
            line_height: 1.25,
            cursor_style: CursorStyle::Block,
            cursor_blink: true,
            default_terminal_type: "xterm-256color".into(),
            scrollback_lines: 10_000,
            copy_on_select: false,
            paste_on_right_click: true,
            smart_ctrl_c: true,
            default_theme: DEFAULT_THEME_ID.into(),
            background_opacity: 1.0,
            encoding: "UTF-8".into(),
        }
    }
}

pub const MIN_FONT_SIZE: f32 = 8.0;
pub const MAX_FONT_SIZE: f32 = 40.0;
pub const DEFAULT_FONT_SIZE: f32 = 14.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshSettings {
    pub connect_timeout_secs: u32,
    pub keepalive_secs: u32,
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
    pub open_with_ssh: bool,
    pub panel_position: PanelPosition,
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
            open_with_ssh: true,
            panel_position: PanelPosition::Right,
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
    pub accent: Rgb,
    pub ui_scale: f32,
    pub ui_font_size: f32,
    pub show_sidebar: bool,
    pub show_toolbar: bool,
    pub show_status_bar: bool,
    pub compact_sidebar: bool,
    pub show_memory_in_status: bool,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            mode: UiMode::Dark,
            accent: Rgb::from_hex(0x4c9aff),
            ui_scale: 1.0,
            ui_font_size: 13.5,
            show_sidebar: true,
            show_toolbar: true,
            show_status_bar: true,
            compact_sidebar: false,
            show_memory_in_status: false,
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
    /// NexTerm's own file, encrypted with the master password.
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
            CredentialStorage::Vault => "NexTerm vault (master password)",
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
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self {
            credentials: CredentialStorage::OsStore,
            lock_on_idle: false,
            lock_timeout_minutes: 15,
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
        let text = toml::to_string_pretty(self)?;
        write_atomic(path, text.as_bytes())
    }

    pub fn defaults() -> Self {
        Self {
            version: SETTINGS_VERSION,
            ..Default::default()
        }
    }

    /// Clamps numeric values into supported ranges.
    pub fn sanitize(&mut self) {
        self.version = SETTINGS_VERSION;
        let t = &mut self.terminal;
        t.font_size = finite_or(t.font_size, DEFAULT_FONT_SIZE).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        t.line_height = finite_or(t.line_height, 1.25).clamp(1.0, 2.0);
        t.scrollback_lines = t.scrollback_lines.clamp(100, 200_000);
        t.background_opacity = finite_or(t.background_opacity, 1.0).clamp(0.3, 1.0);
        if t.default_terminal_type.trim().is_empty() {
            t.default_terminal_type = "xterm-256color".into();
        }
        if t.default_theme.trim().is_empty() {
            t.default_theme = DEFAULT_THEME_ID.into();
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
        a.ui_font_size = finite_or(a.ui_font_size, 13.5).clamp(10.0, 20.0);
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

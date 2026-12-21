//! User intents produced by views and applied by the app after the frame's
//! UI has been built. Views never mutate shared state directly, which keeps
//! borrowing simple and makes every state change go through one place.

use crate::core::event::Level;
use crate::core::session::{Protocol, SessionConfig};
use crate::core::workspace::SplitDir;
use crate::session::exporter::{ExportBundle, ExportSelection, ImportOptions};
use crate::themes::palette::TerminalTheme;
use uuid::Uuid;

pub enum Action {
    // sessions
    NewSession {
        protocol: Protocol,
        group: String,
    },
    EditSession(Uuid),
    SaveSession(Box<SessionConfig>),
    OpenSession(Uuid),
    DuplicateSession(Uuid),
    RequestDeleteSession(Uuid),
    DeleteSession(Uuid),
    RequestRenameSession(Uuid),
    RenameSession(Uuid, String),
    ToggleFavorite(Uuid),
    MoveSession(Uuid, String),
    // connections (keyed by tab id)
    /// Connects (or reconnects) the terminal of a tab.
    Connect(u64),
    Disconnect(u64),
    /// Removes the stale known_hosts entry behind a host-key mismatch, then
    /// reconnects so the user is asked about the new key.
    ForgetHostKeyAndReconnect(u64),
    OpenLocalShell,
    /// Show or hide the file manager of an SSH tab.
    ToggleFiles(u64),
    /// Open the find bar of a terminal tab.
    Find(u64),
    ClearTerminal(u64),
    ClearScrollback(u64),
    SaveTerminalOutput(u64),
    ToggleSessionLog(u64),
    /// Quit even though connections are open.
    ConfirmQuit,
    // groups
    RequestNewGroup(String),
    CreateGroup(String),
    RequestRenameGroup(String),
    RenameGroup(String, String),
    RequestDeleteGroup(String),
    DeleteGroup(String),
    // tabs
    OpenWelcome,
    OpenSettings,
    OpenThemes,
    NewTab,
    ActivateTab(usize),
    CloseTab(usize),
    CloseActiveTab,
    CloseOtherTabs(usize),
    NextTab,
    PrevTab,
    SetSplit(Option<SplitDir>),
    OpenInSplit(usize, SplitDir),
    // themes & appearance
    SetGlobalTheme(String),
    SetTabTheme(u64, Option<String>),
    SaveCustomTheme(Box<TerminalTheme>),
    DeleteCustomTheme(String),
    ImportThemeFile,
    ExportTheme(String),
    AdjustFontSize(f32),
    ResetFontSize,
    ToggleSidebar,
    // import / export
    ImportBackup,
    /// Pick a WindTerm folder (profile, `profiles` or install folder).
    ImportWindTermFolder,
    ConfirmImport(Box<ExportBundle>, ImportOptions),
    RequestExport(ExportSelection),
    Export {
        selection: ExportSelection,
        include_themes: bool,
        include_settings: bool,
        /// Encrypt (and include saved secrets) with this passphrase.
        passphrase: Option<zeroize::Zeroizing<String>>,
    },
    /// Delete the saved passwords of sessions from the credential store.
    ForgetSavedSecrets(Vec<Uuid>),
    /// Lock the window and the vault now.
    LockNow,
    // misc
    FocusSearch,
    ToggleDiagnostics,
    ShowAbout,
    Notify(Level, String),
}

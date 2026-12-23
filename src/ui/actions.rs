//! User intents produced by views and applied by the app after the frame's
//! UI has been built. Views never mutate shared state directly, which keeps
//! borrowing simple and makes every state change go through one place.

use crate::core::event::Level;
use crate::core::session::{Protocol, SessionConfig};
use crate::core::workspace::SplitDir;
use crate::session::exporter::{ExportBundle, ExportSelection, ImportOptions};
use crate::themes::palette::TerminalTheme;
use uuid::Uuid;

/// Parts of the window that View › Panels shows and hides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Sidebar,
    Toolbar,
    TabBar,
    StatusBar,
    /// The file manager of the active SSH tab.
    FileManager,
    TransferQueue,
    TimestampGutter,
    LineNumberGutter,
}

pub enum Action {
    // sessions
    NewSession {
        protocol: Protocol,
        group: String,
    },
    EditSession(Uuid),
    /// The session editor, opened at its port forwardings.
    EditForwards(Uuid),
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
    // tabs (keyed by tab id, which stays valid when tabs move or hide)
    OpenWelcome,
    OpenSettings,
    OpenThemes,
    /// A new, empty tab (the landing page). Never opens or copies a
    /// connection.
    NewTab,
    /// Shows a saved session in the landing tab `tab` (or a new tab) and
    /// connects it.
    OpenSessionIn {
        session: Uuid,
        tab: Option<u64>,
    },
    /// Starts a local shell in the landing tab `tab` (or a new tab).
    OpenLocalShellIn(Option<u64>),
    /// `user@host[:port]`: finds or creates a session in the "Quick connect"
    /// group and opens it in `tab` (or a new tab).
    QuickConnect {
        target: String,
        tab: Option<u64>,
    },
    /// A second tab with the same session and its own new connection.
    DuplicateTab(u64),
    ReopenClosedTab,
    ActivateTab(u64),
    /// Focus the n-th visible tab (`usize::MAX` = last).
    ActivatePosition(usize),
    CloseTab(u64),
    CloseActiveTab,
    /// "Close other tabs" / "Close tabs to the right" of this tab (visible,
    /// unpinned), asking first if any of them is connected.
    RequestCloseOthers(u64),
    RequestCloseRight(u64),
    /// Reconnect a tab, asking first if it is still connected.
    RequestReconnect(u64),
    /// Close these tabs, asking first if any of them is connected.
    RequestCloseTabs(Vec<u64>),
    CloseTabs(Vec<u64>),
    HideTab(u64),
    ShowTabs(Vec<u64>),
    ShowAllTabs,
    ManageHiddenTabs,
    OpenTabSwitcher,
    MoveTab {
        id: u64,
        to: usize,
    },
    SetPinned(u64, bool),
    RequestRenameTab(u64),
    RenameTab(u64, Option<String>),
    CopyConnectionDetails(u64),
    NextTab,
    PrevTab,
    SetSplit(Option<SplitDir>),
    /// Show this tab in the other split pane (moved, not copied).
    OpenInSplit(u64, SplitDir),
    FocusOtherPane,
    /// Close one pane of the split; its tab stays open.
    ClosePane(u64),
    ToggleMaximizePane,
    ResetLayout,
    RestoreDefaultLayout,
    TogglePanel(Panel),
    ToggleFullscreen,
    // themes & appearance
    SetGlobalTheme(String),
    SetTabTheme(u64, Option<String>),
    /// A session's own theme (`None`: the default).
    SetSessionTheme(uuid::Uuid, Option<String>),
    /// The default terminal font (settings value of a font).
    SetGlobalFont(String),
    /// The default terminal font size (clears per-tab zoom).
    SetGlobalFontSize(f32),
    /// A session's own font (`None`: the default).
    SetSessionFont(uuid::Uuid, Option<String>),
    /// A session's own font size (`None`: the default).
    SetSessionFontSize(uuid::Uuid, Option<f32>),
    /// Stores the tab's current theme in its session (`None` clears it), so
    /// the theme comes back on every connection of that session.
    SaveTabThemeToSession(u64),
    SaveCustomTheme(Box<TerminalTheme>),
    DeleteCustomTheme(String),
    ImportThemeFile,
    ExportTheme(String),
    /// Terminal zoom by `steps` zoom steps, for a tab or (None) the active
    /// tab; applies to every terminal when the zoom scope is global.
    Zoom {
        tab: Option<u64>,
        steps: f32,
    },
    ResetZoom(Option<u64>),
    // import / export
    ImportBackup,
    /// Pick a WindTerm folder (profile, `profiles` or install folder).
    ImportWindTermFolder,
    /// Pick `MobaXterm.ini` or an exported `.mxtsessions` file.
    ImportMobaXterm,
    /// Pick a Termius host list (CSV).
    ImportTermius,
    /// Read `~/.ssh/config`, or ask for a file if there is none.
    ImportSshConfig,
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
    /// "Choose…": a file dialog that fills in a path setting.
    ChoosePath(crate::ui::background::PathTarget),
    /// Lock the window and the vault now.
    LockNow,
    /// Create an SSH key, or set up login with one.
    OpenKeyDialog(crate::ui::key_dialog::Purpose),
    // snippets
    /// Send a snippet to the active terminal.
    UseSnippet(Uuid),
    ManageSnippets,
    /// Open the editor with this command.
    NewSnippet(String),
    // misc
    FocusSearch,
    ToggleDiagnostics,
    ShowAbout,
    Notify(Level, String),
}

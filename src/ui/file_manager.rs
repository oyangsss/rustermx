//! The file panel: one pane with a Local | Remote switch (or both panes side
//! by side), the transfer list below.
//!
//! Listing and file operations never block the UI: local ones run on the
//! blocking pool, remote ones as tasks on the network runtime, and both
//! report back through a channel drained every frame.

use super::icons::{self, Icon};
use super::tokens::{size, Tokens};
use super::widgets;
use crate::core::settings::SftpSettings;
use crate::sftp::transfer::{Direction, JobState, TransferQueue};
use crate::sftp::Remote;
use crate::sftp::{self, Entry};
use crate::utils::process_stats::format_bytes;
use crate::utils::time::format_local;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, EventFilter, Id, Key, Layout, Modifiers, Pos2,
    Rect, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

const ROW_H: f32 = 24.0;
const TOOLBAR_H: f32 = size::ROW + 4.0;
const HEADER_H: f32 = 22.0;
/// Default height of the transfer list (header and three rows).
const QUEUE_DEFAULT_H: f32 =
    super::transfers_view::HEADER_H + 3.0 * super::transfers_view::ROW_H + 4.0;
/// Narrower than this, the panes stack instead of sitting side by side.
const SIDE_BY_SIDE_MIN: f32 = 640.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Local,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Name,
    Size,
    Modified,
}

/// Rows dragged from one pane to the other.
#[derive(Debug, Clone)]
struct DragPayload {
    tab_id: u64,
    side: Side,
    names: Vec<String>,
}

struct Pane {
    side: Side,
    path: String,
    path_edit: String,
    entries: Vec<Entry>,
    /// Indices into `entries`: filtered and sorted.
    view: Vec<usize>,
    selected: HashSet<String>,
    cursor: Option<usize>,
    anchor: Option<usize>,
    loading: bool,
    error: Option<String>,
    request: u64,
    sort: SortKey,
    ascending: bool,
    show_hidden: bool,
    scroll_to_cursor: bool,
}

impl Pane {
    fn new(side: Side, path: String, show_hidden: bool) -> Self {
        Self {
            side,
            path_edit: path.clone(),
            path,
            entries: Vec::new(),
            view: Vec::new(),
            selected: HashSet::new(),
            cursor: None,
            anchor: None,
            loading: false,
            error: None,
            request: 0,
            sort: SortKey::Name,
            ascending: true,
            show_hidden,
            scroll_to_cursor: false,
        }
    }

    fn rebuild_view(&mut self) {
        let mut v: Vec<usize> = (0..self.entries.len())
            .filter(|&i| self.show_hidden || !self.entries[i].is_hidden())
            .collect();
        let e = &self.entries;
        v.sort_by(|&a, &b| {
            let (a, b) = (&e[a], &e[b]);
            // Folders first, whatever the order.
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                let o = match self.sort {
                    SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                    SortKey::Size => a.size.cmp(&b.size),
                    SortKey::Modified => a.mtime.cmp(&b.mtime),
                };
                if self.ascending {
                    o
                } else {
                    o.reverse()
                }
            })
        });
        self.view = v;
        let names: HashSet<&str> = self.entries.iter().map(|e| e.name.as_str()).collect();
        self.selected.retain(|n| names.contains(n.as_str()));
        if self.cursor.is_some_and(|c| c >= self.view.len()) {
            self.cursor = self.view.len().checked_sub(1);
        }
    }

    fn entry_at(&self, view_idx: usize) -> Option<&Entry> {
        self.view.get(view_idx).map(|&i| &self.entries[i])
    }

    fn find(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.name == name)
    }

    /// Selected names in display order.
    fn selection(&self) -> Vec<String> {
        self.view
            .iter()
            .map(|&i| &self.entries[i].name)
            .filter(|n| self.selected.contains(*n))
            .cloned()
            .collect()
    }

    fn select_only(&mut self, view_idx: usize) {
        self.selected.clear();
        if let Some(name) = self.entry_at(view_idx).map(|e| e.name.clone()) {
            self.selected.insert(name);
        }
        self.cursor = Some(view_idx);
        self.anchor = Some(view_idx);
    }

    fn select_range(&mut self, to: usize) {
        let from = self.anchor.unwrap_or(to);
        let (a, b) = (from.min(to), from.max(to));
        self.selected = (a..=b)
            .filter_map(|i| self.entry_at(i).map(|e| e.name.clone()))
            .collect();
        self.cursor = Some(to);
    }

    fn full_path(&self, name: &str) -> String {
        match self.side {
            Side::Local => sftp::local_join(&self.path, name)
                .to_string_lossy()
                .into_owned(),
            Side::Remote => sftp::remote_join(&self.path, name),
        }
    }

    fn parent(&self) -> Option<String> {
        match self.side {
            Side::Local => sftp::local_parent(&self.path),
            Side::Remote => (self.path != "/").then(|| sftp::remote_parent(&self.path)),
        }
    }
}

/// One item about to be transferred, with its final source and destination.
#[derive(Debug, Clone, PartialEq)]
struct Planned {
    dir: Direction,
    local: PathBuf,
    remote: String,
    is_dir: bool,
}

impl Planned {
    /// The item's name at the destination.
    fn dest_name(&self) -> String {
        match self.dir {
            Direction::Upload => sftp::remote_name(&self.remote).to_string(),
            Direction::Download => self
                .local
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }
    }

    /// The folder the item goes into.
    fn dest_dir(&self) -> String {
        match self.dir {
            Direction::Upload => sftp::remote_parent(&self.remote),
            Direction::Download => self
                .local
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
        }
    }

    /// The same item under another name at the destination.
    fn renamed(&self, name: &str) -> Planned {
        let mut p = self.clone();
        match self.dir {
            Direction::Upload => p.remote = sftp::remote_join(&self.dest_dir(), name),
            Direction::Download => p.local.set_file_name(name),
        }
        p
    }
}

/// Uploads of local `paths` into the remote folder `remote_dir`.
fn plan_upload(paths: &[PathBuf], remote_dir: &str) -> Vec<Planned> {
    paths
        .iter()
        .filter_map(|p| {
            let name = p.file_name()?.to_string_lossy().into_owned();
            Some(Planned {
                dir: Direction::Upload,
                local: p.clone(),
                remote: sftp::remote_join(remote_dir, &name),
                is_dir: p.is_dir(),
            })
        })
        .collect()
}

/// Downloads of remote `(path, is_dir)` items into the local `dir`.
fn plan_download(items: &[(String, bool)], dir: &Path) -> Vec<Planned> {
    items
        .iter()
        .map(|(remote, is_dir)| Planned {
            dir: Direction::Download,
            local: dir.join(sftp::local_name(remote)),
            remote: remote.clone(),
            is_dir: *is_dir,
        })
        .collect()
}

/// `name` made unique among `taken`: "report (1).pdf", "logs (2)".
fn unique_name(name: &str, taken: &HashSet<String>) -> String {
    // A leading dot is part of the stem (".bashrc"), not an extension.
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|c| !taken.contains(c))
        .unwrap_or_else(|| name.to_string())
}

/// What a file picker was opened for.
enum Picked {
    /// Upload the chosen files or folder into this remote folder.
    Upload { remote_dir: String },
    /// Download these remote items into the chosen folder.
    DownloadTo { items: Vec<(String, bool)> },
}

enum FmEvent {
    Listed {
        side: Side,
        request: u64,
        path: String,
        result: Result<Vec<Entry>, String>,
    },
    /// A file operation finished; the side is refreshed.
    Op {
        side: Side,
        result: Result<(), String>,
    },
    /// The names in a remote destination folder, read to find conflicts.
    Checked {
        plans: Vec<Planned>,
        taken: HashSet<String>,
    },
    /// A file dialog closed (empty: cancelled).
    Picked { what: Picked, paths: Vec<PathBuf> },
}

enum FmDialog {
    NewFolder {
        side: Side,
        name: String,
        error: Option<String>,
    },
    Rename {
        side: Side,
        old: String,
        name: String,
        error: Option<String>,
    },
    Delete {
        side: Side,
        names: Vec<String>,
    },
    Chmod {
        names: Vec<String>,
        mode: u32,
        octal: String,
    },
    /// Items whose name already exists at the destination, asked one by one.
    Conflict {
        /// Items cleared to go once every conflict is answered.
        ready: Vec<Planned>,
        pending: VecDeque<Planned>,
        /// Names in the destination, including the ones chosen by "Rename".
        taken: HashSet<String>,
        apply_all: bool,
    },
}

/// An answer in the conflict dialog.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Resolve {
    Overwrite,
    Rename,
    Skip,
}

/// What the file manager needs from the app for one frame.
pub struct FmCtx<'a> {
    pub tab_id: u64,
    pub sftp: Option<Remote>,
    /// Shown in the remote pane while there is no SFTP session.
    pub sftp_status: Option<(String, bool)>,
    pub transfers: &'a mut TransferQueue,
    pub settings: &'a SftpSettings,
    pub chrome: Tokens,
    /// Local and remote side by side instead of one pane with a switch.
    pub dual_pane: bool,
    /// View › Panels › Transfer queue.
    pub show_queue: bool,
    /// Where downloads go (Settings › General › Default download folder).
    pub download_dir: PathBuf,
    /// Ask for a folder on every download instead.
    pub ask_download_location: bool,
    /// The tab has a terminal ("Open in terminal" changes its directory).
    pub has_terminal: bool,
}

#[derive(Default)]
pub struct FmOutput {
    /// The user asked to (re)open SFTP on the connection.
    pub request_sftp: bool,
    /// "Open in terminal": change the terminal's directory to this path.
    pub cd_in_terminal: Option<String>,
    /// "Edit": open this remote file in the local editor.
    pub edit: Option<String>,
}

/// Commands collected while drawing a pane, applied afterwards.
enum Cmd {
    Navigate(Side, String),
    Up(Side),
    Refresh(Side),
    Home(Side),
    Open(Side, usize),
    Transfer(Side, Vec<String>),
    /// Download the remote items into a folder chosen in a dialog.
    DownloadTo(Vec<String>),
    /// Pick files (or a folder) to upload into a remote folder.
    PickUpload {
        folder: bool,
        remote_dir: String,
    },
    /// Rows dragged onto a folder row of the other pane.
    DropInto(DragPayload, Side, String),
    CdInTerminal(String),
    /// Edit a remote file.
    Edit(String),
    ShowInFolder(String),
    NewFolder(Side),
    Rename(Side, String),
    Delete(Side, Vec<String>),
    Chmod(Vec<String>),
    ToggleHidden(Side),
    Sort(Side, SortKey),
    Drop(DragPayload, Side),
    CopyPath(String),
    Activate(Side),
}

pub struct FileManager {
    /// Shown next to / below the terminal (SSH tabs).
    pub visible: bool,
    local: Pane,
    remote: Pane,
    remote_start: String,
    remote_started: bool,
    /// Folder asked for from the terminal, opened once SFTP is ready.
    go_to: Option<String>,
    /// The next remote listing may fall back to the parent folder.
    try_parent: bool,
    local_started: bool,
    active: Side,
    tx: Sender<FmEvent>,
    rx: Receiver<FmEvent>,
    dialog: Option<FmDialog>,
    queue_open: bool,
    /// Height of the transfer list (drag its top edge).
    queue_height: f32,
    /// Files dropped from the operating system before the remote folder was
    /// known (the panel was closed or SFTP still opening).
    pending_drops: Vec<PathBuf>,
    /// "Open in terminal" was chosen; handed to the app by `show`.
    cd_request: Option<String>,
    edit_request: Option<String>,
    message: Option<(String, bool, Instant)>,
    repaint: egui::Context,
}

impl FileManager {
    pub fn new(
        settings: &SftpSettings,
        remote_start: String,
        visible: bool,
        repaint: egui::Context,
    ) -> Self {
        let local = settings
            .default_local_dir
            .clone()
            .filter(|p| p.is_dir())
            .unwrap_or_else(sftp::home_dir)
            .to_string_lossy()
            .into_owned();
        let (tx, rx) = channel();
        Self {
            visible,
            local: Pane::new(Side::Local, local, settings.show_hidden),
            remote: Pane::new(Side::Remote, String::new(), settings.show_hidden),
            remote_start,
            remote_started: false,
            go_to: None,
            try_parent: false,
            local_started: false,
            active: Side::Remote,
            tx,
            rx,
            dialog: None,
            queue_open: true,
            queue_height: QUEUE_DEFAULT_H,
            pending_drops: Vec::new(),
            cd_request: None,
            edit_request: None,
            message: None,
            repaint,
        }
    }

    fn pane(&mut self, side: Side) -> &mut Pane {
        match side {
            Side::Local => &mut self.local,
            Side::Remote => &mut self.remote,
        }
    }

    /// Lists `path` (relative paths are resolved by the server / OS).
    fn navigate(&mut self, side: Side, path: String, sftp: &Option<Remote>) {
        let tx = self.tx.clone();
        let repaint = self.repaint.clone();
        let pane = self.pane(side);
        pane.request += 1;
        pane.loading = true;
        let request = pane.request;
        let rt = crate::ssh::runtime().handle().clone();
        match side {
            Side::Local => {
                rt.spawn_blocking(move || {
                    let path = if path != sftp::DRIVES {
                        std::fs::canonicalize(&path)
                            .map(|p| clean_local(&p))
                            .unwrap_or(path)
                    } else {
                        path
                    };
                    let result = sftp::list_local(&path).map_err(|e| format!("{e:#}"));
                    let _ = tx.send(FmEvent::Listed {
                        side,
                        request,
                        path,
                        result,
                    });
                    repaint.request_repaint();
                });
            }
            Side::Remote => {
                let Some(s) = sftp.clone() else {
                    pane.loading = false;
                    return;
                };
                let try_parent = std::mem::take(&mut self.try_parent);
                rt.spawn(async move {
                    let list = async |path: &str| {
                        let p = sftp::remote_canonical(&s, path).await?;
                        let list = sftp::list_remote(&s, &p).await?;
                        anyhow::Ok((p, list))
                    };
                    let mut r = list(&path).await;
                    if let (Err(_), true, Some((dir, _))) = (&r, try_parent, path.rsplit_once('/'))
                    {
                        let dir = if dir.is_empty() { "/" } else { dir };
                        if let Ok(ok) = list(dir).await {
                            r = Ok(ok);
                        }
                    }
                    let (path, result) = match r {
                        Ok((p, l)) => (p, Ok(l)),
                        Err(e) => (path, Err(format!("{e:#}"))),
                    };
                    let _ = tx.send(FmEvent::Listed {
                        side,
                        request,
                        path,
                        result,
                    });
                    repaint.request_repaint();
                });
            }
        }
    }

    fn refresh(&mut self, side: Side, sftp: &Option<Remote>) {
        let path = self.pane(side).path.clone();
        self.navigate(side, path, sftp);
    }

    /// Refreshes the side that received files (after a transfer finished).
    pub fn transfer_finished(&mut self, direction: Direction, sftp: &Option<Remote>) {
        let side = match direction {
            Direction::Upload => Side::Remote,
            Direction::Download => Side::Local,
        };
        self.refresh(side, sftp);
    }

    fn remote_op<F>(&self, sftp: &Option<Remote>, op: impl FnOnce(Remote) -> F + Send + 'static)
    where
        F: std::future::Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        let Some(s) = sftp.clone() else { return };
        let tx = self.tx.clone();
        let repaint = self.repaint.clone();
        crate::ssh::runtime().spawn(async move {
            let result = op(s).await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(FmEvent::Op {
                side: Side::Remote,
                result,
            });
            repaint.request_repaint();
        });
    }

    fn local_op(&self, op: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
        let tx = self.tx.clone();
        let repaint = self.repaint.clone();
        crate::ssh::runtime().spawn_blocking(move || {
            let result = op().map_err(|e| format!("{e:#}"));
            let _ = tx.send(FmEvent::Op {
                side: Side::Local,
                result,
            });
            repaint.request_repaint();
        });
    }

    fn poll(&mut self, fc: &mut FmCtx) {
        let sftp = &fc.sftp.clone();
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                FmEvent::Listed {
                    side,
                    request,
                    path,
                    result,
                } => {
                    let pane = self.pane(side);
                    if request != pane.request {
                        continue;
                    }
                    pane.loading = false;
                    match result {
                        Ok(entries) => {
                            if pane.path != path {
                                pane.selected.clear();
                                pane.cursor = None;
                                pane.anchor = None;
                            }
                            pane.path = path.clone();
                            pane.path_edit = path;
                            pane.entries = entries;
                            pane.error = None;
                            pane.rebuild_view();
                        }
                        Err(e) => {
                            pane.error = Some(e);
                            pane.path_edit = pane.path.clone();
                        }
                    }
                }
                FmEvent::Op { side, result } => {
                    if let Err(e) = result {
                        self.message = Some((e, true, Instant::now()));
                    }
                    self.refresh(side, sftp);
                }
                FmEvent::Checked { plans, taken } => self.resolve(plans, taken, fc),
                FmEvent::Picked { what, paths } => {
                    if paths.is_empty() {
                        continue;
                    }
                    match what {
                        Picked::Upload { remote_dir } => self.upload_into(&paths, &remote_dir, fc),
                        Picked::DownloadTo { items } => self.download_into(&items, &paths[0], fc),
                    }
                }
            }
        }
    }

    /// Transfers `names` from `from` to the other side: uploads go to the
    /// remote folder shown, downloads to the local folder shown (both panes
    /// visible) or else to the download folder (Settings › General).
    fn transfer(&mut self, from: Side, names: Vec<String>, fc: &mut FmCtx) {
        if names.is_empty() {
            return;
        }
        match from {
            Side::Local => {
                if self.local.path == sftp::DRIVES {
                    return;
                }
                let paths: Vec<PathBuf> = names
                    .iter()
                    .map(|n| sftp::local_join(&self.local.path, n))
                    .collect();
                let dir = self.remote.path.clone();
                self.upload_into(&paths, &dir, fc);
            }
            Side::Remote => {
                let items = self.remote_items(&names);
                if fc.ask_download_location {
                    self.pick(Picked::DownloadTo { items }, true, true, fc);
                    return;
                }
                let dir = if fc.dual_pane && self.local.path != sftp::DRIVES {
                    PathBuf::from(&self.local.path)
                } else {
                    fc.download_dir.clone()
                };
                self.download_into(&items, &dir, fc);
            }
        }
    }

    /// `(remote path, is_dir)` of the named entries of the remote pane.
    fn remote_items(&self, names: &[String]) -> Vec<(String, bool)> {
        names
            .iter()
            .map(|n| {
                (
                    self.remote.full_path(n),
                    self.remote.find(n).is_some_and(|e| e.is_dir),
                )
            })
            .collect()
    }

    fn upload_into(&mut self, paths: &[PathBuf], remote_dir: &str, fc: &mut FmCtx) {
        if fc.sftp.is_none() || remote_dir.is_empty() {
            self.message = Some(("Not connected.".into(), true, Instant::now()));
            return;
        }
        let plans = plan_upload(paths, remote_dir);
        self.submit(plans, fc);
    }

    fn download_into(&mut self, items: &[(String, bool)], dir: &Path, fc: &mut FmCtx) {
        if fc.sftp.is_none() {
            self.message = Some(("Not connected.".into(), true, Instant::now()));
            return;
        }
        if let Err(e) = std::fs::create_dir_all(dir) {
            self.message = Some((
                format!("Cannot use {}: {e}", dir.display()),
                true,
                Instant::now(),
            ));
            return;
        }
        let plans = plan_download(items, dir);
        self.submit(plans, fc);
    }

    /// Finds which planned items already exist at their destination (one
    /// folder per call), then asks about those or queues everything.
    fn submit(&mut self, plans: Vec<Planned>, fc: &mut FmCtx) {
        let Some(first) = plans.first() else {
            return;
        };
        if !fc.settings.confirm_overwrite {
            self.enqueue(plans, fc);
            return;
        }
        let dest = first.dest_dir();
        match first.dir {
            Direction::Download => {
                let taken: HashSet<String> = std::fs::read_dir(&dest)
                    .map(|rd| {
                        rd.flatten()
                            .map(|e| e.file_name().to_string_lossy().into_owned())
                            .collect()
                    })
                    .unwrap_or_default();
                self.resolve(plans, taken, fc);
            }
            Direction::Upload if dest == self.remote.path && !self.remote.loading => {
                let taken = self.remote.entries.iter().map(|e| e.name.clone()).collect();
                self.resolve(plans, taken, fc);
            }
            Direction::Upload => {
                // Another folder (a folder row): list it first.
                let Some(s) = fc.sftp.clone() else { return };
                let tx = self.tx.clone();
                let repaint = self.repaint.clone();
                crate::ssh::runtime().spawn(async move {
                    // A folder that cannot be listed (not there yet) has no
                    // conflicts; the transfer reports real errors.
                    let taken = sftp::list_remote(&s, &dest)
                        .await
                        .map(|l| l.into_iter().map(|e| e.name).collect())
                        .unwrap_or_default();
                    let _ = tx.send(FmEvent::Checked { plans, taken });
                    repaint.request_repaint();
                });
            }
        }
    }

    /// Queues the items without a conflict; asks about the others.
    fn resolve(&mut self, plans: Vec<Planned>, taken: HashSet<String>, fc: &mut FmCtx) {
        let (pending, ready): (Vec<Planned>, Vec<Planned>) = plans
            .into_iter()
            .partition(|p| taken.contains(&p.dest_name()));
        if pending.is_empty() {
            self.enqueue(ready, fc);
        } else {
            self.dialog = Some(FmDialog::Conflict {
                ready,
                pending: pending.into(),
                taken,
                apply_all: false,
            });
        }
    }

    fn enqueue(&mut self, plans: Vec<Planned>, fc: &mut FmCtx) {
        if plans.is_empty() {
            return;
        }
        for p in plans {
            fc.transfers
                .add(fc.tab_id, p.dir, p.local, p.remote, p.is_dir);
        }
        self.queue_open = true;
    }

    /// Opens a file dialog on a worker thread (it would block drawing);
    /// the answer arrives as [`FmEvent::Picked`].
    fn pick(&mut self, what: Picked, folder: bool, single: bool, fc: &FmCtx) {
        if fc.sftp.is_none() {
            self.message = Some(("Not connected.".into(), true, Instant::now()));
            return;
        }
        let tx = self.tx.clone();
        let repaint = self.repaint.clone();
        let start = match &what {
            Picked::Upload { .. } if self.local.path != sftp::DRIVES => {
                PathBuf::from(&self.local.path)
            }
            Picked::Upload { .. } => sftp::home_dir(),
            Picked::DownloadTo { .. } => fc.download_dir.clone(),
        };
        let title = match (&what, folder) {
            (Picked::Upload { .. }, false) => "Upload files",
            (Picked::Upload { .. }, true) => "Upload folder",
            (Picked::DownloadTo { .. }, _) => "Download to",
        };
        std::thread::spawn(move || {
            let d = rfd::FileDialog::new()
                .set_title(title)
                .set_directory(&start);
            let paths = match (folder, single) {
                (true, _) => d.pick_folder().into_iter().collect(),
                (false, _) => d.pick_files().unwrap_or_default(),
            };
            let _ = tx.send(FmEvent::Picked { what, paths });
            repaint.request_repaint();
        });
    }

    /// Uploads files dropped from the operating system into the remote
    /// folder shown (as soon as it is known).
    pub fn drop_files(&mut self, paths: Vec<PathBuf>) {
        self.pending_drops.extend(paths);
        self.visible = true;
        self.active = Side::Remote;
        self.repaint.request_repaint();
    }

    /// Whether dropped files would be uploaded right now (or are waiting).
    pub fn has_pending_drops(&self) -> bool {
        !self.pending_drops.is_empty()
    }

    /// The remote folder shown (empty until SFTP has listed it).
    pub fn remote_path(&self) -> &str {
        &self.remote.path
    }

    /// Opens the panel on `path` of the server (a file opens its folder).
    pub fn open_remote(&mut self, path: &str) {
        self.visible = true;
        self.active = Side::Remote;
        // "~/x" is relative to the login folder, which is where SFTP starts.
        self.go_to = Some(path.strip_prefix("~/").unwrap_or(path).to_string());
        self.repaint.request_repaint();
    }

    pub fn show(&mut self, ui: &mut Ui, fc: &mut FmCtx) -> FmOutput {
        let mut out = FmOutput::default();
        self.poll(fc);
        if !self.local_started {
            self.local_started = true;
            let p = self.local.path.clone();
            self.navigate(Side::Local, p, &fc.sftp);
        }
        match (&fc.sftp, self.remote_started) {
            (Some(_), false) => {
                self.remote_started = true;
                let start = if self.remote.path.is_empty() {
                    self.remote_start.clone()
                } else {
                    self.remote.path.clone()
                };
                self.navigate(Side::Remote, start, &fc.sftp);
            }
            // Connection gone: list again once a new session arrives.
            (None, true) => self.remote_started = false,
            _ => {}
        }
        if fc.sftp.is_some() {
            if let Some(p) = self.go_to.take() {
                self.try_parent = true;
                self.navigate(Side::Remote, p, &fc.sftp);
            }
        }

        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, Sense::hover());
        let chrome = fc.chrome;
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, chrome.bg_app);

        // Transfer list at the bottom.
        let tab_jobs = fc
            .transfers
            .jobs
            .iter()
            .filter(|j| j.tab_id == fc.tab_id)
            .count();
        use super::transfers_view::{HEADER_H as Q_HEAD, ROW_H as Q_ROW};
        // The list takes its own height (drag the top edge to change it),
        // never more than the rows need nor more than 60 % of the panel, so
        // the folder listing always keeps some room.
        let queue_h = if tab_jobs == 0 || !fc.show_queue {
            0.0
        } else if self.queue_open {
            let need = Q_HEAD + tab_jobs as f32 * Q_ROW + 4.0;
            let max = (rect.height() * 0.6).max(Q_HEAD + Q_ROW + 4.0);
            self.queue_height
                .min(need)
                .clamp(Q_HEAD + Q_ROW + 4.0, max)
                .min(need)
        } else {
            Q_HEAD
        };
        let msg_h = if self.message.is_some() { 24.0 } else { 0.0 };
        let panes_rect = Rect::from_min_max(
            rect.min,
            Pos2::new(rect.right(), rect.bottom() - queue_h - msg_h),
        );
        let mut cmds = Vec::new();
        // One pane with a Local | Remote switch, or both panes (Settings ›
        // Appearance › Dual-pane file panel).
        let mut layout: Vec<(Side, Rect)> = Vec::new();
        let drop_rect = if fc.dual_pane {
            let (a, b) = if panes_rect.width() >= SIDE_BY_SIDE_MIN {
                let mid = panes_rect.center().x;
                (
                    Rect::from_min_max(panes_rect.min, Pos2::new(mid, panes_rect.bottom())),
                    Rect::from_min_max(Pos2::new(mid + 1.0, panes_rect.top()), panes_rect.max),
                )
            } else {
                let mid = panes_rect.center().y;
                (
                    Rect::from_min_max(panes_rect.min, Pos2::new(panes_rect.right(), mid)),
                    Rect::from_min_max(Pos2::new(panes_rect.left(), mid + 1.0), panes_rect.max),
                )
            };
            let divider = if panes_rect.width() >= SIDE_BY_SIDE_MIN {
                [a.right_top(), a.right_bottom()]
            } else {
                [a.left_bottom(), a.right_bottom()]
            };
            ui.painter()
                .line_segment(divider, Stroke::new(1.0, chrome.border_subtle));
            layout.push((Side::Local, a));
            layout.push((Side::Remote, b));
            b
        } else {
            let bar = Rect::from_min_size(
                panes_rect.min,
                Vec2::new(panes_rect.width(), size::ROW + 6.0),
            );
            let body =
                Rect::from_min_max(Pos2::new(panes_rect.left(), bar.bottom()), panes_rect.max);
            let mut bar_ui = ui.new_child(
                UiBuilder::new()
                    .max_rect(bar.shrink2(Vec2::new(6.0, 3.0)))
                    .layout(Layout::left_to_right(Align::Center))
                    .id_salt("fm_switch"),
            );
            if let Some(side) = side_switch(&mut bar_ui, self.active, fc.tab_id, &chrome) {
                match side {
                    SwitchEvent::Show(s) => cmds.push(Cmd::Activate(s)),
                    SwitchEvent::Drop(p, s) => cmds.push(Cmd::Drop(p, s)),
                }
            }
            layout.push((self.active, body));
            body
        };

        for (side, r) in layout {
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(r)
                    .id_salt(("fm_pane", side as u8)),
            );
            let status = if side == Side::Remote && fc.sftp.is_none() {
                Some(
                    fc.sftp_status
                        .clone()
                        .unwrap_or(("Not connected.".into(), false)),
                )
            } else {
                None
            };
            let pane = match side {
                Side::Local => &mut self.local,
                Side::Remote => &mut self.remote,
            };
            pane_ui(
                &mut child,
                pane,
                fc.tab_id,
                &chrome,
                status,
                fc.dual_pane,
                fc.has_terminal,
                &mut cmds,
                &mut out,
            );
        }

        // Files dropped from the operating system (anywhere on the window,
        // routed here by the app) go to the remote folder once it is listed.
        if !self.pending_drops.is_empty()
            && fc.sftp.is_some()
            && !self.remote.path.is_empty()
            && !self.remote.loading
        {
            let paths = std::mem::take(&mut self.pending_drops);
            let dir = self.remote.path.clone();
            self.upload_into(&paths, &dir, fc);
        }
        let hovering_files = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        if hovering_files {
            ui.painter().rect_filled(
                drop_rect,
                CornerRadius::ZERO,
                chrome.bg_selected.gamma_multiply(0.5),
            );
            ui.painter().rect_stroke(
                drop_rect.shrink(2.0),
                CornerRadius::same(super::tokens::radius::CONTROL),
                Stroke::new(1.0, chrome.text_muted),
                StrokeKind::Inside,
            );
            ui.painter().text(
                drop_rect.center(),
                Align2::CENTER_CENTER,
                if self.remote.path.is_empty() {
                    "Drop to upload to the server".to_string()
                } else {
                    format!("Drop to upload to {}", self.remote.path)
                },
                super::style::font_title(ui),
                chrome.text_primary,
            );
        }

        if let Some((text, error, at)) = &self.message {
            if at.elapsed().as_secs() > 8 {
                self.message = None;
            } else {
                let r = Rect::from_min_max(
                    Pos2::new(rect.left(), panes_rect.bottom()),
                    Pos2::new(rect.right(), panes_rect.bottom() + msg_h),
                );
                let color = if *error {
                    chrome.err
                } else {
                    chrome.text_secondary
                };
                ui.painter().text(
                    Pos2::new(r.left() + 10.0, r.center().y),
                    Align2::LEFT_CENTER,
                    text,
                    super::style::font_meta(ui),
                    color,
                );
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(1));
            }
        }

        if queue_h > 0.0 {
            let r = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - queue_h), rect.max);
            if self.queue_open {
                // Drag the top edge to resize the list.
                let edge = Rect::from_center_size(
                    Pos2::new(r.center().x, r.top()),
                    Vec2::new(r.width(), 6.0),
                );
                let h = ui.interact(
                    edge,
                    Id::unique(("fm_queue_resize", fc.tab_id)),
                    Sense::drag(),
                );
                if h.hovered() || h.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                }
                if h.dragged() {
                    self.queue_height = (queue_h - h.drag_delta().y).max(Q_HEAD + Q_ROW + 4.0);
                }
            }
            let mut child = ui.new_child(UiBuilder::new().max_rect(r).id_salt("fm_queue"));
            child.set_clip_rect(r);
            self.queue_ui(&mut child, fc);
        }

        for c in cmds {
            self.apply(c, fc);
        }
        self.dialog_ui(ui.ctx(), fc);
        out.cd_in_terminal = self.cd_request.take();
        out.edit = self.edit_request.take();
        out
    }

    fn apply(&mut self, cmd: Cmd, fc: &mut FmCtx) {
        let sftp = fc.sftp.clone();
        match cmd {
            Cmd::Activate(side) => self.active = side,
            Cmd::Navigate(side, p) => self.navigate(side, p, &sftp),
            Cmd::Up(side) => {
                if let Some(p) = self.pane(side).parent() {
                    self.navigate(side, p, &sftp);
                }
            }
            Cmd::Refresh(side) => self.refresh(side, &sftp),
            Cmd::Home(side) => {
                let p = match side {
                    Side::Local => sftp::home_dir().to_string_lossy().into_owned(),
                    Side::Remote => ".".into(),
                };
                self.navigate(side, p, &sftp);
            }
            Cmd::Open(side, idx) => {
                let Some(e) = self.pane(side).entry_at(idx).cloned() else {
                    return;
                };
                if e.is_dir {
                    let p = self.pane(side).full_path(&e.name);
                    self.navigate(side, p, &sftp);
                } else {
                    self.transfer(side, vec![e.name], fc);
                }
            }
            Cmd::Transfer(side, names) => self.transfer(side, names, fc),
            Cmd::DownloadTo(names) => {
                let items = self.remote_items(&names);
                self.pick(Picked::DownloadTo { items }, true, true, fc);
            }
            Cmd::PickUpload { folder, remote_dir } => {
                self.pick(Picked::Upload { remote_dir }, folder, false, fc);
            }
            Cmd::Drop(p, onto) => {
                if p.tab_id == fc.tab_id && p.side != onto {
                    // Dropped on a pane: into the folder it shows.
                    let dir = self.pane(onto).path.clone();
                    self.drop_payload(p, onto, dir, fc);
                }
            }
            Cmd::DropInto(p, onto, folder) => {
                if p.tab_id == fc.tab_id && p.side != onto {
                    let dir = self.pane(onto).full_path(&folder);
                    self.drop_payload(p, onto, dir, fc);
                }
            }
            Cmd::CdInTerminal(path) => self.cd_request = Some(path),
            Cmd::Edit(path) => self.edit_request = Some(path),
            Cmd::ShowInFolder(path) => {
                if let Err(e) = crate::utils::reveal::show_in_folder(Path::new(&path)) {
                    self.message = Some((
                        format!("Could not open the file manager: {e}"),
                        true,
                        Instant::now(),
                    ));
                }
            }
            Cmd::NewFolder(side) => {
                self.dialog = Some(FmDialog::NewFolder {
                    side,
                    name: String::new(),
                    error: None,
                })
            }
            Cmd::Rename(side, old) => {
                self.dialog = Some(FmDialog::Rename {
                    side,
                    name: old.clone(),
                    old,
                    error: None,
                })
            }
            Cmd::Delete(side, names) => {
                if names.is_empty() {
                    return;
                }
                if fc.settings.confirm_delete {
                    self.dialog = Some(FmDialog::Delete { side, names });
                } else {
                    self.delete(side, names, &sftp);
                }
            }
            Cmd::Chmod(names) => {
                let mode = names
                    .first()
                    .and_then(|n| self.remote.find(n))
                    .and_then(|e| e.perms)
                    .unwrap_or(0o644);
                self.dialog = Some(FmDialog::Chmod {
                    names,
                    mode,
                    octal: format!("{:03o}", mode & 0o777),
                });
            }
            Cmd::ToggleHidden(side) => {
                let pane = self.pane(side);
                pane.show_hidden = !pane.show_hidden;
                pane.rebuild_view();
            }
            Cmd::Sort(side, key) => {
                let pane = self.pane(side);
                if pane.sort == key {
                    pane.ascending = !pane.ascending;
                } else {
                    pane.sort = key;
                    pane.ascending = true;
                }
                pane.rebuild_view();
            }
            Cmd::CopyPath(p) => self.repaint.copy_text(p),
        }
    }

    /// Rows dragged from the other pane, dropped into the folder `dir` of
    /// `onto`.
    fn drop_payload(&mut self, p: DragPayload, onto: Side, dir: String, fc: &mut FmCtx) {
        match onto {
            Side::Remote => {
                let paths: Vec<PathBuf> = p
                    .names
                    .iter()
                    .map(|n| sftp::local_join(&self.local.path, n))
                    .collect();
                self.upload_into(&paths, &dir, fc);
            }
            Side::Local => {
                if dir == sftp::DRIVES {
                    return;
                }
                let items = self.remote_items(&p.names);
                self.download_into(&items, Path::new(&dir), fc);
            }
        }
    }

    fn delete(&mut self, side: Side, names: Vec<String>, sftp: &Option<Remote>) {
        let paths: Vec<String> = names.iter().map(|n| self.pane(side).full_path(n)).collect();
        match side {
            Side::Local => self.local_op(move || {
                for p in paths {
                    sftp::local_remove(std::path::Path::new(&p))?;
                }
                Ok(())
            }),
            Side::Remote => self.remote_op(sftp, move |s| async move {
                for p in paths {
                    sftp::remote_remove(&s, &p).await?;
                }
                Ok(())
            }),
        }
    }

    fn queue_ui(&mut self, ui: &mut Ui, fc: &mut FmCtx) {
        use super::transfers_view as tv;
        let chrome = fc.chrome;
        let r = ui.max_rect();
        ui.painter()
            .rect_filled(r, CornerRadius::ZERO, chrome.bg_panel);
        ui.painter()
            .hline(r.x_range(), r.top(), Stroke::new(1.0, chrome.border_subtle));
        let ids: Vec<u64> = fc
            .transfers
            .jobs
            .iter()
            .filter(|j| j.tab_id == fc.tab_id)
            .map(|j| j.id)
            .collect();
        if tv::header(ui, fc.transfers, &ids, &chrome, Some(self.queue_open)) {
            self.queue_open = !self.queue_open;
        }
        if !self.queue_open {
            return;
        }
        let mut actions = Vec::new();
        egui::ScrollArea::vertical()
            .id_salt("fm_queue_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                actions = tv::rows(ui, fc.transfers, &ids, &chrome);
            });
        for a in tv::apply(fc.transfers, actions) {
            if let Some(e) = tv::run_local(&a) {
                self.message = Some((e, true, Instant::now()));
            }
        }
        if fc
            .transfers
            .jobs
            .iter()
            .any(|j| j.tab_id == fc.tab_id && j.state == JobState::Running)
        {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    fn dialog_ui(&mut self, ctx: &egui::Context, fc: &mut FmCtx) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let chrome = fc.chrome;
        let sftp = fc.sftp.clone();
        let mut keep = true;
        let modal = egui::Modal::new(Id::unique(("fm_dialog", fc.tab_id))).frame(widgets::dialog_frame(ctx)).show(ctx, |ui| {
            ui.set_width(400.0);
            match &mut dialog {
                FmDialog::NewFolder { side, name, error } => {
                    ui.label(RichText::new("New folder").heading().strong());
                    ui.add_space(6.0);
                    let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if !enter && !ui.ctx().memory(|m| m.focused().is_some()) {
                        r.request_focus();
                    }
                    if let Some(e) = error {
                        ui.label(RichText::new(e.as_str()).color(chrome.err));
                    }
                    match ok_cancel(ui, &chrome, "Create", enter) {
                        Some(true) => match sftp::valid_name(name) {
                            Ok(n) => {
                                let path = self.pane(*side).full_path(n);
                                match side {
                                    Side::Local => self.local_op(move || {
                                        std::fs::create_dir(&path).map_err(Into::into)
                                    }),
                                    Side::Remote => self.remote_op(&sftp, move |s| async move {
                                        sftp::remote_mkdir(&s, &path).await
                                    }),
                                }
                                keep = false;
                            }
                            Err(e) => *error = Some(e),
                        },
                        Some(false) => keep = false,
                        None => {}
                    }
                }
                FmDialog::Rename {
                    side,
                    old,
                    name,
                    error,
                } => {
                    ui.label(RichText::new("Rename").heading().strong());
                    ui.add_space(6.0);
                    let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if !enter && !ui.ctx().memory(|m| m.focused().is_some()) {
                        r.request_focus();
                    }
                    if let Some(e) = error {
                        ui.label(RichText::new(e.as_str()).color(chrome.err));
                    }
                    match ok_cancel(ui, &chrome, "Rename", enter) {
                        Some(true) => match sftp::valid_name(name) {
                            Ok(n) if n == old => keep = false,
                            Ok(n) => {
                                let from = self.pane(*side).full_path(old);
                                let to = self.pane(*side).full_path(n);
                                match side {
                                    Side::Local => self.local_op(move || {
                                        std::fs::rename(&from, &to).map_err(Into::into)
                                    }),
                                    Side::Remote => self.remote_op(&sftp, move |s| async move {
                                        sftp::remote_rename(&s, &from, &to).await
                                    }),
                                }
                                keep = false;
                            }
                            Err(e) => *error = Some(e),
                        },
                        Some(false) => keep = false,
                        None => {}
                    }
                }
                FmDialog::Delete { side, names } => {
                    ui.label(RichText::new("Delete").heading().strong());
                    ui.add_space(6.0);
                    let what = if names.len() == 1 {
                        format!("“{}”", names[0])
                    } else {
                        format!("{} items", names.len())
                    };
                    let place = match side {
                        Side::Local => "from this computer. They do not go to the Recycle Bin / Trash",
                        Side::Remote => "from the server",
                    };
                    ui.label(format!(
                        "Delete {what} permanently {place}? Folders are deleted with everything inside."
                    ));
                    ui.add_space(10.0);
                    let mut result = None;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::danger_button(ui, &chrome, "Delete").clicked() {
                            result = Some(true);
                        }
                        if widgets::secondary_button(ui, "Cancel").clicked() {
                            result = Some(false);
                        }
                    });
                    if let Some(yes) = result {
                        if yes {
                            let (side, names) = (*side, std::mem::take(names));
                            self.delete(side, names, &sftp);
                        }
                        keep = false;
                    }
                }
                FmDialog::Chmod { names, mode, octal } => {
                    ui.label(RichText::new("Permissions").heading().strong());
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(if names.len() == 1 {
                            names[0].clone()
                        } else {
                            format!("{} items", names.len())
                        })
                        .color(chrome.text_secondary),
                    );
                    ui.add_space(6.0);
                    let before = *mode;
                    egui::Grid::new("chmod_grid").num_columns(4).show(ui, |ui| {
                        ui.label("");
                        for h in ["Read", "Write", "Execute"] {
                            ui.label(RichText::new(h).small().color(chrome.text_secondary));
                        }
                        ui.end_row();
                        for (row, who) in ["Owner", "Group", "Others"].iter().enumerate() {
                            ui.label(*who);
                            for bit in 0..3 {
                                let mask = 1u32 << (8 - (row * 3 + bit));
                                let mut on = *mode & mask != 0;
                                if ui.checkbox(&mut on, "").changed() {
                                    *mode = if on { *mode | mask } else { *mode & !mask };
                                }
                            }
                            ui.end_row();
                        }
                    });
                    if *mode != before {
                        *octal = format!("{:03o}", *mode & 0o777);
                    }
                    ui.horizontal(|ui| {
                        ui.label("Octal");
                        if ui
                            .add(egui::TextEdit::singleline(octal).desired_width(60.0))
                            .changed()
                        {
                            if let Ok(v) = u32::from_str_radix(octal.trim(), 8) {
                                if v <= 0o7777 {
                                    *mode = v;
                                }
                            }
                        }
                        ui.label(
                            RichText::new(sftp::perms_string(*mode & 0o777))
                                .monospace()
                                .color(chrome.text_secondary),
                        );
                    });
                    match ok_cancel(ui, &chrome, "Apply", false) {
                        Some(true) => {
                            let mode = *mode;
                            let paths: Vec<String> =
                                names.iter().map(|n| self.remote.full_path(n)).collect();
                            self.remote_op(&sftp, move |s| async move {
                                for p in paths {
                                    sftp::remote_chmod(&s, &p, mode).await?;
                                }
                                Ok(())
                            });
                            keep = false;
                        }
                        Some(false) => keep = false,
                        None => {}
                    }
                }
                FmDialog::Conflict {
                    ready,
                    pending,
                    taken,
                    apply_all,
                } => {
                    let Some(item) = pending.front().cloned() else {
                        keep = false;
                        return;
                    };
                    let name = item.dest_name();
                    let place = match item.dir {
                        Direction::Upload => "on the server",
                        Direction::Download => "on this computer",
                    };
                    ui.label(RichText::new("Name already in use").heading().strong());
                    ui.add_space(6.0);
                    ui.label(format!("“{name}” already exists {place} in"));
                    ui.add(egui::Label::new(
                        RichText::new(item.dest_dir())
                            .font(super::style::font_data(ui))
                            .color(chrome.text_secondary),
                    ));
                    ui.add_space(4.0);
                    let new_name = unique_name(&name, taken);
                    ui.label(
                        RichText::new(if item.is_dir {
                            format!(
                                "Overwrite merges the folders (files with the same name are \
                                 replaced). Rename uploads it as “{new_name}”."
                            )
                        } else {
                            format!("Rename keeps both: the new one is saved as “{new_name}”.")
                        })
                        .small()
                        .color(chrome.text_muted),
                    );
                    if pending.len() > 1 {
                        ui.add_space(6.0);
                        ui.checkbox(
                            apply_all,
                            format!("Apply to all {} conflicts", pending.len()),
                        );
                    }
                    ui.add_space(10.0);
                    let mut choice = None;
                    let mut cancel = false;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::danger_button(ui, &chrome, "Overwrite").clicked() {
                            choice = Some(Resolve::Overwrite);
                        }
                        if widgets::secondary_button(ui, "Rename").clicked() {
                            choice = Some(Resolve::Rename);
                        }
                        if widgets::secondary_button(ui, "Skip").clicked() {
                            choice = Some(Resolve::Skip);
                        }
                        if widgets::secondary_button(ui, "Cancel").clicked() {
                            cancel = true;
                        }
                    });
                    if cancel {
                        keep = false;
                    } else if let Some(c) = choice {
                        let n = if *apply_all { pending.len() } else { 1 };
                        for _ in 0..n {
                            let Some(item) = pending.pop_front() else { break };
                            match c {
                                Resolve::Overwrite => ready.push(item),
                                Resolve::Skip => {}
                                Resolve::Rename => {
                                    let new = unique_name(&item.dest_name(), taken);
                                    taken.insert(new.clone());
                                    ready.push(item.renamed(&new));
                                }
                            }
                        }
                        if pending.is_empty() {
                            keep = false;
                            let ready = std::mem::take(ready);
                            self.enqueue(ready, fc);
                        }
                    }
                }
            }
        });
        if modal.should_close() {
            keep = false;
        }
        if keep && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
        let _ = sftp;
    }
}

/// Windows `canonicalize` returns `\\?\C:\…`; show the familiar form.
fn clean_local(p: &std::path::Path) -> String {
    let s = p.to_string_lossy().into_owned();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => rest.to_string(),
        Some(rest) => format!(r"\\{}", &rest[4..]),
        None => s,
    }
}

fn ok_cancel(ui: &mut Ui, chrome: &Tokens, ok: &str, enter: bool) -> Option<bool> {
    let mut result = None;
    ui.add_space(10.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if widgets::primary_button(ui, chrome, ok).clicked() || enter {
            result = Some(true);
        }
        if widgets::secondary_button(ui, "Cancel").clicked() {
            result = Some(false);
        }
    });
    result
}

#[allow(clippy::too_many_arguments)]
fn pane_ui(
    ui: &mut Ui,
    pane: &mut Pane,
    tab_id: u64,
    chrome: &Tokens,
    status: Option<(String, bool)>,
    show_side_label: bool,
    has_terminal: bool,
    cmds: &mut Vec<Cmd>,
    out: &mut FmOutput,
) {
    let side = pane.side;
    let rect = ui.max_rect();
    let pane_id = Id::unique(("fm_pane_focus", tab_id, side as u8));
    let bg = ui.interact(rect, pane_id, Sense::click());
    if bg.clicked() || bg.secondary_clicked() {
        bg.request_focus();
        cmds.push(Cmd::Activate(side));
    }
    let focused = ui.memory(|m| m.has_focus(pane_id));
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                pane_id,
                EventFilter {
                    tab: false,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: false,
                },
            )
        });
    }
    // Toolbar: up / refresh / home, the clickable path, hidden + new folder.
    let tb = Rect::from_min_size(rect.min, Vec2::new(rect.width(), TOOLBAR_H));
    ui.painter().line_segment(
        [tb.left_bottom(), tb.right_bottom()],
        Stroke::new(1.0, chrome.border_subtle),
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(tb.shrink2(Vec2::new(4.0, 2.0)))
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if show_side_label {
                let label = match side {
                    Side::Local => "LOCAL",
                    Side::Remote => "REMOTE",
                };
                ui.add_space(4.0);
                ui.label(widgets::header_text(label, chrome));
                ui.add_space(4.0);
            }
            let has_parent = pane.parent().is_some();
            ui.add_enabled_ui(has_parent, |ui| {
                if icons::icon_button(ui, chrome, Icon::ArrowUp, "Up one folder (Backspace)")
                    .clicked()
                {
                    cmds.push(Cmd::Up(side));
                }
            });
            if icons::icon_button(ui, chrome, Icon::Refresh, "Refresh (F5)").clicked() {
                cmds.push(Cmd::Refresh(side));
            }
            if icons::icon_button(ui, chrome, Icon::Home, "Home folder").clicked() {
                cmds.push(Cmd::Home(side));
            }
            ui.add_space(4.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icons::icon_button(ui, chrome, Icon::FolderPlus, "New folder (F7)").clicked() {
                    cmds.push(Cmd::NewFolder(side));
                }
                match side {
                    Side::Remote if status.is_none() => {
                        let selection = pane.selection();
                        ui.add_enabled_ui(!selection.is_empty(), |ui| {
                            if icons::icon_button(
                                ui,
                                chrome,
                                Icon::Download,
                                "Download the selected items (Ctrl+Enter)",
                            )
                            .clicked()
                            {
                                cmds.push(Cmd::Transfer(side, selection.clone()));
                            }
                        });
                        icons::menu(ui, Icon::Upload, "Upload to this folder", |ui| {
                            if widgets::menu_item(ui, Icon::File, "Upload files…").clicked() {
                                cmds.push(Cmd::PickUpload {
                                    folder: false,
                                    remote_dir: pane.path.clone(),
                                });
                                ui.close();
                            }
                            if widgets::menu_item(ui, Icon::Folder, "Upload folder…").clicked() {
                                cmds.push(Cmd::PickUpload {
                                    folder: true,
                                    remote_dir: pane.path.clone(),
                                });
                                ui.close();
                            }
                        });
                    }
                    Side::Local => {
                        let selection = pane.selection();
                        ui.add_enabled_ui(!selection.is_empty(), |ui| {
                            if icons::icon_button(
                                ui,
                                chrome,
                                Icon::Upload,
                                "Upload the selected items (Ctrl+Enter)",
                            )
                            .clicked()
                            {
                                cmds.push(Cmd::Transfer(side, selection.clone()));
                            }
                        });
                    }
                    _ => {}
                }
                let (eye, tip) = if pane.show_hidden {
                    (Icon::Eye, format!("Hidden files shown ({HIDDEN_KEYS})"))
                } else {
                    (
                        Icon::EyeOff,
                        format!("Hidden files not shown ({HIDDEN_KEYS})"),
                    )
                };
                if icons::toggle_button(ui, chrome, eye, &tip, pane.show_hidden).clicked() {
                    cmds.push(Cmd::ToggleHidden(side));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    path_bar(ui, pane, tab_id, chrome, cmds);
                });
            });
        },
    );

    let body = Rect::from_min_max(Pos2::new(rect.left(), tb.bottom() + 1.0), rect.max);
    if let Some((text, error)) = status {
        ui.scope_builder(UiBuilder::new().max_rect(body.shrink(16.0)), |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.label(RichText::new(text).color(if error {
                    chrome.err
                } else {
                    chrome.text_secondary
                }));
                if error {
                    ui.add_space(8.0);
                    if widgets::button(ui, "Try again").clicked() {
                        out.request_sftp = true;
                    }
                }
            });
        });
        return;
    }

    // Column layout.
    let w = body.width();
    let show_mtime = w > 380.0;
    let show_perms = side == Side::Remote && w > 480.0;
    let size_w = 76.0;
    let mtime_w = if show_mtime { 128.0 } else { 0.0 };
    let perms_w = if show_perms { 82.0 } else { 0.0 };
    let name_w = (w - size_w - mtime_w - perms_w - 16.0).max(60.0);
    let x_name = body.left() + 8.0;
    let x_size = x_name + name_w;
    let x_mtime = x_size + size_w + 8.0;
    let x_perms = x_mtime + mtime_w;

    // Header.
    let hr = Rect::from_min_size(body.min, Vec2::new(w, HEADER_H));
    ui.painter().line_segment(
        [hr.left_bottom(), hr.right_bottom()],
        Stroke::new(1.0, chrome.border_subtle),
    );
    let arrow = |k: SortKey| {
        if pane.sort == k {
            if pane.ascending {
                " ↑"
            } else {
                " ↓"
            }
        } else {
            ""
        }
    };
    let mut header_cell = |x: f32, width: f32, text: String, key: Option<SortKey>, right: bool| {
        let r = Rect::from_min_size(Pos2::new(x, hr.top()), Vec2::new(width, HEADER_H));
        let resp = ui.interact(
            r,
            Id::unique(("fm_hdr", tab_id, side as u8, x as i32)),
            Sense::click(),
        );
        let (pos, align) = if right {
            (
                Pos2::new(r.right() - 4.0, r.center().y),
                Align2::RIGHT_CENTER,
            )
        } else {
            (Pos2::new(r.left(), r.center().y), Align2::LEFT_CENTER)
        };
        ui.painter().text(
            pos,
            align,
            text,
            super::style::font_meta(ui),
            super::icons::lerp(
                chrome.text_muted,
                chrome.text_primary,
                super::icons::hover_fade(ui, resp.id, resp.hovered() || resp.has_focus()),
            ),
        );
        super::motion::focus_ring(ui, r, &resp, chrome.accent);
        if let (true, Some(k)) = (resp.clicked(), key) {
            cmds.push(Cmd::Sort(side, k));
        }
    };
    header_cell(
        x_name,
        name_w,
        format!("Name{}", arrow(SortKey::Name)),
        Some(SortKey::Name),
        false,
    );
    header_cell(
        x_size,
        size_w,
        format!("Size{}", arrow(SortKey::Size)),
        Some(SortKey::Size),
        true,
    );
    if show_mtime {
        header_cell(
            x_mtime,
            mtime_w,
            format!("Modified{}", arrow(SortKey::Modified)),
            Some(SortKey::Modified),
            false,
        );
    }
    if show_perms {
        header_cell(x_perms, perms_w, "Permissions".into(), None, false);
    }

    let list = Rect::from_min_max(Pos2::new(body.left(), hr.bottom()), body.max);

    // Drop target for rows dragged from the other pane.
    let payload_here = egui::DragAndDrop::payload::<DragPayload>(ui.ctx())
        .filter(|p| p.tab_id == tab_id && p.side != side);
    let mut release_on_pane = false;
    let mut taken_by_row = false;
    if payload_here.is_some() {
        let over = ui
            .ctx()
            .pointer_hover_pos()
            .is_some_and(|p| rect.contains(p));
        if over {
            ui.painter().rect_filled(
                rect,
                CornerRadius::ZERO,
                chrome.bg_selected.gamma_multiply(0.35),
            );
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                CornerRadius::same(super::tokens::radius::CONTROL),
                Stroke::new(1.0, chrome.text_muted),
                StrokeKind::Inside,
            );
            release_on_pane = ui.input(|i| i.pointer.any_released());
        }
    }

    // Keyboard.
    if focused {
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::L)) {
            edit_path(ui.ctx(), pane, tab_id);
        }
        keyboard(ui, pane, side, cmds);
    }

    let mut list_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(list)
            .id_salt(("fm_list", side as u8)),
    );
    if pane.loading && pane.entries.is_empty() {
        list_ui.add_space(12.0);
        list_ui.vertical_centered(|ui| ui.spinner());
    }
    if let Some(e) = &pane.error {
        list_ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(e).color(chrome.err).small()).truncate());
        });
    }
    if pane.view.is_empty() && !pane.loading && pane.error.is_none() {
        list_ui.add_space(12.0);
        list_ui.vertical_centered(|ui| {
            ui.label(RichText::new("Empty folder").color(chrome.text_muted));
        });
    }

    let n = pane.view.len();
    let scroll_to = pane.scroll_to_cursor.then_some(pane.cursor).flatten();
    pane.scroll_to_cursor = false;
    let salt = ("fm_scroll", tab_id, side as u8);
    let mut sa = egui::ScrollArea::vertical()
        .id_salt(salt)
        .auto_shrink([false, false]);
    if let Some(c) = scroll_to {
        // Keep the keyboard cursor visible (only scroll when it is outside).
        let id = list_ui.make_persistent_id(salt);
        let offset =
            egui::scroll_area::State::load(list_ui.ctx(), id).map_or(0.0, |s| s.clamped_offset().y);
        let (top, bottom) = (c as f32 * ROW_H, (c + 1) as f32 * ROW_H);
        let view_h = (list.height() - ROW_H).max(ROW_H);
        if top < offset {
            sa = sa.vertical_scroll_offset(top);
        } else if bottom > offset + view_h {
            sa = sa.vertical_scroll_offset(bottom - view_h);
        }
    }
    sa.show_rows(&mut list_ui, ROW_H, n, |ui, range| {
        for vi in range {
            let Some(e) = pane.entry_at(vi).cloned() else {
                continue;
            };
            let (r, resp) = ui.allocate_exact_size(Vec2::new(w, ROW_H), Sense::click_and_drag());
            let selected = pane.selected.contains(&e.name);
            if selected {
                ui.painter().rect_filled(
                    r,
                    CornerRadius::ZERO,
                    chrome
                        .bg_selected
                        .gamma_multiply(if focused { 1.0 } else { 0.6 }),
                );
            } else {
                // By name, not by row: scrolling must not carry the fade along.
                let id = Id::unique(("fm_row", tab_id, side as u8, &e.name));
                let k = super::icons::hover_fade(ui, id, resp.hovered());
                if k > 0.0 {
                    ui.painter().rect_filled(
                        r,
                        CornerRadius::ZERO,
                        chrome.bg_hover.gamma_multiply(k),
                    );
                }
            }
            if resp.is_pointer_button_down_on() {
                ui.painter()
                    .rect_filled(r, CornerRadius::ZERO, chrome.pressed());
            }
            // A folder row under rows dragged from the other pane: drop into it.
            if e.is_dir
                && payload_here.is_some()
                && ui.ctx().pointer_hover_pos().is_some_and(|p| r.contains(p))
            {
                ui.painter()
                    .rect_filled(r, CornerRadius::ZERO, chrome.bg_selected);
                ui.painter().rect_stroke(
                    r.shrink(0.5),
                    CornerRadius::same(super::tokens::radius::CONTROL),
                    Stroke::new(1.5, chrome.accent),
                    StrokeKind::Inside,
                );
                if ui.input(|i| i.pointer.any_released()) {
                    if let Some(p) = egui::DragAndDrop::take_payload::<DragPayload>(ui.ctx()) {
                        cmds.push(Cmd::DropInto((*p).clone(), side, e.name.clone()));
                        taken_by_row = true;
                    }
                }
            }
            if focused && pane.cursor == Some(vi) {
                ui.painter().rect_stroke(
                    r.shrink(0.5),
                    CornerRadius::ZERO,
                    Stroke::new(1.0, chrome.text_muted),
                    StrokeKind::Inside,
                );
            }
            let color = if e.is_hidden() {
                chrome.text_secondary
            } else {
                chrome.text_primary
            };
            let painter = ui.painter_at(r);
            let icon_rect = Rect::from_center_size(
                Pos2::new(x_name + size::ICON / 2.0, r.center().y),
                Vec2::splat(size::ICON - 2.0),
            );
            let (icon, tint) = if e.is_dir {
                (Icon::Folder, chrome.text_secondary)
            } else {
                (Icon::File, chrome.file_tint(&e.name))
            };
            icons::paint(&painter, icon_rect, icon, tint);
            let name_galley = painter.layout(
                if e.is_link {
                    format!("{} ↪", e.name)
                } else {
                    e.name.clone()
                },
                super::style::font_body(ui),
                color,
                f32::INFINITY,
            );
            let name_x = x_name + size::ICON + 6.0;
            let name_clip = Rect::from_min_max(
                Pos2::new(name_x, r.top()),
                Pos2::new(x_size - 6.0, r.bottom()),
            );
            ui.painter_at(name_clip).galley(
                Pos2::new(name_x, r.center().y - name_galley.size().y / 2.0),
                name_galley,
                color,
            );
            let data_font = super::style::font_data(ui);
            if !e.is_dir {
                painter.text(
                    Pos2::new(x_size + size_w - 4.0, r.center().y),
                    Align2::RIGHT_CENTER,
                    format_bytes(e.size),
                    data_font.clone(),
                    chrome.text_muted,
                );
            }
            if show_mtime {
                if let Some(t) = e.mtime {
                    painter.text(
                        Pos2::new(x_mtime, r.center().y),
                        Align2::LEFT_CENTER,
                        format_local(t),
                        data_font.clone(),
                        chrome.text_muted,
                    );
                }
            }
            if show_perms {
                if let Some(p) = e.perms {
                    painter.text(
                        Pos2::new(x_perms, r.center().y),
                        Align2::LEFT_CENTER,
                        sftp::perms_string(p & 0o777),
                        data_font,
                        chrome.text_muted,
                    );
                }
            }

            // Interaction.
            let mods = ui.input(|i| i.modifiers);
            if resp.clicked() || resp.secondary_clicked() {
                ui.memory_mut(|m| m.request_focus(pane_id));
                cmds.push(Cmd::Activate(side));
                if mods.command && resp.clicked() {
                    if !pane.selected.remove(&e.name) {
                        pane.selected.insert(e.name.clone());
                    }
                    pane.cursor = Some(vi);
                    pane.anchor = Some(vi);
                } else if mods.shift && resp.clicked() {
                    pane.select_range(vi);
                } else if !(resp.secondary_clicked() && selected) {
                    pane.select_only(vi);
                }
            }
            if resp.double_clicked() {
                cmds.push(Cmd::Open(side, vi));
            }
            if resp.drag_started() {
                if !pane.selected.contains(&e.name) {
                    pane.select_only(vi);
                }
                let names = pane.selection();
                egui::DragAndDrop::set_payload(
                    ui.ctx(),
                    DragPayload {
                        tab_id,
                        side,
                        names,
                    },
                );
            }
            if resp.dragged() {
                if let Some(p) = egui::DragAndDrop::payload::<DragPayload>(ui.ctx()) {
                    let verb = match side {
                        Side::Local => "Upload",
                        Side::Remote => "Download",
                    };
                    let text = if p.names.len() == 1 {
                        format!("{verb} {}", p.names[0])
                    } else {
                        format!("{verb} {} items", p.names.len())
                    };
                    egui::Tooltip::always_open(
                        ui.ctx().clone(),
                        ui.layer_id(),
                        Id::unique("fm_drag_tip"),
                        egui::PopupAnchor::Pointer,
                    )
                    .gap(12.0)
                    .show(|ui| ui.label(text));
                }
            }
            resp.context_menu(|ui| {
                let names = pane.selection();
                let one = names.len() == 1;
                if e.is_dir && one && widgets::button(ui, "Open").clicked() {
                    cmds.push(Cmd::Open(side, vi));
                    ui.close();
                }
                if side == Side::Remote
                    && !e.is_dir
                    && one
                    && widgets::add_button(
                        ui,
                        egui::Button::new((icons::atom(Icon::Pencil), "Edit")).shortcut_text("F4"),
                    )
                    .on_hover_text("Open in your editor; saving sends it back")
                    .clicked()
                {
                    cmds.push(Cmd::Edit(pane.full_path(&e.name)));
                    ui.close();
                }
                let (verb, icon) = match side {
                    Side::Local => ("Upload", Icon::Upload),
                    Side::Remote => ("Download", Icon::Download),
                };
                if widgets::add_button(
                    ui,
                    egui::Button::new((icons::atom(icon), verb))
                        .shortcut_text(super::keys::shown("Ctrl+Enter").into_owned()),
                )
                .clicked()
                {
                    cmds.push(Cmd::Transfer(side, names.clone()));
                    ui.close();
                }
                if side == Side::Remote && widgets::button(ui, "Download to…").clicked() {
                    cmds.push(Cmd::DownloadTo(names.clone()));
                    ui.close();
                }
                if side == Side::Remote && e.is_dir && one {
                    if widgets::button(ui, "Upload files here…").clicked() {
                        cmds.push(Cmd::PickUpload {
                            folder: false,
                            remote_dir: pane.full_path(&e.name),
                        });
                        ui.close();
                    }
                    if has_terminal && widgets::button(ui, "Open in terminal").clicked() {
                        cmds.push(Cmd::CdInTerminal(pane.full_path(&e.name)));
                        ui.close();
                    }
                }
                if side == Side::Local && one && widgets::button(ui, "Show in folder").clicked() {
                    cmds.push(Cmd::ShowInFolder(pane.full_path(&e.name)));
                    ui.close();
                }
                ui.separator();
                if widgets::add_button_enabled(
                    ui,
                    one,
                    egui::Button::new("Rename").shortcut_text("F2"),
                )
                .clicked()
                {
                    cmds.push(Cmd::Rename(side, e.name.clone()));
                    ui.close();
                }
                if side == Side::Remote && widgets::button(ui, "Permissions…").clicked() {
                    cmds.push(Cmd::Chmod(names.clone()));
                    ui.close();
                }
                if widgets::add_button(ui, egui::Button::new("Delete").shortcut_text("Del"))
                    .clicked()
                {
                    cmds.push(Cmd::Delete(side, names.clone()));
                    ui.close();
                }
                ui.separator();
                if widgets::button(ui, "Copy path").clicked() {
                    cmds.push(Cmd::CopyPath(pane.full_path(&e.name)));
                    ui.close();
                }
                if widgets::add_button(ui, egui::Button::new("New folder").shortcut_text("F7"))
                    .clicked()
                {
                    cmds.push(Cmd::NewFolder(side));
                    ui.close();
                }
                if widgets::add_button(ui, egui::Button::new("Refresh").shortcut_text("F5"))
                    .clicked()
                {
                    cmds.push(Cmd::Refresh(side));
                    ui.close();
                }
            });
        }
    });
    if release_on_pane && !taken_by_row {
        if let Some(p) = egui::DragAndDrop::take_payload::<DragPayload>(ui.ctx()) {
            cmds.push(Cmd::Drop((*p).clone(), side));
        }
    }
    // Right-click on the empty part of the list.
    bg.context_menu(|ui| {
        if side == Side::Remote {
            if widgets::menu_item(ui, Icon::File, "Upload files…").clicked() {
                cmds.push(Cmd::PickUpload {
                    folder: false,
                    remote_dir: pane.path.clone(),
                });
                ui.close();
            }
            if widgets::menu_item(ui, Icon::Folder, "Upload folder…").clicked() {
                cmds.push(Cmd::PickUpload {
                    folder: true,
                    remote_dir: pane.path.clone(),
                });
                ui.close();
            }
            if has_terminal && widgets::button(ui, "Open in terminal").clicked() {
                cmds.push(Cmd::CdInTerminal(pane.path.clone()));
                ui.close();
            }
            ui.separator();
        } else if pane.path != sftp::DRIVES && widgets::button(ui, "Show in folder").clicked() {
            cmds.push(Cmd::ShowInFolder(pane.path.clone()));
            ui.close();
        }
        if widgets::add_button(ui, egui::Button::new("New folder").shortcut_text("F7")).clicked() {
            cmds.push(Cmd::NewFolder(side));
            ui.close();
        }
        if widgets::add_button(ui, egui::Button::new("Refresh").shortcut_text("F5")).clicked() {
            cmds.push(Cmd::Refresh(side));
            ui.close();
        }
        if widgets::button(ui, "Copy path").clicked() {
            cmds.push(Cmd::CopyPath(pane.path.clone()));
            ui.close();
        }
    });
    if pane.loading && !pane.entries.is_empty() {
        ui.painter().text(
            Pos2::new(rect.right() - 10.0, hr.center().y),
            Align2::RIGHT_CENTER,
            "Loading…",
            super::style::font_meta(ui),
            chrome.text_muted,
        );
    }
}

fn keyboard(ui: &mut Ui, pane: &mut Pane, side: Side, cmds: &mut Vec<Cmd>) {
    let n = pane.view.len();
    let (keys, mods): (Vec<Key>, Modifiers) = ui.input(|i| {
        (
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key, pressed: true, ..
                    } => Some(*key),
                    _ => None,
                })
                .collect(),
            i.modifiers,
        )
    });
    for key in keys {
        match key {
            Key::ArrowDown | Key::ArrowUp | Key::Home | Key::End | Key::PageDown | Key::PageUp
                if n > 0 =>
            {
                let cur = pane.cursor.unwrap_or(0) as i64;
                let page = 10;
                let next = match key {
                    Key::ArrowDown => cur + 1,
                    Key::ArrowUp => cur - 1,
                    Key::PageDown => cur + page,
                    Key::PageUp => cur - page,
                    Key::Home => 0,
                    _ => n as i64 - 1,
                }
                .clamp(0, n as i64 - 1) as usize;
                if pane.cursor.is_none() {
                    pane.select_only(0);
                } else if mods.shift {
                    pane.select_range(next);
                } else {
                    pane.select_only(next);
                }
                pane.scroll_to_cursor = true;
            }
            Key::Enter if mods.command => cmds.push(Cmd::Transfer(side, pane.selection())),
            Key::Enter => {
                if let Some(c) = pane.cursor {
                    cmds.push(Cmd::Open(side, c));
                }
            }
            // As in the Finder; many Mac keyboards have no Delete key.
            Key::Backspace if mods.mac_cmd => cmds.push(Cmd::Delete(side, pane.selection())),
            Key::Backspace => cmds.push(Cmd::Up(side)),
            Key::F5 => cmds.push(Cmd::Refresh(side)),
            Key::R if mods.command => cmds.push(Cmd::Refresh(side)),
            Key::F2 => {
                if let [one] = pane.selection().as_slice() {
                    cmds.push(Cmd::Rename(side, one.clone()));
                }
            }
            Key::F4 if side == Side::Remote => {
                if let [one] = pane.selection().as_slice() {
                    if pane.find(one).is_some_and(|e| !e.is_dir) {
                        cmds.push(Cmd::Edit(pane.full_path(one)));
                    }
                }
            }
            Key::F7 => cmds.push(Cmd::NewFolder(side)),
            Key::Delete => cmds.push(Cmd::Delete(side, pane.selection())),
            Key::A if mods.command => {
                pane.selected = pane
                    .view
                    .iter()
                    .map(|&i| pane.entries[i].name.clone())
                    .collect();
            }
            // Cmd+H hides the whole program on macOS; this is the Finder's key.
            Key::Period if mods.mac_cmd && mods.shift => cmds.push(Cmd::ToggleHidden(side)),
            Key::H if mods.command && !mods.mac_cmd => cmds.push(Cmd::ToggleHidden(side)),
            _ => {}
        }
    }
}

/// Shows or hides hidden files.
const HIDDEN_KEYS: &str = if cfg!(target_os = "macos") {
    "Cmd+Shift+."
} else {
    "Ctrl+H"
};

/// The folder path as clickable segments; click the empty space (or press
/// Ctrl+L while the pane has focus) to type a path instead.
fn path_bar(ui: &mut Ui, pane: &mut Pane, tab_id: u64, chrome: &Tokens, cmds: &mut Vec<Cmd>) {
    let side = pane.side;
    let edit_id = Id::unique(("fm_path_edit", tab_id, side as u8));
    let mut editing = ui.data(|d| d.get_temp::<bool>(edit_id)).unwrap_or(false);
    let area = ui.available_rect_before_wrap();
    if editing {
        let r = ui.add(
            egui::TextEdit::singleline(&mut pane.path_edit)
                .id(edit_id.with("text"))
                .desired_width(ui.available_width())
                .font(egui::TextStyle::Monospace)
                .hint_text("Path, Enter to open"),
        );
        if !r.has_focus() && !r.lost_focus() {
            r.request_focus();
        }
        if r.lost_focus() {
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                cmds.push(Cmd::Navigate(side, pane.path_edit.trim().to_string()));
            } else {
                pane.path_edit = pane.path.clone();
            }
            editing = false;
        }
        ui.data_mut(|d| d.insert_temp(edit_id, editing));
        return;
    }

    // Segments: (label, full path to open).
    let path = pane.path.clone();
    let mut segs: Vec<(String, String)> = Vec::new();
    match side {
        Side::Remote => {
            segs.push(("/".into(), "/".into()));
            let mut acc = String::new();
            for part in path.split('/').filter(|p| !p.is_empty()) {
                acc.push('/');
                acc.push_str(part);
                segs.push((part.to_string(), acc.clone()));
            }
        }
        Side::Local => {
            let p = std::path::Path::new(&path);
            let mut acc = std::path::PathBuf::new();
            for c in p.components() {
                acc.push(c.as_os_str());
                let label = match c {
                    std::path::Component::Prefix(px) => {
                        px.as_os_str().to_string_lossy().into_owned()
                    }
                    std::path::Component::RootDir => continue,
                    other => other.as_os_str().to_string_lossy().into_owned(),
                };
                let mut target = acc.clone();
                if matches!(c, std::path::Component::Prefix(_)) {
                    target.push(std::path::MAIN_SEPARATOR_STR);
                }
                segs.push((label, target.to_string_lossy().into_owned()));
            }
        }
    }
    // Too long: keep the last segments that fit, behind an ellipsis.
    let font = super::style::font_data(ui);
    let sep_w = 14.0;
    let widths: Vec<f32> = segs
        .iter()
        .map(|(l, _)| {
            ui.fonts_mut(|f| f.layout_no_wrap(l.clone(), font.clone(), chrome.text_primary))
                .size()
                .x
                + 8.0
                + sep_w
        })
        .collect();
    let budget = (area.width() - 24.0).max(40.0);
    let mut first = 0;
    while first + 1 < segs.len() && widths[first..].iter().sum::<f32>() > budget {
        first += 1;
    }

    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if first > 0 {
            ui.label(
                RichText::new("…")
                    .font(font.clone())
                    .color(chrome.text_muted),
            );
            ui.label(
                RichText::new(" / ")
                    .font(font.clone())
                    .color(chrome.text_muted),
            );
        }
        let last = segs.len().saturating_sub(1);
        for (i, (label, target)) in segs.iter().enumerate().skip(first) {
            let color = if i == last {
                chrome.text_primary
            } else {
                chrome.text_secondary
            };
            let b = widgets::add_button(
                ui,
                egui::Button::new(RichText::new(label).font(font.clone()).color(color))
                    .frame_when_inactive(false)
                    .min_size(Vec2::new(0.0, size::ICON_BUTTON - 4.0)),
            )
            .on_hover_text(target.as_str());
            if b.clicked() && i != last {
                cmds.push(Cmd::Navigate(side, target.clone()));
            }
            if i != last && !(side == Side::Remote && i == 0) {
                ui.label(
                    RichText::new(" / ")
                        .font(font.clone())
                        .color(chrome.text_muted),
                );
            }
        }
    });
    // The empty space after the path switches to typing.
    let rest = Rect::from_min_max(
        Pos2::new(row.response.rect.right() + 2.0, area.top()),
        area.right_bottom(),
    );
    if rest.width() > 4.0 {
        let r = ui
            .interact(rest, edit_id.with("rest"), Sense::click())
            .on_hover_text(super::keys::shown("Click to type a path (Ctrl+L)"));
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        if r.clicked() {
            pane.path_edit = pane.path.clone();
            ui.data_mut(|d| d.insert_temp(edit_id, true));
        }
    }
}

/// Starts typing a path in a pane's path bar.
fn edit_path(ctx: &egui::Context, pane: &mut Pane, tab_id: u64) {
    pane.path_edit = pane.path.clone();
    let id = Id::unique(("fm_path_edit", tab_id, pane.side as u8));
    ctx.data_mut(|d| d.insert_temp(id, true));
}

enum SwitchEvent {
    Show(Side),
    /// Rows from the other side were dropped on this segment.
    Drop(DragPayload, Side),
}

/// The flat `Local | Remote` segmented switch of the single-pane layout.
/// Dropping dragged rows on the other segment transfers them.
fn side_switch(ui: &mut Ui, active: Side, tab_id: u64, t: &Tokens) -> Option<SwitchEvent> {
    let mut event = None;
    let frame = egui::Frame::NONE
        .fill(t.bg_input)
        .corner_radius(CornerRadius::same(super::tokens::radius::CONTROL))
        .inner_margin(egui::Margin::same(2));
    frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (side, label, icon) in [
            (Side::Local, "Local", Icon::Monitor),
            (Side::Remote, "Remote", Icon::Server),
        ] {
            let on = side == active;
            let text =
                RichText::new(label).color(if on { t.text_primary } else { t.text_secondary });
            let b = egui::Button::new((icons::atom(icon), text))
                .fill(if on {
                    t.bg_selected
                } else {
                    Color32::TRANSPARENT
                })
                .frame_when_inactive(on)
                .min_size(Vec2::new(84.0, size::ICON_BUTTON - 4.0));
            let r = ui.add(b);
            if r.clicked() && !on {
                event = Some(SwitchEvent::Show(side));
            }
            // A drag from the visible pane onto the other segment.
            let dragging = egui::DragAndDrop::payload::<DragPayload>(ui.ctx())
                .filter(|p| p.tab_id == tab_id && p.side != side);
            if dragging.is_some() && r.contains_pointer() {
                ui.painter().rect_stroke(
                    r.rect,
                    CornerRadius::same(super::tokens::radius::CONTROL),
                    Stroke::new(1.0, t.text_muted),
                    StrokeKind::Inside,
                );
                if ui.input(|i| i.pointer.any_released()) {
                    if let Some(p) = egui::DragAndDrop::take_payload::<DragPayload>(ui.ctx()) {
                        event = Some(SwitchEvent::Drop((*p).clone(), side));
                    }
                }
            }
            r.on_hover_text(match side {
                Side::Local => "Files on this computer. Drop remote rows here to download.",
                Side::Remote => "Files on the server. Drop local rows here to upload.",
            });
        }
    });
    event
}

#[cfg(test)]
mod transfer_plan_tests {
    use super::*;

    fn set(names: &[&str]) -> HashSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn unique_names_keep_the_extension() {
        assert_eq!(
            unique_name("report.pdf", &set(&["report.pdf"])),
            "report (1).pdf"
        );
        assert_eq!(
            unique_name("report.pdf", &set(&["report.pdf", "report (1).pdf"])),
            "report (2).pdf"
        );
        assert_eq!(unique_name("logs", &set(&["logs"])), "logs (1)");
        assert_eq!(unique_name(".bashrc", &set(&[".bashrc"])), ".bashrc (1)");
        assert_eq!(unique_name("a.tar.gz", &set(&["a.tar.gz"])), "a.tar (1).gz");
    }

    #[test]
    fn uploads_go_into_the_given_remote_folder() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "x").unwrap();
        let sub = dir.path().join("photos");
        std::fs::create_dir(&sub).unwrap();
        let plans = plan_upload(&[file.clone(), sub.clone()], "/srv/www");
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].remote, "/srv/www/notes.txt");
        assert!(!plans[0].is_dir);
        assert_eq!(plans[1].remote, "/srv/www/photos");
        assert!(plans[1].is_dir, "folders upload recursively");
        assert_eq!(plans[0].dest_dir(), "/srv/www");
        assert_eq!(plans[0].dest_name(), "notes.txt");
        let renamed = plans[0].renamed("notes (1).txt");
        assert_eq!(renamed.remote, "/srv/www/notes (1).txt");
        assert_eq!(renamed.local, file, "the source stays the same");
    }

    #[test]
    fn downloads_go_into_the_given_local_folder() {
        let dir = std::path::Path::new("/home/me/Downloads");
        let plans = plan_download(
            &[
                ("/var/log/syslog".into(), false),
                ("/etc/nginx".into(), true),
            ],
            dir,
        );
        assert_eq!(plans[0].local, dir.join("syslog"));
        assert_eq!(plans[1].local, dir.join("nginx"));
        assert!(plans[1].is_dir);
        let renamed = plans[0].renamed("syslog (1)");
        assert_eq!(renamed.local, dir.join("syslog (1)"));
        assert_eq!(renamed.remote, "/var/log/syslog");
    }
}

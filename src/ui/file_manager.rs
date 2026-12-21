//! The dual-pane file manager: local files on the left, the server's on the
//! right, the transfer list below.
//!
//! Listing and file operations never block the UI: local ones run on the
//! blocking pool, remote ones as tasks on the network runtime, and both
//! report back through a channel drained every frame.

use super::style::Chrome;
use super::widgets;
use crate::core::settings::SftpSettings;
use crate::sftp::transfer::{Direction, JobState, TransferQueue};
use crate::sftp::Remote;
use crate::sftp::{self, Entry};
use crate::utils::process_stats::format_bytes;
use crate::utils::time::format_local;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, EventFilter, FontId, Id, Key, Layout, Modifiers,
    Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
};
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

const ROW_H: f32 = 22.0;
const TOOLBAR_H: f32 = 56.0;
const HEADER_H: f32 = 20.0;
const QUEUE_ROW_H: f32 = 40.0;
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
    Overwrite {
        from: Side,
        names: Vec<String>,
        conflicts: Vec<String>,
    },
}

/// What the file manager needs from the app for one frame.
pub struct FmCtx<'a> {
    pub tab_id: u64,
    pub sftp: Option<Remote>,
    /// Shown in the remote pane while there is no SFTP session.
    pub sftp_status: Option<(String, bool)>,
    pub transfers: &'a mut TransferQueue,
    pub settings: &'a SftpSettings,
    pub chrome: Chrome,
    /// View › Panels › Transfer queue.
    pub show_queue: bool,
}

#[derive(Default)]
pub struct FmOutput {
    /// The user asked to (re)open SFTP on the connection.
    pub request_sftp: bool,
}

/// Commands collected while drawing a pane, applied afterwards.
enum Cmd {
    Navigate(Side, String),
    Up(Side),
    Refresh(Side),
    Home(Side),
    Open(Side, usize),
    Transfer(Side, Vec<String>),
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
    /// Share of the tab used by the file manager when beside a terminal.
    pub ratio: f32,
    local: Pane,
    remote: Pane,
    remote_start: String,
    remote_started: bool,
    local_started: bool,
    active: Side,
    tx: Sender<FmEvent>,
    rx: Receiver<FmEvent>,
    dialog: Option<FmDialog>,
    queue_open: bool,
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
            ratio: 0.45,
            local: Pane::new(Side::Local, local, settings.show_hidden),
            remote: Pane::new(Side::Remote, String::new(), settings.show_hidden),
            remote_start,
            remote_started: false,
            local_started: false,
            active: Side::Remote,
            tx,
            rx,
            dialog: None,
            queue_open: true,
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
                rt.spawn(async move {
                    let r = async {
                        let p = sftp::remote_canonical(&s, &path).await?;
                        let list = sftp::list_remote(&s, &p).await?;
                        anyhow::Ok((p, list))
                    }
                    .await;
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

    fn poll(&mut self, sftp: &Option<Remote>) {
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
            }
        }
    }

    /// Queues transfers of `names` from `from` to the other side, asking
    /// first if that would overwrite something.
    fn transfer(&mut self, from: Side, names: Vec<String>, fc: &mut FmCtx, confirmed: bool) {
        if names.is_empty() {
            return;
        }
        if fc.sftp.is_none() {
            self.message = Some(("Not connected.".into(), true, Instant::now()));
            return;
        }
        if from == Side::Local && self.local.path == sftp::DRIVES {
            return;
        }
        let to = match from {
            Side::Local => &self.remote,
            Side::Remote => &self.local,
        };
        if !confirmed && fc.settings.confirm_overwrite {
            let conflicts: Vec<String> = names
                .iter()
                .filter(|n| to.find(n).is_some())
                .cloned()
                .collect();
            if !conflicts.is_empty() {
                self.dialog = Some(FmDialog::Overwrite {
                    from,
                    names,
                    conflicts,
                });
                return;
            }
        }
        let src = match from {
            Side::Local => &self.local,
            Side::Remote => &self.remote,
        };
        for name in &names {
            let is_dir = src.find(name).is_some_and(|e| e.is_dir);
            let local = sftp::local_join(&self.local.path, name);
            let remote = sftp::remote_join(&self.remote.path, name);
            let dir = match from {
                Side::Local => Direction::Upload,
                Side::Remote => Direction::Download,
            };
            fc.transfers.add(fc.tab_id, dir, local, remote, is_dir);
        }
        self.queue_open = true;
    }

    /// Uploads files dropped from the operating system.
    fn upload_paths(&mut self, paths: Vec<std::path::PathBuf>, fc: &mut FmCtx) {
        if fc.sftp.is_none() {
            self.message = Some(("Not connected.".into(), true, Instant::now()));
            return;
        }
        for p in paths {
            let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let remote = sftp::remote_join(&self.remote.path, &name);
            fc.transfers
                .add(fc.tab_id, Direction::Upload, p.clone(), remote, p.is_dir());
        }
        self.queue_open = true;
    }

    pub fn show(&mut self, ui: &mut Ui, fc: &mut FmCtx) -> FmOutput {
        let mut out = FmOutput::default();
        self.poll(&fc.sftp);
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

        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, Sense::hover());
        let chrome = fc.chrome;
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, chrome.app_bg);

        // Transfer list at the bottom.
        let tab_jobs = fc
            .transfers
            .jobs
            .iter()
            .filter(|j| j.tab_id == fc.tab_id)
            .count();
        let queue_h = if tab_jobs == 0 || !fc.show_queue {
            0.0
        } else if self.queue_open {
            24.0 + (tab_jobs.min(4) as f32) * QUEUE_ROW_H
        } else {
            24.0
        };
        let msg_h = if self.message.is_some() { 24.0 } else { 0.0 };
        let panes_rect = Rect::from_min_max(
            rect.min,
            Pos2::new(rect.right(), rect.bottom() - queue_h - msg_h),
        );
        let (a, b) = if panes_rect.width() >= SIDE_BY_SIDE_MIN {
            let mid = panes_rect.center().x;
            (
                Rect::from_min_max(panes_rect.min, Pos2::new(mid - 2.0, panes_rect.bottom())),
                Rect::from_min_max(Pos2::new(mid + 2.0, panes_rect.top()), panes_rect.max),
            )
        } else {
            let mid = panes_rect.center().y;
            (
                Rect::from_min_max(panes_rect.min, Pos2::new(panes_rect.right(), mid - 2.0)),
                Rect::from_min_max(Pos2::new(panes_rect.left(), mid + 2.0), panes_rect.max),
            )
        };

        let mut cmds = Vec::new();
        for (side, r) in [(Side::Local, a), (Side::Remote, b)] {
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
            let active = self.active == side;
            let pane = match side {
                Side::Local => &mut self.local,
                Side::Remote => &mut self.remote,
            };
            pane_ui(
                &mut child, pane, fc.tab_id, &chrome, active, status, &mut cmds, &mut out,
            );
        }

        // OS file drops upload to the remote folder.
        let dropped: Vec<std::path::PathBuf> = ui.ctx().input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        if !dropped.is_empty() {
            let pointer = ui.ctx().input(|i| i.pointer.latest_pos());
            if pointer.is_none_or(|p| rect.contains(p)) {
                self.upload_paths(dropped, fc);
            }
        }
        let hovering_files = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        if hovering_files {
            ui.painter().rect_stroke(
                b.shrink(2.0),
                CornerRadius::same(4),
                Stroke::new(2.0, chrome.accent),
                StrokeKind::Inside,
            );
            ui.painter().text(
                b.center(),
                Align2::CENTER_CENTER,
                "Drop to upload here",
                FontId::proportional(15.0),
                chrome.accent,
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
                    chrome.danger
                } else {
                    chrome.text_dim
                };
                ui.painter().text(
                    Pos2::new(r.left() + 10.0, r.center().y),
                    Align2::LEFT_CENTER,
                    text,
                    FontId::proportional(12.0),
                    color,
                );
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(1));
            }
        }

        if queue_h > 0.0 {
            let r = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - queue_h), rect.max);
            let mut child = ui.new_child(UiBuilder::new().max_rect(r).id_salt("fm_queue"));
            self.queue_ui(&mut child, fc);
        }

        for c in cmds {
            self.apply(c, fc);
        }
        self.dialog_ui(ui.ctx(), fc);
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
                    self.transfer(side, vec![e.name], fc, false);
                }
            }
            Cmd::Transfer(side, names) => self.transfer(side, names, fc, false),
            Cmd::Drop(p, onto) => {
                if p.tab_id == fc.tab_id && p.side != onto {
                    self.transfer(p.side, p.names, fc, false);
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
        let chrome = fc.chrome;
        let r = ui.max_rect();
        ui.painter()
            .rect_filled(r, CornerRadius::ZERO, chrome.card_bg);
        ui.painter()
            .hline(r.x_range(), r.top(), Stroke::new(1.0, chrome.border));
        let ids: Vec<u64> = fc
            .transfers
            .jobs
            .iter()
            .filter(|j| j.tab_id == fc.tab_id)
            .map(|j| j.id)
            .collect();
        let (up, down) = {
            let mine = fc.transfers.jobs.iter().filter(|j| j.tab_id == fc.tab_id);
            mine.fold((0, 0), |(u, d), j| {
                match (j.state.is_active(), j.direction) {
                    (true, Direction::Upload) => (u + 1, d),
                    (true, Direction::Download) => (u, d + 1),
                    _ => (u, d),
                }
            })
        };
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let arrow = if self.queue_open { "⏷" } else { "⏵" };
            if ui
                .add(egui::Button::new(RichText::new(arrow).size(11.0)).frame(false))
                .clicked()
            {
                self.queue_open = !self.queue_open;
            }
            ui.label(RichText::new("Transfers").strong().size(12.5));
            ui.label(
                RichText::new(format!("{down} download(s) · {up} upload(s) active"))
                    .size(11.5)
                    .color(chrome.text_dim),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                if ui.small_button("Clear finished").clicked() {
                    fc.transfers.clear_finished();
                }
                if up + down > 0 && ui.small_button("Cancel all").clicked() {
                    for id in &ids {
                        fc.transfers.cancel(*id);
                    }
                }
            });
        });
        if !self.queue_open {
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("fm_queue_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for id in ids {
                    let Some(job) = fc.transfers.jobs.iter().find(|j| j.id == id) else {
                        continue;
                    };
                    let p = &job.progress;
                    let (done, total) = (
                        p.done.load(Ordering::Relaxed),
                        p.total.load(Ordering::Relaxed),
                    );
                    let frac = if total > 0 {
                        done as f32 / total as f32
                    } else if job.state == JobState::Done {
                        1.0
                    } else {
                        0.0
                    };
                    let arrow = match job.direction {
                        Direction::Upload => "⏶",
                        Direction::Download => "⏷",
                    };
                    let (state_text, color) = match &job.state {
                        JobState::Queued => ("Queued".to_string(), chrome.text_dim),
                        JobState::Running => ("".to_string(), chrome.accent),
                        JobState::Done => ("Done".to_string(), chrome.success),
                        JobState::Cancelled => ("Cancelled".to_string(), chrome.text_dim),
                        JobState::Failed(e) => (format!("Failed: {e}"), chrome.danger),
                    };
                    let mut detail = format!("{} / {}", format_bytes(done), format_bytes(total));
                    let files_total = p.files_total.load(Ordering::Relaxed);
                    if job.is_dir && files_total > 0 {
                        detail.push_str(&format!(
                            " · file {}/{}",
                            p.files_done.load(Ordering::Relaxed),
                            files_total
                        ));
                    }
                    if let Some(speed) = job.speed().filter(|_| job.state == JobState::Running) {
                        detail.push_str(&format!(" · {}/s", format_bytes(speed as u64)));
                    }
                    let (action_cancel, action_retry, action_remove) = ui
                        .horizontal(|ui| {
                            ui.set_height(QUEUE_ROW_H - 4.0);
                            ui.add_space(8.0);
                            ui.label(RichText::new(arrow).color(color));
                            let mut c = (false, false, false);
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 110.0).max(80.0));
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::Label::new(RichText::new(job.name()).size(12.0))
                                            .truncate(),
                                    );
                                    if !state_text.is_empty() {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&state_text).size(11.0).color(color),
                                            )
                                            .truncate(),
                                        );
                                    }
                                });
                                ui.add(
                                    egui::ProgressBar::new(frac).desired_height(5.0).fill(color),
                                );
                                ui.label(RichText::new(&detail).size(10.5).color(chrome.text_dim));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_space(8.0);
                                if job.state.is_active() {
                                    c.0 = ui.small_button("Cancel").clicked();
                                } else {
                                    c.2 = ui.small_button("✖").on_hover_text("Remove").clicked();
                                    if !matches!(job.state, JobState::Done) {
                                        c.1 = ui.small_button("Retry").clicked();
                                    }
                                }
                            });
                            c
                        })
                        .inner;
                    if action_cancel {
                        fc.transfers.cancel(id);
                    }
                    if action_retry {
                        fc.transfers.retry(id);
                    }
                    if action_remove {
                        fc.transfers.remove(id);
                    }
                }
            });
    }

    fn dialog_ui(&mut self, ctx: &egui::Context, fc: &mut FmCtx) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let chrome = fc.chrome;
        let sftp = fc.sftp.clone();
        let mut keep = true;
        let modal = egui::Modal::new(Id::unique(("fm_dialog", fc.tab_id))).show(ctx, |ui| {
            ui.set_width(400.0);
            match &mut dialog {
                FmDialog::NewFolder { side, name, error } => {
                    ui.label(RichText::new("New folder").size(17.0).strong());
                    ui.add_space(6.0);
                    let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if !enter && !ui.ctx().memory(|m| m.focused().is_some()) {
                        r.request_focus();
                    }
                    if let Some(e) = error {
                        ui.label(RichText::new(e.as_str()).color(chrome.danger));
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
                    ui.label(RichText::new("Rename").size(17.0).strong());
                    ui.add_space(6.0);
                    let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if !enter && !ui.ctx().memory(|m| m.focused().is_some()) {
                        r.request_focus();
                    }
                    if let Some(e) = error {
                        ui.label(RichText::new(e.as_str()).color(chrome.danger));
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
                    ui.label(RichText::new("Delete").size(17.0).strong());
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
                    ui.label(RichText::new("Permissions").size(17.0).strong());
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(if names.len() == 1 {
                            names[0].clone()
                        } else {
                            format!("{} items", names.len())
                        })
                        .color(chrome.text_dim),
                    );
                    ui.add_space(6.0);
                    let before = *mode;
                    egui::Grid::new("chmod_grid").num_columns(4).show(ui, |ui| {
                        ui.label("");
                        for h in ["Read", "Write", "Execute"] {
                            ui.label(RichText::new(h).size(11.5).color(chrome.text_dim));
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
                                .color(chrome.text_dim),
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
                FmDialog::Overwrite {
                    from,
                    names,
                    conflicts,
                } => {
                    ui.label(RichText::new("Replace existing files?").size(17.0).strong());
                    ui.add_space(6.0);
                    let list = conflicts
                        .iter()
                        .take(5)
                        .map(|c| format!("“{c}”"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let more = conflicts.len().saturating_sub(5);
                    ui.label(format!(
                        "{list}{} already exist{} in the destination. Folders are merged; files are replaced.",
                        if more > 0 { format!(" and {more} more") } else { String::new() },
                        if conflicts.len() == 1 { "s" } else { "" },
                    ));
                    ui.add_space(10.0);
                    let mut choice = None;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::danger_button(ui, &chrome, "Replace").clicked() {
                            choice = Some(2);
                        }
                        if widgets::secondary_button(ui, "Skip existing").clicked() {
                            choice = Some(1);
                        }
                        if widgets::secondary_button(ui, "Cancel").clicked() {
                            choice = Some(0);
                        }
                    });
                    if let Some(c) = choice {
                        let from = *from;
                        let mut names = std::mem::take(names);
                        if c == 1 {
                            names.retain(|n| !conflicts.contains(n));
                        }
                        keep = false;
                        if c > 0 {
                            // The dialog is taken; transfer() may not reopen it.
                            self.transfer(from, names, fc, true);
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

fn ok_cancel(ui: &mut Ui, chrome: &Chrome, ok: &str, enter: bool) -> Option<bool> {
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
    chrome: &Chrome,
    active: bool,
    status: Option<(String, bool)>,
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
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(2),
        Stroke::new(
            1.0,
            if focused || active {
                chrome
                    .accent
                    .gamma_multiply(if focused { 0.8 } else { 0.3 })
            } else {
                chrome.border
            },
        ),
        StrokeKind::Inside,
    );

    // Toolbar.
    let tb = Rect::from_min_size(rect.min, Vec2::new(rect.width(), TOOLBAR_H / 2.0));
    let path_row = Rect::from_min_size(
        Pos2::new(rect.left(), rect.top() + TOOLBAR_H / 2.0),
        Vec2::new(rect.width(), TOOLBAR_H / 2.0),
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(tb.shrink2(Vec2::new(6.0, 3.0)))
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            let label = match side {
                Side::Local => "Local",
                Side::Remote => "Remote",
            };
            ui.label(RichText::new(label).strong().size(12.0));
            let has_parent = pane.parent().is_some();
            if ui
                .add_enabled(has_parent, egui::Button::new("⏶").small())
                .on_hover_text("Up one folder (Backspace)")
                .clicked()
            {
                cmds.push(Cmd::Up(side));
            }
            if ui.small_button("⟳").on_hover_text("Refresh (F5)").clicked() {
                cmds.push(Cmd::Refresh(side));
            }
            if ui.small_button("🏠").on_hover_text("Home folder").clicked() {
                cmds.push(Cmd::Home(side));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let eye = if pane.show_hidden {
                    "Hidden: on"
                } else {
                    "Hidden: off"
                };
                if ui
                    .small_button(eye)
                    .on_hover_text("Show hidden files")
                    .clicked()
                {
                    cmds.push(Cmd::ToggleHidden(side));
                }
                if ui
                    .small_button("+ Folder")
                    .on_hover_text("New folder (F7)")
                    .clicked()
                {
                    cmds.push(Cmd::NewFolder(side));
                }
            });
        },
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(path_row.shrink2(Vec2::new(6.0, 2.0)))
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut pane.path_edit)
                    .desired_width(ui.available_width())
                    .font(egui::TextStyle::Monospace)
                    .hint_text("Path — Enter to open"),
            );
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                cmds.push(Cmd::Navigate(side, pane.path_edit.trim().to_string()));
            }
        },
    );

    let body = Rect::from_min_max(Pos2::new(rect.left(), path_row.bottom()), rect.max).shrink(1.0);
    if let Some((text, error)) = status {
        ui.scope_builder(UiBuilder::new().max_rect(body.shrink(16.0)), |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.label(RichText::new(text).color(if error {
                    chrome.danger
                } else {
                    chrome.text_dim
                }));
                if error {
                    ui.add_space(8.0);
                    if ui.button("Try again").clicked() {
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
    let mtime_w = if show_mtime { 118.0 } else { 0.0 };
    let perms_w = if show_perms { 82.0 } else { 0.0 };
    let name_w = (w - size_w - mtime_w - perms_w - 16.0).max(60.0);
    let x_name = body.left() + 8.0;
    let x_size = x_name + name_w;
    let x_mtime = x_size + size_w + 8.0;
    let x_perms = x_mtime + mtime_w;

    // Header.
    let hr = Rect::from_min_size(body.min, Vec2::new(w, HEADER_H));
    ui.painter()
        .rect_filled(hr, CornerRadius::ZERO, chrome.card_bg);
    let arrow = |k: SortKey| {
        if pane.sort == k {
            if pane.ascending {
                " ⏶"
            } else {
                " ⏷"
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
            FontId::proportional(11.5),
            if resp.hovered() {
                chrome.text
            } else {
                chrome.text_dim
            },
        );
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
    if payload_here.is_some() {
        let over = ui
            .ctx()
            .pointer_hover_pos()
            .is_some_and(|p| rect.contains(p));
        if over {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                CornerRadius::same(3),
                Stroke::new(2.0, chrome.accent),
                StrokeKind::Inside,
            );
            if ui.input(|i| i.pointer.any_released()) {
                if let Some(p) = egui::DragAndDrop::take_payload::<DragPayload>(ui.ctx()) {
                    cmds.push(Cmd::Drop((*p).clone(), side));
                }
            }
        }
    }

    // Keyboard.
    if focused {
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
            ui.add(egui::Label::new(RichText::new(e).color(chrome.danger).size(12.0)).truncate());
        });
    }
    if pane.view.is_empty() && !pane.loading && pane.error.is_none() {
        list_ui.add_space(12.0);
        list_ui.vertical_centered(|ui| {
            ui.label(RichText::new("Empty folder").color(chrome.text_dim));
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
                        .selection
                        .gamma_multiply(if focused { 1.0 } else { 0.6 }),
                );
            } else if resp.hovered() {
                ui.painter()
                    .rect_filled(r, CornerRadius::ZERO, chrome.hover_bg);
            }
            if focused && pane.cursor == Some(vi) {
                ui.painter().rect_stroke(
                    r.shrink(0.5),
                    CornerRadius::ZERO,
                    Stroke::new(1.0, chrome.accent.gamma_multiply(0.6)),
                    StrokeKind::Inside,
                );
            }
            let icon = if e.is_dir { "📁" } else { "📄" };
            let color = if e.is_hidden() {
                chrome.text_dim
            } else {
                chrome.text
            };
            let painter = ui.painter_at(r);
            painter.text(
                Pos2::new(x_name, r.center().y),
                Align2::LEFT_CENTER,
                icon,
                FontId::proportional(12.0),
                if e.is_dir {
                    chrome.accent
                } else {
                    chrome.text_dim
                },
            );
            let name_font = FontId::proportional(12.5);
            let name_galley = painter.layout(
                if e.is_link {
                    format!("{} ↪", e.name)
                } else {
                    e.name.clone()
                },
                name_font,
                color,
                f32::INFINITY,
            );
            let name_clip = Rect::from_min_max(
                Pos2::new(x_name + 20.0, r.top()),
                Pos2::new(x_size - 6.0, r.bottom()),
            );
            ui.painter_at(name_clip).galley(
                Pos2::new(x_name + 20.0, r.center().y - name_galley.size().y / 2.0),
                name_galley,
                color,
            );
            if !e.is_dir {
                painter.text(
                    Pos2::new(x_size + size_w - 4.0, r.center().y),
                    Align2::RIGHT_CENTER,
                    format_bytes(e.size),
                    FontId::proportional(11.5),
                    chrome.text_dim,
                );
            }
            if show_mtime {
                if let Some(t) = e.mtime {
                    painter.text(
                        Pos2::new(x_mtime, r.center().y),
                        Align2::LEFT_CENTER,
                        format_local(t),
                        FontId::proportional(11.5),
                        chrome.text_dim,
                    );
                }
            }
            if show_perms {
                if let Some(p) = e.perms {
                    painter.text(
                        Pos2::new(x_perms, r.center().y),
                        Align2::LEFT_CENTER,
                        sftp::perms_string(p & 0o777),
                        FontId::monospace(11.0),
                        chrome.text_dim,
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
                if e.is_dir && one && ui.button("Open").clicked() {
                    cmds.push(Cmd::Open(side, vi));
                    ui.close();
                }
                let verb = match side {
                    Side::Local => "Upload",
                    Side::Remote => "Download",
                };
                if ui
                    .add(egui::Button::new(verb).shortcut_text("Ctrl+Enter"))
                    .clicked()
                {
                    cmds.push(Cmd::Transfer(side, names.clone()));
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(one, egui::Button::new("Rename").shortcut_text("F2"))
                    .clicked()
                {
                    cmds.push(Cmd::Rename(side, e.name.clone()));
                    ui.close();
                }
                if side == Side::Remote && ui.button("Permissions…").clicked() {
                    cmds.push(Cmd::Chmod(names.clone()));
                    ui.close();
                }
                if ui
                    .add(egui::Button::new("Delete").shortcut_text("Del"))
                    .clicked()
                {
                    cmds.push(Cmd::Delete(side, names.clone()));
                    ui.close();
                }
                ui.separator();
                if ui.button("Copy path").clicked() {
                    cmds.push(Cmd::CopyPath(pane.full_path(&e.name)));
                    ui.close();
                }
                if ui
                    .add(egui::Button::new("New folder").shortcut_text("F7"))
                    .clicked()
                {
                    cmds.push(Cmd::NewFolder(side));
                    ui.close();
                }
                if ui
                    .add(egui::Button::new("Refresh").shortcut_text("F5"))
                    .clicked()
                {
                    cmds.push(Cmd::Refresh(side));
                    ui.close();
                }
            });
        }
    });
    if pane.loading && !pane.entries.is_empty() {
        ui.painter().text(
            Pos2::new(rect.right() - 10.0, hr.center().y),
            Align2::RIGHT_CENTER,
            "Loading…",
            FontId::proportional(11.0),
            chrome.text_dim,
        );
    }
    let _ = Color32::TRANSPARENT;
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
            Key::Backspace => cmds.push(Cmd::Up(side)),
            Key::F5 => cmds.push(Cmd::Refresh(side)),
            Key::R if mods.command => cmds.push(Cmd::Refresh(side)),
            Key::F2 => {
                if let [one] = pane.selection().as_slice() {
                    cmds.push(Cmd::Rename(side, one.clone()));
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
            Key::H if mods.command => cmds.push(Cmd::ToggleHidden(side)),
            _ => {}
        }
    }
}

/// Short status for the status bar: "Transfers: 2 ⏷ 1 ⏶" or "idle".
pub fn transfer_summary(q: &TransferQueue) -> String {
    let (up, down) = q.active_counts();
    if up + down == 0 {
        "Transfers: idle".into()
    } else {
        let mut parts = Vec::new();
        if down > 0 {
            parts.push(format!("{down} download(s)"));
        }
        if up > 0 {
            parts.push(format!("{up} upload(s)"));
        }
        format!("Transfers: {}", parts.join(" · "))
    }
}

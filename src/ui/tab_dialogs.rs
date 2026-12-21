//! Tab management views: the New Tab landing page, the hidden-tabs manager
//! and the searchable tab switcher.

use super::actions::Action;
use super::icons::{self, Icon};
use super::session_tab::state_style;
use super::style;
use super::tokens::{radius, size, Tokens};
use super::widgets;
use crate::app::NexTermApp;
use crate::core::session::{OsKind, Protocol, SessionConfig};
use crate::core::workspace::{Tab, TabKind};
use eframe::egui::{self, Align, Align2, CornerRadius, Key, Layout, RichText, Sense, Ui};
use std::collections::HashSet;
use std::time::SystemTime;
use uuid::Uuid;

/// State of the hidden-tabs manager: which rows are ticked.
#[derive(Default)]
pub struct HiddenTabs {
    pub selected: HashSet<u64>,
}

/// Text typed on the landing page.
#[derive(Default)]
pub struct Landing {
    pub quick: String,
    /// Highlighted row (arrow keys); `None` = the input.
    pub cursor: Option<usize>,
    pub focused: bool,
}

/// One tab as the manager and switcher list it.
struct Row {
    id: u64,
    name: String,
    host: String,
    user: String,
    protocol: Option<Protocol>,
    status: (egui::Color32, String),
    hidden_at: Option<SystemTime>,
}

fn row(app: &NexTermApp, tab: &Tab) -> Row {
    let session = match tab.kind {
        TabKind::Session(id) => app.sessions.get(id),
        _ => None,
    };
    let protocol = match tab.kind {
        TabKind::LocalShell => Some(Protocol::LocalShell),
        _ => session.map(|s| s.protocol),
    };
    let status = match app.terminals.get(&tab.id) {
        Some(t) => state_style(&app.chrome, &t.state),
        None if tab.kind.is_connection() => (app.chrome.text_secondary, "Not connected".into()),
        None => (app.chrome.text_secondary, "—".into()),
    };
    Row {
        id: tab.id,
        name: app.tab_label(tab),
        host: session.map(|s| s.host.clone()).unwrap_or_default(),
        user: session.map(|s| s.username.clone()).unwrap_or_default(),
        protocol,
        status,
        hidden_at: tab.hidden_at,
    }
}

fn ago(t: SystemTime) -> String {
    let s = t.elapsed().map(|d| d.as_secs()).unwrap_or(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

pub fn show(ctx: &egui::Context, app: &mut NexTermApp) {
    if app.view.hidden_tabs.is_some() {
        hidden_manager(ctx, app);
    }
    if app.view.tab_switcher.is_some() {
        super::command_palette::show(ctx, app);
    }
}

// ----- hidden tabs ------------------------------------------------------------

fn hidden_manager(ctx: &egui::Context, app: &mut NexTermApp) {
    let chrome = app.chrome;
    let rows: Vec<Row> = app.workspace.hidden().map(|t| row(app, t)).collect();
    let Some(state) = app.view.hidden_tabs.as_mut() else {
        return;
    };
    state.selected.retain(|id| rows.iter().any(|r| r.id == *id));
    let mut actions = Vec::new();
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("hidden_tabs")).show(ctx, |ui| {
        ui.set_width(720.0);
        ui.heading("Hidden tabs");
        ui.label(
            RichText::new(
                "Hidden tabs stay open: connections, programs and scrollback keep running.",
            )
            .color(chrome.text_secondary),
        );
        ui.add_space(8.0);
        if rows.is_empty() {
            ui.label("No hidden tabs. Right-click a tab and choose Hide tab (Ctrl+Shift+H).");
        } else {
            egui::ScrollArea::vertical()
                .max_height(360.0)
                .show(ui, |ui| {
                    egui::Grid::new("hidden_grid")
                        .num_columns(9)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            let all = rows.iter().all(|r| state.selected.contains(&r.id));
                            let mut all_t = all;
                            if ui.checkbox(&mut all_t, "").changed() {
                                state.selected = if all_t {
                                    rows.iter().map(|r| r.id).collect()
                                } else {
                                    HashSet::new()
                                };
                            }
                            for h in ["Tab", "Host", "User", "Protocol", "Status", "Hidden"] {
                                ui.label(RichText::new(h).strong());
                            }
                            ui.label("");
                            ui.label("");
                            ui.end_row();
                            for r in &rows {
                                let mut on = state.selected.contains(&r.id);
                                if ui.checkbox(&mut on, "").changed() {
                                    if on {
                                        state.selected.insert(r.id);
                                    } else {
                                        state.selected.remove(&r.id);
                                    }
                                }
                                ui.label(&r.name);
                                ui.label(&r.host);
                                ui.label(&r.user);
                                match r.protocol {
                                    Some(p) => ui.label(widgets::mono(p.short(), &chrome)),
                                    None => ui.label(""),
                                };
                                ui.label(RichText::new(&r.status.1).color(r.status.0));
                                ui.label(r.hidden_at.map(ago).unwrap_or_default());
                                if ui.small_button("Restore").clicked() {
                                    actions.push(Action::ShowTabs(vec![r.id]));
                                }
                                if ui.small_button("Close").clicked() {
                                    actions.push(Action::RequestCloseTabs(vec![r.id]));
                                }
                                ui.end_row();
                            }
                        });
                });
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let sel: Vec<u64> = rows
                .iter()
                .filter(|r| state.selected.contains(&r.id))
                .map(|r| r.id)
                .collect();
            if ui
                .add_enabled(!sel.is_empty(), egui::Button::new("Restore selected"))
                .clicked()
            {
                actions.push(Action::ShowTabs(sel.clone()));
            }
            if ui
                .add_enabled(!rows.is_empty(), egui::Button::new("Restore all"))
                .clicked()
            {
                actions.push(Action::ShowAllTabs);
            }
            if ui
                .add_enabled(!sel.is_empty(), egui::Button::new("Close selected"))
                .clicked()
            {
                actions.push(Action::RequestCloseTabs(sel));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::primary_button(ui, &chrome, "Done").clicked() {
                    close = true;
                }
            });
        });
    });
    if modal.should_close() {
        close = true;
    }
    // A confirmation dialog takes over; the manager stays open behind it
    // unless the user closed it.
    if close
        || actions
            .iter()
            .any(|a| matches!(a, Action::RequestCloseTabs(_)))
    {
        app.view.hidden_tabs = None;
    }
    app.actions.extend(actions);
}

// ----- landing page ---------------------------------------------------------------

/// One row of the landing list.
struct LandingRow {
    kind: LandingKind,
    title: String,
    detail: String,
    os: Option<(OsKind, Protocol)>,
    icon: Icon,
    group: &'static str,
}

#[derive(Clone, Copy, PartialEq)]
enum LandingKind {
    Local,
    NewSsh,
    Session(Uuid),
}

/// Rows for the landing list: start actions, then recent and saved
/// sessions filtered by `q` (name, host, user or group).
fn landing_rows(app: &NexTermApp, q: &str) -> Vec<LandingRow> {
    let q = q.trim().to_lowercase();
    let mut out = Vec::new();
    if q.is_empty() {
        out.push(LandingRow {
            kind: LandingKind::Local,
            title: "Local terminal".into(),
            detail: String::new(),
            os: None,
            icon: Icon::Monitor,
            group: "Start",
        });
        out.push(LandingRow {
            kind: LandingKind::NewSsh,
            title: "New SSH session…".into(),
            detail: String::new(),
            os: None,
            icon: Icon::Plus,
            group: "Start",
        });
    }
    let hit = |s: &SessionConfig| {
        q.is_empty()
            || s.name.to_lowercase().contains(&q)
            || s.host.to_lowercase().contains(&q)
            || s.username.to_lowercase().contains(&q)
            || s.group.to_lowercase().contains(&q)
    };
    let recent: Vec<&SessionConfig> = app
        .state
        .recent
        .iter()
        .filter_map(|id| app.sessions.get(*id))
        .filter(|s| hit(s))
        .take(5)
        .collect();
    let mut rest: Vec<&SessionConfig> = app
        .sessions
        .all()
        .iter()
        .filter(|s| hit(s) && !recent.iter().any(|r| r.id == s.id))
        .collect();
    rest.sort_by_key(|s| s.name.to_lowercase());
    for (group, list) in [("Recent", recent), ("Saved sessions", rest)] {
        for s in list.into_iter().take(12) {
            out.push(LandingRow {
                kind: LandingKind::Session(s.id),
                title: s.name.clone(),
                detail: s.endpoint(),
                os: Some((s.os(), s.protocol)),
                icon: widgets::protocol_icon(s.protocol),
                group,
            });
        }
    }
    out
}

/// The New Tab page: one quick-connect / filter input, then plain lists.
/// `tab` is the landing tab it fills (its choice turns that tab into a
/// session or shell), or `None` when no tab is visible.
pub fn landing_page(ui: &mut Ui, app: &mut NexTermApp, tab: Option<u64>) {
    let t = app.chrome;
    let rows = landing_rows(app, &app.view.landing.quick);
    let (up, down) = ui.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
    let mut pick: Option<LandingKind> = None;
    egui::ScrollArea::vertical()
        .id_salt(("landing", tab))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = ui.available_size();
            let width = (avail.x - 64.0).clamp(280.0, 640.0);
            let left = ((avail.x - width) * 0.38).max(32.0);
            ui.add_space((avail.y * 0.16).clamp(24.0, 160.0));
            ui.horizontal(|ui| {
                ui.add_space(left);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.heading("New tab");
                    ui.label(widgets::meta("Nothing connects until you choose.", &t));
                    ui.add_space(12.0);

                    let state = &mut app.view.landing;
                    let input = widgets::flat_input(
                        ui,
                        &t,
                        &mut state.quick,
                        "Quick connect: user@host:port, or type to filter",
                        Some(Icon::Zap),
                        &format!("landing_quick_{tab:?}"),
                    );
                    if !state.focused {
                        input.request_focus();
                        state.focused = true;
                    }
                    if input.changed() {
                        state.cursor = None;
                    }
                    if input.has_focus() || state.cursor.is_some() {
                        if down && !rows.is_empty() {
                            state.cursor = Some(state.cursor.map_or(0, |c| (c + 1) % rows.len()));
                        }
                        if up && !rows.is_empty() {
                            state.cursor = match state.cursor {
                                None | Some(0) => None,
                                Some(c) => Some(c - 1),
                            };
                        }
                    }
                    if let Some(c) = state.cursor {
                        if c >= rows.len() {
                            state.cursor = None;
                        }
                    }
                    let enter = ui.input(|i| i.key_pressed(Key::Enter))
                        && (input.has_focus() || input.lost_focus() || state.cursor.is_some());
                    if enter {
                        match state.cursor.and_then(|c| rows.get(c)) {
                            Some(r) => pick = Some(r.kind),
                            None if !state.quick.trim().is_empty() => {
                                app.actions.push(Action::QuickConnect {
                                    target: std::mem::take(&mut state.quick),
                                    tab,
                                });
                            }
                            None => {}
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(2.0);
                        ui.label(widgets::meta(
                            "Enter connects over SSH · ↑↓ choose from the list · saved to the “Quick connect” group, no password stored",
                            &t,
                        ));
                    });
                    ui.add_space(12.0);

                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut group = "";
                    for (i, r) in rows.iter().enumerate() {
                        if r.group != group {
                            group = r.group;
                            ui.add_space(8.0);
                            widgets::section_header(ui, &t, group, None, None);
                        }
                        let selected = state.cursor == Some(i);
                        let resp = landing_row(ui, &t, r, selected);
                        if selected && (up || down) {
                            resp.scroll_to_me(None);
                        }
                        if resp.clicked() {
                            pick = Some(r.kind);
                        }
                    }
                    if rows.is_empty() {
                        ui.add_space(8.0);
                        ui.label(widgets::meta(
                            "No saved session matches. Press Enter to quick-connect.",
                            &t,
                        ));
                    }
                    ui.add_space(20.0);
                    ui.label(widgets::meta(
                        "Ctrl+K command palette · Ctrl+Shift+T new tab · Ctrl+Shift+R reopen closed tab · Ctrl+B sidebar",
                        &t,
                    ));
                    ui.add_space(24.0);
                });
            });
        });
    if let Some(kind) = pick {
        app.view.landing.cursor = None;
        app.view.landing.focused = false;
        match kind {
            LandingKind::Local => app.actions.push(Action::OpenLocalShellIn(tab)),
            LandingKind::NewSsh => app.actions.push(Action::NewSession {
                protocol: Protocol::Ssh,
                group: String::new(),
            }),
            LandingKind::Session(id) => {
                app.actions.push(Action::OpenSessionIn { session: id, tab })
            }
        }
    }
}

fn landing_row(ui: &mut Ui, t: &Tokens, r: &LandingRow, selected: bool) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), size::ROW), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let hot = icons::hover_fade(ui, resp.id, resp.hovered());
        let bg = if selected {
            p.rect_filled(rect, CornerRadius::same(radius::CONTROL), t.bg_selected);
            t.bg_selected
        } else if hot > 0.0 {
            p.rect_filled(
                rect,
                CornerRadius::same(radius::CONTROL),
                t.bg_hover.gamma_multiply(hot),
            );
            t.bg_hover
        } else {
            t.bg_app
        };
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 14.0, rect.center().y),
            egui::vec2(size::ICON, size::ICON),
        );
        match r.os {
            Some((os, proto)) => widgets::paint_kind_icon(p, icon_rect, os, proto, t, bg),
            None => icons::paint(p, icon_rect, r.icon, t.text_secondary),
        }
        let x = rect.left() + 32.0;
        let title = p.layout_no_wrap(r.title.clone(), style::font_body(ui), t.text_primary);
        let tw = title.size().x;
        p.galley(
            egui::pos2(x, rect.center().y - title.size().y / 2.0),
            title,
            t.text_primary,
        );
        if !r.detail.is_empty() {
            p.text(
                egui::pos2(x + tw + 12.0, rect.center().y),
                Align2::LEFT_CENTER,
                &r.detail,
                style::font_data(ui),
                t.text_muted,
            );
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// "Terminal zoom: 16 px" over the top-right corner of `rect`, for a moment
/// after a zoom. Repaints only while shown.
pub fn zoom_flash(ui: &Ui, app: &mut NexTermApp, tab: u64, rect: egui::Rect) {
    const SHOW: f32 = 1.2;
    let Some((id, px, at)) = app.view.zoom_flash else {
        return;
    };
    if id != tab {
        return;
    }
    let age = at.elapsed().as_secs_f32();
    if age >= SHOW {
        app.view.zoom_flash = None;
        return;
    }
    let chrome: Tokens = app.chrome;
    let text = format!("Terminal zoom: {px:.0} px");
    let galley = ui
        .painter()
        .layout_no_wrap(text, style::font_body(ui), chrome.text_primary);
    let pad = egui::vec2(10.0, 6.0);
    let box_rect = egui::Rect::from_min_size(
        egui::pos2(
            rect.right() - galley.size().x - pad.x * 2.0 - 12.0,
            rect.top() + 10.0,
        ),
        galley.size() + pad * 2.0,
    );
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::unique(("zoom_flash", tab)),
    ));
    painter.rect(
        box_rect,
        egui::CornerRadius::same(radius::MENU),
        chrome.bg_elevated,
        egui::Stroke::new(1.0, chrome.border_subtle),
        egui::StrokeKind::Inside,
    );
    painter.galley(box_rect.min + pad, galley, chrome.text_primary);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f32(SHOW - age));
}

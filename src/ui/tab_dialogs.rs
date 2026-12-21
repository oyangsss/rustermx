//! Tab management views: the New Tab landing page, the hidden-tabs manager
//! and the searchable tab switcher.

use super::actions::Action;
use super::session_tab::state_style;
use super::style::Chrome;
use super::widgets::{self, protocol_color};
use crate::app::NexTermApp;
use crate::core::session::Protocol;
use crate::core::workspace::{Tab, TabKind};
use eframe::egui::{self, Align, Key, Layout, RichText, Ui};
use std::collections::HashSet;
use std::time::SystemTime;
use uuid::Uuid;

/// State of the hidden-tabs manager: which rows are ticked.
#[derive(Default)]
pub struct HiddenTabs {
    pub selected: HashSet<u64>,
}

/// State of the tab switcher.
#[derive(Default)]
pub struct TabSwitcher {
    pub query: String,
    pub cursor: usize,
    focused: bool,
}

/// Text typed on the landing page.
#[derive(Default)]
pub struct Landing {
    pub quick: String,
    pub filter: String,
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
        None if tab.kind.is_connection() => (app.chrome.text_dim, "Not connected".into()),
        None => (app.chrome.text_dim, "—".into()),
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
        switcher(ctx, app);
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
        ui.label(RichText::new("Hidden tabs").size(17.0).strong());
        ui.label(
            RichText::new(
                "Hidden tabs stay open: connections, programs and scrollback keep running.",
            )
            .color(chrome.text_dim),
        );
        ui.add_space(8.0);
        if rows.is_empty() {
            ui.label("No hidden tabs. Right-click a tab and choose Hide tab (Ctrl+Shift+H).");
        } else {
            egui::ScrollArea::vertical()
                .max_height(360.0)
                .show(ui, |ui| {
                    egui::Grid::new("hidden_grid")
                        .striped(true)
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
                                    Some(p) => {
                                        ui.label(RichText::new(p.label()).color(protocol_color(p)))
                                    }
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

// ----- tab switcher -------------------------------------------------------------

fn switcher(ctx: &egui::Context, app: &mut NexTermApp) {
    let chrome = app.chrome;
    let active = app.workspace.active_id();
    let Some(q) = app
        .view
        .tab_switcher
        .as_ref()
        .map(|s| s.query.to_lowercase())
    else {
        return;
    };
    let rows: Vec<(Row, bool)> = app
        .workspace
        .tabs()
        .iter()
        .map(|t| (row(app, t), t.is_hidden()))
        .filter(|(r, _)| {
            q.is_empty()
                || r.name.to_lowercase().contains(&q)
                || r.host.to_lowercase().contains(&q)
                || r.user.to_lowercase().contains(&q)
        })
        .collect();
    let state = app.view.tab_switcher.as_mut().expect("checked above");
    let mut pick = None;
    let mut close = false;
    let (up, down, enter, esc) = ctx.input(|i| {
        (
            i.key_pressed(Key::ArrowUp),
            i.key_pressed(Key::ArrowDown),
            i.key_pressed(Key::Enter),
            i.key_pressed(Key::Escape),
        )
    });
    if down && !rows.is_empty() {
        state.cursor = (state.cursor + 1) % rows.len();
    }
    if up && !rows.is_empty() {
        state.cursor = (state.cursor + rows.len() - 1) % rows.len();
    }
    state.cursor = state.cursor.min(rows.len().saturating_sub(1));
    if enter {
        pick = rows.get(state.cursor).map(|(r, _)| r.id);
    }
    let modal = egui::Modal::new(egui::Id::unique("tab_switcher")).show(ctx, |ui| {
        ui.set_width(480.0);
        let edit = ui.add(
            egui::TextEdit::singleline(&mut state.query)
                .hint_text("Switch to tab… (name, host or user)")
                .desired_width(f32::INFINITY),
        );
        if !state.focused {
            edit.request_focus();
            state.focused = true;
        }
        if edit.changed() {
            state.cursor = 0;
        }
        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .max_height(380.0)
            .show(ui, |ui| {
                if rows.is_empty() {
                    ui.label(RichText::new("No matching tab").color(chrome.text_dim));
                }
                for (i, (r, hidden)) in rows.iter().enumerate() {
                    let selected = i == state.cursor;
                    let text = {
                        let mut s = r.name.clone();
                        if !r.host.is_empty() {
                            s.push_str(&format!("   {}@{}", r.user, r.host));
                        }
                        if *hidden {
                            s.push_str("   (hidden)");
                        }
                        if Some(r.id) == active {
                            s.push_str("   • current");
                        }
                        s
                    };
                    let resp = ui.add(
                        egui::Button::selectable(
                            selected,
                            RichText::new(text).color(if *hidden {
                                chrome.text_dim
                            } else {
                                chrome.text
                            }),
                        )
                        .min_size(egui::vec2(ui.available_width(), 24.0)),
                    );
                    if selected && (up || down) {
                        resp.scroll_to_me(None);
                    }
                    if resp.clicked() {
                        pick = Some(r.id);
                    }
                }
            });
    });
    if modal.should_close() || esc {
        close = true;
    }
    if let Some(id) = pick {
        app.actions.push(Action::ActivateTab(id));
        close = true;
    }
    if close {
        app.view.tab_switcher = None;
    }
}

// ----- landing page ---------------------------------------------------------------

/// The New Tab page. `tab` is the landing tab it fills (its choice turns
/// that tab into a session or shell), or `None` when no tab is visible.
pub fn landing_page(ui: &mut Ui, app: &mut NexTermApp, tab: Option<u64>) {
    let chrome = app.chrome;
    egui::ScrollArea::vertical()
        .id_salt(("landing", tab))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.set_max_width(560.0);
                ui.add_space(36.0);
                widgets::logo(ui, 40.0, &chrome);
                ui.add_space(6.0);
                ui.label(RichText::new("New tab").size(20.0).strong());
                ui.label(
                    RichText::new("Nothing is connected until you choose.")
                        .color(chrome.text_dim),
                );
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 8.0) / 2.0;
                    if ui
                        .add_sized([w, 44.0], egui::Button::new("🖥  New local terminal"))
                        .clicked()
                    {
                        app.actions.push(Action::OpenLocalShellIn(tab));
                    }
                    if ui
                        .add_sized([w, 44.0], egui::Button::new("🔌  New SSH session…"))
                        .on_hover_text("Create and save an SSH session")
                        .clicked()
                    {
                        app.actions.push(Action::NewSession {
                            protocol: Protocol::Ssh,
                            group: String::new(),
                        });
                    }
                });
                ui.add_space(16.0);
                widgets::card(ui, &chrome, |ui| {
                    ui.label(RichText::new("⚡ Quick connect (SSH)").strong());
                    ui.horizontal(|ui| {
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut app.view.landing.quick)
                                .hint_text("user@host or user@host:port")
                                .desired_width(ui.available_width() - 90.0),
                        );
                        let enter =
                            edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        let go = ui
                            .add_enabled(
                                !app.view.landing.quick.trim().is_empty(),
                                egui::Button::new("Connect"),
                            )
                            .clicked();
                        if (go || enter) && !app.view.landing.quick.trim().is_empty() {
                            app.actions.push(Action::QuickConnect {
                                target: std::mem::take(&mut app.view.landing.quick),
                                tab,
                            });
                        }
                    });
                    ui.label(
                        RichText::new(
                            "Saved in the “Quick connect” group (no password is stored).",
                        )
                        .size(11.0)
                        .color(chrome.text_dim),
                    );
                });
                ui.add_space(12.0);
                widgets::card(ui, &chrome, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("📚 Connect to a saved session").strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut app.view.landing.filter)
                                    .hint_text("Filter")
                                    .desired_width(160.0),
                            );
                        });
                    });
                    let list = saved_sessions(app);
                    if list.is_empty() {
                        ui.label(RichText::new("No saved session matches.").color(chrome.text_dim));
                    }
                    for (id, name, endpoint, protocol) in list {
                        let resp = ui.add(
                            egui::Button::new(
                                RichText::new(format!("{name}    {endpoint}"))
                                    .color(protocol_color(protocol)),
                            )
                            .frame(false)
                            .min_size(egui::vec2(ui.available_width(), 22.0)),
                        );
                        if resp.on_hover_text(protocol.label()).clicked() {
                            app.actions.push(Action::OpenSessionIn { session: id, tab });
                        }
                    }
                });
                ui.add_space(12.0);
                ui.label(
                    RichText::new(
                        "Ctrl+Shift+T new tab · Ctrl+Shift+P switch tab · Ctrl+Shift+R reopen closed tab",
                    )
                    .size(11.0)
                    .color(chrome.text_dim),
                );
            });
        });
}

/// Recent sessions first, then the rest by name; at most 12, filtered.
fn saved_sessions(app: &NexTermApp) -> Vec<(Uuid, String, String, Protocol)> {
    let q = app.view.landing.filter.to_lowercase();
    let mut out: Vec<(Uuid, String, String, Protocol)> = Vec::new();
    let recent = app
        .state
        .recent
        .iter()
        .filter_map(|id| app.sessions.get(*id));
    let mut rest: Vec<_> = app.sessions.all().iter().collect();
    rest.sort_by_key(|s| s.name.to_lowercase());
    for s in recent.chain(rest) {
        if out.iter().any(|(id, ..)| *id == s.id) {
            continue;
        }
        let hit = q.is_empty()
            || s.name.to_lowercase().contains(&q)
            || s.host.to_lowercase().contains(&q)
            || s.group.to_lowercase().contains(&q);
        if hit {
            out.push((s.id, s.name.clone(), s.endpoint(), s.protocol));
        }
        if out.len() >= 12 {
            break;
        }
    }
    out
}

/// "Terminal zoom: 16 px" over the top-right corner of `rect`, for a moment
/// after a zoom. Repaints only while shown.
pub fn zoom_flash(ui: &Ui, app: &mut NexTermApp, tab: u64, rect: egui::Rect) {
    const SHOW: f32 = 1.2;
    let Some((id, size, at)) = app.view.zoom_flash else {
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
    let chrome: Chrome = app.chrome;
    let text = format!("Terminal zoom: {size:.0} px");
    let galley =
        ui.painter()
            .layout_no_wrap(text, egui::FontId::proportional(13.0), chrome.on_accent);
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
    painter.rect_filled(box_rect, egui::CornerRadius::same(6), chrome.accent);
    painter.galley(box_rect.min + pad, galley, chrome.on_accent);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f32(SHOW - age));
}

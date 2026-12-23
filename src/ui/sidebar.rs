//! Left sidebar: search, favorites, recent sessions and the group tree.
//! Sessions can be dragged onto groups to move them.
//!
//! Rows are one line: OS mark and name. The endpoint appears in mono on
//! hover (or as a second line with "Show host in sidebar"). Only sessions
//! with a live tab get a status dot.

use super::actions::Action;
use super::icons::{self, Icon};
use super::motion;
use super::style;
use super::tokens::{radius, size, Status, Tokens};
use super::widgets;
use crate::app::RustermXApp;
use crate::core::session::{group_leaf, Protocol, SessionConfig};
use crate::session::exporter::ExportSelection;
use crate::session::manager::{SessionSort, SessionStore};
use eframe::egui::{
    self, CornerRadius, Id, Key, LayerId, Order, RichText, Sense, Stroke, StrokeKind, Ui,
};
use std::collections::HashMap;
use uuid::Uuid;

/// Drag-and-drop payload for moving a session between groups.
#[derive(Clone, Copy)]
struct SessionDrag(Uuid);

struct RowCtx<'a> {
    store: &'a SessionStore,
    actions: &'a mut Vec<Action>,
    selected: &'a mut Option<Uuid>,
    t: Tokens,
    show_host: bool,
    sort: SessionSort,
    status: HashMap<Uuid, Status>,
}

pub fn show(ui: &mut Ui, app: &mut RustermXApp, modal: bool) {
    let t = app.chrome;
    let width = app.settings.appearance.sidebar_width;
    // Slides in and out (View › Sidebar).
    let mut open = app.settings.appearance.show_sidebar;
    let resp = egui::Panel::left("sidebar")
        .drag_to_open(false)
        .resizable(true)
        .default_size(width)
        .size_range(160.0..=520.0)
        .frame(
            egui::Frame::NONE
                .fill(t.bg_panel)
                .stroke(Stroke::new(1.0, t.border_subtle))
                .inner_margin(egui::Margin::symmetric(6, 6)),
        )
        .show_collapsible(ui, &mut open, |ui| {
            if modal {
                ui.disable();
            }
            header_row(ui, app);
            search_box(ui, app);
            ui.add_space(4.0);

            egui::Panel::bottom("sidebar_footer")
                .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                    left: 0,
                    right: 0,
                    top: 4,
                    bottom: 0,
                }))
                .show(ui, |ui| footer(ui, app));

            let status = app.session_statuses();
            let RustermXApp {
                sessions,
                actions,
                view,
                state,
                settings,
                ..
            } = app;
            let mut rc = RowCtx {
                store: sessions,
                actions,
                selected: &mut view.selected_session,
                t,
                show_host: settings.appearance.sidebar_show_host,
                sort: state.sort,
                status,
            };
            egui::ScrollArea::vertical()
                .id_salt("sidebar_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let query = view.search.trim();
                    if !query.is_empty() {
                        search_results(ui, &mut rc, query);
                    } else {
                        session_tree(ui, &mut rc, &state.recent);
                    }
                });
        });
    drag_preview(ui.ctx(), app);
    // Keep the width the user dragged to (not one from the animation).
    let sliding = ui.ctx().input(|i| i.time) - toggled_at(ui, app) < 0.5;
    let (Some(resp), true, false) = (resp, app.settings.appearance.show_sidebar, sliding) else {
        return;
    };
    let w = resp.response.rect.width();
    if (w - width).abs() > 0.5 && w.is_finite() {
        app.settings.appearance.sidebar_width = w.round();
        app.mark_settings_dirty();
    }
}

/// When the sidebar was last shown or hidden (program time).
fn toggled_at(ui: &Ui, app: &RustermXApp) -> f64 {
    let shown = app.settings.appearance.show_sidebar;
    let now = ui.input(|i| i.time);
    let id = Id::unique("sidebar_toggled");
    ui.data_mut(|d| {
        let last = d.get_temp_mut_or_insert_with(id, || (shown, now - 1.0));
        if last.0 != shown {
            *last = (shown, now);
        }
        last.1
    })
}

fn header_row(ui: &mut Ui, app: &mut RustermXApp) {
    let t = app.chrome;
    ui.horizontal(|ui| {
        ui.set_height(size::ICON_BUTTON);
        ui.add_space(4.0);
        widgets::section_label(ui, "Sessions", &t);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            egui::containers::menu::MenuButton::from_button(icons::ghost(Icon::Plus))
                .ui(ui, |ui| {
                    new_menu(ui, &mut app.actions, "");
                })
                .0
                .on_hover_text("New session or group");
            let before = app.state.sort;
            egui::containers::menu::MenuButton::from_button(icons::ghost(Icon::Sort))
                .ui(ui, |ui| {
                    ui.label(widgets::header_text("Sort by", &t));
                    for s in SessionSort::ALL {
                        if ui
                            .selectable_label(app.state.sort == s, s.label())
                            .clicked()
                        {
                            app.state.sort = s;
                            ui.close();
                        }
                    }
                })
                .0
                .on_hover_text(format!("Sort: {}", app.state.sort.label()));
            if app.state.sort != before {
                app.mark_state_dirty();
            }
        });
    });
}

fn search_box(ui: &mut Ui, app: &mut RustermXApp) {
    let t = app.chrome;
    let resp = widgets::flat_input(
        ui,
        &t,
        &mut app.view.search,
        &super::keys::shown("Search   Ctrl+K"),
        Some(Icon::Search),
        "sidebar_search",
    );
    if app.view.focus_search {
        resp.request_focus();
        app.view.focus_search = false;
    }
    if resp.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
        app.view.search.clear();
    }
    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        let q = app.view.search.trim().to_string();
        if let Some(first) = app.sessions.search(&q, app.state.sort).first() {
            app.actions.push(Action::OpenSession(first.id));
        }
    }
}

fn new_menu(ui: &mut Ui, actions: &mut Vec<Action>, group: &str) {
    for (p, icon, label) in [
        (Protocol::Ssh, Icon::Terminal, "New SSH session"),
        (Protocol::Sftp, Icon::Folder, "New SFTP session"),
        (Protocol::Ftp, Icon::Folder, "New FTP / FTPS session"),
        (
            Protocol::LocalShell,
            Icon::Monitor,
            "New local shell session",
        ),
    ] {
        if widgets::menu_item(ui, icon, label).clicked() {
            actions.push(Action::NewSession {
                protocol: p,
                group: group.to_string(),
            });
            ui.close();
        }
    }
    ui.separator();
    if widgets::menu_item(ui, Icon::FolderPlus, "New group…").clicked() {
        actions.push(Action::RequestNewGroup(group.to_string()));
        ui.close();
    }
}

fn footer(ui: &mut Ui, app: &mut RustermXApp) {
    let t = app.chrome;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        egui::containers::menu::MenuButton::from_button(icons::ghost(Icon::Download))
            .ui(ui, |ui| {
                if widgets::button(ui, "OpenSSH config (~/.ssh/config)…")
                    .on_hover_text("Hosts, users, keys, jump hosts and port forwardings")
                    .clicked()
                {
                    app.actions.push(Action::ImportSshConfig);
                }
                if widgets::button(ui, "Backup or session file…")
                    .on_hover_text(
                        "A RustermX backup, or a file from WindTerm, MobaXterm or Termius",
                    )
                    .clicked()
                {
                    app.actions.push(Action::ImportBackup);
                }
                if widgets::button(ui, "MobaXterm…")
                    .on_hover_text("MobaXterm.ini or an exported .mxtsessions file")
                    .clicked()
                {
                    app.actions.push(Action::ImportMobaXterm);
                }
                if widgets::button(ui, "Termius (CSV)…")
                    .on_hover_text("A CSV file with the columns of Termius' import template")
                    .clicked()
                {
                    app.actions.push(Action::ImportTermius);
                }
                if widgets::button(ui, "WindTerm folder…")
                    .on_hover_text("WindTerm's install folder, its profiles folder or a profile")
                    .clicked()
                {
                    app.actions.push(Action::ImportWindTermFolder);
                }
            })
            .0
            .on_hover_text("Import sessions");
        ui.add_enabled_ui(!app.sessions.is_empty(), |ui| {
            if icons::icon_button(ui, &t, Icon::Upload, "Export all sessions to a backup file")
                .clicked()
            {
                app.actions
                    .push(Action::RequestExport(ExportSelection::All));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icons::icon_button(ui, &t, Icon::Settings, "Settings (Ctrl+,)").clicked() {
                app.actions.push(Action::OpenSettings);
            }
            if icons::icon_button(ui, &t, Icon::Palette, "Themes").clicked() {
                app.actions.push(Action::OpenThemes);
            }
        });
    });
}

fn search_results(ui: &mut Ui, rc: &mut RowCtx, query: &str) {
    let store = rc.store;
    let results = store.search(query, rc.sort);
    widgets::section_header(ui, &rc.t, "Results", Some(results.len()), None);
    if results.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new("  No sessions match.").color(rc.t.text_muted));
    }
    for s in results {
        session_row(ui, rc, s, 0.0);
    }
}

fn session_tree(ui: &mut Ui, rc: &mut RowCtx, recent: &[Uuid]) {
    let store = rc.store;
    let t = rc.t;
    if store.is_empty() && store.groups().is_empty() {
        ui.add_space(12.0);
        ui.label(RichText::new("No saved sessions yet.").color(t.text_secondary));
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = 4.0;
        if widgets::menu_item(ui, Icon::Plus, "New SSH session").clicked() {
            rc.actions.push(Action::NewSession {
                protocol: Protocol::Ssh,
                group: String::new(),
            });
        }
        if widgets::menu_item(ui, Icon::Download, "Import ~/.ssh/config").clicked() {
            rc.actions.push(Action::ImportSshConfig);
        }
        if widgets::menu_item(ui, Icon::Download, "Import sessions").clicked() {
            rc.actions.push(Action::ImportBackup);
        }
        if widgets::menu_item(ui, Icon::Folder, "Import WindTerm folder").clicked() {
            rc.actions.push(Action::ImportWindTermFolder);
        }
        if widgets::menu_item(ui, Icon::Download, "Import from MobaXterm").clicked() {
            rc.actions.push(Action::ImportMobaXterm);
        }
        if widgets::menu_item(ui, Icon::Download, "Import from Termius (CSV)").clicked() {
            rc.actions.push(Action::ImportTermius);
        }
        return;
    }

    let favorites = store.favorites(rc.sort);
    if !favorites.is_empty() {
        let open = section(ui, rc, "fav", "Favorites", favorites.len());
        if open {
            for s in favorites {
                session_row(ui, rc, s, 0.0);
            }
        }
        ui.add_space(4.0);
    }

    let recent: Vec<&SessionConfig> = recent
        .iter()
        .filter_map(|id| store.get(*id))
        .take(5)
        .collect();
    if !recent.is_empty() {
        let open = section(ui, rc, "recent", "Recent", recent.len());
        if open {
            for s in recent {
                session_row(ui, rc, s, 0.0);
            }
        }
        ui.add_space(4.0);
    }

    // Root drop target / header.
    let total = store.len();
    let key = Id::unique(("sidebar_section", "all"));
    let open = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(true);
    let header = widgets::section_header(ui, &t, "All sessions", Some(total), Some(open));
    if header.clicked() {
        ui.data_mut(|d| d.insert_temp(key, !open));
    }
    drop_target(ui, rc, &header, "");
    header.context_menu(|ui| new_menu(ui, rc.actions, ""));
    if open {
        group_children(ui, rc, "", 0.0);
    }
}

/// A collapsible section header; returns whether it is open.
fn section(ui: &mut Ui, rc: &RowCtx, key: &str, title: &str, count: usize) -> bool {
    let id = Id::unique(("sidebar_section", key));
    let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
    if widgets::section_header(ui, &rc.t, title, Some(count), Some(open)).clicked() {
        ui.data_mut(|d| d.insert_temp(id, !open));
    }
    open
}

fn group_children(ui: &mut Ui, rc: &mut RowCtx, parent: &str, indent: f32) {
    let store = rc.store;
    for child in store.child_groups(parent) {
        let id = Id::unique(("sidebar_group", &child));
        let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
        let count = store.count_within(&child);
        let resp = ui
            .horizontal(|ui| {
                ui.add_space(indent);
                widgets::section_header(ui, &rc.t, group_leaf(&child), Some(count), Some(open))
            })
            .inner;
        if resp.clicked() {
            ui.data_mut(|d| d.insert_temp(id, !open));
        }
        group_menu(rc, &resp, &child);
        drop_target(ui, rc, &resp, &child);
        if open {
            group_children(ui, rc, &child, indent + 10.0);
        }
    }
    for s in store.sessions_in(parent, rc.sort) {
        session_row(ui, rc, s, indent);
    }
}

fn group_menu(rc: &mut RowCtx, resp: &egui::Response, path: &str) {
    resp.context_menu(|ui| {
        new_menu(ui, rc.actions, path);
        ui.separator();
        if widgets::menu_item(ui, Icon::Pencil, "Rename group…").clicked() {
            rc.actions
                .push(Action::RequestRenameGroup(path.to_string()));
            ui.close();
        }
        if widgets::menu_item(ui, Icon::Upload, "Export group…").clicked() {
            rc.actions
                .push(Action::RequestExport(ExportSelection::Group(
                    path.to_string(),
                )));
            ui.close();
        }
        if widgets::menu_item(ui, Icon::Trash, "Delete group…").clicked() {
            rc.actions
                .push(Action::RequestDeleteGroup(path.to_string()));
            ui.close();
        }
    });
}

fn drop_target(ui: &Ui, rc: &mut RowCtx, resp: &egui::Response, group: &str) {
    if resp.dnd_hover_payload::<SessionDrag>().is_some() {
        ui.painter().rect_stroke(
            resp.rect,
            CornerRadius::same(radius::CONTROL),
            Stroke::new(1.0, rc.t.accent),
            StrokeKind::Inside,
        );
    }
    if let Some(p) = resp.dnd_release_payload::<SessionDrag>() {
        rc.actions.push(Action::MoveSession(p.0, group.to_string()));
    }
}

fn session_row(ui: &mut Ui, rc: &mut RowCtx, s: &SessionConfig, indent: f32) {
    let h = if rc.show_host { 38.0 } else { size::ROW };
    // Rows outside the view only take their space.
    let next = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), h));
    if !ui.is_rect_visible(next) {
        ui.allocate_space(next.size());
        return;
    }
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::click_and_drag());
    let selected = *rc.selected == Some(s.id);
    let t = rc.t;
    if ui.is_rect_visible(rect) {
        let p = ui.painter_at(rect);
        let hot = icons::hover_fade(ui, resp.id, resp.hovered() || resp.has_focus());
        motion::row_background(ui, rect, &resp, &t, selected);
        let bg = if selected {
            // 2 px accent bar on the left.
            p.rect_filled(
                egui::Rect::from_min_size(rect.min, egui::vec2(size::INDICATOR, rect.height())),
                CornerRadius::ZERO,
                t.accent,
            );
            t.bg_selected
        } else if hot > 0.0 {
            t.bg_hover
        } else {
            t.bg_panel
        };
        let left = rect.left() + 8.0 + indent;
        let line1_y = if rc.show_host {
            rect.top() + 12.0
        } else {
            rect.center().y
        };
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(left + 7.0, line1_y),
            egui::vec2(size::ICON, size::ICON),
        );
        widgets::paint_session_icon(&p, icon_rect, s, &t, bg);
        let x = left + 22.0;

        // Right side: status dot (live sessions only), favourite mark.
        let mut right = rect.right() - 8.0;
        if let Some(st) = rc.status.get(&s.id) {
            widgets::status_dot(&p, egui::pos2(right - 3.0, line1_y), &t, *st);
            right -= 14.0;
        }
        if s.favorite {
            let r = egui::Rect::from_center_size(
                egui::pos2(right - 6.0, line1_y),
                egui::vec2(11.0, 11.0),
            );
            icons::paint(&p, r, Icon::StarFilled, t.text_muted);
            right -= 16.0;
        }
        let body = style::font_body(ui);
        let name_color = if selected {
            t.text_primary
        } else {
            icons::lerp(t.text_secondary, t.text_primary, hot.max(0.6))
        };
        let name = truncate_galley(ui, &s.name, right - x - 4.0, body.clone(), name_color)
            .unwrap_or_else(|| ui.painter().layout_no_wrap(String::new(), body, name_color));
        let name_w = name.size().x;
        p.galley(
            egui::pos2(x, line1_y - name.size().y / 2.0),
            name,
            name_color,
        );

        let endpoint = s.endpoint();
        if rc.show_host {
            if let Some(g) = truncate_galley(
                ui,
                &endpoint,
                rect.right() - x - 8.0,
                style::font_data(ui),
                t.text_muted,
            ) {
                p.galley(
                    egui::pos2(x, rect.bottom() - 6.0 - g.size().y),
                    g,
                    t.text_muted,
                );
            }
        } else if resp.hovered() && !endpoint.is_empty() {
            // The endpoint fades in to the right of the name when there is room.
            let room = right - (x + name_w + 12.0);
            if room > 40.0 {
                if let Some(g) =
                    truncate_galley(ui, &endpoint, room, style::font_data(ui), t.text_muted)
                {
                    p.galley(
                        egui::pos2(right - g.size().x, line1_y - g.size().y / 2.0),
                        g,
                        t.text_muted,
                    );
                }
            }
        }
    }

    if resp.clicked() {
        *rc.selected = Some(s.id);
    }
    if resp.double_clicked() {
        rc.actions.push(Action::OpenSession(s.id));
    }
    if resp.drag_started() {
        egui::DragAndDrop::set_payload(ui.ctx(), SessionDrag(s.id));
    }
    if resp.has_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        rc.actions.push(Action::OpenSession(s.id));
    }

    let id = s.id;
    resp.context_menu(|ui| {
        *rc.selected = Some(id);
        if widgets::menu_item(ui, Icon::Play, "Open").clicked() {
            rc.actions.push(Action::OpenSession(id));
            ui.close();
        }
        if widgets::menu_item(ui, Icon::Pencil, "Edit…").clicked() {
            rc.actions.push(Action::EditSession(id));
            ui.close();
        }
        if widgets::button(ui, "Rename…").clicked() {
            rc.actions.push(Action::RequestRenameSession(id));
            ui.close();
        }
        if widgets::menu_item(ui, Icon::Copy, "Duplicate").clicked() {
            rc.actions.push(Action::DuplicateSession(id));
            ui.close();
        }
        let (icon, fav) = if s.favorite {
            (Icon::Star, "Remove from favorites")
        } else {
            (Icon::StarFilled, "Add to favorites")
        };
        if widgets::menu_item(ui, icon, fav).clicked() {
            rc.actions.push(Action::ToggleFavorite(id));
            ui.close();
        }
        ui.menu_button("Move to group", |ui| {
            if ui
                .selectable_label(s.group.is_empty(), "(top level)")
                .clicked()
            {
                rc.actions.push(Action::MoveSession(id, String::new()));
                ui.close();
            }
            for g in rc.store.groups() {
                if ui.selectable_label(s.group == g, g.as_str()).clicked() {
                    rc.actions.push(Action::MoveSession(id, g));
                    ui.close();
                }
            }
        });
        if widgets::menu_item(ui, Icon::Upload, "Export…").clicked() {
            rc.actions
                .push(Action::RequestExport(ExportSelection::Sessions(vec![id])));
            ui.close();
        }
        ui.separator();
        if widgets::add_button(
            ui,
            egui::Button::new((
                icons::atom_colored(Icon::Trash, rc.t.err),
                RichText::new("Delete…").color(rc.t.err),
            )),
        )
        .clicked()
        {
            rc.actions.push(Action::RequestDeleteSession(id));
            ui.close();
        }
    });
    resp.on_hover_ui_at_pointer(|ui| {
        ui.label(&s.name);
        let mut line = format!("{} · {}", s.protocol.label(), s.endpoint());
        if !s.group.is_empty() {
            line.push_str(&format!(" · {}", s.group));
        }
        ui.label(widgets::mono(line, &rc.t));
        ui.label(widgets::meta(
            "Double-click to open · drag onto a group to move",
            &rc.t,
        ));
    });
}

/// One line of text cut to `width` with an ellipsis; `None` if no room.
fn truncate_galley(
    ui: &Ui,
    text: &str,
    width: f32,
    font: egui::FontId,
    color: egui::Color32,
) -> Option<std::sync::Arc<egui::Galley>> {
    if width < 12.0 {
        return None;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    Some(ui.fonts_mut(|f| f.layout_job(job)))
}

/// Floating label that follows the pointer while dragging a session.
fn drag_preview(ctx: &egui::Context, app: &RustermXApp) {
    let Some(payload) = egui::DragAndDrop::payload::<SessionDrag>(ctx) else {
        return;
    };
    let Some(pos) = ctx.pointer_interact_pos() else {
        return;
    };
    let t = app.chrome;
    let name = app
        .sessions
        .get(payload.0)
        .map(|s| s.name.clone())
        .unwrap_or_default();
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::unique("session_drag")));
    let font = ctx.global_style().text_styles[&egui::TextStyle::Body].clone();
    let galley = painter.layout_no_wrap(name, font, t.text_primary);
    let rect = egui::Rect::from_min_size(
        pos + egui::vec2(14.0, 6.0),
        galley.size() + egui::vec2(16.0, 8.0),
    );
    painter.rect(
        rect,
        CornerRadius::same(radius::CONTROL),
        t.bg_elevated,
        Stroke::new(1.0, t.border_subtle),
        StrokeKind::Inside,
    );
    painter.galley(rect.min + egui::vec2(8.0, 4.0), galley, t.text_primary);
}

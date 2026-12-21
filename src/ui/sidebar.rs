//! Left sidebar: search, favorites, recent sessions and the group tree.
//! Sessions can be dragged onto groups to move them.

use super::actions::Action;
use super::style::Chrome;
use super::widgets::{self, protocol_color};
use crate::app::NexTermApp;
use crate::core::session::{group_leaf, Protocol, SessionConfig};
use crate::session::exporter::ExportSelection;
use crate::session::manager::{SessionSort, SessionStore};
use eframe::egui::{
    self, Align2, CornerRadius, FontId, Id, Key, LayerId, Order, RichText, Sense, Stroke,
    StrokeKind, Ui,
};
use uuid::Uuid;

/// Drag-and-drop payload for moving a session between groups.
#[derive(Clone, Copy)]
struct SessionDrag(Uuid);

struct RowCtx<'a> {
    store: &'a SessionStore,
    actions: &'a mut Vec<Action>,
    selected: &'a mut Option<Uuid>,
    chrome: Chrome,
    compact: bool,
    sort: SessionSort,
}

pub fn show(ui: &mut Ui, app: &mut NexTermApp, modal: bool) {
    let chrome = app.chrome;
    egui::Panel::left("sidebar")
        .resizable(true)
        .default_size(270.0)
        .size_range(210.0..=460.0)
        .frame(
            egui::Frame::NONE
                .fill(chrome.sidebar_bg)
                .inner_margin(egui::Margin::symmetric(10, 10)),
        )
        .show(ui, |ui| {
            if modal {
                ui.disable();
            }
            search_box(ui, app);
            ui.add_space(4.0);
            controls_row(ui, app);
            ui.add_space(2.0);

            egui::Panel::bottom("sidebar_footer")
                .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                    left: 0,
                    right: 0,
                    top: 8,
                    bottom: 0,
                }))
                .show(ui, |ui| footer(ui, app));

            let NexTermApp {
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
                chrome,
                compact: settings.appearance.compact_sidebar,
                sort: state.sort,
            };
            egui::ScrollArea::vertical()
                .id_salt("sidebar_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let query = view.search.trim();
                    if !query.is_empty() {
                        search_results(ui, &mut rc, query);
                    } else {
                        session_tree(ui, &mut rc, &state.recent);
                    }
                });
        });
    drag_preview(ui.ctx(), app);
}

fn search_box(ui: &mut Ui, app: &mut NexTermApp) {
    let resp = ui.add(
        egui::TextEdit::singleline(&mut app.view.search)
            .hint_text("🔍  Search sessions   Ctrl+K")
            .desired_width(f32::INFINITY),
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

fn controls_row(ui: &mut Ui, app: &mut NexTermApp) {
    ui.horizontal(|ui| {
        let before = app.state.sort;
        egui::ComboBox::from_id_salt("sidebar_sort")
            .selected_text(format!("Sort: {}", app.state.sort.label()))
            .width(150.0)
            .show_ui(ui, |ui| {
                for s in SessionSort::ALL {
                    ui.selectable_value(&mut app.state.sort, s, s.label());
                }
            });
        if app.state.sort != before {
            app.mark_state_dirty();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.menu_button(RichText::new("+").strong(), |ui| {
                new_menu(ui, &mut app.actions, "");
            })
            .response
            .on_hover_text("New session or group");
        });
    });
}

fn new_menu(ui: &mut Ui, actions: &mut Vec<Action>, group: &str) {
    for (p, label) in [
        (Protocol::Ssh, "New SSH session"),
        (Protocol::Sftp, "New SFTP session"),
        (Protocol::Ftp, "New FTP / FTPS session"),
        (Protocol::LocalShell, "New local shell session"),
    ] {
        if ui.button(label).clicked() {
            actions.push(Action::NewSession {
                protocol: p,
                group: group.to_string(),
            });
            ui.close();
        }
    }
    ui.separator();
    if ui.button("New group…").clicked() {
        actions.push(Action::RequestNewGroup(group.to_string()));
        ui.close();
    }
}

fn footer(ui: &mut Ui, app: &mut NexTermApp) {
    ui.horizontal(|ui| {
        ui.menu_button("📥 Import", |ui| {
            if ui
                .button("Backup or WindTerm file…")
                .on_hover_text("A NexTerm backup or a WindTerm user.sessions file")
                .clicked()
            {
                app.actions.push(Action::ImportBackup);
            }
            if ui
                .button("WindTerm folder…")
                .on_hover_text("WindTerm's install folder, its profiles folder or a profile")
                .clicked()
            {
                app.actions.push(Action::ImportWindTermFolder);
            }
        })
        .response
        .on_hover_text("Import sessions");
        if ui
            .add_enabled(!app.sessions.is_empty(), egui::Button::new("📤 Export"))
            .on_hover_text("Export all sessions to a backup file")
            .clicked()
        {
            app.actions
                .push(Action::RequestExport(ExportSelection::All));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(egui::Button::new("⚙").frame(false))
                .on_hover_text("Settings")
                .clicked()
            {
                app.actions.push(Action::OpenSettings);
            }
            if ui
                .add(egui::Button::new("🎨").frame(false))
                .on_hover_text("Themes")
                .clicked()
            {
                app.actions.push(Action::OpenThemes);
            }
        });
    });
}

fn search_results(ui: &mut Ui, rc: &mut RowCtx, query: &str) {
    let store = rc.store;
    let results = store.search(query, rc.sort);
    widgets::section_label(ui, &format!("{} result(s)", results.len()), &rc.chrome);
    if results.is_empty() {
        ui.label(RichText::new("No sessions match your search.").color(rc.chrome.text_dim));
    }
    for s in results {
        session_row(ui, rc, s, true);
    }
}

fn session_tree(ui: &mut Ui, rc: &mut RowCtx, recent: &[Uuid]) {
    let store = rc.store;
    if store.is_empty() && store.groups().is_empty() {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("No saved sessions yet").color(rc.chrome.text_dim));
            ui.add_space(6.0);
            if ui.button("+ New SSH session").clicked() {
                rc.actions.push(Action::NewSession {
                    protocol: Protocol::Ssh,
                    group: String::new(),
                });
            }
            if ui.button("📥 Import sessions").clicked() {
                rc.actions.push(Action::ImportBackup);
            }
            if ui.button("📁 Import WindTerm folder").clicked() {
                rc.actions.push(Action::ImportWindTermFolder);
            }
        });
        return;
    }

    let favorites = store.favorites(rc.sort);
    if !favorites.is_empty() {
        widgets::section_label(ui, "★ Favorites", &rc.chrome);
        for s in favorites {
            session_row(ui, rc, s, true);
        }
        ui.add_space(8.0);
    }

    let recent: Vec<&SessionConfig> = recent
        .iter()
        .filter_map(|id| store.get(*id))
        .take(5)
        .collect();
    if !recent.is_empty() {
        widgets::section_label(ui, "🕓 Recent", &rc.chrome);
        for s in recent {
            session_row(ui, rc, s, true);
        }
        ui.add_space(8.0);
    }

    // Root drop target / header.
    let header = widgets::section_label(ui, "Sessions", &rc.chrome).interact(Sense::click());
    drop_target(ui, rc, &header, "");
    header.context_menu(|ui| new_menu(ui, rc.actions, ""));
    group_children(ui, rc, "");
}

fn group_children(ui: &mut Ui, rc: &mut RowCtx, parent: &str) {
    let store = rc.store;
    for child in store.child_groups(parent) {
        let id = ui.make_persistent_id(("group", &child));
        let count = store.count_within(&child);
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
            .show_header(ui, |ui| group_header(ui, rc, &child, count))
            .body(|ui| group_children(ui, rc, &child));
    }
    for s in store.sessions_in(parent, rc.sort) {
        session_row(ui, rc, s, false);
    }
}

fn group_header(ui: &mut Ui, rc: &mut RowCtx, path: &str, count: usize) {
    let text = RichText::new(format!("📁 {}", group_leaf(path))).strong();
    let resp = ui.add(egui::Label::new(text).sense(Sense::click()).truncate());
    ui.label(
        RichText::new(count.to_string())
            .size(11.0)
            .color(rc.chrome.text_dim),
    );
    drop_target(ui, rc, &resp, path);
    resp.context_menu(|ui| {
        new_menu(ui, rc.actions, path);
        ui.separator();
        if ui.button("Rename group…").clicked() {
            rc.actions
                .push(Action::RequestRenameGroup(path.to_string()));
            ui.close();
        }
        if ui.button("Export group…").clicked() {
            rc.actions
                .push(Action::RequestExport(ExportSelection::Group(
                    path.to_string(),
                )));
            ui.close();
        }
        if ui.button("Delete group…").clicked() {
            rc.actions
                .push(Action::RequestDeleteGroup(path.to_string()));
            ui.close();
        }
    });
}

fn drop_target(ui: &Ui, rc: &mut RowCtx, resp: &egui::Response, group: &str) {
    if resp.dnd_hover_payload::<SessionDrag>().is_some() {
        ui.painter().rect_stroke(
            resp.rect.expand(3.0),
            CornerRadius::same(4),
            Stroke::new(1.5, rc.chrome.accent),
            StrokeKind::Outside,
        );
    }
    if let Some(p) = resp.dnd_release_payload::<SessionDrag>() {
        rc.actions.push(Action::MoveSession(p.0, group.to_string()));
    }
}

fn session_row(ui: &mut Ui, rc: &mut RowCtx, s: &SessionConfig, show_group: bool) {
    let h = if rc.compact { 24.0 } else { 36.0 };
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::click_and_drag());
    let selected = *rc.selected == Some(s.id);
    if ui.is_rect_visible(rect) {
        let p = ui.painter_at(rect);
        let ch = &rc.chrome;
        if selected {
            p.rect_filled(rect, CornerRadius::same(5), ch.selection);
        } else if resp.hovered() {
            p.rect_filled(rect, CornerRadius::same(5), ch.hover_bg);
        }
        let dot = egui::pos2(rect.left() + 9.0, rect.center().y);
        p.circle_filled(dot, 4.0, protocol_color(s.protocol));
        let x = rect.left() + 20.0;
        let star_w = if s.favorite { 16.0 } else { 0.0 };
        let name_font = FontId::proportional(13.0);
        if rc.compact {
            p.text(
                egui::pos2(x, rect.center().y),
                Align2::LEFT_CENTER,
                &s.name,
                name_font,
                ch.text,
            );
        } else {
            p.text(
                egui::pos2(x, rect.top() + 4.0),
                Align2::LEFT_TOP,
                &s.name,
                name_font,
                ch.text,
            );
            let mut sub = s.endpoint();
            if show_group && !s.group.is_empty() {
                sub = format!("{sub}  ·  {}", s.group);
            }
            p.text(
                egui::pos2(x, rect.bottom() - 4.0),
                Align2::LEFT_BOTTOM,
                sub,
                FontId::proportional(11.0),
                ch.text_dim,
            );
        }
        if s.favorite {
            p.text(
                egui::pos2(rect.right() - star_w + 2.0, rect.center().y),
                Align2::LEFT_CENTER,
                "★",
                FontId::proportional(11.0),
                ch.warning,
            );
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
        if ui.button("▶  Open").clicked() {
            rc.actions.push(Action::OpenSession(id));
            ui.close();
        }
        if ui.button("✏  Edit…").clicked() {
            rc.actions.push(Action::EditSession(id));
            ui.close();
        }
        if ui.button("Rename…").clicked() {
            rc.actions.push(Action::RequestRenameSession(id));
            ui.close();
        }
        if ui.button("Duplicate").clicked() {
            rc.actions.push(Action::DuplicateSession(id));
            ui.close();
        }
        let fav = if s.favorite {
            "☆  Remove from favorites"
        } else {
            "★  Add to favorites"
        };
        if ui.button(fav).clicked() {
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
        if ui.button("Export…").clicked() {
            rc.actions
                .push(Action::RequestExport(ExportSelection::Sessions(vec![id])));
            ui.close();
        }
        ui.separator();
        if ui
            .button(RichText::new("🗑  Delete…").color(rc.chrome.danger))
            .clicked()
        {
            rc.actions.push(Action::RequestDeleteSession(id));
            ui.close();
        }
    });
    resp.on_hover_text_at_pointer(format!(
        "{}\n{} · {}\nDouble-click to open · drag onto a group to move",
        s.name,
        s.protocol.label(),
        s.endpoint()
    ));
}

/// Floating label that follows the pointer while dragging a session.
fn drag_preview(ctx: &egui::Context, app: &NexTermApp) {
    let Some(payload) = egui::DragAndDrop::payload::<SessionDrag>(ctx) else {
        return;
    };
    let Some(pos) = ctx.pointer_interact_pos() else {
        return;
    };
    let name = app
        .sessions
        .get(payload.0)
        .map(|s| s.name.clone())
        .unwrap_or_default();
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::unique("session_drag")));
    let galley = painter.layout_no_wrap(name, FontId::proportional(12.5), app.chrome.on_accent);
    let rect = egui::Rect::from_min_size(
        pos + egui::vec2(14.0, 6.0),
        galley.size() + egui::vec2(16.0, 8.0),
    );
    painter.rect_filled(rect, CornerRadius::same(5), app.chrome.accent);
    painter.galley(
        rect.min + egui::vec2(8.0, 4.0),
        galley,
        app.chrome.on_accent,
    );
}

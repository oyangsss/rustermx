//! Tab strip and the central work area (with optional split view).

use super::actions::Action;
use super::style::Chrome;
use super::widgets::protocol_color;
use super::{session_tab, settings_view, theme_view, welcome};
use crate::app::NexTermApp;
use crate::core::session::Protocol;
use crate::core::workspace::{SplitDir, TabKind};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Id, RichText, Sense, Ui};

pub fn show(ui: &mut Ui, app: &mut NexTermApp, modal: bool) {
    let chrome = app.chrome;
    let active_id = app.workspace.active().map(|t| t.id);
    if active_id != app.view.last_active_tab {
        app.view.last_active_tab = active_id;
        if let Some(t) = active_id.and_then(|id| app.terminals.get_mut(&id)) {
            t.focus_requested = true;
        }
    }
    egui::Panel::top("tab_bar")
        .exact_size(34.0)
        .frame(
            egui::Frame::NONE
                .fill(chrome.tab_bar_bg)
                .inner_margin(egui::Margin {
                    left: 6,
                    right: 6,
                    top: 5,
                    bottom: 0,
                }),
        )
        .show(ui, |ui| {
            if modal {
                ui.disable();
            }
            tab_strip(ui, app);
        });

    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(chrome.app_bg))
        .show(ui, |ui| {
            if modal {
                ui.disable();
            }
            if app.workspace.is_empty() {
                empty_state(ui, app);
                return;
            }
            if let Some(split) = app.workspace.split() {
                if let Some(sec) = app.workspace.index_of(split.secondary) {
                    let panel = match split.dir {
                        SplitDir::Vertical => egui::Panel::right("split_secondary_v")
                            .default_size(ui.available_width() / 2.0),
                        SplitDir::Horizontal => egui::Panel::bottom("split_secondary_h")
                            .default_size(ui.available_height() / 2.0),
                    };
                    panel
                        .resizable(true)
                        .min_size(220.0)
                        .frame(egui::Frame::NONE.fill(chrome.app_bg))
                        .show(ui, |ui| render_tab(ui, app, sec));
                }
            }
            let idx = app.workspace.active_index();
            render_tab(ui, app, idx);
        });
}

fn render_tab(ui: &mut Ui, app: &mut NexTermApp, idx: usize) {
    let Some(tab) = app.workspace.tabs().get(idx) else {
        return;
    };
    let (tab_id, kind) = (tab.id, tab.kind.clone());
    ui.push_id(("tab", tab_id), |ui| match kind {
        TabKind::Welcome => welcome::show(ui, app),
        TabKind::Session(_) => session_tab::show(ui, app, idx),
        TabKind::LocalShell => session_tab::show_terminal(ui, app, idx),
        TabKind::Settings => settings_view::show(ui, app),
        TabKind::Themes => theme_view::show(ui, app),
    });
}

fn tab_title(app: &NexTermApp, kind: &TabKind) -> (String, Color32) {
    match kind {
        TabKind::Welcome => ("🏠 Welcome".into(), app.chrome.text_dim),
        TabKind::Settings => ("⚙ Settings".into(), app.chrome.text_dim),
        TabKind::Themes => ("🎨 Themes".into(), app.chrome.text_dim),
        TabKind::Session(id) => match app.sessions.get(*id) {
            Some(s) => (s.name.clone(), protocol_color(s.protocol)),
            None => ("(deleted session)".into(), app.chrome.danger),
        },
        TabKind::LocalShell => ("Local shell".into(), protocol_color(Protocol::LocalShell)),
    }
}

fn tab_strip(ui: &mut Ui, app: &mut NexTermApp) {
    let chrome = app.chrome;
    let active = app.workspace.active_index();
    let secondary = app.workspace.split().map(|s| s.secondary);
    let items: Vec<(u64, String, Color32)> = app
        .workspace
        .tabs()
        .iter()
        .map(|t| {
            let (title, color) = tab_title(app, &t.kind);
            (t.id, title, color)
        })
        .collect();
    egui::ScrollArea::horizontal()
        .id_salt("tab_strip_scroll")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, (id, title, color)) in items.iter().enumerate() {
                    tab_button(
                        ui,
                        &chrome,
                        &mut app.actions,
                        TabButton {
                            index: i,
                            id: *id,
                            title,
                            color: *color,
                            active: i == active,
                            secondary: secondary == Some(*id),
                        },
                    );
                }
                if ui
                    .add(egui::Button::new(RichText::new("+").size(15.0)).frame(false))
                    .on_hover_text("New tab (Ctrl+Shift+T)")
                    .clicked()
                {
                    app.actions.push(Action::NewTab);
                }
            });
        });
}

struct TabButton<'a> {
    index: usize,
    id: u64,
    title: &'a str,
    color: Color32,
    active: bool,
    secondary: bool,
}

fn tab_button(ui: &mut Ui, chrome: &Chrome, actions: &mut Vec<Action>, t: TabButton) {
    let title: String = if t.title.chars().count() > 28 {
        format!("{}…", t.title.chars().take(27).collect::<String>())
    } else {
        t.title.to_string()
    };
    let text_color = if t.active {
        chrome.text
    } else {
        chrome.text_dim
    };
    let galley = ui
        .painter()
        .layout_no_wrap(title, FontId::proportional(12.5), text_color);
    let w = (galley.size().x + 50.0).clamp(110.0, 260.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 29.0), Sense::click());
    let close_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 14.0, rect.center().y),
        egui::vec2(18.0, 18.0),
    );
    let close = ui.interact(close_rect, Id::unique(("tab_close", t.id)), Sense::click());

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let top = CornerRadius {
            nw: 7,
            ne: 7,
            sw: 0,
            se: 0,
        };
        if t.active {
            p.rect_filled(rect, top, chrome.tab_active_bg);
            p.rect_filled(
                egui::Rect::from_min_size(
                    rect.min + egui::vec2(6.0, 0.0),
                    egui::vec2(rect.width() - 12.0, 2.0),
                ),
                CornerRadius::same(1),
                chrome.accent,
            );
        } else if resp.hovered() {
            p.rect_filled(rect, top, chrome.hover_bg);
        }
        if t.secondary {
            p.rect_filled(
                egui::Rect::from_min_size(
                    rect.min + egui::vec2(6.0, 0.0),
                    egui::vec2(rect.width() - 12.0, 2.0),
                ),
                CornerRadius::same(1),
                chrome.accent.gamma_multiply(0.45),
            );
        }
        p.circle_filled(
            egui::pos2(rect.left() + 13.0, rect.center().y),
            3.5,
            t.color,
        );
        p.galley(
            egui::pos2(rect.left() + 24.0, rect.center().y - galley.size().y / 2.0),
            galley,
            text_color,
        );
        if resp.hovered() || close.hovered() || t.active {
            if close.hovered() {
                p.circle_filled(close_rect.center(), 8.0, chrome.border);
            }
            p.text(
                close_rect.center(),
                Align2::CENTER_CENTER,
                "×",
                FontId::proportional(14.0),
                chrome.text_dim,
            );
        }
    }

    if close.clicked() || resp.middle_clicked() {
        actions.push(Action::CloseTab(t.index));
    } else if resp.clicked() {
        actions.push(Action::ActivateTab(t.index));
    }
    resp.context_menu(|ui| {
        if ui.button("Close").clicked() {
            actions.push(Action::CloseTab(t.index));
            ui.close();
        }
        if ui.button("Close other tabs").clicked() {
            actions.push(Action::CloseOtherTabs(t.index));
            ui.close();
        }
        ui.separator();
        if ui
            .add_enabled(!t.active, egui::Button::new("Show in split (side by side)"))
            .clicked()
        {
            actions.push(Action::OpenInSplit(t.index, SplitDir::Vertical));
            ui.close();
        }
        if ui
            .add_enabled(!t.active, egui::Button::new("Show in split (stacked)"))
            .clicked()
        {
            actions.push(Action::OpenInSplit(t.index, SplitDir::Horizontal));
            ui.close();
        }
    });
}

fn empty_state(ui: &mut Ui, app: &mut NexTermApp) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.3);
        super::widgets::logo(ui, 48.0, &app.chrome);
        ui.add_space(10.0);
        ui.label(RichText::new("No open tabs").size(18.0));
        ui.label(
            RichText::new("Double-click a session in the sidebar, or press Ctrl+K to search.")
                .color(app.chrome.text_dim),
        );
        ui.add_space(12.0);
        if ui.button("Open welcome page").clicked() {
            app.actions.push(Action::OpenWelcome);
        }
    });
}

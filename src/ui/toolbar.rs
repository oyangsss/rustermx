//! Top toolbar (36 px): sidebar toggle, the "New ▾" split button, the
//! command palette, and icon-only ghost buttons. Themes live in Settings
//! and the palette, not here.

use super::actions::{Action, Panel};
use super::icons::{self, Icon};
use super::tokens::{radius, size};
use super::widgets;
use crate::app::RustermXApp;
use crate::core::session::Protocol;
use crate::core::workspace::SplitDir;
use eframe::egui::{self, Align, CornerRadius, Layout, RichText, Sense, Stroke};

pub fn show(ui: &mut egui::Ui, app: &mut RustermXApp, modal: bool) {
    let t = app.chrome;
    egui::Panel::top("toolbar")
        .exact_size(size::TOOLBAR)
        .frame(
            egui::Frame::NONE
                .fill(t.bg_app)
                .stroke(Stroke::new(1.0, t.border_subtle))
                .inner_margin(egui::Margin::symmetric(6, 0)),
        )
        .show(ui, |ui| {
            if modal {
                ui.disable();
            }
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let sidebar = app.settings.appearance.show_sidebar;
                if icons::toggle_button(ui, &t, Icon::PanelLeft, "Toggle sidebar (Ctrl+B)", sidebar)
                    .clicked()
                {
                    app.actions.push(Action::TogglePanel(Panel::Sidebar));
                }
                ui.add_space(4.0);
                // The custom title bar already shows the logo.
                if app.settings.general.native_frame() {
                    widgets::logo(ui, 18.0);
                    ui.label(RichText::new("RustermX").color(t.text_secondary));
                }
                ui.add_space(10.0);

                new_split_button(ui, app);
                ui.add_space(4.0);
                palette_button(ui, app);

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if icons::icon_button(ui, &t, Icon::Settings, "Settings (Ctrl+,)").clicked() {
                        app.actions.push(Action::OpenSettings);
                    }
                    if icons::icon_button(ui, &t, Icon::Activity, "Diagnostics").clicked() {
                        app.actions.push(Action::ToggleDiagnostics);
                    }
                    let files_on = app
                        .workspace
                        .active_id()
                        .and_then(|id| app.file_managers.get(&id))
                        .is_some_and(|fm| fm.visible);
                    let can_files = app
                        .workspace
                        .active()
                        .is_some_and(|t| t.kind.is_connection());
                    ui.add_enabled_ui(can_files, |ui| {
                        if icons::toggle_button(
                            ui,
                            &t,
                            Icon::Folder,
                            "File panel (Ctrl+Shift+E)",
                            files_on,
                        )
                        .clicked()
                        {
                            app.actions.push(Action::TogglePanel(Panel::FileManager));
                        }
                    });
                    split_menu(ui, app);
                    if icons::icon_button(ui, &t, Icon::Plus, "New tab (Ctrl+Shift+T)").clicked() {
                        app.actions.push(Action::NewTab);
                    }
                });
            });
        });
}

/// "New ▾": the main part opens a new SSH session, the chevron the menu
/// of every kind of session.
fn new_split_button(ui: &mut egui::Ui, app: &mut RustermXApp) {
    let t = app.chrome;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().button_padding = egui::vec2(6.0, 3.0);
        let main = widgets::add_button(
            ui,
            egui::Button::new((icons::atom(Icon::Plus), "New"))
                .frame_when_inactive(false)
                .corner_radius(CornerRadius {
                    nw: radius::CONTROL,
                    sw: radius::CONTROL,
                    ne: 0,
                    se: 0,
                })
                .min_size(egui::vec2(0.0, size::ICON_BUTTON)),
        )
        .on_hover_text(super::keys::shown("New SSH session (Ctrl+N)"));
        if main.clicked() {
            app.actions.push(Action::NewSession {
                protocol: Protocol::Ssh,
                group: String::new(),
            });
        }
        let (sep, _) = ui.allocate_exact_size(egui::vec2(1.0, 14.0), Sense::hover());
        ui.painter()
            .rect_filled(sep, CornerRadius::ZERO, t.border_subtle);
        egui::containers::menu::MenuButton::from_button(icons::ghost(Icon::ChevronDown))
            .ui(ui, |ui| {
                for (p, icon, label) in [
                    (Protocol::Ssh, Icon::Terminal, "SSH session…"),
                    (Protocol::Sftp, Icon::Folder, "SFTP session…"),
                    (Protocol::Ftp, Icon::Folder, "FTP / FTPS session…"),
                ] {
                    if widgets::menu_item(ui, icon, label).clicked() {
                        app.actions.push(Action::NewSession {
                            protocol: p,
                            group: String::new(),
                        });
                        ui.close();
                    }
                }
                if widgets::menu_item(ui, Icon::Monitor, "Local shell").clicked() {
                    app.actions.push(Action::OpenLocalShell);
                    ui.close();
                }
                ui.separator();
                if widgets::menu_item(ui, Icon::Plus, "Empty tab").clicked() {
                    app.actions.push(Action::NewTab);
                    ui.close();
                }
            })
            .0
            .on_hover_text("New SSH, SFTP, FTP or local session");
    });
}

/// A quiet search-like button that opens the command palette.
fn palette_button(ui: &mut egui::Ui, app: &mut RustermXApp) {
    let t = app.chrome;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(240.0, 24.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let hot = icons::hover_fade(ui, resp.id, resp.hovered());
        let p = ui.painter();
        p.rect_filled(
            rect,
            CornerRadius::same(radius::CONTROL),
            if resp.is_pointer_button_down_on() {
                t.pressed()
            } else {
                icons::lerp(t.bg_input, t.bg_hover, hot)
            },
        );
        super::motion::focus_ring(ui, rect, &resp, t.accent);
        let icon = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 14.0, rect.center().y),
            egui::vec2(14.0, 14.0),
        );
        icons::paint(p, icon, Icon::Search, t.text_muted);
        p.text(
            egui::pos2(rect.left() + 28.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            "Go to session or command",
            super::style::font_meta(ui),
            t.text_muted,
        );
        p.text(
            egui::pos2(rect.right() - 8.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            super::keys::shown("Ctrl+K"),
            super::style::font_meta(ui),
            t.text_muted,
        );
    }
    if resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(super::keys::shown(
            "Command palette (Ctrl+K or Ctrl+Shift+P)",
        ))
        .clicked()
    {
        app.actions.push(Action::OpenTabSwitcher);
    }
}

fn split_menu(ui: &mut egui::Ui, app: &mut RustermXApp) {
    let split = app.workspace.split();
    let icon = match split.map(|s| s.dir) {
        Some(SplitDir::Horizontal) => Icon::Rows,
        _ => Icon::Columns,
    };
    egui::containers::menu::MenuButton::from_button(icons::ghost(icon))
        .ui(ui, |ui| {
            if widgets::menu_item(ui, Icon::Columns, "Side by side").clicked() {
                app.actions.push(Action::SetSplit(Some(SplitDir::Vertical)));
                ui.close();
            }
            if widgets::menu_item(ui, Icon::Rows, "Stacked").clicked() {
                app.actions
                    .push(Action::SetSplit(Some(SplitDir::Horizontal)));
                ui.close();
            }
            if widgets::add_button_enabled(ui, split.is_some(), egui::Button::new("Unsplit"))
                .clicked()
            {
                app.actions.push(Action::SetSplit(None));
                ui.close();
            }
        })
        .0
        .on_hover_text(if split.is_some() {
            "Split view (on)"
        } else {
            "Split view"
        });
}

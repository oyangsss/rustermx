//! Welcome page: quick actions, recent sessions, favorites, shortcuts.

use super::actions::Action;
use super::widgets::{self, card, protocol_badge};
use crate::app::NexTermApp;
use crate::core::session::{Protocol, SessionConfig};
use eframe::egui::{self, RichText, Sense, Ui};

const SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+N", "New SSH session"),
    ("Ctrl+K", "Search sessions"),
    ("Ctrl+Shift+T", "New tab"),
    ("Ctrl+Shift+W", "Close tab"),
    ("Ctrl+Tab", "Next tab"),
    ("Ctrl+Shift+Tab", "Previous tab"),
    ("Ctrl+ +  /  Ctrl+ −", "Terminal font size"),
    ("Ctrl+0", "Reset font size"),
    ("Ctrl+B", "Toggle sidebar"),
    ("Ctrl+,", "Settings"),
];

pub fn show(ui: &mut Ui, app: &mut NexTermApp) {
    let chrome = app.chrome;
    egui::ScrollArea::vertical()
        .id_salt("welcome_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let max_w = (ui.available_width() - 48.0).clamp(320.0, 920.0);
            let pad = ((ui.available_width() - max_w) / 2.0).max(24.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(max_w);
                    ui.add_space(36.0);
                    ui.horizontal(|ui| {
                        widgets::logo(ui, 56.0, &chrome);
                        ui.add_space(8.0);
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Welcome to NexTerm").size(26.0).strong());
                            ui.label(
                                RichText::new(format!(
                                    "Lightweight SSH, SFTP & FTP client  ·  v{}",
                                    crate::APP_VERSION
                                ))
                                .color(chrome.text_dim),
                            );
                        });
                    });
                    ui.add_space(24.0);

                    let gap = 12.0;
                    let cols = if max_w > 640.0 { 4.0 } else { 2.0 };
                    let cw = (max_w - gap * (cols - 1.0)) / cols - 1.0;
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
                        let cards: [(&str, &str, &str, Action); 4] = [
                            ("🖧", "New SSH session", "Save a server connection", Action::NewSession { protocol: Protocol::Ssh, group: String::new() }),
                            ("📥", "Import sessions", "NexTerm backup or WindTerm", Action::ImportBackup),
                            ("🎨", "Themes", "26 built-in, or make your own", Action::OpenThemes),
                            ("⚙", "Settings", "Terminal, SSH, appearance", Action::OpenSettings),
                        ];
                        for (icon, title, sub, action) in cards {
                            if widgets::action_card(ui, &chrome, icon, title, sub, cw).clicked() {
                                app.actions.push(action);
                            }
                        }
                    });
                    ui.add_space(20.0);

                    ui.columns(2, |cols| {
                        session_list(&mut cols[0], app, "Recent sessions", true);
                        session_list(&mut cols[1], app, "Favorites", false);
                    });
                    ui.add_space(16.0);

                    card(ui, &chrome, |ui| {
                        ui.set_width(ui.available_width());
                        widgets::section_label(ui, "Keyboard shortcuts", &chrome);
                        ui.add_space(4.0);
                        egui::Grid::new("welcome_shortcuts")
                            .num_columns(4)
                            .spacing([18.0, 6.0])
                            .show(ui, |ui| {
                                for pair in SHORTCUTS.chunks(2) {
                                    for (k, d) in pair {
                                        ui.label(RichText::new(*k).monospace().color(chrome.accent));
                                        ui.label(*d);
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                    ui.add_space(16.0);
                    egui::Frame::NONE
                        .fill(chrome.warning.gamma_multiply(0.08))
                        .stroke(egui::Stroke::new(1.0, chrome.warning.gamma_multiply(0.5)))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(format!("Build: {}", crate::BUILD_MILESTONE))
                                    .strong()
                                    .color(chrome.warning),
                            );
                            ui.label(
                                "SSH terminals, local shells and the file manager work in this build: open a saved \
                                 SSH, SFTP, FTP or FTPS session, or press Local. Ctrl+Shift+E shows the files of an SSH tab, \
                                 Ctrl+Shift+F finds text in the output. Import WindTerm sessions from the sidebar.",
                            );
                        });
                    ui.add_space(30.0);
                });
            });
        });
}

fn session_list(ui: &mut Ui, app: &mut NexTermApp, title: &str, recent: bool) {
    let chrome = app.chrome;
    let sessions: Vec<SessionConfig> = if recent {
        app.state
            .recent
            .iter()
            .filter_map(|id| app.sessions.get(*id))
            .take(6)
            .cloned()
            .collect()
    } else {
        app.sessions
            .favorites(app.state.sort)
            .into_iter()
            .take(6)
            .cloned()
            .collect()
    };
    card(ui, &chrome, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(150.0);
        widgets::section_label(ui, title, &chrome);
        ui.add_space(4.0);
        if sessions.is_empty() {
            let hint = if recent {
                "Sessions you open will appear here."
            } else {
                "Right-click a session > Add to favorites."
            };
            ui.label(RichText::new(hint).color(chrome.text_dim));
        }
        for s in &sessions {
            let resp = ui
                .horizontal(|ui| {
                    protocol_badge(ui, s.protocol);
                    ui.add(
                        egui::Label::new(RichText::new(&s.name).strong())
                            .truncate()
                            .selectable(false),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(s.endpoint())
                                .color(chrome.text_dim)
                                .size(11.5),
                        )
                        .truncate()
                        .selectable(false),
                    );
                })
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                app.actions.push(Action::OpenSession(s.id));
            }
        }
    });
}

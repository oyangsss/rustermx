//! The menu bar at the top of the window: File, View and Help.
//!
//! View holds the workspace controls: which panels show, terminal zoom,
//! split layout and tab visibility. Every entry pushes an [`Action`]; panel
//! checkboxes reflect the persisted settings.

use super::actions::{Action, Panel};
use super::icons::Icon;
use super::tokens::size;
use crate::app::RustermXApp;
use crate::core::session::Protocol;
use crate::core::workspace::SplitDir;
use eframe::egui::{self, Button, Ui};

pub fn show(ui: &mut Ui, app: &mut RustermXApp, modal: bool) {
    let chrome = app.chrome;
    // Without the system's decorations this row is the title bar: logo,
    // menus, a drag area and the window buttons.
    let custom = !app.settings.general.native_frame();
    let mut panel =
        egui::Panel::top("menu_bar").frame(egui::Frame::NONE.fill(chrome.bg_app).inner_margin(
            if custom {
                egui::Margin {
                    left: 10,
                    right: 0,
                    top: 0,
                    bottom: 0,
                }
            } else {
                egui::Margin::symmetric(6, 2)
            },
        ));
    if custom {
        panel = panel.exact_size(size::TITLEBAR);
    }
    panel.show(ui, |ui| {
        let bar = ui.max_rect();
        ui.horizontal_centered(|ui| {
            let mut menus_right = bar.left();
            ui.add_enabled_ui(!modal, |ui| {
                if custom {
                    super::widgets::logo(ui, 16.0);
                    ui.add_space(6.0);
                }
                egui::MenuBar::new().ui(ui, |ui| {
                    file_menu(ui, app);
                    view_menu(ui, app);
                    menus_right = help_menu(ui, app);
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if custom {
                    super::titlebar::window_buttons(ui, &chrome);
                    ui.add_space(4.0);
                } else {
                    ui.add_space(2.0);
                }
                if ui
                    .add_enabled_ui(!modal, |ui| {
                        super::icons::icon_button(ui, &chrome, Icon::Lock, "Lock (Ctrl+Shift+L)")
                    })
                    .inner
                    .clicked()
                {
                    app.actions.push(Action::LockNow);
                }
                if custom {
                    let free = ui.available_rect_before_wrap();
                    let drag = egui::Rect::from_min_max(
                        egui::pos2(menus_right + 8.0, bar.top()),
                        egui::pos2(free.right(), bar.bottom()),
                    );
                    super::titlebar::drag_region(ui, drag, egui::Id::unique("titlebar_drag"));
                }
            });
        });
    });
}

/// A menu entry that pushes `action` when clicked.
fn item(ui: &mut Ui, actions: &mut Vec<Action>, text: &str, keys: &str, action: Action) {
    item_if(ui, actions, true, text, keys, action);
}

fn item_if(
    ui: &mut Ui,
    actions: &mut Vec<Action>,
    enabled: bool,
    text: &str,
    keys: &str,
    action: Action,
) {
    let mut b = Button::new(text);
    if !keys.is_empty() {
        b = b.shortcut_text(super::keys::shown(keys).into_owned());
    }
    if ui.add_enabled(enabled, b).clicked() {
        actions.push(action);
        ui.close();
    }
}

fn check(ui: &mut Ui, actions: &mut Vec<Action>, on: bool, text: &str, keys: &str, p: Panel) {
    check_if(ui, actions, true, on, text, keys, p);
}

fn check_if(
    ui: &mut Ui,
    actions: &mut Vec<Action>,
    enabled: bool,
    on: bool,
    text: &str,
    keys: &str,
    p: Panel,
) {
    // A check mark when on; the same width of blank space when off.
    let mark = if on {
        super::icons::atom(super::icons::Icon::Check)
    } else {
        egui::Atom::paint(egui::Vec2::splat(super::tokens::size::ICON), |_, _| {})
    };
    let mut b = Button::new((mark, text));
    if !keys.is_empty() {
        b = b.shortcut_text(super::keys::shown(keys).into_owned());
    }
    if ui.add_enabled(enabled, b).clicked() {
        actions.push(Action::TogglePanel(p));
    }
}

fn file_menu(ui: &mut Ui, app: &mut RustermXApp) {
    let a = &mut app.actions;
    ui.menu_button("File", |ui| {
        item(ui, a, "New tab", "Ctrl+Shift+T", Action::NewTab);
        item(
            ui,
            a,
            "New local terminal",
            "",
            Action::OpenLocalShellIn(None),
        );
        item(
            ui,
            a,
            "New SSH session…",
            "Ctrl+N",
            Action::NewSession {
                protocol: Protocol::Ssh,
                group: String::new(),
            },
        );
        ui.separator();
        item(ui, a, "Import…", "", Action::ImportBackup);
        item(ui, a, "Import ~/.ssh/config…", "", Action::ImportSshConfig);
        item(ui, a, "Import from MobaXterm…", "", Action::ImportMobaXterm);
        item(
            ui,
            a,
            "Import from Termius (CSV)…",
            "",
            Action::ImportTermius,
        );
        item(
            ui,
            a,
            "Import WindTerm folder…",
            "",
            Action::ImportWindTermFolder,
        );
        ui.separator();
        item(ui, a, "Snippets…", "", Action::ManageSnippets);
        item(ui, a, "Settings", "Ctrl+,", Action::OpenSettings);
        ui.separator();
        item(ui, a, "Lock", "Ctrl+Shift+L", Action::LockNow);
        ui.separator();
        if super::widgets::button(ui, "Quit").clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            ui.close();
        }
    });
}

fn view_menu(ui: &mut Ui, app: &mut RustermXApp) {
    let ap = app.settings.appearance.clone();
    let (gutter_ts, gutter_ln) = (
        app.settings.terminal.gutter_timestamps,
        app.settings.terminal.gutter_line_numbers,
    );
    let active = app.workspace.active_id();
    let active_conn = app
        .workspace
        .active()
        .is_some_and(|t| t.kind.is_connection());
    let has_fm = active.is_some_and(|id| app.file_managers.contains_key(&id));
    let fm_on = active.is_some_and(|id| app.sftp_visible(id));
    let split = app.workspace.split();
    let hidden = app.workspace.hidden().count();
    let others = active
        .map(|id| app.workspace.others_of(id))
        .unwrap_or_default();
    let has_closed = !app.workspace.closed().is_empty();
    let fullscreen = app.view.fullscreen;
    let size = app
        .workspace
        .active()
        .map(|t| app.font_size_for(t))
        .unwrap_or(app.settings.terminal.font_size);
    let a = &mut app.actions;
    ui.menu_button("View", |ui| {
        ui.menu_button("Panels", |ui| {
            check(
                ui,
                a,
                ap.show_sidebar,
                "Session explorer",
                "Ctrl+B",
                Panel::Sidebar,
            );
            check(ui, a, ap.show_toolbar, "Toolbar", "", Panel::Toolbar);
            check(
                ui,
                a,
                ap.show_tab_bar,
                "Terminal tab bar",
                "",
                Panel::TabBar,
            );
            check_if(
                ui,
                a,
                has_fm,
                fm_on,
                "SFTP file manager",
                "Ctrl+Shift+E",
                Panel::FileManager,
            );
            check(
                ui,
                a,
                ap.show_transfer_queue,
                "Transfer queue",
                "",
                Panel::TransferQueue,
            );
            check(
                ui,
                a,
                ap.show_status_bar,
                "Status bar",
                "",
                Panel::StatusBar,
            );
        });
        ui.menu_button("Terminal", |ui| {
            ui.label(format!("Font size: {size:.0} px"));
            item(
                ui,
                a,
                "Zoom in",
                "Ctrl+=",
                Action::Zoom {
                    tab: None,
                    steps: 1.0,
                },
            );
            item(
                ui,
                a,
                "Zoom out",
                "Ctrl+-",
                Action::Zoom {
                    tab: None,
                    steps: -1.0,
                },
            );
            item(ui, a, "Reset zoom", "Ctrl+0", Action::ResetZoom(None));
            ui.separator();
            check(
                ui,
                a,
                gutter_ts,
                "Timestamp gutter",
                "",
                Panel::TimestampGutter,
            );
            check(
                ui,
                a,
                gutter_ln,
                "Line-number gutter",
                "",
                Panel::LineNumberGutter,
            );
            ui.separator();
            let label = if fullscreen {
                "Exit full screen"
            } else {
                "Full screen"
            };
            item(ui, a, label, "F11", Action::ToggleFullscreen);
        });
        ui.menu_button("Workspace", |ui| {
            let splits = ap.split_terminals;
            item(ui, a, "Single view", "", Action::SetSplit(None));
            item_if(
                ui,
                a,
                splits,
                "Split vertically (side by side)",
                "",
                Action::SetSplit(Some(SplitDir::Vertical)),
            );
            item_if(
                ui,
                a,
                splits,
                "Split horizontally (stacked)",
                "",
                Action::SetSplit(Some(SplitDir::Horizontal)),
            );
            ui.separator();
            item_if(
                ui,
                a,
                split.is_some(),
                "Focus other pane",
                "Ctrl+Shift+O",
                Action::FocusOtherPane,
            );
            let max = if split.is_some_and(|s| s.maximized) {
                "Restore split"
            } else {
                "Maximize focused pane"
            };
            item_if(ui, a, split.is_some(), max, "", Action::ToggleMaximizePane);
            ui.separator();
            item_if(
                ui,
                a,
                split.is_some(),
                "Reset layout",
                "",
                Action::ResetLayout,
            );
            item(
                ui,
                a,
                "Restore default layout",
                "",
                Action::RestoreDefaultLayout,
            );
        });
        ui.menu_button("Tabs", |ui| {
            item_if(
                ui,
                a,
                hidden > 0,
                &format!("Show all tabs ({hidden} hidden)"),
                "",
                Action::ShowAllTabs,
            );
            if let Some(id) = active {
                item(
                    ui,
                    a,
                    "Hide active tab",
                    "Ctrl+Shift+H",
                    Action::HideTab(id),
                );
            }
            item(ui, a, "Manage hidden tabs…", "", Action::ManageHiddenTabs);
            ui.separator();
            item(
                ui,
                a,
                "Switch to tab…",
                "Ctrl+Shift+P",
                Action::OpenTabSwitcher,
            );
            if let (Some(id), true) = (active, active_conn) {
                item(
                    ui,
                    a,
                    "Duplicate tab",
                    "Ctrl+Shift+D",
                    Action::DuplicateTab(id),
                );
            }
            item_if(
                ui,
                a,
                has_closed,
                "Reopen closed tab",
                "Ctrl+Shift+R",
                Action::ReopenClosedTab,
            );
            ui.separator();
            item_if(
                ui,
                a,
                !others.is_empty(),
                "Close other tabs",
                "",
                Action::RequestCloseTabs(others.clone()),
            );
            item_if(
                ui,
                a,
                active.is_some(),
                "Close tab",
                "Ctrl+Shift+W",
                Action::CloseActiveTab,
            );
        });
    });
}

/// Returns the right edge of the Help button (where the title bar's drag
/// area starts).
fn help_menu(ui: &mut Ui, app: &mut RustermXApp) -> f32 {
    let a = &mut app.actions;
    ui.menu_button("Help", |ui| {
        item(ui, a, "Welcome page", "", Action::OpenWelcome);
        item(ui, a, "Diagnostics", "", Action::ToggleDiagnostics);
        item(ui, a, "About RustermX", "", Action::ShowAbout);
    })
    .response
    .rect
    .right()
}

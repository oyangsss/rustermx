//! Command palette (Ctrl+K / Ctrl+Shift+P): one searchable list of open
//! tabs, saved sessions, commands and terminal themes. It replaces the
//! row of toolbar buttons and the toolbar theme picker.

use super::actions::{Action, Panel};
use super::icons::{self, Icon};
use super::style;
use super::tokens::{radius, size, Tokens};
use super::widgets;
use crate::app::RustermXApp;
use crate::core::session::{OsKind, Protocol};
use crate::core::workspace::{SplitDir, TabKind};
use eframe::egui::{self, Align2, CornerRadius, Key, RichText, Sense};
use uuid::Uuid;

/// Palette state while it is open.
#[derive(Default)]
pub struct Palette {
    pub query: String,
    pub cursor: usize,
    focused: bool,
}

#[derive(Clone)]
enum Pick {
    Tab(u64),
    Session(Uuid),
    Theme(String),
    Snippet(Uuid),
    Command(usize),
}

struct Entry {
    pick: Pick,
    group: &'static str,
    title: String,
    detail: String,
    shortcut: &'static str,
    icon: Icon,
    os: Option<(OsKind, Protocol)>,
}

type Make = fn(Option<u64>) -> Option<Action>;

/// Commands: icon, title, shortcut, action (given the active tab).
const COMMANDS: &[(Icon, &str, &str, Make)] = &[
    (Icon::Terminal, "New SSH session…", "Ctrl+N", |_| {
        Some(Action::NewSession {
            protocol: Protocol::Ssh,
            group: String::new(),
        })
    }),
    (Icon::Folder, "New SFTP session…", "", |_| {
        Some(Action::NewSession {
            protocol: Protocol::Sftp,
            group: String::new(),
        })
    }),
    (Icon::Folder, "New FTP / FTPS session…", "", |_| {
        Some(Action::NewSession {
            protocol: Protocol::Ftp,
            group: String::new(),
        })
    }),
    (Icon::Monitor, "Open local shell", "", |_| {
        Some(Action::OpenLocalShell)
    }),
    (Icon::Plus, "New tab", "Ctrl+Shift+T", |_| {
        Some(Action::NewTab)
    }),
    (Icon::Undo, "Reopen closed tab", "Ctrl+Shift+R", |_| {
        Some(Action::ReopenClosedTab)
    }),
    (Icon::Folder, "Toggle file panel", "Ctrl+Shift+E", |tab| {
        tab.map(Action::ToggleFiles)
    }),
    (Icon::PanelLeft, "Toggle sidebar", "Ctrl+B", |_| {
        Some(Action::TogglePanel(Panel::Sidebar))
    }),
    (Icon::Clock, "Toggle timestamp gutter", "", |_| {
        Some(Action::TogglePanel(Panel::TimestampGutter))
    }),
    (Icon::Menu, "Toggle line-number gutter", "", |_| {
        Some(Action::TogglePanel(Panel::LineNumberGutter))
    }),
    (Icon::Columns, "Split side by side", "", |_| {
        Some(Action::SetSplit(Some(SplitDir::Vertical)))
    }),
    (Icon::Rows, "Split stacked", "", |_| {
        Some(Action::SetSplit(Some(SplitDir::Horizontal)))
    }),
    (Icon::Close, "Unsplit", "", |_| Some(Action::SetSplit(None))),
    (Icon::EyeOff, "Manage hidden tabs…", "", |_| {
        Some(Action::ManageHiddenTabs)
    }),
    (Icon::Key, "Create SSH key…", "", |_| {
        Some(Action::OpenKeyDialog(super::key_dialog::Purpose::Create))
    }),
    (Icon::Zap, "Manage snippets…", "", |_| {
        Some(Action::ManageSnippets)
    }),
    (Icon::Settings, "Settings", "Ctrl+,", |_| {
        Some(Action::OpenSettings)
    }),
    (Icon::Palette, "Browse and customize themes…", "", |_| {
        Some(Action::OpenThemes)
    }),
    (Icon::Activity, "Diagnostics", "", |_| {
        Some(Action::ToggleDiagnostics)
    }),
    (Icon::Download, "Import sessions…", "", |_| {
        Some(Action::ImportBackup)
    }),
    (Icon::Download, "Import ~/.ssh/config…", "", |_| {
        Some(Action::ImportSshConfig)
    }),
    (Icon::Download, "Import from MobaXterm…", "", |_| {
        Some(Action::ImportMobaXterm)
    }),
    (Icon::Download, "Import from Termius (CSV)…", "", |_| {
        Some(Action::ImportTermius)
    }),
    (Icon::Download, "Import WindTerm folder…", "", |_| {
        Some(Action::ImportWindTermFolder)
    }),
    (Icon::Maximize, "Toggle full screen", "F11", |_| {
        Some(Action::ToggleFullscreen)
    }),
    (Icon::Lock, "Lock RustermX", "Ctrl+Shift+L", |_| {
        Some(Action::LockNow)
    }),
];

fn matches(q: &str, hay: &[&str]) -> bool {
    q.split_whitespace().all(|w| {
        hay.iter()
            .any(|h| h.to_lowercase().contains(&w.to_lowercase()))
    })
}

fn entries(app: &RustermXApp, q: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    for tab in app.workspace.tabs() {
        let session = match tab.kind {
            TabKind::Session(id) => app.sessions.get(id),
            _ => None,
        };
        let title = app.tab_label(tab);
        let mut detail = session.map(|s| s.endpoint()).unwrap_or_default();
        if tab.is_hidden() {
            detail.push_str("  hidden");
        }
        if app.workspace.active_id() == Some(tab.id) {
            detail.push_str("  current");
        }
        if matches(q, &[&title, &detail]) {
            out.push(Entry {
                pick: Pick::Tab(tab.id),
                group: "Open tabs",
                title,
                detail,
                shortcut: "",
                icon: Icon::Terminal,
                os: session.map(|s| (s.os(), s.protocol)),
            });
        }
    }
    for s in app.sessions.search(q, app.state.sort).into_iter().take(30) {
        out.push(Entry {
            pick: Pick::Session(s.id),
            group: "Saved sessions",
            title: s.name.clone(),
            detail: s.endpoint(),
            shortcut: "",
            icon: widgets::protocol_icon(s.protocol),
            os: Some((s.os(), s.protocol)),
        });
    }
    if app.snippet_target().is_some() {
        for s in app.snippets.all() {
            if matches(q, &[&s.name, &s.command, "snippet"]) {
                out.push(Entry {
                    pick: Pick::Snippet(s.id),
                    group: "Snippets",
                    title: s.name.clone(),
                    detail: s
                        .command
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(60)
                        .collect(),
                    shortcut: "",
                    icon: Icon::Zap,
                    os: None,
                });
            }
        }
    }
    for (i, (icon, title, shortcut, _)) in COMMANDS.iter().enumerate() {
        if matches(q, &[title]) {
            out.push(Entry {
                pick: Pick::Command(i),
                group: "Commands",
                title: title.to_string(),
                detail: String::new(),
                shortcut,
                icon: *icon,
                os: None,
            });
        }
    }
    let current = app
        .settings
        .terminal
        .global_theme(app.settings.appearance.mode);
    for t in app.themes.all() {
        let title = format!("Theme: {}", t.name);
        if matches(q, &[&title, "theme"]) && !q.is_empty() {
            out.push(Entry {
                pick: Pick::Theme(t.id.clone()),
                group: "Terminal themes",
                detail: if t.id == current {
                    "current".into()
                } else {
                    String::new()
                },
                title,
                shortcut: "",
                icon: Icon::Palette,
                os: None,
            });
        }
    }
    out
}

pub fn show(ctx: &egui::Context, app: &mut RustermXApp) {
    let Some(q) = app.view.tab_switcher.as_ref().map(|s| s.query.clone()) else {
        return;
    };
    let t = app.chrome;
    let list = entries(app, q.trim());
    let active = app.workspace.active_id();
    let (up, down, enter, esc) = ctx.input(|i| {
        (
            i.key_pressed(Key::ArrowUp),
            i.key_pressed(Key::ArrowDown),
            i.key_pressed(Key::Enter),
            i.key_pressed(Key::Escape),
        )
    });
    let state = app.view.tab_switcher.as_mut().expect("checked above");
    if down && !list.is_empty() {
        state.cursor = (state.cursor + 1) % list.len();
    }
    if up && !list.is_empty() {
        state.cursor = (state.cursor + list.len() - 1) % list.len();
    }
    state.cursor = state.cursor.min(list.len().saturating_sub(1));
    let mut pick = if enter {
        list.get(state.cursor).map(|e| e.pick.clone())
    } else {
        None
    };
    let mut hover_theme = None;
    let modal = egui::Modal::new(egui::Id::unique("command_palette"))
        .frame(
            egui::Frame::NONE
                .fill(t.bg_elevated)
                .stroke(egui::Stroke::new(1.0, t.border_subtle))
                .corner_radius(CornerRadius::same(radius::MENU))
                .inner_margin(egui::Margin::same(8)),
        )
        .backdrop_color(t.scrim)
        .show(ctx, |ui| {
            ui.set_width(560.0);
            let edit = widgets::flat_input(
                ui,
                &t,
                &mut state.query,
                "Type a command, tab, session, snippet or theme",
                Some(Icon::Search),
                "palette_query",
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
                .max_height(400.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if list.is_empty() {
                        ui.label(RichText::new("  Nothing matches.").color(t.text_muted));
                    }
                    let mut group = "";
                    for (i, e) in list.iter().enumerate() {
                        if e.group != group {
                            group = e.group;
                            ui.add_space(4.0);
                            widgets::section_header(ui, &t, group, None, None);
                        }
                        let resp = row(ui, &t, e, i == state.cursor);
                        if i == state.cursor && (up || down) {
                            resp.scroll_to_me(None);
                        }
                        if resp.hovered() {
                            if let Pick::Theme(id) = &e.pick {
                                hover_theme = Some(id.clone());
                            }
                        }
                        if resp.clicked() {
                            pick = Some(e.pick.clone());
                        }
                    }
                });
            ui.add_space(4.0);
            ui.label(widgets::meta(
                "↑↓ to move · Enter to open · Esc to close · type \"theme\" for themes",
                &t,
            ));
        });
    if let Some(id) = hover_theme {
        app.view.hover_theme_next = Some(id);
    }
    let mut close = modal.should_close() || esc;
    if let Some(p) = pick {
        match p {
            Pick::Tab(id) => {
                if app.workspace.get(id).is_some_and(|t| t.is_hidden()) {
                    app.actions.push(Action::ShowTabs(vec![id]));
                }
                app.actions.push(Action::ActivateTab(id));
            }
            Pick::Session(id) => app.actions.push(Action::OpenSession(id)),
            Pick::Theme(id) => app.actions.push(Action::SetGlobalTheme(id)),
            Pick::Snippet(id) => app.actions.push(Action::UseSnippet(id)),
            Pick::Command(i) => {
                if let Some(a) = (COMMANDS[i].3)(active) {
                    app.actions.push(a);
                }
            }
        }
        close = true;
    }
    if close {
        app.view.tab_switcher = None;
    }
}

fn row(ui: &mut egui::Ui, t: &Tokens, e: &Entry, selected: bool) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), size::ROW), Sense::click());
    if ui.is_rect_visible(rect) {
        super::motion::row_background(ui, rect, &resp, t, selected);
        let p = ui.painter();
        let bg = if selected || resp.hovered() {
            t.bg_selected
        } else {
            t.bg_elevated
        };
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 16.0, rect.center().y),
            egui::vec2(size::ICON, size::ICON),
        );
        match e.os {
            Some((os, proto)) => widgets::paint_kind_icon(p, icon_rect, os, proto, t, bg),
            None => icons::paint(p, icon_rect, e.icon, t.text_secondary),
        }
        let x = rect.left() + 34.0;
        let title = p.layout_no_wrap(e.title.clone(), style::font_body(ui), t.text_primary);
        let tw = title.size().x;
        p.galley(
            egui::pos2(x, rect.center().y - title.size().y / 2.0),
            title,
            t.text_primary,
        );
        if !e.detail.is_empty() {
            p.text(
                egui::pos2(x + tw + 12.0, rect.center().y),
                Align2::LEFT_CENTER,
                &e.detail,
                style::font_data(ui),
                t.text_muted,
            );
        }
        if !e.shortcut.is_empty() {
            p.text(
                egui::pos2(rect.right() - 10.0, rect.center().y),
                Align2::RIGHT_CENTER,
                super::keys::shown(e.shortcut),
                style::font_meta(ui),
                t.text_muted,
            );
        }
    }
    resp
}

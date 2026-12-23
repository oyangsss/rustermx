//! Content of a session tab: the live terminal when the tab has one,
//! otherwise the saved configuration with a Connect button.

use super::actions::Action;
use super::file_manager::FmCtx;
use super::icons::{self, Icon};
use super::style;
use super::terminal_preview::{self, PreviewOptions};
use super::tokens::{size, Tokens};
use super::widgets::{self, card, kv, protocol_badge};
use crate::app::RustermXApp;
use crate::connections::can_connect;
use crate::core::session::{CredentialState, Protocol, ProxyKind};
use crate::core::settings::{PanelPosition, FOLLOW_INTERFACE_THEME};
use crate::core::workspace::TabKind;
use crate::ssh::forward::ForwardState;
use crate::terminal::session::ConnState;
use eframe::egui::{self, Align, Layout, RichText, Ui};

pub fn show(ui: &mut Ui, app: &mut RustermXApp, idx: usize) {
    let chrome = app.chrome;
    let Some(tab) = app.workspace.tabs().get(idx).cloned() else {
        return;
    };
    let TabKind::Session(id) = tab.kind else {
        return;
    };
    let Some(s) = app.sessions.get(id).cloned() else {
        ui.vertical_centered(|ui| {
            ui.add_space(80.0);
            ui.label(RichText::new("This session was deleted.").heading());
            if widgets::button(ui, "Close tab").clicked() {
                app.actions.push(Action::CloseTab(tab.id));
            }
        });
        return;
    };
    if app.terminals.contains_key(&tab.id) {
        show_terminal(ui, app, idx);
        return;
    }
    let theme = app.theme_for_tab(Some(&tab)).clone();
    let can_connect = can_connect(s.protocol);

    egui::ScrollArea::vertical()
        .id_salt("session_tab_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE.inner_margin(egui::Margin::same(20)).show(ui, |ui| {
                // Header
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(size::ICON, size::ICON), egui::Sense::hover());
                    widgets::paint_session_icon(ui.painter(), r, &s, &chrome, chrome.bg_app);
                    ui.heading(&s.name);
                    ui.label(widgets::mono(s.endpoint(), &chrome));
                    protocol_badge(ui, s.protocol);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let connect = widgets::add_button_enabled(ui, can_connect, egui::Button::new((icons::atom_colored(Icon::Play, chrome.on_accent), RichText::new("Connect").color(chrome.on_accent))).fill(chrome.accent))
                            .on_disabled_hover_text("FTP and FTPS connections arrive in Phase 6.");
                        if connect.clicked() {
                            app.actions.push(Action::Connect(tab.id));
                        }
                        if widgets::add_button(ui, egui::Button::new((icons::atom(Icon::Pencil), "Edit"))).clicked() {
                            app.actions.push(Action::EditSession(id));
                        }
                        let star = if s.favorite { Icon::StarFilled } else { Icon::Star };
                        if icons::icon_button(ui, &chrome, star, "Toggle favorite")
                            .clicked()
                        {
                            app.actions.push(Action::ToggleFavorite(id));
                        }
                    });
                });
                ui.add_space(8.0);

                if can_connect {
                    banner(ui, &chrome, None, "Not connected. Press Connect to open a terminal.");
                }
                if s.protocol == Protocol::Ftp {
                    banner(ui, &chrome, Some(chrome.warn), "Plain FTP is unencrypted. Credentials and files travel in clear text; prefer SFTP or FTPS.");
                }
                if s.credential == CredentialState::RequiresInput {
                    banner(ui, &chrome, Some(chrome.warn), "Credentials for this session were not migrated. You will be asked for them when connecting.");
                }
                ui.add_space(12.0);

                ui.columns(2, |cols| {
                    card(&mut cols[0], &chrome, |ui| {
                        ui.set_width(ui.available_width());
                        widgets::section_label(ui, "Connection", &chrome);
                        ui.add_space(4.0);
                        egui::Grid::new("conn_grid").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
                            kv(ui, &chrome, "Protocol", s.protocol.label());
                            if s.protocol.needs_host() {
                                kv(ui, &chrome, "Host", s.host.clone());
                                kv(ui, &chrome, "Port", s.port.to_string());
                                kv(ui, &chrome, "Username", s.username.clone());
                            }
                            if s.protocol.is_ssh_based() {
                                kv(ui, &chrome, "Authentication", s.auth.label());
                                if let Some(k) = &s.private_key_path {
                                    kv(ui, &chrome, "Private key", k.display().to_string());
                                }
                            }
                            if s.protocol.is_ftp_based() {
                                kv(ui, &chrome, "Transfer mode", if s.ftp.passive { "Passive" } else { "Active" });
                                if s.protocol != Protocol::Ftp {
                                    kv(ui, &chrome, "TLS certificate", if s.ftp.verify_tls { "Verified" } else { "NOT verified" });
                                }
                            }
                            kv(ui, &chrome, "Credentials", s.credential.describe());
                            if s.proxy.kind != ProxyKind::None {
                                kv(ui, &chrome, "Proxy", format!("{} {}:{}", s.proxy.kind.label(), s.proxy.host, s.proxy.port));
                            }
                            if let Some(j) = s.jump_host {
                                let name = app.sessions.get(j).map(|j| j.name.clone()).unwrap_or_else(|| "(missing)".into());
                                kv(ui, &chrome, "Jump host", name);
                            }
                            if !s.forwards.is_empty() {
                                let on = s.forwards.iter().filter(|f| f.enabled).count();
                                kv(ui, &chrome, "Port forwarding", format!("{on} of {} on", s.forwards.len()));
                            }
                            kv(ui, &chrome, "Timeout", format!("{} s", s.connect_timeout_secs));
                            kv(ui, &chrome, "Keepalive", if s.keepalive_secs == 0 { "Off".into() } else { format!("every {} s", s.keepalive_secs) });
                        });
                    });
                    card(&mut cols[1], &chrome, |ui| {
                        ui.set_width(ui.available_width());
                        widgets::section_label(ui, "Session", &chrome);
                        ui.add_space(4.0);
                        egui::Grid::new("session_grid").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
                            kv(ui, &chrome, "Group", if s.group.is_empty() { "(top level)".into() } else { s.group.clone() });
                            kv(ui, &chrome, "Tags", s.tags.join(", "));
                            kv(ui, &chrome, "Terminal type", s.terminal_type.clone());
                            kv(ui, &chrome, "Startup command", s.startup_command.clone());
                            kv(ui, &chrome, "Remote directory", s.remote_directory.clone());
                        });
                        if !s.notes.trim().is_empty() {
                            ui.add_space(8.0);
                            widgets::section_label(ui, "Notes", &chrome);
                            ui.label(&s.notes);
                        }
                    });
                });
                ui.add_space(12.0);

                card(ui, &chrome, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        widgets::section_label(ui, "Terminal appearance", &chrome);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            egui::containers::menu::MenuButton::new("Terminal theme")
                                .config(keep_open_menu())
                                .ui(ui, |ui| {
                                tab_theme_menu(ui, app, tab.id, tab.theme_override.clone(), Some((s.id, s.theme.clone())));
                            });
                        });
                    });
                    ui.add_space(6.0);
                    let opts = PreviewOptions {
                        font_size: app.settings.terminal.font_size,
                        line_height: app.settings.terminal.line_height,
                        cursor_style: app.settings.terminal.cursor_style,
                    };
                    terminal_preview::show(ui, &theme, &opts, 300.0);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "{} · {:.0}px · precedence: tab > session > global default",
                            theme.name, opts.font_size
                        ))
                        .small()
                        .color(chrome.text_muted),
                    );
                });
            });
        });
}

fn banner(ui: &mut Ui, t: &Tokens, warn: Option<egui::Color32>, text: &str) {
    egui::Frame::NONE
        .fill(t.bg_panel)
        .corner_radius(egui::CornerRadius::same(super::tokens::radius::CONTROL))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (icon, color) = match warn {
                    Some(c) => (Icon::Alert, c),
                    None => (Icon::Info, t.text_muted),
                };
                icons::show(ui, icon, color);
                ui.label(RichText::new(text).color(if warn.is_some() {
                    color
                } else {
                    t.text_secondary
                }));
            });
        });
    ui.add_space(4.0);
}

/// Status colour and short text for a connection state.
pub fn state_style(chrome: &super::tokens::Tokens, state: &ConnState) -> (egui::Color32, String) {
    match state {
        ConnState::Connecting(step) => (chrome.warn, step.clone()),
        ConnState::Connected => (chrome.ok, "Connected".into()),
        ConnState::Closed { error: None } => (chrome.text_secondary, "Disconnected".into()),
        ConnState::Closed { error: Some(_) } => (chrome.err, "Connection failed".into()),
    }
}

/// A tab with a live (or ended) terminal: slim header, the terminal, and a
/// footer explaining why it closed.
pub fn show_terminal(ui: &mut Ui, app: &mut RustermXApp, idx: usize) {
    let chrome = app.chrome;
    let Some(tab) = app.workspace.tabs().get(idx).cloned() else {
        return;
    };
    let session = match tab.kind {
        TabKind::Session(id) => app.sessions.get(id).cloned(),
        _ => None,
    };
    let theme = app.theme_for_tab(Some(&tab)).clone();
    let mut term_settings = app.settings.terminal.clone();
    // Per-tab zoom (or the default size).
    term_settings.font_size = app.font_size_for(&tab);
    term_settings.font_family = app.font_family_for(&tab);
    let font_px = term_settings.font_size;
    let zoom_controls = term_settings.zoom.show_controls;
    let Some(term) = app.terminals.get(&tab.id) else {
        if tab.kind == TabKind::LocalShell {
            ui.vertical_centered(|ui| {
                ui.add_space(80.0);
                if widgets::add_button(
                    ui,
                    egui::Button::new((icons::atom(Icon::Play), "Start local shell")),
                )
                .clicked()
                {
                    app.actions.push(Action::Connect(tab.id));
                }
            });
        }
        return;
    };
    let state = term.state.clone();
    let mismatch = term.mismatch.clone();
    let retry = term.retry.clone();
    let title = term.title.clone();
    let size = term.size;
    let can_log = term.can_log();
    let logging = term.logging();
    let searching = term.search.is_some();
    // SFTP and FTP/FTPS sessions have no terminal: only the file manager.
    let files_only = session
        .as_ref()
        .is_some_and(|s| s.protocol == Protocol::Sftp || s.protocol.is_ftp_based());
    let status = state_style(&chrome, &state).1;

    // Plain top-down flow (no nested panels): header, optional banner, then
    // the terminal takes the remaining space.
    ui.spacing_mut().item_spacing.y = 0.0;
    let pane = ui.max_rect();
    // In a narrow pane (split view) the header keeps only the essentials.
    let compact = pane.width() < 700.0;
    // The header belongs to this tab's terminal (in a split, not always the
    // active one): its colours come from this tab's theme.
    let ed = Tokens::build(&app.settings.appearance, &theme).on_editor();
    egui::Frame::NONE
        .fill(ed.bg_editor)
        .inner_margin(egui::Margin::symmetric(10, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(size::ROW + 2.0);
            super::style::on_surface(ui, &ed);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                breadcrumb(ui, &ed, session.as_ref(), title.as_deref(), compact);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if state.is_open() {
                        if icons::icon_button_tinted(
                            ui,
                            &ed,
                            Icon::Power,
                            "Disconnect",
                            Some(ed.err),
                            false,
                        )
                        .clicked()
                        {
                            app.actions.push(Action::Disconnect(tab.id));
                        }
                    } else if icons::icon_button(ui, &ed, Icon::Refresh, "Reconnect").clicked() {
                        app.actions.push(Action::Connect(tab.id));
                    }
                    terminal_menu(
                        ui,
                        app,
                        &tab,
                        session.as_ref(),
                        can_log,
                        logging,
                        files_only,
                    );
                    if session
                        .as_ref()
                        .is_some_and(|s| s.protocol == Protocol::Ssh)
                    {
                        let shown = app.sftp_visible(tab.id);
                        if icons::toggle_button(
                            ui,
                            &ed,
                            Icon::Folder,
                            "File panel (Ctrl+Shift+E)",
                            shown,
                        )
                        .clicked()
                        {
                            app.actions.push(Action::ToggleFiles(tab.id));
                        }
                    }
                    forwards_menu(ui, app, &ed, tab.id, session.as_ref());
                    if files_only {
                        if let Some(s) = session.as_ref().filter(|s| s.protocol.is_ftp_based()) {
                            security_badge(ui, &ed, s);
                        }
                    } else {
                        if zoom_controls {
                            zoom_controls_ui(ui, app, tab.id, font_px);
                        }
                        if logging {
                            ui.label(RichText::new("REC").small().color(ed.err))
                                .on_hover_text(
                                    "This session's output is being written to a log file",
                                );
                            icons::show(ui, Icon::Record, ed.err);
                        }
                        if !compact {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(format!("{}×{}", size.cols, size.rows))
                                    .small()
                                    .family(egui::FontFamily::Monospace)
                                    .color(ed.text_muted),
                            )
                            .on_hover_text("Columns × rows");
                        }
                    }
                    // Only states worth reading: connecting, ended, failed.
                    if !matches!(state, ConnState::Connected) && !compact {
                        let color = match state {
                            ConnState::Closed { error: Some(_) } => ed.err,
                            _ => ed.text_muted,
                        };
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(RichText::new(&status).small().color(color))
                                .truncate(),
                        );
                    }
                });
            });
        });

    if searching {
        find_bar(ui, app, tab.id);
    }

    if let Some(m) = &mismatch {
        egui::Frame::NONE
            .fill(chrome.err.gamma_multiply(0.12))
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(
                    RichText::new("Host key changed — connection refused")
                        .strong()
                        .color(chrome.err),
                );
                ui.label(format!(
                    "The server at {}:{} presented a different {} key than the one recorded. \
                     This happens after a server is reinstalled, but it can also mean someone is \
                     intercepting the connection. Check with the server's administrator first.",
                    m.host, m.port, m.algorithm
                ));
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("New key: {}", m.fingerprint)).monospace(),
                    )
                    .selectable(true),
                );
                ui.horizontal(|ui| {
                    if m.in_own_file {
                        if widgets::danger_button(ui, &chrome, "Remove old key and reconnect")
                            .clicked()
                        {
                            app.actions.push(Action::ForgetHostKeyAndReconnect(tab.id));
                        }
                    } else {
                        ui.label(
                            RichText::new(format!(
                                "The old key is in {} (line {}). RustermX does not edit that \
                                 file; remove the line yourself, then reconnect.",
                                m.file.display(),
                                m.line
                            ))
                            .color(chrome.text_secondary),
                        );
                    }
                });
            });
    } else if let (Some(r), ConnState::Connecting(step)) = (&retry, &state) {
        egui::Frame::NONE
            .fill(chrome.bg_panel)
            .inner_margin(egui::Margin::symmetric(14, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    icons::show(ui, Icon::Alert, chrome.warn);
                    ui.label(RichText::new("Connection lost.").color(chrome.warn))
                        .on_hover_text(&r.error);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::button(ui, "Stop")
                            .on_hover_text("Do not try again")
                            .clicked()
                        {
                            app.actions.push(Action::Disconnect(tab.id));
                        }
                        // Always there, so the buttons do not jump.
                        let waiting = r.due.is_some();
                        let now = egui::Button::new("Reconnect now");
                        if widgets::add_button_enabled(ui, waiting, now).clicked() {
                            app.actions.push(Action::Connect(tab.id));
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let text = format!("{step} (attempt {})", r.attempt);
                            ui.add(
                                egui::Label::new(RichText::new(text).color(chrome.text_secondary))
                                    .truncate(),
                            );
                        });
                    });
                });
            });
    } else if let ConnState::Closed { error } = &state {
        egui::Frame::NONE
            .fill(chrome.bg_panel)
            .inner_margin(egui::Margin::symmetric(14, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    match error {
                        Some(e) => {
                            icons::show(ui, Icon::Alert, chrome.err);
                            ui.label(RichText::new(e).color(chrome.err))
                        }
                        None => {
                            ui.label(RichText::new("Session ended.").color(chrome.text_secondary))
                        }
                    };
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::primary_button(ui, &chrome, "Reconnect").clicked() {
                            app.actions.push(Action::Connect(tab.id));
                        }
                    });
                });
            });
    }

    let fm_visible = files_only || app.file_managers.get(&tab.id).is_some_and(|f| f.visible);
    // Never wider than the pane, even if a header row overflowed.
    let area = ui.available_rect_before_wrap().intersect(pane);
    ui.allocate_rect(area, egui::Sense::hover());

    // The panel slides in from its edge; the terminal takes the rest.
    let slide = if files_only {
        1.0
    } else {
        let k = ui.ctx().animate_bool_with_time(
            egui::Id::unique(("fm_slide", tab.id)),
            fm_visible,
            super::motion::time(ui.ctx(), super::tokens::motion::BASE),
        );
        super::motion::ease_out(k)
    };
    let (term_rect, fm_rect) = if slide <= 0.0 {
        (Some(area), None)
    } else if files_only {
        (None, Some(area))
    } else {
        let ratio = app.settings.appearance.file_panel_ratio.clamp(0.15, 0.85) * slide;
        let full = app.settings.appearance.file_panel_ratio.clamp(0.15, 0.85);
        let below = app.settings.sftp.panel_position == PanelPosition::Bottom;
        const GAP: f32 = 5.0;
        let (t, f, splitter) = if below {
            let y = area.bottom() - area.height() * ratio;
            (
                egui::Rect::from_min_max(area.min, egui::pos2(area.right(), y - GAP / 2.0)),
                egui::Rect::from_min_max(egui::pos2(area.left(), y + GAP / 2.0), area.max),
                egui::Rect::from_min_max(
                    egui::pos2(area.left(), y - GAP / 2.0),
                    egui::pos2(area.right(), y + GAP / 2.0),
                ),
            )
        } else {
            let x = area.right() - area.width() * ratio;
            (
                egui::Rect::from_min_max(area.min, egui::pos2(x - GAP / 2.0, area.bottom())),
                egui::Rect::from_min_max(egui::pos2(x + GAP / 2.0, area.top()), area.max),
                egui::Rect::from_min_max(
                    egui::pos2(x - GAP / 2.0, area.top()),
                    egui::pos2(x + GAP / 2.0, area.bottom()),
                ),
            )
        };
        // Draggable divider between terminal and files.
        let resp = ui.interact(
            splitter,
            egui::Id::unique(("fm_splitter", tab.id)),
            egui::Sense::drag(),
        );
        let hot = resp.hovered() || resp.dragged();
        ui.painter().rect_filled(
            splitter,
            egui::CornerRadius::ZERO,
            if hot {
                chrome.accent.gamma_multiply(0.6)
            } else {
                chrome.border_subtle
            },
        );
        if hot {
            ui.ctx().set_cursor_icon(if below {
                egui::CursorIcon::ResizeVertical
            } else {
                egui::CursorIcon::ResizeHorizontal
            });
        }
        if let (true, Some(p)) = (resp.dragged(), resp.interact_pointer_pos()) {
            let r = if below {
                (area.bottom() - p.y) / area.height()
            } else {
                (area.right() - p.x) / area.width()
            };
            app.settings.appearance.file_panel_ratio = r.clamp(0.15, 0.85);
        }
        if resp.drag_stopped() {
            app.mark_settings_dirty();
        }
        // Full size while sliding, so its content does not reflow.
        let f = if below {
            f.with_max_y(f.top() + area.height() * full)
        } else {
            f.with_max_x(f.left() + area.width() * full)
        };
        (Some(t), Some(f))
    };

    if let Some(r) = term_rect {
        if let Some(sess) = app.terminals.get_mut(&tab.id) {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt("term_area"));
            let out = super::terminal_view::show(&mut child, sess, &theme, &term_settings, tab.id);
            if out.focused {
                app.view.terminal_focused = true;
            }
            if out.zoom_steps != 0 {
                app.actions.push(Action::Zoom {
                    tab: Some(tab.id),
                    steps: out.zoom_steps as f32,
                });
            }
            for r in out.requests {
                app.terminal_request(tab.id, r);
            }
            super::terminal_menu::show(app, &tab, session.as_ref(), &out.response, out.open_menu);
            super::tab_dialogs::zoom_flash(ui, app, tab.id, r);
            super::clipboard_ops::overlays(ui, app, tab.id, r);
        }
    }
    if let Some(r) = fm_rect {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt("fm_area"));
        child.shrink_clip_rect(area);
        show_file_manager(&mut child, app, tab.id);
    }
}

/// The file manager of a tab, wired to its connection and the queue.
fn show_file_manager(ui: &mut Ui, app: &mut RustermXApp, tab_id: u64) {
    // SSH tabs have a terminal beside the panel; SFTP and FTP tabs do not.
    let has_terminal = app
        .workspace
        .get(tab_id)
        .and_then(|t| match t.kind {
            TabKind::Session(id) => app.sessions.get(id),
            _ => None,
        })
        .is_some_and(|s| s.protocol == Protocol::Ssh);
    let (sftp, status) = match app.terminals.get(&tab_id) {
        Some(t) => {
            let status = if t.sftp.is_some() {
                None
            } else if t.sftp_pending {
                let text = match &t.state {
                    ConnState::Connecting(step) => step.clone(),
                    _ => "Opening SFTP…".to_string(),
                };
                Some((text, false))
            } else if let Some(e) = &t.sftp_error {
                Some((format!("SFTP is not available: {e}"), true))
            } else if let ConnState::Closed { error: Some(e) } = &t.state {
                Some((format!("Not connected: {e}"), true))
            } else if !t.state.is_open() {
                Some(("Not connected.".to_string(), false))
            } else {
                Some(("SFTP is not open on this connection.".to_string(), true))
            };
            (t.sftp.clone(), status)
        }
        None => (None, Some(("Not connected.".to_string(), false))),
    };
    let Some(fm) = app.file_managers.get_mut(&tab_id) else {
        return;
    };
    let mut fc = FmCtx {
        tab_id,
        sftp,
        sftp_status: status,
        transfers: &mut app.transfers,
        settings: &app.settings.sftp,
        chrome: app.chrome,
        show_queue: app.settings.appearance.show_transfer_queue,
        dual_pane: app.settings.appearance.file_panel_dual_pane,
        download_dir: app
            .settings
            .general
            .default_download_dir
            .clone()
            .unwrap_or_else(crate::utils::reveal::system_downloads),
        ask_download_location: app.settings.general.ask_download_location,
        has_terminal,
    };
    let out = fm.show(ui, &mut fc);
    if let Some(path) = out.edit {
        app.edit_remote(tab_id, &path);
    }
    if let Some(path) = out.cd_in_terminal {
        if let Some(t) = app.terminals.get_mut(&tab_id) {
            if t.state == ConnState::Connected {
                // Single quotes keep the path literal in POSIX shells.
                let quoted = format!("'{}'", path.replace('\'', "'\\''"));
                t.write(format!("cd {quoted}\r").into_bytes());
                t.focus_requested = true;
            }
        }
    }
    if out.request_sftp {
        if let Some(t) = app.terminals.get_mut(&tab_id) {
            if t.state.is_open() {
                t.request_sftp();
            } else {
                // The connection itself failed (FTP login, TLS, network).
                app.actions.push(Action::Connect(tab_id));
            }
        }
    }
}

/// The find bar under the header of a terminal tab.
fn find_bar(ui: &mut Ui, app: &mut RustermXApp, tab_id: u64) {
    let chrome = app.chrome;
    let Some(t) = app.terminals.get_mut(&tab_id) else {
        return;
    };
    let Some(s) = t.search.as_mut() else {
        return;
    };
    let mut close = false;
    let mut changed = false;
    let mut step = None;
    egui::Frame::NONE
        .fill(chrome.bg_panel)
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icons::show(ui, Icon::Search, chrome.text_muted);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut s.query)
                        .id(egui::Id::unique(("find_query", tab_id)))
                        .hint_text("Find in output")
                        .desired_width(260.0),
                );
                let (enter, shift, esc, f3) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::Enter),
                        i.modifiers.shift,
                        i.key_pressed(egui::Key::Escape),
                        i.key_pressed(egui::Key::F3),
                    )
                });
                if r.changed() {
                    changed = true;
                }
                let submitted = r.lost_focus() && enter;
                if submitted || (f3 && (r.has_focus() || submitted)) {
                    step = Some(if shift {
                        alacritty_terminal::index::Direction::Right
                    } else {
                        alacritty_terminal::index::Direction::Left
                    });
                }
                if (r.has_focus() || r.lost_focus()) && esc {
                    close = true;
                }
                if s.focus || submitted {
                    s.focus = false;
                    r.request_focus();
                }
                if ui
                    .selectable_label(s.match_case, "Aa")
                    .on_hover_text("Match case")
                    .clicked()
                {
                    s.match_case = !s.match_case;
                    changed = true;
                }
                if ui
                    .selectable_label(s.regex, ".*")
                    .on_hover_text("Regular expression")
                    .clicked()
                {
                    s.regex = !s.regex;
                    changed = true;
                }
                if ui
                    .add(icons::ghost(Icon::ChevronUp))
                    .on_hover_text("Previous match, older output (Enter)")
                    .clicked()
                {
                    step = Some(alacritty_terminal::index::Direction::Left);
                }
                if ui
                    .add(icons::ghost(Icon::ChevronDown))
                    .on_hover_text("Next match, newer output (Shift+Enter)")
                    .clicked()
                {
                    step = Some(alacritty_terminal::index::Direction::Right);
                }
                if let Some(e) = &s.error {
                    ui.label(RichText::new(e).small().color(chrome.err));
                } else if s.not_found && !s.query.is_empty() {
                    ui.label(RichText::new("No matches").small().color(chrome.text_muted));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::icon_button(ui, &chrome, Icon::Close, "Close (Esc)").clicked() {
                        close = true;
                    }
                });
            });
        });
    if close {
        t.search = None;
        t.focus_requested = true;
        return;
    }
    let mut term = t.term.lock();
    if changed {
        s.restart(&mut term);
    } else if let Some(dir) = step {
        s.step(&mut term, dir);
    }
}

/// `ssh › user@host:port › name › remote title` in the mono face; the last
/// segment is the brightest.
fn breadcrumb(
    ui: &mut Ui,
    t: &Tokens,
    session: Option<&crate::core::session::SessionConfig>,
    title: Option<&str>,
    compact: bool,
) {
    let mut parts: Vec<String> = Vec::new();
    match session {
        Some(s) => {
            parts.push(s.protocol.short().to_lowercase());
            if !compact && s.protocol.needs_host() {
                parts.push(s.endpoint());
            }
            parts.push(s.name.clone());
        }
        None => parts.push("local".into()),
    }
    if let Some(tt) = title.filter(|tt| !tt.is_empty() && !compact) {
        parts.push(tt.to_string());
    }
    let font = style::font_data(ui);
    let mut job = egui::text::LayoutJob::default();
    let last = parts.len() - 1;
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            job.append(
                "  ›  ",
                0.0,
                egui::TextFormat::simple(font.clone(), t.text_muted),
            );
        }
        let color = if i == last {
            t.text_primary
        } else {
            t.text_secondary
        };
        job.append(p, 0.0, egui::TextFormat::simple(font.clone(), color));
    }
    job.wrap =
        egui::text::TextWrapping::truncate_at_width((ui.available_width() - 260.0).max(80.0));
    let resp = ui.add(egui::Label::new(job).selectable(false));
    if let Some(s) = session {
        resp.on_hover_text(format!("{} · {}", s.protocol.label(), s.endpoint()));
    }
}

/// `− 14 +` zoom controls (drawn right to left); click the size to reset.
fn zoom_controls_ui(ui: &mut Ui, app: &mut RustermXApp, tab_id: u64, px: f32) {
    let t = app.chrome.on_editor();
    if icons::icon_button(ui, &t, Icon::Plus, "Zoom in (Ctrl+= or Ctrl+wheel up)").clicked() {
        app.actions.push(Action::Zoom {
            tab: Some(tab_id),
            steps: 1.0,
        });
    }
    let label = ui
        .add(
            egui::Label::new(
                RichText::new(format!("{px:.1}").trim_end_matches(".0").to_string())
                    .small()
                    .family(egui::FontFamily::Monospace)
                    .color(t.text_muted),
            )
            .sense(egui::Sense::click()),
        )
        .on_hover_text(super::keys::shown(
            "Font size in px; click to reset (Ctrl+0)",
        ));
    if label.clicked() {
        app.actions.push(Action::ResetZoom(Some(tab_id)));
    }
    if icons::icon_button(ui, &t, Icon::Minus, "Zoom out (Ctrl+- or Ctrl+wheel down)").clicked() {
        app.actions.push(Action::Zoom {
            tab: Some(tab_id),
            steps: -1.0,
        });
    }
}

/// "Encrypted" or "unencrypted" marker in the header of an FTP tab.
fn security_badge(ui: &mut Ui, t: &Tokens, s: &crate::core::session::SessionConfig) {
    let (text, color, hover) = match s.protocol {
        Protocol::Ftp => (
            "Unencrypted",
            t.warn,
            "Plain FTP: the password and all files travel in clear text.",
        ),
        _ if s.ftp.verify_tls => (
            "TLS",
            t.text_muted,
            "FTPS: encrypted, and the server certificate was verified.",
        ),
        _ => (
            "TLS, not verified",
            t.warn,
            "FTPS: encrypted, but the server certificate is not verified, so the connection could be intercepted.",
        ),
    };
    ui.label(RichText::new(text).small().color(color))
        .on_hover_text(hover);
    let icon = if s.protocol == Protocol::Ftp {
        Icon::Alert
    } else {
        Icon::Lock
    };
    icons::show(ui, icon, color);
}

/// The "⋯" menu of a terminal tab: find, theme, logging, clearing, editing.
fn terminal_menu(
    ui: &mut Ui,
    app: &mut RustermXApp,
    tab: &crate::core::workspace::Tab,
    session: Option<&crate::core::session::SessionConfig>,
    can_log: bool,
    logging: bool,
    files_only: bool,
) {
    let tab_id = tab.id;
    icons::menu(ui, Icon::More, "More", |ui| {
        if !files_only {
            if widgets::add_button(
                ui,
                egui::Button::new((icons::atom(Icon::Search), "Find…"))
                    .shortcut_text(super::keys::shown("Ctrl+Shift+F").into_owned()),
            )
            .clicked()
            {
                app.actions.push(Action::Find(tab_id));
                ui.close();
            }
            theme_submenu(ui, app, tab, session);
            font_submenu(ui, app, tab, session);
            ui.separator();
            if widgets::button(ui, "Clear terminal")
                .on_hover_text("Clear the screen and the scrollback")
                .clicked()
            {
                app.actions.push(Action::ClearTerminal(tab_id));
                ui.close();
            }
            if widgets::button(ui, "Clear scrollback").clicked() {
                app.actions.push(Action::ClearScrollback(tab_id));
                ui.close();
            }
            ui.separator();
            if widgets::add_button(
                ui,
                egui::Button::new((icons::atom(Icon::Download), "Save output…")),
            )
            .on_hover_text("Save the scrollback and screen as a text file")
            .clicked()
            {
                app.actions.push(Action::SaveTerminalOutput(tab_id));
                ui.close();
            }
            let (icon, label) = if logging {
                (Icon::Stop, "Stop session log")
            } else {
                (Icon::Record, "Start session log…")
            };
            if widgets::add_button_enabled(
                ui,
                can_log || logging,
                egui::Button::new((icons::atom(icon), label)),
            )
            .on_hover_text("Write everything the server sends to a text file, as it arrives")
            .on_disabled_hover_text("Session logging is available for SSH sessions")
            .clicked()
            {
                app.actions.push(Action::ToggleSessionLog(tab_id));
                ui.close();
            }
            ui.separator();
        }
        if let Some(s) = session {
            if widgets::menu_item(ui, Icon::Pencil, "Edit session…").clicked() {
                app.actions.push(Action::EditSession(s.id));
                ui.close();
            }
            if s.protocol.is_ssh_based()
                && widgets::menu_item(ui, Icon::Exchange, "Port forwarding…").clicked()
            {
                app.actions.push(Action::EditForwards(s.id));
                ui.close();
            }
            let connected = app
                .terminals
                .get(&tab_id)
                .is_some_and(|t| t.state == ConnState::Connected);
            if s.protocol.is_ssh_based() {
                let b = egui::Button::new((icons::atom(Icon::Key), "Log in with a key…"));
                if widgets::add_button_enabled(ui, connected, b)
                    .on_hover_text("Put an SSH key on the server and use it for this session")
                    .on_disabled_hover_text("Connect first")
                    .clicked()
                {
                    app.actions
                        .push(Action::OpenKeyDialog(super::key_dialog::Purpose::Install {
                            tab: tab_id,
                            session: s.id,
                        }));
                    ui.close();
                }
            }
        }
        if widgets::menu_item(ui, Icon::Refresh, "Reconnect").clicked() {
            app.actions.push(Action::RequestReconnect(tab_id));
            ui.close();
        }
    });
}

/// The session's open ports, if it has any: a button with a list.
fn forwards_menu(
    ui: &mut Ui,
    app: &mut RustermXApp,
    ed: &Tokens,
    tab_id: u64,
    session: Option<&crate::core::session::SessionConfig>,
) {
    let (Some(s), Some(term)) = (session, app.terminals.get(&tab_id)) else {
        return;
    };
    if term.forwards.is_empty() {
        return;
    }
    let list = term.forwards.clone();
    let t = app.chrome;
    let failed = list
        .iter()
        .any(|(_, s)| matches!(s, ForwardState::Failed(_)));
    let tip = if failed {
        "Port forwarding (a port could not be opened)"
    } else {
        "Port forwarding"
    };
    let r = icons::menu(ui, Icon::Exchange, tip, |ui| {
        ui.set_min_width(300.0);
        for (f, state) in &list {
            ui.horizontal(|ui| {
                let (dot, hover) = match state {
                    ForwardState::Active => (t.ok, "Open"),
                    ForwardState::Starting => (t.warn, "Starting…"),
                    ForwardState::Failed(e) => (t.err, e.as_str()),
                };
                let (rect, r) =
                    ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(rect.center(), size::STATUS_DOT / 2.0, dot);
                r.on_hover_text(hover);
                ui.label(widgets::mono(
                    format!("{} → {}", f.listen(), f.target()),
                    &t,
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::icon_button(ui, &t, Icon::Copy, "Copy address").clicked() {
                        app.clipboard.write(f.listen());
                    }
                    ui.label(widgets::meta(f.kind.label(), &t));
                });
            });
            if let ForwardState::Failed(e) = state {
                ui.label(RichText::new(e).small().color(t.err));
            }
        }
        ui.separator();
        if widgets::menu_item(ui, Icon::Pencil, "Edit port forwarding…").clicked() {
            app.actions.push(Action::EditForwards(s.id));
            ui.close();
        }
    });
    if failed {
        let at = r.rect.right_top() + egui::vec2(-5.0, 5.0);
        ui.painter()
            .circle_filled(at, size::STATUS_DOT / 2.0, ed.err);
    }
}

/// "Terminal theme ›" of a tab. Clicks inside (scope, search) keep it open; a
/// pick closes it.
pub(super) fn theme_submenu(
    ui: &mut Ui,
    app: &mut RustermXApp,
    tab: &crate::core::workspace::Tab,
    session: Option<&crate::core::session::SessionConfig>,
) -> egui::Response {
    egui::containers::menu::SubMenuButton::new((icons::atom(Icon::Palette), "Terminal theme"))
        .config(keep_open_menu())
        .ui(ui, |ui| {
            tab_theme_menu(
                ui,
                app,
                tab.id,
                tab.theme_override.clone(),
                session.map(|s| (s.id, s.theme.clone())),
            );
        })
        .0
}

/// "Font ›" of a tab.
pub(super) fn font_submenu(
    ui: &mut Ui,
    app: &mut RustermXApp,
    tab: &crate::core::workspace::Tab,
    session: Option<&crate::core::session::SessionConfig>,
) -> egui::Response {
    egui::containers::menu::SubMenuButton::new((icons::atom(Icon::Type), "Font"))
        .config(keep_open_menu())
        .ui(ui, |ui| {
            tab_font_menu(ui, app, tab, session.map(|s| s.id));
        })
        .0
}

/// Where a pick in the tab theme menu is stored.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeScope {
    /// The default of every tab without a theme of its own (saved).
    #[default]
    Default,
    /// The session's own theme (saved with the session).
    Session,
    /// This tab only, until it closes (not saved).
    Tab,
}

/// Body of the tab theme submenu. A pick changes the default theme of every
/// tab (the expected result, saved in the settings) unless "This session"
/// (saved with the session) or "This tab" (until the tab closes) is chosen
/// above the list. Hovering an entry previews it on the whole tab.
fn tab_theme_menu(
    ui: &mut Ui,
    app: &mut RustermXApp,
    tab_id: u64,
    tab_theme: Option<String>,
    session: Option<(uuid::Uuid, Option<String>)>,
) {
    ui.set_width(size::PICKER_W);
    let chrome = app.chrome;
    let mode = app.settings.appearance.mode;
    let name_of = |app: &RustermXApp, id: &str| app.themes.get_or_default(id).name.clone();
    let global_setting = app.settings.terminal.global_theme_setting(mode).to_string();
    let global_name = name_of(app, app.settings.terminal.global_theme(mode));
    let session_theme = session.as_ref().and_then(|(_, t)| t.clone());

    // Start on the scope that decides what this tab shows.
    let scope_id = egui::Id::unique(("theme_scope", tab_id));
    let mut scope =
        ui.data(|d| d.get_temp::<ThemeScope>(scope_id))
            .unwrap_or(if tab_theme.is_some() {
                ThemeScope::Tab
            } else if session_theme.is_some() {
                ThemeScope::Session
            } else {
                ThemeScope::Default
            });
    if session.is_none() && scope == ThemeScope::Session {
        scope = ThemeScope::Default;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let mut pick = |ui: &mut Ui, s: ThemeScope, label: &str, tip: &str| {
            if ui
                .selectable_label(scope == s, label)
                .on_hover_text(tip)
                .clicked()
            {
                scope = s;
            }
        };
        pick(
            ui,
            ThemeScope::Default,
            "All tabs",
            "Change the default theme (saved)",
        );
        if session.is_some() {
            pick(
                ui,
                ThemeScope::Session,
                "This session",
                "Use the theme every time this session connects (saved)",
            );
        }
        pick(
            ui,
            ThemeScope::Tab,
            "This tab",
            "Only this tab, until it closes (not saved)",
        );
    });
    ui.data_mut(|d| d.insert_temp(scope_id, scope));

    // What a tab with no choice at the chosen scope falls back to.
    let (current, inherit_label) = match scope {
        ThemeScope::Default => (
            Some(global_setting.clone()).filter(|g| g != FOLLOW_INTERFACE_THEME),
            "Follow interface".to_string(),
        ),
        ThemeScope::Session => (
            session_theme.clone(),
            format!("Use the default ({global_name})"),
        ),
        ThemeScope::Tab => {
            let below = session_theme
                .as_deref()
                .map(|id| format!("Use the session theme ({})", name_of(app, id)))
                .unwrap_or_else(|| format!("Use the default ({global_name})"));
            (tab_theme.clone(), below)
        }
    };
    // Say when a more specific choice hides the one being changed.
    let shadowed = match scope {
        ThemeScope::Default => tab_theme
            .as_deref()
            .map(|id| format!("This tab shows {} (this tab only).", name_of(app, id)))
            .or_else(|| {
                session_theme
                    .as_deref()
                    .map(|id| format!("This session uses {}.", name_of(app, id)))
            }),
        ThemeScope::Session => tab_theme
            .as_deref()
            .map(|id| format!("This tab shows {} (this tab only).", name_of(app, id))),
        ThemeScope::Tab => None,
    };
    if let Some(note) = shadowed {
        ui.label(RichText::new(note).small().color(chrome.text_muted));
    }
    ui.separator();

    let apply = |app: &mut RustermXApp, theme: Option<String>| match scope {
        ThemeScope::Default => {
            app.actions.push(Action::SetGlobalTheme(
                theme.unwrap_or_else(|| FOLLOW_INTERFACE_THEME.to_string()),
            ));
            // The pick should show here at once: drop this tab's own choice.
            app.actions.push(Action::SetTabTheme(tab_id, None));
        }
        ThemeScope::Session => {
            if let Some((sid, _)) = &session {
                app.actions.push(Action::SetSessionTheme(*sid, theme));
                app.actions.push(Action::SetTabTheme(tab_id, None));
            }
        }
        ThemeScope::Tab => app.actions.push(Action::SetTabTheme(tab_id, theme)),
    };

    let search_id = egui::Id::unique(("theme_search", tab_id));
    let mut query = ui
        .data(|d| d.get_temp::<String>(search_id))
        .unwrap_or_default();
    // Stays above the list while it scrolls. Down moves into the list.
    let search = widgets::flat_input(
        ui,
        &chrome,
        &mut query,
        "Search themes",
        Some(Icon::Search),
        "theme_search_input",
    );
    let first = super::motion::first_shown(ui, ("theme_list", tab_id));
    if first {
        query.clear();
        search.request_focus();
    }
    ui.data_mut(|d| d.insert_temp(search_id, query.clone()));
    let query = query.trim().to_lowercase();
    ui.add_space(4.0);

    let themes: Vec<_> = app
        .themes
        .all()
        .filter(|t| t.name.to_lowercase().contains(&query))
        .cloned()
        .collect();
    // Enter in the search field takes the only match.
    if let ([only], true) = (
        themes.as_slice(),
        search.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)),
    ) {
        apply(app, Some(only.id.clone()));
        ui.close();
    }
    if query.is_empty() {
        let r = theme_row(ui, &chrome, None, &inherit_label, current.is_none());
        if r.clicked() {
            apply(app, None);
            ui.close();
        }
    }
    egui::ScrollArea::vertical()
        .max_height(360.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let custom = |t: &crate::themes::palette::TerminalTheme, app: &RustermXApp| {
                !app.themes.is_builtin(&t.id)
            };
            if themes.is_empty() {
                ui.label(RichText::new("No theme matches.").color(chrome.text_muted));
            }
            for title in ["Dark", "Light", "Custom"] {
                let group: Vec<_> = themes
                    .iter()
                    .filter(|t| match title {
                        "Custom" => custom(t, app),
                        "Dark" => !custom(t, app) && t.is_dark(),
                        _ => !custom(t, app) && !t.is_dark(),
                    })
                    .collect();
                if group.is_empty() {
                    continue;
                }
                widgets::section_label(ui, title, &chrome);
                for th in group {
                    let on = current.as_deref() == Some(th.id.as_str());
                    let r = theme_row(ui, &chrome, Some(th), &th.name, on);
                    if on && first {
                        r.scroll_to_me(Some(Align::Center));
                    }
                    if r.gained_focus() {
                        r.scroll_to_me(None);
                    }
                    // The pointer wins over the keyboard position.
                    if r.hovered() || (r.has_focus() && app.view.hover_theme_next.is_none()) {
                        app.view.hover_theme_next = Some(th.id.clone());
                    }
                    if r.clicked() {
                        apply(app, Some(th.id.clone()));
                        ui.close();
                    }
                }
            }
        });
}

/// One full-width row of a theme menu: swatch, name, and a check when chosen.
fn theme_row(
    ui: &mut Ui,
    t: &Tokens,
    theme: Option<&crate::themes::palette::TerminalTheme>,
    name: &str,
    checked: bool,
) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(
        egui::vec2(size::PICKER_W, size::PICKER_ROW),
        egui::Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        super::motion::row_background(ui, rect, &r, t, false);
        let p = ui.painter();
        let x = rect.left() + 8.0;
        if let Some(th) = theme {
            let sw = egui::Rect::from_min_size(
                egui::pos2(x, rect.center().y - 8.0),
                egui::vec2(44.0, 16.0),
            );
            widgets::paint_theme_swatch(p, sw, th);
        }
        p.text(
            egui::pos2(x + 56.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            name,
            egui::TextStyle::Body.resolve(ui.style()),
            t.text_primary,
        );
        if checked {
            let c = egui::Rect::from_center_size(
                egui::pos2(rect.right() - 16.0, rect.center().y),
                egui::vec2(14.0, 14.0),
            );
            icons::paint(p, c, Icon::Check, t.accent);
        }
    }
    r
}

/// A row "label … − value +"; returns the step asked for (-1 or 1).
fn stepper(ui: &mut Ui, t: &Tokens, label: &str, value: String) -> Option<f32> {
    let mut step = None;
    ui.allocate_ui_with_layout(
        egui::vec2(size::PICKER_W, size::PICKER_ROW),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(8.0);
            ui.label(label);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let name = label.to_lowercase();
                if icons::icon_button(ui, t, Icon::Plus, &format!("Increase {name}")).clicked() {
                    step = Some(1.0);
                }
                let font = style::font_data(ui);
                ui.add_sized(
                    [44.0, 20.0],
                    egui::Label::new(RichText::new(value).font(font)).selectable(false),
                );
                if icons::icon_button(ui, t, Icon::Minus, &format!("Decrease {name}")).clicked() {
                    step = Some(-1.0);
                }
            });
        },
    );
    step
}

/// Body of the tab's Font submenu: where a pick is stored (every tab, or
/// this session), the size, then the font list (hover previews, click
/// applies, Esc keeps the current font).
fn tab_font_menu(
    ui: &mut Ui,
    app: &mut RustermXApp,
    tab: &crate::core::workspace::Tab,
    session: Option<uuid::Uuid>,
) {
    ui.set_width(size::PICKER_W);
    let chrome = app.chrome;
    let tab_id = tab.id;
    let cfg = session.and_then(|id| app.sessions.get(id)).cloned();
    let scope_id = egui::Id::unique(("font_scope", tab_id));
    let own = cfg
        .as_ref()
        .is_some_and(|c| c.font_family.is_some() || c.font_size.is_some());
    let mut this_session =
        ui.data(|d| d.get_temp::<bool>(scope_id)).unwrap_or(own) && cfg.is_some();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if ui
            .selectable_label(!this_session, "All tabs")
            .on_hover_text("Change the default font (saved)")
            .clicked()
        {
            this_session = false;
        }
        if cfg.is_some()
            && ui
                .selectable_label(this_session, "This session")
                .on_hover_text("Use this font every time this session connects (saved)")
                .clicked()
        {
            this_session = true;
        }
    });
    ui.data_mut(|d| d.insert_temp(scope_id, this_session));

    let global = app.settings.terminal.font_family.clone();
    let (current, size) = match (&cfg, this_session) {
        (Some(c), true) => (
            c.font_family.clone().unwrap_or_default(),
            c.font_size.unwrap_or(app.settings.terminal.font_size),
        ),
        _ => (global.clone(), app.settings.terminal.font_size),
    };
    ui.spacing_mut().item_spacing.y = 0.0;
    // Size of the chosen scope.
    let trim = |v: f32, d: usize| format!("{v:.d$}");
    if let Some(d) = stepper(ui, &chrome, "Size", trim(size, 1)) {
        match (&cfg, this_session) {
            (Some(c), true) => app
                .actions
                .push(Action::SetSessionFontSize(c.id, Some(size + d))),
            _ => app.actions.push(Action::SetGlobalFontSize(size + d)),
        }
    }
    // These two are the same for every tab.
    let ts = &mut app.settings.terminal;
    let before = (ts.line_height, ts.letter_spacing);
    if let Some(d) = stepper(ui, &chrome, "Line height", trim(ts.line_height, 2)) {
        ts.line_height = ((ts.line_height + d * 0.05) * 20.0).round() / 20.0;
        ts.line_height = ts.line_height.clamp(1.0, 1.6);
    }
    if let Some(d) = stepper(ui, &chrome, "Letter spacing", trim(ts.letter_spacing, 2)) {
        ts.letter_spacing = ((ts.letter_spacing + d * 0.25) * 4.0).round() / 4.0;
        ts.letter_spacing = ts.letter_spacing.clamp(-1.0, 2.0);
    }
    if before != (ts.line_height, ts.letter_spacing) {
        app.mark_settings_dirty();
    }
    if tab.font_size.is_some() {
        ui.label(
            RichText::new(super::keys::shown("This tab is zoomed (Ctrl+0 resets it)."))
                .small()
                .color(chrome.text_muted),
        );
    }
    ui.separator();
    if let (Some(c), true) = (&cfg, this_session) {
        let label = format!("Use the default ({})", super::fonts::font_label(&global));
        let on = c.font_family.is_none() && c.font_size.is_none();
        if ui.selectable_label(on, label).clicked() {
            app.actions.push(Action::SetSessionFont(c.id, None));
            app.actions.push(Action::SetSessionFontSize(c.id, None));
            ui.close();
        }
    }
    let shown = if current.is_empty() {
        global.clone()
    } else {
        current
    };
    let mut hover = None;
    if let Some(f) = super::font_picker::font_list(ui, &chrome, &shown, &mut hover) {
        match (&cfg, this_session) {
            (Some(c), true) => app.actions.push(Action::SetSessionFont(c.id, Some(f))),
            _ => app.actions.push(Action::SetGlobalFont(f)),
        }
        ui.close();
    }
    if hover.is_some() {
        app.view.hover_font_next = hover;
    }
    ui.separator();
    if widgets::menu_item(ui, Icon::Settings, "Font settings…").clicked() {
        app.actions.push(Action::OpenSettings);
        ui.close();
    }
}

/// Menus whose own clicks (scope, size) must not close them; picking an
/// entry closes them explicitly.
fn keep_open_menu() -> egui::containers::menu::MenuConfig {
    egui::containers::menu::MenuConfig::new()
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
}

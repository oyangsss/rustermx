//! Settings tab. Edits `app.settings` in place; any change schedules a
//! debounced save and takes effect on the next frame.

use super::actions::Action;
use super::background::PathTarget;
use super::clipboard_ops::{KeyCapture, KeyList};
use super::widgets;
use crate::app::RustermXApp;
use crate::core::event::Level;
use crate::core::session::AuthMethod;
use crate::core::settings::*;
use crate::themes::palette::Rgb;
use eframe::egui::{self, RichText, Ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Category {
    #[default]
    General,
    Terminal,
    Keyboard,
    Ssh,
    Sftp,
    Ftp,
    Appearance,
    Security,
    Performance,
    About,
}

impl Category {
    const ALL: [Category; 10] = [
        Category::General,
        Category::Terminal,
        Category::Keyboard,
        Category::Ssh,
        Category::Sftp,
        Category::Ftp,
        Category::Appearance,
        Category::Security,
        Category::Performance,
        Category::About,
    ];
    fn label(self) -> &'static str {
        match self {
            Category::General => "General",
            Category::Terminal => "Terminal",
            Category::Keyboard => "Keyboard & clipboard",
            Category::Ssh => "SSH",
            Category::Sftp => "SFTP",
            Category::Ftp => "FTP / FTPS",
            Category::Appearance => "Appearance",
            Category::Security => "Security",
            Category::Performance => "Performance",
            Category::About => "About & files",
        }
    }
}

pub fn show(ui: &mut Ui, app: &mut RustermXApp) {
    let chrome = app.chrome;
    egui::Panel::left("settings_nav")
        .resizable(false)
        .exact_size(180.0)
        .frame(
            egui::Frame::NONE
                .fill(chrome.bg_panel)
                .inner_margin(egui::Margin::same(12)),
        )
        .show(ui, |ui| {
            ui.label(RichText::new("Settings").heading().strong());
            ui.add_space(8.0);
            for c in Category::ALL {
                let selected = app.view.settings_category == c;
                let item = egui::Button::selectable(selected, c.label())
                    .min_size(egui::vec2(ui.available_width(), 28.0));
                if ui
                    .with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                        ui.add(item)
                    })
                    .inner
                    .clicked()
                {
                    app.view.settings_category = c;
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                if widgets::button(ui, "Reset all to defaults").clicked() {
                    app.settings = AppSettings::defaults();
                    app.mark_settings_dirty();
                    app.actions.push(Action::Notify(
                        crate::core::event::Level::Info,
                        "Settings reset to defaults".into(),
                    ));
                }
            });
        });

    let before = app.settings.clone();
    egui::ScrollArea::vertical()
        .id_salt("settings_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(24))
                .show(ui, |ui| {
                    ui.set_max_width(720.0);
                    ui.label(
                        RichText::new(app.view.settings_category.label())
                            .heading()
                            .strong(),
                    );
                    ui.add_space(12.0);
                    match app.view.settings_category {
                        Category::General => general(ui, app),
                        Category::Terminal => terminal(ui, app),
                        Category::Keyboard => keyboard(ui, app),
                        Category::Ssh => ssh(ui, app),
                        Category::Sftp => sftp(ui, app),
                        Category::Ftp => ftp(ui, app),
                        Category::Appearance => appearance(ui, app),
                        Category::Security => security(ui, app),
                        Category::Performance => performance(ui, app),
                        Category::About => about(ui, app),
                    }
                });
        });
    if app.settings != before {
        app.settings.sanitize();
        app.mark_settings_dirty();
    }
    let _ = chrome;
}

fn form(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([24.0, 12.0])
        .min_col_width(200.0)
        .show(ui, add);
}

fn note(ui: &mut Ui, app: &RustermXApp, text: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(text).small().color(app.chrome.text_secondary));
}

fn enum_combo<T: Copy + PartialEq + 'static>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    all: &[T],
    label: fn(T) -> &'static str,
) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(label(*value))
        .width(260.0)
        .show_ui(ui, |ui| {
            for v in all {
                ui.selectable_value(value, *v, label(*v));
            }
        });
}

fn path_picker(
    ui: &mut Ui,
    value: &mut Option<std::path::PathBuf>,
    default_label: &str,
    target: PathTarget,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        let label = value
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| default_label.to_string());
        ui.add(egui::Label::new(label).truncate());
        if widgets::button(ui, "Choose…").clicked() {
            actions.push(Action::ChoosePath(target));
        }
        if value.is_some() && widgets::button(ui, "Reset").clicked() {
            *value = None;
        }
    });
}

/// Id and name of every theme.
fn theme_names(app: &RustermXApp) -> Vec<(String, String)> {
    app.themes
        .all()
        .map(|t| (t.id.clone(), t.name.clone()))
        .collect()
}

/// Picks a default terminal theme. `hovered` gets the theme under the
/// pointer, which is previewed while the list is open.
fn theme_combo(
    ui: &mut Ui,
    salt: &str,
    value: &mut String,
    names: &[(String, String)],
    hovered: &mut Option<String>,
) -> egui::Response {
    const FOLLOW_LABEL: &str = "Follow interface (RustermX Dark / Light)";
    let current = if value == FOLLOW_INTERFACE_THEME {
        FOLLOW_LABEL
    } else {
        names
            .iter()
            .find(|(id, _)| id == value)
            .map_or("", |(_, n)| n.as_str())
    };
    egui::ComboBox::from_id_salt(salt)
        .selected_text(current)
        .width(260.0)
        .height(360.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(value, FOLLOW_INTERFACE_THEME.to_string(), FOLLOW_LABEL);
            ui.separator();
            for (id, name) in names {
                if ui
                    .selectable_value(value, id.clone(), name.as_str())
                    .hovered()
                {
                    *hovered = Some(id.clone());
                }
            }
        })
        .response
}

fn general(ui: &mut Ui, app: &mut RustermXApp) {
    let g = &mut app.settings.general;
    form(ui, "set_general", |ui| {
        ui.label("On startup");
        enum_combo(
            ui,
            "startup",
            &mut g.startup,
            StartupBehavior::ALL,
            StartupBehavior::label,
        );
        ui.end_row();
        ui.label("New tab opens");
        enum_combo(
            ui,
            "new_tab",
            &mut g.new_tab,
            NewTabBehavior::ALL,
            NewTabBehavior::label,
        );
        ui.end_row();
        ui.label("Language");
        egui::ComboBox::from_id_salt("lang")
            .selected_text("English")
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut g.language, "en".to_string(), "English");
            });
        ui.end_row();
        ui.label("Default download folder");
        path_picker(
            ui,
            &mut g.default_download_dir,
            "System Downloads folder",
            PathTarget::DownloadDir,
            &mut app.actions,
        );
        ui.end_row();
        ui.label("");
        ui.checkbox(
            &mut g.ask_download_location,
            "Always ask where to save downloads",
        );
        ui.end_row();
        if !cfg!(target_os = "macos") {
            ui.label("Window");
            ui.checkbox(&mut g.native_decorations, "Use native window decorations")
                .on_hover_text("The system's title bar instead of RustermX's own");
            ui.end_row();
        }
        if cfg!(target_os = "linux") {
            ui.label("");
            ui.checkbox(&mut g.linux_x11, "Run through XWayland on Wayland desktops")
                .on_hover_text(
                    "Needed to drop files from the file manager onto RustermX (native \
                     Wayland has no file drag-and-drop in the windowing library yet). With \
                     fractional display scaling, text may look softer. Applies after a restart.",
                );
            ui.end_row();
        }
        ui.label("Confirm before closing");
        ui.checkbox(
            &mut g.confirm_close_with_connections,
            "When connections are open",
        );
        ui.end_row();
    });
}

fn terminal(ui: &mut Ui, app: &mut RustermXApp) {
    let theme_names = theme_names(app);
    let mut theme_hover = None;
    let warn = app.chrome.warn;
    let chrome_dim = app.chrome.text_secondary;
    let scrollback_before = app.settings.terminal.scrollback_lines;
    let mut font_changed = false;
    let mut reset_tab_zoom = false;
    let chrome = app.chrome;
    let mut font_hover: Option<String> = None;
    let t = &mut app.settings.terminal;
    form(ui, "set_terminal", |ui| {
        ui.label("Font");
        let before_font = t.font_family.clone();
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("font_family")
                .selected_text(super::fonts::font_label(&t.font_family))
                .width(220.0)
                .height(360.0)
                .show_ui(ui, |ui| {
                    if let Some(f) =
                        super::font_picker::font_list(ui, &chrome, &t.font_family, &mut font_hover)
                    {
                        t.font_family = f;
                    }
                });
            if widgets::button(ui, "Font file…")
                .on_hover_text("Use a .ttf / .otf monospace font file")
                .clicked()
            {
                app.actions
                    .push(Action::ChoosePath(PathTarget::TerminalFont));
            }
        });
        ui.end_row();
        if t.font_family != before_font {
            font_changed = true;
        }
        if !super::fonts::terminal_font_is_monospace(ui.ctx()) {
            ui.label("");
            ui.label(
                RichText::new("This font is not monospaced: terminal columns will not line up.")
                    .small()
                    .color(warn),
            );
            ui.end_row();
        }
        ui.label("Default font size");
        ui.add(
            egui::Slider::new(&mut t.font_size, MIN_FONT_SIZE..=MAX_FONT_SIZE)
                .step_by(0.5)
                .suffix(" px"),
        );
        ui.end_row();
        ui.label("Zoom range");
        ui.horizontal(|ui| {
            let z = &mut t.zoom;
            ui.add(
                egui::DragValue::new(&mut z.min)
                    .range(MIN_FONT_SIZE..=MAX_FONT_SIZE)
                    .prefix("min ")
                    .suffix(" px"),
            );
            ui.add(
                egui::DragValue::new(&mut z.max)
                    .range(MIN_FONT_SIZE..=MAX_FONT_SIZE)
                    .prefix("max ")
                    .suffix(" px"),
            );
            ui.add(
                egui::DragValue::new(&mut z.step)
                    .range(0.5..=8.0)
                    .speed(0.1)
                    .prefix("step ")
                    .suffix(" px"),
            );
        });
        ui.end_row();
        ui.label("Zoom with");
        ui.vertical(|ui| {
            ui.checkbox(
                &mut t.zoom.mouse_wheel,
                super::keys::shown("Ctrl + mouse wheel over a terminal"),
            );
            ui.checkbox(
                &mut t.zoom.keyboard,
                super::keys::shown("Ctrl + =  /  Ctrl + -  /  Ctrl + 0"),
            );
            ui.checkbox(
                &mut t.zoom.show_controls,
                "Zoom buttons in the terminal header",
            );
        });
        ui.end_row();
        ui.label("Zoom applies to");
        enum_combo(
            ui,
            "zoom_scope",
            &mut t.zoom.scope,
            ZoomScope::ALL,
            ZoomScope::label,
        );
        ui.end_row();
        ui.label("");
        if widgets::button(ui, "Reset every tab to the default size")
            .on_hover_text("Clears the per-tab zoom of all open tabs")
            .clicked()
        {
            reset_tab_zoom = true;
        }
        ui.end_row();
        ui.label("Line height");
        ui.add(egui::Slider::new(&mut t.line_height, 1.0..=1.6).step_by(0.05));
        ui.end_row();
        ui.label("Letter spacing");
        ui.add(
            egui::Slider::new(&mut t.letter_spacing, -1.0..=2.0)
                .step_by(0.1)
                .suffix(" px"),
        );
        ui.end_row();
        ui.label("Font weight");
        ui.horizontal(|ui| {
            for w in FontWeight::ALL {
                ui.radio_value(&mut t.font_weight, *w, w.label());
            }
        });
        ui.end_row();
        ui.label("Ligatures");
        let has_ligatures = super::fonts::bundled(&t.font_family).is_none_or(|b| b.ligatures);
        ui.checkbox(&mut t.ligatures, "Draw programming ligatures (=> != ->)")
            .on_hover_text(if has_ligatures {
                "For fonts that have them, e.g. Fira Code, Cascadia Code, Victor Mono"
            } else {
                "The selected font has no ligatures"
            });
        ui.end_row();
        ui.label("Cursor style");
        ui.horizontal(|ui| {
            for c in CursorStyle::ALL {
                ui.radio_value(&mut t.cursor_style, *c, c.label());
            }
        });
        ui.end_row();
        ui.label("");
        ui.checkbox(&mut t.cursor_blink, "Blinking cursor");
        ui.end_row();
        for (label, salt, value) in [
            ("Default theme", "default_theme", &mut t.default_theme),
            (
                "Default theme (light interface)",
                "default_light_theme",
                &mut t.default_light_theme,
            ),
        ] {
            ui.label(label);
            theme_combo(ui, salt, value, &theme_names, &mut theme_hover).on_hover_text(
                "Used by tabs whose theme is \"Inherit\". A light interface uses the light one.",
            );
            ui.end_row();
        }
        ui.label("Terminal type ($TERM)");
        ui.add(egui::TextEdit::singleline(&mut t.default_terminal_type).desired_width(200.0));
        ui.end_row();
        ui.label("Scrollback");
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut t.scrollback_lines)
                    .range(100..=200_000)
                    .speed(100.0)
                    .suffix(" lines"),
            );
            // Measured cost: one grid cell per column per line.
            let bytes = u64::from(t.scrollback_lines)
                * 120
                * std::mem::size_of::<alacritty_terminal::term::cell::Cell>() as u64;
            ui.label(
                RichText::new(format!(
                    "up to ≈ {} per terminal when full (120 columns)",
                    crate::utils::process_stats::format_bytes(bytes)
                ))
                .small()
                .color(chrome_dim),
            );
        });
        ui.end_row();
        ui.label("Copy & paste");
        ui.vertical(|ui| {
            if widgets::button(ui, "Keyboard and paste settings…").clicked() {
                app.view.settings_category = Category::Keyboard;
            }
        });
        ui.end_row();
        ui.label("Gutter");
        ui.vertical(|ui| {
            ui.checkbox(&mut t.gutter_timestamps, "Timestamps [HH:MM:SS]")
                .on_hover_text(
                    "When each line arrived, as seen by RustermX. Also in View › Terminal.",
                );
            ui.checkbox(&mut t.gutter_line_numbers, "Line numbers");
        });
        ui.end_row();
        ui.label("Finished commands");
        ui.vertical(|ui| {
            ui.checkbox(&mut t.notify_finished, "Notify when a long command ends")
                .on_hover_text(
                    "When its terminal is not in view. A command counts as ended when the \
                     prompt is back; programs inside tmux or screen are not followed.",
                );
            ui.add_enabled_ui(t.notify_finished, |ui| {
                ui.horizontal(|ui| {
                    ui.label("If it ran at least");
                    ui.add(
                        egui::DragValue::new(&mut t.notify_after_secs)
                            .range(1..=86_400)
                            .suffix(" s"),
                    );
                });
            });
        });
        ui.end_row();
        ui.label("Encoding");
        ui.label("UTF-8");
        ui.end_row();
    });
    if theme_hover.is_some() {
        app.view.hover_theme_next = theme_hover;
    }
    if font_hover.is_some() {
        app.view.hover_font_next = font_hover;
    }
    if font_changed {
        let family = app.settings.terminal.font_family.clone();
        if let Err(e) = super::fonts::set_terminal_font(ui.ctx(), &family) {
            app.settings.terminal.font_family = super::fonts::BUNDLED_MONO.into();
            app.notify(Level::Error, format!("Terminal font: {e}"));
        }
    }
    if reset_tab_zoom {
        let size = app.settings.terminal.font_size;
        app.set_default_font_size(size);
    }
    if app.settings.terminal.scrollback_lines != scrollback_before {
        app.apply_term_options();
    }
    note(ui, app, "Changes apply to open terminals immediately, except the terminal type, which applies to new connections. Background transparency is not offered: the renderer draws an opaque window on both Windows and Linux.");
}

fn ssh(ui: &mut Ui, app: &mut RustermXApp) {
    let s = &mut app.settings.ssh;
    form(ui, "set_ssh", |ui| {
        ui.label("Default port");
        ui.add(egui::DragValue::new(&mut s.default_port).range(1..=65535));
        ui.end_row();
        ui.label("Default username");
        ui.add(egui::TextEdit::singleline(&mut s.default_username).desired_width(200.0));
        ui.end_row();
        ui.label("Default authentication");
        enum_combo(
            ui,
            "def_auth",
            &mut s.default_auth,
            &AuthMethod::ALL,
            AuthMethod::label,
        );
        ui.end_row();
        ui.label("Connection timeout");
        ui.add(
            egui::DragValue::new(&mut s.connect_timeout_secs)
                .range(1..=300)
                .suffix(" s"),
        );
        ui.end_row();
        ui.label("Keepalive interval");
        ui.add(
            egui::DragValue::new(&mut s.keepalive_secs)
                .range(0..=3600)
                .suffix(" s"),
        );
        ui.end_row();
        ui.label("Lost connections");
        ui.vertical(|ui| {
            ui.checkbox(&mut s.auto_reconnect, "Reconnect automatically")
                .on_hover_text("When the network drops a connection.");
            ui.checkbox(&mut s.resume_shell, "Come back to the same shell (needs tmux on the server)")
                .on_hover_text(
                    "Programs keep running on the server while the connection is lost, and the tab \
                     returns to them. Without this, a reconnect starts a new shell. Closing the tab \
                     ends the shell. Applies to new connections; a session can differ.",
                );
        });
        ui.end_row();
        ui.label("Unknown host keys");
        enum_combo(
            ui,
            "hostkey",
            &mut s.host_key_policy,
            HostKeyPolicy::ALL,
            HostKeyPolicy::label,
        );
        ui.end_row();
    });
    note(ui, app, "Host-key verification is always on. A changed host key is always refused with a warning, regardless of this setting. Known hosts are stored in the RustermX config folder.");
}

/// Shortcuts and clipboard behaviour of the terminal.
fn keyboard(ui: &mut Ui, app: &mut RustermXApp) {
    let chrome = app.chrome;
    let words_before = app.settings.terminal.word_separators.clone();
    let mut capture = std::mem::take(&mut app.view.key_capture);
    let t = &mut app.settings.terminal;
    form(ui, "set_keys", |ui| {
        for (label, list, keys) in [
            ("Copy", KeyList::Copy, &mut t.copy_keys),
            ("Paste", KeyList::Paste, &mut t.paste_keys),
        ] {
            ui.label(label);
            ui.vertical(|ui| {
                shortcut_list(ui, &chrome, list, keys, &mut capture);
            });
            ui.end_row();
        }
        ui.label("Ctrl keys");
        ui.vertical(|ui| {
            ui.checkbox(
                &mut t.ctrl_c_copies,
                "Ctrl+C copies when text is selected",
            )
            .on_hover_text("Without a selection, Ctrl+C is sent to the program as always.");
            if cfg!(target_os = "macos") {
                ui.checkbox(&mut t.option_is_meta, "Option is the Meta key")
                    .on_hover_text("For Alt shortcuts such as Alt+B in shells. Off: Option types special characters.");
            }
            ui.checkbox(&mut t.ctrl_v_pastes, "Ctrl+V pastes")
                .on_hover_text("Off: Ctrl+V goes to the program (quoted insert in shells, block selection in vim).");
        });
        ui.end_row();
        ui.label("Right-click action");
        enum_combo(
            ui,
            "right_click",
            &mut t.right_click,
            RightClick::ALL,
            RightClick::label,
        );
        ui.end_row();
        ui.label("Selecting");
        ui.vertical(|ui| {
            ui.checkbox(&mut t.copy_on_select, "Copy on select");
            if cfg!(target_os = "linux") {
                ui.checkbox(
                    &mut t.middle_click_paste,
                    "Middle click pastes the selection",
                );
            }
        });
        ui.end_row();
        ui.label("Word separators");
        ui.horizontal(|ui| {
            // A tab cannot be typed in the field; it always separates words.
            let mut shown = t.word_separators.replace('\t', "");
            let r = ui.add(
                egui::TextEdit::singleline(&mut shown)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(220.0),
            );
            if r.changed() {
                t.word_separators = format!("{shown}\t");
            }
            r.on_hover_text(
                "Characters that end the word a double click selects. Without / . : - in this \
                 list, paths, host names and IP addresses are selected whole.",
            );
            if t.word_separators != DEFAULT_WORD_SEPARATORS
                && widgets::button(ui, "Reset").clicked()
            {
                t.word_separators = DEFAULT_WORD_SEPARATORS.into();
            }
        });
        ui.end_row();
        ui.label("Before pasting");
        ui.vertical(|ui| {
            let p = &mut t.paste;
            ui.checkbox(
                &mut p.confirm_multiline,
                "Ask before pasting several lines into a program that runs them at once",
            )
            .on_hover_text("Shells with bracketed paste (bash 5.1+, zsh, fish) hold the lines, so they do not ask.");
            ui.horizontal(|ui| {
                ui.checkbox(&mut p.confirm_large, "Ask before pasting more than");
                ui.add_enabled(
                    p.confirm_large,
                    egui::DragValue::new(&mut p.large_kb).range(1..=10_240).suffix(" KB"),
                );
            });
            ui.checkbox(&mut p.trim_trailing_newline, "Remove the line end at the end")
                .on_hover_text("A pasted command then waits for Enter.");
        });
        ui.end_row();
    });
    app.view.key_capture = capture;
    if app.settings.terminal.word_separators != words_before {
        app.apply_term_options();
    }
    ui.add_space(16.0);
    widgets::section_label(ui, "Other shortcuts", &chrome);
    form(ui, "set_fixed_keys", |ui| {
        let fixed = super::keys::FIXED
            .iter()
            .map(|(n, k)| (*n, super::keys::shown(k)));
        let more = [
            ("Select a rectangle", "Alt+drag".into()),
            ("Open a web address", super::keys::shown("Ctrl+click")),
            ("Cancel a paste being sent", "Esc".into()),
        ];
        for (name, keys) in fixed.chain(more) {
            ui.label(name);
            let keys = keys.replace("Equals", "=").replace("Minus", "-");
            ui.label(widgets::mono(keys, &chrome));
            ui.end_row();
        }
    });
}

/// Shortcuts as removable chips, and a button that records another one.
fn shortcut_list(
    ui: &mut Ui,
    t: &super::tokens::Tokens,
    list: KeyList,
    keys: &mut Vec<String>,
    capture: &mut KeyCapture,
) {
    ui.horizontal(|ui| {
        let mut remove = None;
        for (i, k) in keys.iter().enumerate() {
            egui::Frame::NONE
                .fill(t.bg_input)
                .corner_radius(super::tokens::radius::CONTROL)
                .inner_margin(egui::Margin::symmetric(6, 0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.label(widgets::mono(k, t));
                    if super::icons::icon_button(ui, t, super::icons::Icon::Close, "Remove")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                });
        }
        if let Some(i) = remove {
            keys.remove(i);
        }
        if capture.list == Some(list) {
            ui.label(RichText::new("Press the keys…  (Esc cancels)").color(t.accent));
        } else if widgets::button(ui, "Add…").clicked() {
            *capture = KeyCapture {
                list: Some(list),
                error: None,
            };
        }
    });
    if capture.list == Some(list) {
        if let Some(e) = &capture.error {
            ui.label(RichText::new(e).small().color(t.warn));
        }
    }
}

fn sftp(ui: &mut Ui, app: &mut RustermXApp) {
    let s = &mut app.settings.sftp;
    form(ui, "set_sftp", |ui| {
        ui.label("Default local folder");
        path_picker(
            ui,
            &mut s.default_local_dir,
            "Home folder",
            PathTarget::SftpLocalDir,
            &mut app.actions,
        );
        ui.end_row();
        ui.label("Default remote folder");
        ui.add(
            egui::TextEdit::singleline(&mut s.default_remote_dir)
                .hint_text("login directory")
                .desired_width(260.0),
        );
        ui.end_row();
        ui.label("Concurrent transfers");
        ui.add(egui::Slider::new(&mut s.max_concurrent_transfers, 1..=16));
        ui.end_row();
        ui.label("Editor for server files");
        path_picker(
            ui,
            &mut s.editor,
            if cfg!(windows) {
                "Notepad"
            } else {
                "The system's text editor"
            },
            PathTarget::Editor,
            &mut app.actions,
        );
        ui.end_row();
        ui.label("File panel position");
        enum_combo(
            ui,
            "sftp_pos",
            &mut s.panel_position,
            PanelPosition::ALL,
            PanelPosition::label,
        );
        ui.end_row();
        ui.label("Behaviour");
        ui.vertical(|ui| {
            ui.checkbox(
                &mut s.open_with_ssh,
                "Open the file panel with every SSH session",
            );
            ui.checkbox(&mut s.show_hidden, "Show hidden files");
            ui.checkbox(&mut s.confirm_overwrite, "Confirm before overwriting");
            ui.checkbox(&mut s.confirm_delete, "Confirm before deleting");
        });
        ui.end_row();
    });
    note(
        ui,
        app,
        "Used by the SFTP file manager beside SSH terminals and in SFTP tabs.",
    );
}

fn ftp(ui: &mut Ui, app: &mut RustermXApp) {
    let f = &mut app.settings.ftp;
    form(ui, "set_ftp", |ui| {
        ui.label("Default transfer mode");
        enum_combo(
            ui,
            "ftp_mode",
            &mut f.default_mode,
            FtpMode::ALL,
            FtpMode::label,
        );
        ui.end_row();
        ui.label("TLS certificates");
        ui.checkbox(&mut f.verify_tls, "Verify FTPS server certificates");
        ui.end_row();
        ui.label("Connection timeout");
        ui.add(
            egui::DragValue::new(&mut f.connect_timeout_secs)
                .range(1..=300)
                .suffix(" s"),
        );
        ui.end_row();
    });
    if !f.verify_tls {
        ui.label(
            RichText::new("New FTPS sessions will not verify certificates.").color(app.chrome.warn),
        );
    }
    note(
        ui,
        app,
        "Defaults for new FTP/FTPS sessions. RustermX never falls back from FTPS to plain FTP.",
    );
}

/// A row of [`form`] with several lines on the right: the label stays level
/// with the first line instead of the middle of the group.
fn group(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 24.0;
        ui.allocate_ui_with_layout(
            egui::vec2(200.0, ui.spacing().interact_size.y),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(200.0);
                ui.label(label);
            },
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            add(ui);
        });
    });
    ui.add_space(12.0);
}

fn appearance(ui: &mut Ui, app: &mut RustermXApp) {
    let names = theme_names(app);
    let chrome = app.chrome;
    let mut hovered = None;
    let a = &mut app.settings.appearance;
    group(ui, "Mode", |ui| {
        ui.horizontal(|ui| {
            for m in UiMode::ALL {
                ui.radio_value(&mut a.mode, *m, m.label());
            }
        });
        let hint = match a.mode {
            UiMode::MatchTerminal => {
                "The whole window takes the colours of the active tab's terminal theme."
            }
            _ => "Only the terminal takes the theme's colours; menus and panels keep their own.",
        };
        ui.label(RichText::new(hint).small().color(chrome.text_secondary));
    });
    form(ui, "set_appearance", |ui| {
        ui.label("Terminal theme");
        ui.horizontal(|ui| {
            theme_combo(
                ui,
                "appearance_theme",
                app.settings.terminal.global_theme_mut(a.mode),
                &names,
                &mut hovered,
            )
            .on_hover_text("For every tab without a theme of its own");
            if widgets::button(ui, "Browse themes…").clicked() {
                app.actions.push(Action::OpenThemes);
            }
        });
        ui.end_row();
        ui.label("Accent colour");
        ui.checkbox(&mut a.accent_from_theme, "From the terminal theme")
            .on_hover_text("Use a colour taken from the active tab's terminal theme for the active tab, focus rings and the primary button.");
        ui.end_row();
        ui.label("");
        ui.add_enabled_ui(!a.accent_from_theme, |ui| {
            ui.horizontal(|ui| {
                let mut c = a.accent.to_array();
                if egui::color_picker::color_edit_button_srgb(ui, &mut c).changed() {
                    a.accent = Rgb::from_array(c);
                }
                for hex in super::tokens::ACCENT_PRESETS {
                    let col = Rgb::from_hex(hex);
                    let (r, resp) =
                        ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
                    let k = super::icons::hover_fade(ui, resp.id, resp.hovered());
                    let radius = if resp.is_pointer_button_down_on() {
                        6.0
                    } else {
                        7.0 + k
                    };
                    ui.painter()
                        .circle_filled(r.center(), radius, col.to_color32());
                    if a.accent == col && !a.accent_from_theme {
                        ui.painter().circle_stroke(
                            r.center(),
                            9.5,
                            egui::Stroke::new(1.5, chrome.text_primary),
                        );
                    }
                    super::motion::focus_ring(ui, r, &resp, ui.visuals().text_color());
                    if resp.clicked() {
                        a.accent = col;
                    }
                }
            })
        });
        ui.end_row();
        ui.label("Interface scale");
        ui.add(egui::Slider::new(&mut a.ui_scale, 0.75..=2.0).step_by(0.05));
        ui.end_row();
        ui.label("Interface font size");
        ui.add(
            egui::Slider::new(&mut a.ui_font_size, 10.0..=20.0)
                .step_by(0.5)
                .suffix(" px"),
        );
        ui.end_row();
        ui.label("Interface text");
        ui.checkbox(&mut a.compact_mono_ui, "Compact mono UI")
            .on_hover_text("Draw the whole interface in the bundled monospace face.");
        ui.end_row();
    });
    ui.add_space(12.0);
    group(ui, "Animations", |ui| {
        ui.checkbox(&mut a.reduce_motion, "Reduce animations")
            .on_hover_text("No hover or fade animations.");
        if crate::utils::system_motion::reduced() {
            ui.add_enabled(
                !a.reduce_motion,
                egui::Checkbox::new(&mut a.animate_anyway, "Animate anyway"),
            )
            .on_hover_text("Animations are off in the system settings, which RustermX follows.");
        }
    });
    group(ui, "Show", |ui| {
        ui.checkbox(&mut a.show_sidebar, "Session explorer (sidebar)");
        ui.checkbox(&mut a.show_toolbar, "Toolbar");
        ui.checkbox(&mut a.show_tab_bar, "Terminal tab bar");
        ui.checkbox(&mut a.show_status_bar, "Status bar");
        ui.add_enabled(
            a.show_status_bar,
            egui::Checkbox::new(
                &mut a.show_memory_in_status,
                "Show memory usage in the status bar",
            ),
        );
    });
    group(ui, "Session list", |ui| {
        ui.checkbox(&mut a.compact_sidebar, "Compact session list");
        ui.checkbox(
            &mut a.sidebar_show_host,
            "Show user@host under each session",
        );
    });
    group(ui, "File manager", |ui| {
        ui.checkbox(
            &mut a.file_panel_dual_pane,
            "Dual-pane file panel (local and remote side by side)",
        );
        ui.checkbox(
            &mut a.show_transfer_queue,
            "Transfer queue in the file manager",
        );
    });
    group(ui, "Workspace", |ui| {
        ui.checkbox(&mut a.tab_drag_and_drop, "Reorder tabs by dragging");
        ui.checkbox(&mut a.split_terminals, "Allow split view");
    });
    group(ui, "Default layout", |ui| {
        enum_combo(
            ui,
            "default_layout",
            &mut a.default_layout,
            LayoutPreset::ALL,
            LayoutPreset::label,
        );
    });
    ui.add_space(8.0);
    if widgets::button(ui, "Reset appearance")
        .on_hover_text("Everything on this page back to its default, except the terminal theme")
        .clicked()
    {
        *a = AppearanceSettings::default();
    }
    if hovered.is_some() {
        app.view.hover_theme_next = hovered;
    }
}

fn security(ui: &mut Ui, app: &mut RustermXApp) {
    use crate::security::StoreStatus;
    use crate::ui::security_view::VaultDialog;
    let chrome = app.chrome;
    let status = app.credential_status();
    let vault_exists = app.credentials.vault.exists();
    let saved_sessions: Vec<uuid::Uuid> = app
        .sessions
        .all()
        .iter()
        .filter(|s| !s.saved_secrets.is_empty())
        .map(|s| s.id)
        .collect();
    let mut open_dialog = None;
    form(ui, "set_security", |ui| {
        ui.label("Save passwords in");
        let s = &mut app.settings.security;
        ui.add_enabled_ui(saved_sessions.is_empty(), |ui| {
            enum_combo(
                ui,
                "cred_store",
                &mut s.credentials,
                &CredentialStorage::ALL,
                CredentialStorage::label,
            );
        })
        .response
        .on_disabled_hover_text(
            "Passwords are saved in the current store. Forget them below before switching.",
        );
        ui.end_row();

        ui.label("Status");
        let (text, color) = match &status {
            StoreStatus::Off => (
                "Passwords are never saved; you are asked each time.".to_string(),
                chrome.text_secondary,
            ),
            StoreStatus::Probing => (
                "Opening the OS credential store…".into(),
                chrome.text_secondary,
            ),
            StoreStatus::Ready(name) => (format!("Ready: {name}"), chrome.ok),
            StoreStatus::NoMasterPassword => (
                "Set a master password to create the vault.".into(),
                chrome.warn,
            ),
            StoreStatus::Locked => (
                "Locked: you will be asked for the master password when needed.".into(),
                chrome.text_secondary,
            ),
            StoreStatus::Unavailable(e) => (
                format!("Unavailable: {e}. Passwords will be asked for each time."),
                chrome.warn,
            ),
        };
        ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
        ui.end_row();

        ui.label("Master password");
        ui.horizontal(|ui| {
            if vault_exists {
                if widgets::button(ui, "Change…").clicked() {
                    open_dialog = Some(VaultDialog::Change {
                        old: Default::default(),
                        new: Default::default(),
                        confirm: Default::default(),
                        error: None,
                    });
                }
                if widgets::button(ui, "Remove…").clicked() {
                    open_dialog = Some(VaultDialog::Remove {
                        current: Default::default(),
                        error: None,
                    });
                }
                if status == StoreStatus::Locked {
                    if widgets::button(ui, "Unlock…").clicked() {
                        open_dialog = Some(VaultDialog::Unlock {
                            password: Default::default(),
                            error: None,
                            connect: Vec::new(),
                        });
                    }
                } else if widgets::add_button(
                    ui,
                    egui::Button::new((super::icons::atom(super::icons::Icon::Lock), "Lock now")),
                )
                .clicked()
                {
                    app.actions.push(Action::LockNow);
                }
            } else if widgets::button(ui, "Set master password…").clicked() {
                open_dialog = Some(VaultDialog::Create {
                    new: Default::default(),
                    confirm: Default::default(),
                    error: None,
                });
            }
        });
        ui.end_row();

        let s = &mut app.settings.security;
        ui.label("Lock when idle");
        ui.add_enabled_ui(vault_exists, |ui| {
            let current = if s.lock_on_idle {
                format!("After {} min", s.lock_timeout_minutes)
            } else {
                "Off".to_string()
            };
            egui::ComboBox::from_id_salt("idle_lock")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    if ui.selectable_label(!s.lock_on_idle, "Off").clicked() {
                        s.lock_on_idle = false;
                    }
                    for m in [5, 10, 15, 30, 60] {
                        let on = s.lock_on_idle && s.lock_timeout_minutes == m;
                        if ui.selectable_label(on, format!("After {m} min")).clicked() {
                            s.lock_on_idle = true;
                            s.lock_timeout_minutes = m;
                        }
                    }
                });
        })
        .response
        .on_disabled_hover_text("Needs a master password.");
        ui.end_row();
        ui.label("Also lock");
        ui.add_enabled_ui(vault_exists, |ui| {
            ui.vertical(|ui| {
                ui.checkbox(
                    &mut s.lock_on_os_lock,
                    "When the computer locks its screen or goes to sleep",
                );
                ui.checkbox(&mut s.lock_on_minimize, "When the window is minimised");
                ui.checkbox(&mut s.lock_on_start, "Every time RustermX starts")
                    .on_hover_text("Ask for the master password before showing anything");
            });
        })
        .response
        .on_disabled_hover_text("Needs a master password.");
        ui.end_row();
        if crate::utils::capture::SUPPORTED {
            ui.label("Screen capture");
            ui.checkbox(
                &mut app.settings.general.hide_from_capture,
                "Hide the window from screenshots and screen sharing",
            )
            .on_hover_text(
                "Screenshots, recordings and shared screens show a black area instead of \
                 RustermX. Applies at once.",
            );
            ui.end_row();
        }

        ui.label("Saved passwords");
        ui.horizontal(|ui| {
            ui.label(format!("{} session(s)", saved_sessions.len()));
            if !saved_sessions.is_empty()
                && widgets::danger_button(ui, &chrome, "Forget all").clicked()
            {
                app.actions
                    .push(Action::ForgetSavedSecrets(saved_sessions.clone()));
            }
        });
        ui.end_row();
    });
    if let Some(d) = open_dialog {
        app.view.vault_dialog = Some(d);
    }
    note(
        ui,
        app,
        "A password is saved only when you tick “Remember” in the password prompt. Session \
         files and plain exports never contain secrets, and RustermX never writes them to logs. \
         The vault is encrypted with Argon2id + ChaCha20-Poly1305; the master password itself \
         is never stored.",
    );
}

fn performance(ui: &mut Ui, app: &mut RustermXApp) {
    let p = &mut app.settings.performance;
    form(ui, "set_perf", |ui| {
        ui.label("Maximum active sessions");
        ui.add(egui::DragValue::new(&mut p.max_active_sessions).range(1..=256));
        ui.end_row();
        ui.label("Inactive tabs");
        ui.checkbox(
            &mut p.redraw_inactive_tabs,
            "Keep redrawing terminals in background tabs",
        );
        ui.end_row();
    });
    ui.add_space(10.0);
    if widgets::add_button(
        ui,
        egui::Button::new((
            super::icons::atom(super::icons::Icon::Activity),
            "Open diagnostics",
        )),
    )
    .clicked()
    {
        app.actions.push(Action::ToggleDiagnostics);
    }
}

fn about(ui: &mut Ui, app: &mut RustermXApp) {
    let chrome = app.chrome;
    ui.horizontal(|ui| {
        widgets::logo(ui, 40.0);
        ui.vertical(|ui| {
            ui.label(
                RichText::new(format!("RustermX {}", crate::APP_VERSION))
                    .heading()
                    .strong(),
            );
            ui.label(RichText::new(crate::BUILD_MILESTONE).color(chrome.text_secondary));
        });
    });
    ui.add_space(12.0);
    form(ui, "set_about", |ui| {
        let p = &app.paths;
        for (k, v) in [
            ("Settings", p.settings_file()),
            ("Sessions", p.sessions_file()),
            ("Custom themes", p.themes_dir()),
            ("UI state", p.state_file()),
        ] {
            ui.label(k);
            ui.add(
                egui::Label::new(RichText::new(v.display().to_string()).monospace().small())
                    .truncate(),
            );
            ui.end_row();
        }
        ui.label("Mode");
        ui.label(if p.portable {
            "Portable (data stored beside the executable)"
        } else {
            "Installed"
        });
        ui.end_row();
    });
}

//! The right-click menu of a terminal.

use super::actions::Action;
use super::icons::{self, Icon};
use super::session_tab;
use super::terminal_view::{self, TerminalRequest};
use crate::app::RustermXApp;
use crate::core::workspace::{SplitDir, Tab};
use crate::terminal::links::{Hit, Kind};
use eframe::egui::{self, Event, Popup, PopupCloseBehavior, Response, SetOpenCommand, Ui};

/// What the menu was opened on.
#[derive(Clone, Default)]
struct MenuState {
    hit: Option<Hit>,
    was_open: bool,
    /// The chosen command moves the keyboard elsewhere (the find bar).
    keep_focus_away: bool,
}

/// One entry; remembers it for first-letter navigation.
struct Items<'a> {
    ui: &'a mut Ui,
    letters: Vec<(egui::Id, char)>,
    /// An entry was chosen, by a click or with Enter.
    chosen: bool,
}

impl Items<'_> {
    fn add(&mut self, icon: Icon, label: &str, keys: &str, enabled: bool) -> bool {
        let mut b = egui::Button::new((icons::atom(icon), label));
        if !keys.is_empty() {
            b = b.shortcut_text(super::keys::shown(keys).into_owned());
        }
        if !enabled {
            self.ui.add_enabled(false, b);
            return false;
        }
        let r = super::widgets::add_button(self.ui, b);
        self.letter(&r, label);
        self.chosen |= r.clicked();
        r.clicked()
    }

    fn letter(&mut self, r: &Response, label: &str) {
        if let Some(c) = label.chars().next() {
            self.letters.push((r.id, c.to_ascii_lowercase()));
        }
    }

    /// Typing a letter moves to the next entry starting with it (Enter
    /// runs it; arrows and Esc are handled by egui).
    fn navigate(&self) {
        let typed = self.ui.input(|i| {
            i.events.iter().find_map(|e| match e {
                Event::Text(t) => t.chars().next().map(|c| c.to_ascii_lowercase()),
                _ => None,
            })
        });
        let Some(c) = typed else { return };
        let focused = self.ui.memory(|m| m.focused());
        let at = self.letters.iter().position(|(id, _)| Some(*id) == focused);
        if focused.is_some() && at.is_none() {
            return; // Typing in a submenu's search field.
        }
        let n = self.letters.len();
        let from = at.map_or(0, |i| i + 1);
        let next = (0..n)
            .map(|k| self.letters[(from + k) % n])
            .find(|(_, l)| *l == c);
        if let Some((id, _)) = next {
            self.ui.memory_mut(|m| m.request_focus(id));
        }
    }
}

/// Shows the menu for the terminal widget `resp`. `open` is set in the frame
/// it was right-clicked, with what is under the pointer.
pub fn show(
    app: &mut RustermXApp,
    tab: &Tab,
    session: Option<&crate::core::session::SessionConfig>,
    resp: &Response,
    open: Option<Option<Hit>>,
) {
    let id = resp.id.with("terminal_menu");
    let ctx = resp.ctx.clone();
    let mut state: MenuState = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let opened = open.is_some();
    if let Some(hit) = open {
        state = MenuState {
            hit,
            ..Default::default()
        };
        // The arrow keys drive the menu while it is open.
        resp.surrender_focus();
    }
    let shown = Popup::menu(resp)
        .id(id)
        .open_memory(opened.then_some(SetOpenCommand::Bool(true)))
        .close_behavior(PopupCloseBehavior::CloseOnClick)
        .at_pointer_fixed()
        .show(|ui| {
            ui.set_min_width(230.0);
            body(ui, app, tab, session, &mut state);
        });
    if shown.is_none() && state.was_open && !opened {
        // Closed: the keyboard goes back to the terminal.
        if !state.keep_focus_away {
            if let Some(t) = app.terminals.get_mut(&tab.id) {
                t.focus_requested = true;
            }
        }
        state = MenuState::default();
    }
    state.was_open = shown.is_some();
    ctx.data_mut(|d| d.insert_temp(id, state));
}

fn body(
    ui: &mut Ui,
    app: &mut RustermXApp,
    tab: &Tab,
    session: Option<&crate::core::session::SessionConfig>,
    state: &mut MenuState,
) {
    let id = tab.id;
    let Some(sess) = app.terminals.get(&id) else {
        ui.close();
        return;
    };
    let connected = sess.state == crate::terminal::session::ConnState::Connected;
    let has_sel = terminal_view::has_selection(sess);
    let can_log = sess.can_log() || sess.logging();
    let logging = sess.logging();
    let files = app.file_managers.contains_key(&id);
    let ts = &app.settings.terminal;
    let first = |keys: &[String]| keys.first().cloned().unwrap_or_default();
    let (copy_key, paste_key) = (first(&ts.copy_keys), first(&ts.paste_keys));
    let theme = app.theme_for_tab(Some(tab)).clone();
    let font = ts.font_family.clone();

    let mut m = Items {
        ui,
        letters: Vec::new(),
        chosen: false,
    };
    let mut copy = None;
    if m.add(Icon::Copy, "Copy", &copy_key, has_sel) {
        copy = Some(false);
    }
    if m.add(Icon::Palette, "Copy as rich text", "", has_sel) {
        copy = Some(true);
    }
    if let (Some(rich), Some(sess)) = (copy, app.terminals.get(&id)) {
        let text = terminal_view::selection_text(sess);
        let html = rich.then(|| terminal_view::selection_html(sess, &theme, &font));
        app.copy_from_terminal(id, text, html);
    }
    if m.add(Icon::Clipboard, "Paste", &paste_key, connected) {
        app.terminal_request(id, TerminalRequest::Paste);
    }
    if m.add(
        Icon::TextCursor,
        "Paste selection",
        "",
        connected && has_sel,
    ) {
        if let Some(sess) = app.terminals.get(&id) {
            let text = terminal_view::selection_text(sess);
            app.request_paste(id, &text);
        }
    }
    if m.add(Icon::SelectAll, "Select all", "", true) {
        if let Some(sess) = app.terminals.get(&id) {
            terminal_view::select_all(sess);
        }
    }

    if let Some(hit) = &state.hit {
        m.ui.separator();
        let copy_label = match hit.kind {
            Kind::Url => "Copy link",
            Kind::Path => "Copy path",
            Kind::Ip => "Copy IP address",
        };
        if hit.kind == Kind::Url && m.add(Icon::ExternalLink, "Open link", "Ctrl+Click", true) {
            app.open_link(&hit.text);
        }
        if m.add(Icon::Link, copy_label, "", true) {
            app.copy_from_terminal(id, hit.text.clone(), None);
        }
        if hit.kind == Kind::Path
            && files
            && m.add(Icon::Folder, "Open in file panel", "", connected)
        {
            app.show_in_file_panel(id, &hit.text);
        }
    }

    m.ui.separator();
    snippets(&mut m, app, id, connected, has_sel);
    if m.add(Icon::Search, "Find…", "Ctrl+Shift+F", true) {
        state.keep_focus_away = true;
        app.actions.push(Action::Find(id));
    }
    if m.add(Icon::Eraser, "Clear terminal", "", true) {
        app.actions.push(Action::ClearTerminal(id));
    }
    if m.add(Icon::Trash, "Clear scrollback", "", true) {
        app.actions.push(Action::ClearScrollback(id));
    }
    m.ui.separator();
    if m.add(Icon::Download, "Save output…", "", true) {
        app.actions.push(Action::SaveTerminalOutput(id));
    }
    let (icon, label) = if logging {
        (Icon::Stop, "Stop session log")
    } else {
        (Icon::Record, "Start session log…")
    };
    if m.add(icon, label, "", can_log) {
        app.actions.push(Action::ToggleSessionLog(id));
    }
    m.ui.separator();
    if m.add(Icon::Columns, "Split right", "", true) {
        app.actions.push(Action::SetSplit(Some(SplitDir::Vertical)));
    }
    if m.add(Icon::Rows, "Split down", "", true) {
        app.actions
            .push(Action::SetSplit(Some(SplitDir::Horizontal)));
    }
    m.ui.separator();
    let r = session_tab::theme_submenu(m.ui, app, tab, session);
    m.letter(&r, "Terminal theme");
    let r = session_tab::font_submenu(m.ui, app, tab, session);
    m.letter(&r, "Font");
    m.navigate();
    if m.chosen {
        ui.close();
    }
}

/// Submenu with the saved commands.
fn snippets(m: &mut Items, app: &mut RustermXApp, tab: u64, connected: bool, has_sel: bool) {
    let list: Vec<_> = app
        .snippets
        .all()
        .iter()
        .map(|s| (s.id, s.name.clone()))
        .collect();
    let mut chosen = None;
    let r =
        m.ui.menu_button((icons::atom(Icon::Zap), "Snippets"), |ui| {
            ui.set_min_width(200.0);
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for (id, name) in &list {
                        ui.add_enabled_ui(connected, |ui| {
                            if super::widgets::button(ui, name.as_str()).clicked() {
                                chosen = Some(Action::UseSnippet(*id));
                            }
                        });
                    }
                });
            if !list.is_empty() {
                ui.separator();
            }
            ui.add_enabled_ui(has_sel, |ui| {
                if super::widgets::button(ui, "Save selection as snippet…").clicked() {
                    if let Some(sess) = app.terminals.get(&tab) {
                        chosen = Some(Action::NewSnippet(terminal_view::selection_text(sess)));
                    }
                }
            });
            if super::widgets::button(ui, "Manage snippets…").clicked() {
                chosen = Some(Action::ManageSnippets);
            }
        })
        .response;
    m.letter(&r, "Snippets");
    if let Some(a) = chosen {
        // The snippet goes to the terminal the menu belongs to.
        app.actions.push(Action::ActivateTab(tab));
        app.actions.push(a);
        m.chosen = true;
    }
}

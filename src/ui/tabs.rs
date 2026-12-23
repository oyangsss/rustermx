//! Tab strip and the central work area (single view or two split panes).
//!
//! Tabs are drawn from the workspace by id. Dragging a tab reorders it, or,
//! dropped on the work area, shows it in a split pane; either way only the
//! workspace model changes, so the tab keeps its terminal and connection.

use super::actions::Action;
use super::icons::{self, Icon};
use super::motion;
use super::style;
use super::tokens::motion as dur;
use super::tokens::{radius, size, Status, Tokens};
use super::widgets;
use super::{session_tab, settings_view, tab_dialogs, theme_view};
use crate::app::RustermXApp;
use crate::core::session::{OsKind, Protocol, SessionConfig};
use crate::core::workspace::{SplitDir, TabKind};
use crate::terminal::session::ConnState;
use eframe::egui::{self, Align, Align2, CornerRadius, Id, Layout, Rect, RichText, Sense, Ui};

/// Payload of a tab being dragged.
#[derive(Clone, Copy)]
struct TabDrag(u64);

const SPLITTER: f32 = 4.0;
const PANE_HEADER: f32 = 26.0;

pub fn show(ui: &mut Ui, app: &mut RustermXApp, modal: bool) {
    let chrome = app.chrome;
    let active_id = app.workspace.active_id();
    let switched = active_id != app.view.last_active_tab;
    if switched {
        app.view.last_active_tab = active_id;
        // The sidebar highlights the session of the focused tab.
        if let Some(TabKind::Session(sid)) = active_id
            .and_then(|id| app.workspace.get(id))
            .map(|t| t.kind.clone())
        {
            app.view.selected_session = Some(sid);
        }
        if let Some(t) = active_id.and_then(|id| app.terminals.get_mut(&id)) {
            t.focus_requested = true;
        }
    }
    if app.settings.appearance.show_tab_bar {
        egui::Panel::top("tab_bar")
            .exact_size(size::TAB)
            .frame(
                egui::Frame::NONE
                    .fill(chrome.bg_app)
                    .inner_margin(egui::Margin {
                        left: 0,
                        right: 4,
                        top: 0,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| {
                if modal {
                    ui.disable();
                }
                tab_strip(ui, app, switched);
            });
    }

    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(chrome.bg_app))
        .show(ui, |ui| {
            if modal {
                ui.disable();
            }
            let area = ui.available_rect_before_wrap();
            work_area(ui, app, area);
            split_drop_zone(ui, app, area);
        });
}

// ----- work area ----------------------------------------------------------------

fn work_area(ui: &mut Ui, app: &mut RustermXApp, area: Rect) {
    let Some(active) = app.workspace.active_id() else {
        // No visible tab: the landing page (hidden tabs stay reachable).
        let hidden = app.workspace.hidden().count();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area).id_salt("landing"));
        if hidden > 0 {
            child.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(
                    RichText::new(format!("{hidden} hidden tab(s) still open."))
                        .small()
                        .color(app.chrome.text_secondary),
                );
                if widgets::small_button(ui, "Show all").clicked() {
                    app.actions.push(Action::ShowAllTabs);
                }
                if widgets::small_button(ui, "Manage…").clicked() {
                    app.actions.push(Action::ManageHiddenTabs);
                }
            });
        }
        tab_dialogs::landing_page(&mut child, app, None);
        return;
    };
    ui.allocate_rect(area, Sense::hover());
    let split = app.workspace.split();
    match app.workspace.panes() {
        Some((first, second)) => {
            let s = split.expect("panes imply a split");
            let (a, b, bar) = split_rects(area, s.dir, s.ratio);
            splitter(ui, app, area, bar, s.dir);
            pane(ui, app, first, a, true);
            pane(ui, app, second, b, true);
        }
        None if split.is_some_and(|s| s.maximized) => pane(ui, app, active, area, true),
        None => pane(ui, app, active, area, false),
    }
}

fn split_rects(area: Rect, dir: SplitDir, ratio: f32) -> (Rect, Rect, Rect) {
    match dir {
        SplitDir::Vertical => {
            let x = area.left() + area.width() * ratio;
            (
                Rect::from_min_max(area.min, egui::pos2(x - SPLITTER / 2.0, area.bottom())),
                Rect::from_min_max(egui::pos2(x + SPLITTER / 2.0, area.top()), area.max),
                Rect::from_min_max(
                    egui::pos2(x - SPLITTER / 2.0, area.top()),
                    egui::pos2(x + SPLITTER / 2.0, area.bottom()),
                ),
            )
        }
        SplitDir::Horizontal => {
            let y = area.top() + area.height() * ratio;
            (
                Rect::from_min_max(area.min, egui::pos2(area.right(), y - SPLITTER / 2.0)),
                Rect::from_min_max(egui::pos2(area.left(), y + SPLITTER / 2.0), area.max),
                Rect::from_min_max(
                    egui::pos2(area.left(), y - SPLITTER / 2.0),
                    egui::pos2(area.right(), y + SPLITTER / 2.0),
                ),
            )
        }
    }
}

/// The draggable bar between split panes. Dragging only changes the ratio;
/// each terminal recomputes its rows / columns from its new rectangle.
fn splitter(ui: &mut Ui, app: &mut RustermXApp, area: Rect, bar: Rect, dir: SplitDir) {
    let chrome = app.chrome;
    let resp = ui.interact(bar, Id::unique("split_bar"), Sense::drag());
    let hot = resp.hovered() || resp.dragged();
    ui.painter()
        .rect_filled(bar, CornerRadius::ZERO, chrome.bg_app);
    let line = match dir {
        SplitDir::Vertical => Rect::from_center_size(bar.center(), egui::vec2(1.0, bar.height())),
        SplitDir::Horizontal => Rect::from_center_size(bar.center(), egui::vec2(bar.width(), 1.0)),
    };
    ui.painter().rect_filled(
        line,
        CornerRadius::ZERO,
        if hot {
            chrome.text_muted
        } else {
            chrome.border_subtle
        },
    );
    if hot {
        ui.ctx().set_cursor_icon(match dir {
            SplitDir::Vertical => egui::CursorIcon::ResizeHorizontal,
            SplitDir::Horizontal => egui::CursorIcon::ResizeVertical,
        });
    }
    if let (true, Some(p)) = (resp.dragged(), resp.interact_pointer_pos()) {
        let r = match dir {
            SplitDir::Vertical => (p.x - area.left()) / area.width(),
            SplitDir::Horizontal => (p.y - area.top()) / area.height(),
        };
        app.workspace.set_ratio(r);
    }
    if resp.double_clicked() {
        app.workspace.reset_layout();
    }
}

/// One pane: a slim header when split (title, maximize, close pane), then
/// the tab's content. A click anywhere in an unfocused pane focuses it.
fn pane(ui: &mut Ui, app: &mut RustermXApp, tab_id: u64, rect: Rect, header: bool) {
    let chrome = app.chrome;
    let focused = app.workspace.active_id() == Some(tab_id);
    let clicked_inside = ui.input(|i| {
        i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| rect.contains(p))
    });
    if clicked_inside && !focused && ui.is_enabled() {
        app.actions.push(Action::ActivateTab(tab_id));
    }
    let mut content = rect;
    if header {
        let head = Rect::from_min_size(rect.min, egui::vec2(rect.width(), PANE_HEADER));
        content.min.y += PANE_HEADER;
        pane_header(ui, app, tab_id, head, focused);
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(content)
            .id_salt(("pane", tab_id))
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(content);
    render_tab(&mut child, app, tab_id);
    let _ = chrome;
}

/// Pane title bar in split view; the focused pane's bar carries the
/// accent line, like the active tab.
fn pane_header(ui: &mut Ui, app: &mut RustermXApp, tab_id: u64, head: Rect, focused: bool) {
    let t = if focused {
        app.chrome.on_editor()
    } else {
        app.chrome
    };
    let Some(tab) = app.workspace.get(tab_id) else {
        return;
    };
    let label = app.tab_label(tab);
    let look = tab_look(app, tab_id, &tab.kind);
    let maximized = app.workspace.split().is_some_and(|s| s.maximized);
    let bg = if focused { t.bg_editor } else { t.bg_app };
    ui.painter().rect_filled(head, CornerRadius::ZERO, bg);
    if focused {
        ui.painter().rect_filled(
            Rect::from_min_size(head.min, egui::vec2(head.width(), size::INDICATOR)),
            CornerRadius::ZERO,
            t.accent,
        );
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(head.shrink2(egui::vec2(8.0, 0.0)))
            .id_salt(("pane_head", tab_id))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let (icon_rect, _) =
        child.allocate_exact_size(egui::vec2(size::ICON, size::ICON), Sense::hover());
    match look.protocol {
        Some(p) => widgets::paint_kind_icon(child.painter(), icon_rect, look.os, p, &t, bg),
        None => icons::paint(child.painter(), icon_rect, look.icon, t.text_secondary),
    }
    let mut text = RichText::new(label).color(if focused {
        t.text_primary
    } else {
        t.text_secondary
    });
    if look.ended {
        text = text.italics().color(t.text_muted);
    }
    child.add(egui::Label::new(text).truncate().selectable(false));
    child.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if icons::icon_button(ui, &t, Icon::Close, "Close this pane (the tab stays open)").clicked()
        {
            app.actions.push(Action::ClosePane(tab_id));
        }
        let (icon, tip) = if maximized {
            (Icon::Restore, "Restore the split")
        } else {
            (Icon::Maximize, "Maximize this pane")
        };
        if icons::icon_button(ui, &t, icon, tip).clicked() {
            if !focused {
                app.actions.push(Action::ActivateTab(tab_id));
            }
            app.actions.push(Action::ToggleMaximizePane);
        }
    });
}

fn render_tab(ui: &mut Ui, app: &mut RustermXApp, tab_id: u64) {
    let Some(idx) = app.workspace.index_of(tab_id) else {
        return;
    };
    let kind = app.workspace.tabs()[idx].kind.clone();
    ui.push_id(("tab", tab_id), |ui| match kind {
        TabKind::Welcome => tab_dialogs::landing_page(ui, app, Some(tab_id)),
        TabKind::NewTab => tab_dialogs::landing_page(ui, app, Some(tab_id)),
        TabKind::Session(_) => session_tab::show(ui, app, idx),
        TabKind::LocalShell => session_tab::show_terminal(ui, app, idx),
        TabKind::Settings => settings_view::show(ui, app),
        TabKind::Themes => theme_view::show(ui, app),
    });
}

/// While a tab is dragged over the work area: the right or bottom third
/// shows it in a split pane on release.
fn split_drop_zone(ui: &mut Ui, app: &mut RustermXApp, area: Rect) {
    let Some(drag) = egui::DragAndDrop::payload::<TabDrag>(ui.ctx()) else {
        return;
    };
    if !app.settings.appearance.split_terminals {
        return;
    }
    let Some(pos) = ui.ctx().pointer_hover_pos().filter(|p| area.contains(*p)) else {
        return;
    };
    let dir = if pos.x > area.right() - area.width() / 3.0 {
        SplitDir::Vertical
    } else if pos.y > area.bottom() - area.height() / 3.0 {
        SplitDir::Horizontal
    } else {
        return;
    };
    let zone = match dir {
        SplitDir::Vertical => Rect::from_min_max(egui::pos2(area.center().x, area.top()), area.max),
        SplitDir::Horizontal => {
            Rect::from_min_max(egui::pos2(area.left(), area.center().y), area.max)
        }
    };
    let chrome = app.chrome;
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        Id::unique("split_drop"),
    ));
    painter.rect(
        zone.shrink(4.0),
        CornerRadius::same(radius::MENU),
        chrome.bg_selected.gamma_multiply(0.85),
        egui::Stroke::new(1.0, chrome.text_muted),
        egui::StrokeKind::Inside,
    );
    painter.text(
        zone.center(),
        Align2::CENTER_CENTER,
        "Show in split",
        style::font_title(ui),
        chrome.text_primary,
    );
    if ui.input(|i| i.pointer.any_released()) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        if app.workspace.active_id() != Some(drag.0) {
            app.actions.push(Action::OpenInSplit(drag.0, dir));
        }
    }
}

// ----- tab strip ------------------------------------------------------------------

/// What a tab shows besides its title: icon, connection status, and
/// whether it is a connection that has ended (italic, muted title).
struct TabLook {
    os: OsKind,
    protocol: Option<Protocol>,
    icon: Icon,
    status: Status,
    status_text: String,
    ended: bool,
}

fn tab_look(app: &RustermXApp, id: u64, kind: &TabKind) -> TabLook {
    let status = app.tab_status(id);
    let term = app.terminals.get(&id);
    let ended = term.is_some_and(|t| !t.state.is_open());
    let status_text = match term.map(|t| &t.state) {
        Some(ConnState::Connected) => "Connected".to_string(),
        Some(ConnState::Connecting(step)) => step.clone(),
        Some(ConnState::Closed { error: None }) => "Disconnected".into(),
        Some(ConnState::Closed { error: Some(_) }) => "Connection failed".into(),
        None if kind.is_connection() => "Not connected".into(),
        None => String::new(),
    };
    let (os, protocol, icon) = match kind {
        TabKind::Session(sid) => match app.sessions.get(*sid) {
            Some(s) => (s.os(), Some(s.protocol), widgets::protocol_icon(s.protocol)),
            None => (OsKind::Auto, None, Icon::Alert),
        },
        TabKind::LocalShell => {
            let local = SessionConfig::new("", Protocol::LocalShell);
            (local.os(), Some(Protocol::LocalShell), Icon::Monitor)
        }
        TabKind::Welcome => (OsKind::Auto, None, Icon::Home),
        TabKind::NewTab => (OsKind::Auto, None, Icon::Plus),
        TabKind::Settings => (OsKind::Auto, None, Icon::Settings),
        TabKind::Themes => (OsKind::Auto, None, Icon::Palette),
    };
    TabLook {
        os,
        protocol,
        icon,
        status,
        status_text,
        ended,
    }
}

struct TabItem {
    index: usize,
    id: u64,
    title: String,
    tooltip: String,
    look: TabLook,
    pinned: bool,
    logging: bool,
    /// A long command ended there, not looked at yet.
    finished: bool,
    connection: bool,
    live: bool,
}

fn tab_strip(ui: &mut Ui, app: &mut RustermXApp, switched: bool) {
    let t = app.chrome;
    let active = app.workspace.active_id();
    let other = app
        .workspace
        .split()
        .filter(|s| !s.maximized)
        .map(|s| s.other);
    let items: Vec<TabItem> = app
        .workspace
        .visible()
        .map(|(index, tab)| {
            let look = tab_look(app, tab.id, &tab.kind);
            let endpoint = match tab.kind {
                TabKind::Session(id) => app.sessions.get(id).map(|s| s.endpoint()),
                _ => None,
            };
            let title = app.tab_label(tab);
            let mut tooltip = title.clone();
            if let Some(e) = endpoint {
                tooltip.push_str(&format!("\n{e}"));
            }
            if !look.status_text.is_empty() {
                tooltip.push_str(&format!("\n{}", look.status_text));
            }
            let finished = app.terminals.get(&tab.id).is_some_and(|s| s.unseen_result);
            if finished {
                tooltip.push_str("\nA command has finished");
            }
            TabItem {
                index,
                id: tab.id,
                title,
                tooltip,
                look,
                pinned: tab.pinned,
                logging: app.terminals.get(&tab.id).is_some_and(|s| s.logging()),
                finished,
                connection: tab.kind.is_connection(),
                live: app.tab_is_live(tab.id),
            }
        })
        .collect();
    let len = app.workspace.len();
    let dnd = app.settings.appearance.tab_drag_and_drop;
    let split_ok = app.settings.appearance.split_terminals;
    let dragging = egui::DragAndDrop::payload::<TabDrag>(ui.ctx()).map(|d| d.0);
    let mut rects: Vec<(usize, Rect)> = Vec::new();

    let mut overflow_left = ui.max_rect().right();
    let mut plus_right = ui.max_rect().left();
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        // Overflow: every tab, searchable (also Ctrl+Shift+P).
        let overflow = icons::icon_button(ui, &t, Icon::ChevronDown, "All tabs… (Ctrl+Shift+P)");
        overflow_left = overflow.rect.left();
        if overflow.clicked() {
            app.actions.push(Action::OpenTabSwitcher);
        }
        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("tab_strip_scroll")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for it in &items {
                            let state = TabState {
                                active: Some(it.id) == active,
                                secondary: Some(it.id) == other,
                                dnd,
                                split_ok,
                                others: !app.workspace.others_of(it.id).is_empty(),
                                right: !app.workspace.right_of(it.id).is_empty(),
                            };
                            let resp = tab_button(ui, &t, &mut app.actions, it, &state);
                            if state.active && switched {
                                resp.scroll_to_me(None);
                            }
                            if dnd && resp.drag_started() {
                                resp.dnd_set_drag_payload(TabDrag(it.id));
                            }
                            rects.push((it.index, resp.rect));
                        }
                        closing_tabs(ui, &t, &items);
                        ui.add_space(2.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(size::ICON_BUTTON, size::TAB),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                let plus = icons::icon_button(
                                    ui,
                                    &t,
                                    Icon::Plus,
                                    "New tab (Ctrl+Shift+T)",
                                );
                                plus_right = plus.rect.right();
                                if plus.clicked() {
                                    app.actions.push(Action::NewTab);
                                }
                            },
                        );
                    });
                });
        });
    });

    // The empty part of the tab bar moves the window and maximises it on a
    // double click (tabs and buttons keep their clicks: they are not in it).
    if dragging.is_none() {
        let strip = ui.max_rect();
        let empty = Rect::from_min_max(
            egui::pos2(plus_right.max(strip.left()) + 4.0, strip.top()),
            egui::pos2(overflow_left - 4.0, strip.bottom()),
        );
        super::titlebar::drag_region(ui, empty, egui::Id::unique("tab_bar_drag"));
    }

    // Reordering: a line marks where the dragged tab will land.
    if let (Some(id), Some(pos)) = (dragging, ui.ctx().pointer_hover_pos()) {
        let strip = ui.max_rect();
        if strip.expand(8.0).contains(pos) {
            let target = rects
                .iter()
                .find(|(_, r)| pos.x < r.center().x)
                .map(|(i, r)| (*i, r.left()))
                .or_else(|| rects.last().map(|(_, r)| (len, r.right())));
            if let Some((to, x)) = target {
                ui.painter()
                    .vline(x, strip.y_range(), egui::Stroke::new(2.0, t.accent));
                if ui.input(|i| i.pointer.any_released()) {
                    egui::DragAndDrop::clear_payload(ui.ctx());
                    app.actions.push(Action::MoveTab { id, to });
                }
            }
        }
    }
}

/// A tab that was just closed or hidden fades and shrinks at the end of the
/// strip's row, so the remaining tabs do not jump.
fn closing_tabs(ui: &mut Ui, t: &Tokens, items: &[TabItem]) {
    #[derive(Clone, Default)]
    struct Seen {
        tabs: Vec<(u64, String)>,
        gone: Vec<(String, f64)>,
    }
    let id = Id::unique("tabs_seen");
    let now = ui.input(|i| i.time);
    let mut seen: Seen = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let fade = f64::from(motion::time(ui.ctx(), dur::FAST));
    for (tab, title) in std::mem::take(&mut seen.tabs) {
        if !items.iter().any(|i| i.id == tab) {
            seen.gone.push((title, now));
        }
    }
    seen.tabs = items.iter().map(|i| (i.id, i.title.clone())).collect();
    seen.gone.retain(|(_, at)| now - at < fade);
    for (title, at) in &seen.gone {
        let k = 1.0 - motion::ease_in(((now - at) / fade) as f32);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(120.0 * k, size::TAB), Sense::hover());
        ui.painter_at(rect).text(
            rect.left_center() + egui::vec2(12.0, 0.0),
            Align2::LEFT_CENTER,
            title,
            style::font_body(ui),
            t.text_secondary.gamma_multiply(k),
        );
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(id, seen));
}

struct TabState {
    active: bool,
    secondary: bool,
    dnd: bool,
    split_ok: bool,
    others: bool,
    right: bool,
}

const TAB_MAX_W: f32 = 240.0;

fn tab_button(
    ui: &mut Ui,
    t: &Tokens,
    actions: &mut Vec<Action>,
    it: &TabItem,
    s: &TabState,
) -> egui::Response {
    // The active tab sits on the terminal background: its colours come from
    // the terminal theme.
    let on_editor = t.on_editor();
    let t = if s.active { &on_editor } else { t };
    let text_color = if s.active {
        t.text_primary
    } else if it.look.ended {
        t.text_muted
    } else {
        t.text_secondary
    };
    let font = if s.active {
        style::font_medium(ui)
    } else {
        style::font_body(ui)
    };
    // Icon + gap, title, close button (not on pinned tabs), padding.
    let lead = 12.0 + size::ICON + 8.0 + if it.pinned { 16.0 } else { 0.0 };
    let trail = if it.pinned { 12.0 } else { 30.0 } + if it.logging { 12.0 } else { 0.0 };
    let mut job = egui::text::LayoutJob::simple_singleline(it.title.clone(), font, text_color);
    job.sections[0].format.italics = it.look.ended;
    job.wrap = egui::text::TextWrapping::truncate_at_width(TAB_MAX_W - lead - trail);
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let w = (galley.size().x + lead + trail).clamp(if it.pinned { 64.0 } else { 96.0 }, TAB_MAX_W);
    let sense = if s.dnd {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, size::TAB), sense);
    let close_rect = Rect::from_center_size(
        egui::pos2(rect.right() - 16.0, rect.center().y),
        egui::vec2(20.0, 20.0),
    );
    let close = (!it.pinned)
        .then(|| ui.interact(close_rect, Id::unique(("tab_close", it.id)), Sense::click()));
    let close_hovered = close.as_ref().is_some_and(|c| c.hovered());

    if ui.is_rect_visible(rect) {
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(motion::ease_out(motion::appear(
            ui.ctx(),
            Id::unique(("tab", it.id)),
            dur::BASE,
        )));
        let p = &painter;
        let hot = icons::hover_fade(ui, resp.id, resp.hovered() || resp.dragged());
        let bg = if s.active {
            p.rect_filled(rect, CornerRadius::ZERO, t.bg_editor);
            t.bg_editor
        } else {
            if resp.is_pointer_button_down_on() {
                p.rect_filled(rect, CornerRadius::ZERO, t.pressed());
            } else if hot > 0.0 {
                p.rect_filled(rect, CornerRadius::ZERO, t.bg_hover.gamma_multiply(hot));
            }
            t.bg_app
        };
        // The indicator grows from the middle when a tab becomes active.
        let k = ui.ctx().animate_bool_with_time(
            Id::unique(("tab_indicator", it.id)),
            s.active || s.secondary,
            motion::time(ui.ctx(), dur::BASE),
        );
        if k > 0.0 {
            let w = rect.width() * motion::ease_out(k);
            p.rect_filled(
                Rect::from_center_size(
                    egui::pos2(rect.center().x, rect.top() + size::INDICATOR / 2.0),
                    egui::vec2(w, size::INDICATOR),
                ),
                CornerRadius::ZERO,
                if s.active { t.accent } else { t.text_muted },
            );
        }
        if resp.has_focus() {
            motion::focus_ring(ui, rect, &resp, t.accent);
        }
        let mut x = rect.left() + 12.0;
        let cy = rect.center().y;
        if it.pinned {
            let r = Rect::from_center_size(egui::pos2(x + 6.0, cy), egui::vec2(12.0, 12.0));
            icons::paint(p, r, Icon::Pin, t.text_muted);
            x += 16.0;
        }
        let icon_rect = Rect::from_center_size(
            egui::pos2(x + size::ICON / 2.0, cy),
            egui::vec2(size::ICON, size::ICON),
        );
        match it.look.protocol {
            Some(proto) => widgets::paint_kind_icon(p, icon_rect, it.look.os, proto, t, bg),
            None => icons::paint(p, icon_rect, it.look.icon, t.text_secondary),
        }
        // Connecting / failed: a small dot on the icon's corner.
        if matches!(it.look.status, Status::Connecting | Status::Error) {
            let c = icon_rect.right_bottom() - egui::vec2(1.0, 1.0);
            p.circle_filled(c, 4.0, bg);
            widgets::status_dot(p, c, t, it.look.status);
        } else if it.finished {
            let c = icon_rect.right_bottom() - egui::vec2(1.0, 1.0);
            p.circle_filled(c, 4.0, bg);
            p.circle_filled(c, 3.0, t.accent);
        }
        x += size::ICON + 8.0;
        let gw = galley.size().x;
        p.galley(
            egui::pos2(x, cy - galley.size().y / 2.0),
            galley,
            text_color,
        );
        if it.logging {
            let r = Rect::from_center_size(egui::pos2(x + gw + 8.0, cy), egui::vec2(8.0, 8.0));
            icons::paint(p, r, Icon::Record, t.err);
        }
        if close.is_some() && (resp.hovered() || close_hovered || s.active) {
            let color = match &close {
                Some(c) => {
                    let k = icons::hover_fade(ui, c.id, close_hovered);
                    let fill = if c.is_pointer_button_down_on() {
                        t.pressed()
                    } else {
                        t.bg_selected.gamma_multiply(k)
                    };
                    p.rect_filled(close_rect, CornerRadius::same(radius::CONTROL), fill);
                    motion::focus_ring(ui, close_rect, c, t.accent);
                    icons::lerp(t.text_secondary, t.text_primary, k)
                }
                None => t.text_secondary,
            };
            icons::paint(p, close_rect.shrink(4.0), Icon::Close, color);
        }
    }

    let close_clicked = close.as_ref().is_some_and(|c| c.clicked());
    if close_clicked || (resp.middle_clicked() && !it.pinned) {
        actions.push(Action::CloseTab(it.id));
    } else if resp.double_clicked() {
        actions.push(Action::RequestRenameTab(it.id));
    } else if resp.clicked() {
        actions.push(Action::ActivateTab(it.id));
    }
    let resp = resp.on_hover_text(&it.tooltip);
    resp.context_menu(|ui| context_menu(ui, actions, it, s));
    resp
}

fn context_menu(ui: &mut Ui, actions: &mut Vec<Action>, t: &TabItem, s: &TabState) {
    ui.label(RichText::new(&t.title).strong());
    ui.separator();
    if t.connection {
        let text = if t.live { "Reconnect" } else { "Connect" };
        if widgets::button(ui, text).clicked() {
            {
                actions.push(Action::RequestReconnect(t.id));
                ui.close();
            }
        }
    }
    if widgets::button(ui, "Rename tab…").clicked() {
        {
            actions.push(Action::RequestRenameTab(t.id));
            ui.close();
        }
    }
    if widgets::add_button_enabled(ui, t.connection, egui::Button::new("Duplicate tab"))
        .on_hover_text("A new tab with its own, new connection")
        .clicked()
    {
        {
            actions.push(Action::DuplicateTab(t.id));
            ui.close();
        }
    }
    let pin = if t.pinned { "Unpin tab" } else { "Pin tab" };
    if widgets::button(ui, pin).clicked() {
        {
            actions.push(Action::SetPinned(t.id, !t.pinned));
            ui.close();
        }
    }
    if widgets::button(ui, "Hide tab")
        .on_hover_text("Keeps the tab and its connection open; View › Tabs shows it again")
        .clicked()
    {
        {
            actions.push(Action::HideTab(t.id));
            ui.close();
        }
    }
    if s.split_ok {
        ui.menu_button("Move to split view", |ui| {
            let enabled = !s.active;
            if widgets::add_button_enabled(ui, enabled, egui::Button::new("Side by side")).clicked()
            {
                actions.push(Action::OpenInSplit(t.id, SplitDir::Vertical));
                ui.close();
            }
            if widgets::add_button_enabled(ui, enabled, egui::Button::new("Stacked")).clicked() {
                actions.push(Action::OpenInSplit(t.id, SplitDir::Horizontal));
                ui.close();
            }
            if !enabled {
                ui.label("(choose another tab: this one is focused)");
            }
        });
    }
    if t.connection && widgets::button(ui, "Copy connection details").clicked() {
        actions.push(Action::CopyConnectionDetails(t.id));
        ui.close();
    }
    ui.separator();
    if widgets::button(ui, "Close tab").clicked() {
        actions.push(Action::CloseTab(t.id));
        ui.close();
    }
    if widgets::add_button_enabled(ui, s.others, egui::Button::new("Close other tabs")).clicked() {
        actions.push(Action::RequestCloseOthers(t.id));
        ui.close();
    }
    if widgets::add_button_enabled(ui, s.right, egui::Button::new("Close tabs to the right"))
        .clicked()
    {
        actions.push(Action::RequestCloseRight(t.id));
        ui.close();
    }
}

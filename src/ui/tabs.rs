//! Tab strip and the central work area (single view or two split panes).
//!
//! Tabs are drawn from the workspace by id. Dragging a tab reorders it, or,
//! dropped on the work area, shows it in a split pane; either way only the
//! workspace model changes, so the tab keeps its terminal and connection.

use super::actions::Action;
use super::style::Chrome;
use super::widgets::protocol_color;
use super::{session_tab, settings_view, tab_dialogs, theme_view, welcome};
use crate::app::NexTermApp;
use crate::core::session::Protocol;
use crate::core::workspace::{SplitDir, TabKind};
use crate::terminal::session::ConnState;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Id, Layout, Rect, RichText, Sense, Ui,
};

/// Payload of a tab being dragged.
#[derive(Clone, Copy)]
struct TabDrag(u64);

const SPLITTER: f32 = 5.0;
const PANE_HEADER: f32 = 22.0;

pub fn show(ui: &mut Ui, app: &mut NexTermApp, modal: bool) {
    let chrome = app.chrome;
    let active_id = app.workspace.active_id();
    let switched = active_id != app.view.last_active_tab;
    if switched {
        app.view.last_active_tab = active_id;
        if let Some(t) = active_id.and_then(|id| app.terminals.get_mut(&id)) {
            t.focus_requested = true;
        }
    }
    if app.settings.appearance.show_tab_bar {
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
                tab_strip(ui, app, switched);
            });
    }

    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(chrome.app_bg))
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

fn work_area(ui: &mut Ui, app: &mut NexTermApp, area: Rect) {
    let Some(active) = app.workspace.active_id() else {
        // No visible tab: the landing page (hidden tabs stay reachable).
        let hidden = app.workspace.hidden().count();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area).id_salt("landing"));
        if hidden > 0 {
            child.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(
                    RichText::new(format!("{hidden} hidden tab(s) still open."))
                        .color(app.chrome.text_dim),
                );
                if ui.small_button("Show all").clicked() {
                    app.actions.push(Action::ShowAllTabs);
                }
                if ui.small_button("Manage…").clicked() {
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
fn splitter(ui: &mut Ui, app: &mut NexTermApp, area: Rect, bar: Rect, dir: SplitDir) {
    let chrome = app.chrome;
    let resp = ui.interact(bar, Id::unique("split_bar"), Sense::drag());
    let hot = resp.hovered() || resp.dragged();
    ui.painter().rect_filled(
        bar,
        CornerRadius::ZERO,
        if hot {
            chrome.accent.gamma_multiply(0.6)
        } else {
            chrome.border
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
fn pane(ui: &mut Ui, app: &mut NexTermApp, tab_id: u64, rect: Rect, header: bool) {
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
    if header && focused {
        ui.painter().rect_stroke(
            rect.shrink(0.5),
            CornerRadius::ZERO,
            egui::Stroke::new(1.0, chrome.accent.gamma_multiply(0.7)),
            egui::StrokeKind::Inside,
        );
    }
}

fn pane_header(ui: &mut Ui, app: &mut NexTermApp, tab_id: u64, head: Rect, focused: bool) {
    let chrome = app.chrome;
    let Some(tab) = app.workspace.get(tab_id) else {
        return;
    };
    let label = app.tab_label(tab);
    let (dot, _) = tab_dot(app, tab_id, &tab.kind);
    let maximized = app.workspace.split().is_some_and(|s| s.maximized);
    ui.painter().rect_filled(
        head,
        CornerRadius::ZERO,
        if focused {
            chrome.tab_active_bg
        } else {
            chrome.tab_bar_bg
        },
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(head.shrink2(egui::vec2(8.0, 2.0)))
            .id_salt(("pane_head", tab_id))
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.label(RichText::new("⏺").size(9.0).color(dot));
    child.label(RichText::new(label).size(12.0).color(if focused {
        chrome.text
    } else {
        chrome.text_dim
    }));
    child.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui
            .add(egui::Button::new(RichText::new("×").size(13.0)).frame(false))
            .on_hover_text("Close this pane (the tab stays open)")
            .clicked()
        {
            app.actions.push(Action::ClosePane(tab_id));
        }
        let (icon, tip) = if maximized {
            ("🗗", "Restore the split")
        } else {
            ("🗖", "Maximize this pane")
        };
        if ui
            .add(egui::Button::new(RichText::new(icon).size(12.0)).frame(false))
            .on_hover_text(tip)
            .clicked()
        {
            if !focused {
                app.actions.push(Action::ActivateTab(tab_id));
            }
            app.actions.push(Action::ToggleMaximizePane);
        }
    });
}

fn render_tab(ui: &mut Ui, app: &mut NexTermApp, tab_id: u64) {
    let Some(idx) = app.workspace.index_of(tab_id) else {
        return;
    };
    let kind = app.workspace.tabs()[idx].kind.clone();
    ui.push_id(("tab", tab_id), |ui| match kind {
        TabKind::Welcome => welcome::show(ui, app),
        TabKind::NewTab => tab_dialogs::landing_page(ui, app, Some(tab_id)),
        TabKind::Session(_) => session_tab::show(ui, app, idx),
        TabKind::LocalShell => session_tab::show_terminal(ui, app, idx),
        TabKind::Settings => settings_view::show(ui, app),
        TabKind::Themes => theme_view::show(ui, app),
    });
}

/// While a tab is dragged over the work area: the right or bottom third
/// shows it in a split pane on release.
fn split_drop_zone(ui: &mut Ui, app: &mut NexTermApp, area: Rect) {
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
    painter.rect_filled(
        zone,
        CornerRadius::same(4),
        chrome.accent.gamma_multiply(0.18),
    );
    painter.text(
        zone.center(),
        Align2::CENTER_CENTER,
        "Show in split",
        FontId::proportional(15.0),
        chrome.text,
    );
    if ui.input(|i| i.pointer.any_released()) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        if app.workspace.active_id() != Some(drag.0) {
            app.actions.push(Action::OpenInSplit(drag.0, dir));
        }
    }
}

// ----- tab strip ------------------------------------------------------------------

/// Status dot colour and a status word for a tab.
fn tab_dot(app: &NexTermApp, id: u64, kind: &TabKind) -> (Color32, String) {
    let chrome = &app.chrome;
    if let Some(t) = app.terminals.get(&id) {
        return match &t.state {
            ConnState::Connected => (chrome.success, "Connected".into()),
            ConnState::Connecting(_) => (chrome.warning, "Connecting".into()),
            ConnState::Closed { error: None } => (chrome.text_dim, "Disconnected".into()),
            ConnState::Closed { error: Some(_) } => (chrome.danger, "Connection failed".into()),
        };
    }
    match kind {
        TabKind::Session(sid) => match app.sessions.get(*sid) {
            Some(s) => (
                protocol_color(s.protocol).gamma_multiply(0.55),
                "Not connected".into(),
            ),
            None => (chrome.danger, "Session deleted".into()),
        },
        TabKind::LocalShell => (
            protocol_color(Protocol::LocalShell).gamma_multiply(0.55),
            "Not started".into(),
        ),
        _ => (chrome.text_dim, String::new()),
    }
}

struct TabItem {
    index: usize,
    id: u64,
    title: String,
    tooltip: String,
    dot: Color32,
    pinned: bool,
    logging: bool,
    connection: bool,
    live: bool,
}

fn tab_strip(ui: &mut Ui, app: &mut NexTermApp, switched: bool) {
    let chrome = app.chrome;
    let active = app.workspace.active_id();
    let other = app
        .workspace
        .split()
        .filter(|s| !s.maximized)
        .map(|s| s.other);
    let items: Vec<TabItem> = app
        .workspace
        .visible()
        .map(|(index, t)| {
            let (dot, status) = tab_dot(app, t.id, &t.kind);
            let endpoint = match t.kind {
                TabKind::Session(id) => app.sessions.get(id).map(|s| s.endpoint()),
                _ => None,
            };
            let title = app.tab_label(t);
            let mut tooltip = title.clone();
            if let Some(e) = endpoint {
                tooltip.push_str(&format!("\n{e}"));
            }
            if !status.is_empty() {
                tooltip.push_str(&format!("\n{status}"));
            }
            TabItem {
                index,
                id: t.id,
                title,
                tooltip,
                dot,
                pinned: t.pinned,
                logging: app.terminals.get(&t.id).is_some_and(|s| s.logging()),
                connection: t.kind.is_connection(),
                live: app.tab_is_live(t.id),
            }
        })
        .collect();
    let len = app.workspace.len();
    let dnd = app.settings.appearance.tab_drag_and_drop;
    let split_ok = app.settings.appearance.split_terminals;
    let dragging = egui::DragAndDrop::payload::<TabDrag>(ui.ctx()).map(|d| d.0);
    let mut rects: Vec<(usize, Rect)> = Vec::new();

    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        // Overflow: every tab, searchable (also Ctrl+Shift+P).
        if ui
            .add(egui::Button::new(RichText::new("⏷").size(15.0)).frame(false))
            .on_hover_text("All tabs… (Ctrl+Shift+P)")
            .clicked()
        {
            app.actions.push(Action::OpenTabSwitcher);
        }
        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("tab_strip_scroll")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for it in &items {
                            let state = TabState {
                                active: Some(it.id) == active,
                                secondary: Some(it.id) == other,
                                dnd,
                                split_ok,
                                others: !app.workspace.others_of(it.id).is_empty(),
                                right: !app.workspace.right_of(it.id).is_empty(),
                            };
                            let resp = tab_button(ui, &chrome, &mut app.actions, it, &state);
                            if state.active && switched {
                                resp.scroll_to_me(None);
                            }
                            if dnd && resp.drag_started() {
                                resp.dnd_set_drag_payload(TabDrag(it.id));
                            }
                            rects.push((it.index, resp.rect));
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
        });
    });

    // Reordering: a line marks where the dragged tab will land.
    if let (Some(id), Some(pos)) = (dragging, ui.ctx().pointer_hover_pos()) {
        let strip = ui.max_rect();
        if strip.expand(8.0).contains(pos) {
            let target = rects
                .iter()
                .find(|(_, r)| pos.x < r.center().x)
                .map(|(i, r)| (*i, r.left() - 1.0))
                .or_else(|| rects.last().map(|(_, r)| (len, r.right() + 1.0)));
            if let Some((to, x)) = target {
                ui.painter()
                    .vline(x, strip.y_range(), egui::Stroke::new(2.0, chrome.accent));
                if ui.input(|i| i.pointer.any_released()) {
                    egui::DragAndDrop::clear_payload(ui.ctx());
                    app.actions.push(Action::MoveTab { id, to });
                }
            }
        }
    }
}

struct TabState {
    active: bool,
    secondary: bool,
    dnd: bool,
    split_ok: bool,
    others: bool,
    right: bool,
}

fn tab_button(
    ui: &mut Ui,
    chrome: &Chrome,
    actions: &mut Vec<Action>,
    t: &TabItem,
    s: &TabState,
) -> egui::Response {
    let title: String = if t.title.chars().count() > 28 {
        format!("{}…", t.title.chars().take(27).collect::<String>())
    } else {
        t.title.clone()
    };
    let text_color = if s.active {
        chrome.text
    } else {
        chrome.text_dim
    };
    let galley = ui
        .painter()
        .layout_no_wrap(title, FontId::proportional(12.5), text_color);
    // Pinned tabs are compact and have no close button.
    let extra = if t.pinned { 40.0 } else { 50.0 } + if t.logging { 14.0 } else { 0.0 };
    let w = (galley.size().x + extra).clamp(if t.pinned { 70.0 } else { 110.0 }, 260.0);
    let sense = if s.dnd {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 29.0), sense);
    let close_rect = Rect::from_center_size(
        egui::pos2(rect.right() - 14.0, rect.center().y),
        egui::vec2(18.0, 18.0),
    );
    let close = (!t.pinned)
        .then(|| ui.interact(close_rect, Id::unique(("tab_close", t.id)), Sense::click()));
    let close_hovered = close.as_ref().is_some_and(|c| c.hovered());

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let top = CornerRadius {
            nw: 7,
            ne: 7,
            sw: 0,
            se: 0,
        };
        if s.active {
            p.rect_filled(rect, top, chrome.tab_active_bg);
        } else if resp.hovered() || resp.dragged() {
            p.rect_filled(rect, top, chrome.hover_bg);
        }
        if s.active || s.secondary {
            p.rect_filled(
                Rect::from_min_size(
                    rect.min + egui::vec2(6.0, 0.0),
                    egui::vec2(rect.width() - 12.0, 2.0),
                ),
                CornerRadius::same(1),
                if s.active {
                    chrome.accent
                } else {
                    chrome.accent.gamma_multiply(0.45)
                },
            );
        }
        let mut x = rect.left() + 10.0;
        if t.pinned {
            p.text(
                egui::pos2(x, rect.center().y),
                Align2::LEFT_CENTER,
                "📌",
                FontId::proportional(10.0),
                chrome.text_dim,
            );
            x += 13.0;
        }
        p.circle_filled(egui::pos2(x + 3.0, rect.center().y), 3.5, t.dot);
        x += 11.0;
        let gw = galley.size().x;
        p.galley(
            egui::pos2(x, rect.center().y - galley.size().y / 2.0),
            galley,
            text_color,
        );
        if t.logging {
            p.text(
                egui::pos2(x + gw + 5.0, rect.center().y),
                Align2::LEFT_CENTER,
                "⏺",
                FontId::proportional(9.0),
                chrome.danger,
            );
        }
        if close.is_some() && (resp.hovered() || close_hovered || s.active) {
            if close_hovered {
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

    let close_clicked = close.as_ref().is_some_and(|c| c.clicked());
    if close_clicked || (resp.middle_clicked() && !t.pinned) {
        actions.push(Action::CloseTab(t.id));
    } else if resp.double_clicked() {
        actions.push(Action::RequestRenameTab(t.id));
    } else if resp.clicked() {
        actions.push(Action::ActivateTab(t.id));
    }
    let resp = resp.on_hover_text(&t.tooltip);
    resp.context_menu(|ui| context_menu(ui, actions, t, s));
    resp
}

fn context_menu(ui: &mut Ui, actions: &mut Vec<Action>, t: &TabItem, s: &TabState) {
    ui.label(RichText::new(&t.title).strong());
    ui.separator();
    if t.connection {
        let text = if t.live { "Reconnect" } else { "Connect" };
        if ui.button(text).clicked() {
            {
                actions.push(Action::RequestReconnect(t.id));
                ui.close();
            }
        }
    }
    if ui.button("Rename tab…").clicked() {
        {
            actions.push(Action::RequestRenameTab(t.id));
            ui.close();
        }
    }
    if ui
        .add_enabled(t.connection, egui::Button::new("Duplicate tab"))
        .on_hover_text("A new tab with its own, new connection")
        .clicked()
    {
        {
            actions.push(Action::DuplicateTab(t.id));
            ui.close();
        }
    }
    let pin = if t.pinned { "Unpin tab" } else { "Pin tab" };
    if ui.button(pin).clicked() {
        {
            actions.push(Action::SetPinned(t.id, !t.pinned));
            ui.close();
        }
    }
    if ui
        .button("Hide tab")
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
            if ui
                .add_enabled(enabled, egui::Button::new("Side by side"))
                .clicked()
            {
                actions.push(Action::OpenInSplit(t.id, SplitDir::Vertical));
                ui.close();
            }
            if ui
                .add_enabled(enabled, egui::Button::new("Stacked"))
                .clicked()
            {
                actions.push(Action::OpenInSplit(t.id, SplitDir::Horizontal));
                ui.close();
            }
            if !enabled {
                ui.label("(choose another tab: this one is focused)");
            }
        });
    }
    if t.connection && ui.button("Copy connection details").clicked() {
        actions.push(Action::CopyConnectionDetails(t.id));
        ui.close();
    }
    ui.separator();
    if ui.button("Close tab").clicked() {
        actions.push(Action::CloseTab(t.id));
        ui.close();
    }
    if ui
        .add_enabled(s.others, egui::Button::new("Close other tabs"))
        .clicked()
    {
        actions.push(Action::RequestCloseOthers(t.id));
        ui.close();
    }
    if ui
        .add_enabled(s.right, egui::Button::new("Close tabs to the right"))
        .clicked()
    {
        actions.push(Action::RequestCloseRight(t.id));
        ui.close();
    }
}

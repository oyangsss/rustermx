//! RustermX's own title bar, drawn when the system's window decorations are
//! off (the default; Settings › General › Use native window decorations):
//! one 36 px row with the logo, the File / View / Help menus, an empty drag
//! area and the minimise, maximise / restore and close buttons.
//!
//! The empty part of the title bar and of the tab bar moves the window when
//! dragged and toggles maximise on a double click; tabs, menus and buttons
//! keep their own clicks because they sit on top of it. Without system
//! decorations the window edges resize it.

use super::icons::{self, Icon};
use super::tokens::{size, Tokens, CLOSE_HOVER};
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Id, Pos2, Rect, ResizeDirection, Sense, Ui, Vec2,
    ViewportCommand,
};

fn maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

fn fullscreen(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

/// Makes `rect` an empty, draggable part of the window chrome: dragging moves
/// the window, a double click maximises or restores it. Register it after the
/// widgets around it so they keep their clicks.
pub fn drag_region(ui: &mut Ui, rect: Rect, id: Id) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let ctx = ui.ctx();
    if resp.double_clicked() {
        if fullscreen(ctx) {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized(ctx)));
        }
    } else if resp.drag_started_by(egui::PointerButton::Primary) && !fullscreen(ctx) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

/// Minimise, maximise / restore and close, right-aligned in `ui` (a
/// right-to-left layout). Each has a 46 × 36 hit area.
pub fn window_buttons(ui: &mut Ui, t: &Tokens) {
    let ctx = ui.ctx().clone();
    let max = maximized(&ctx);
    if button(ui, t, Icon::Close, "Close", true).clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
    let (icon, tip) = if max {
        (Icon::WindowRestore, "Restore down")
    } else {
        (Icon::WindowMaximize, "Maximize")
    };
    if button(ui, t, icon, tip, false).clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
    }
    if button(ui, t, Icon::Minus, "Minimize", false).clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
    }
}

fn button(ui: &mut Ui, t: &Tokens, icon: Icon, tip: &str, close: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(size::WINDOW_BUTTON_W, size::TITLEBAR),
        Sense::click(),
    );
    let down = resp.is_pointer_button_down_on();
    let k = icons::hover_fade(ui, resp.id, resp.hovered() || down || resp.has_focus());
    let hot_color = if close {
        Color32::WHITE
    } else {
        t.text_primary
    };
    let color = icons::lerp(t.text_secondary, hot_color, k);
    let fill = match (close, down) {
        (true, true) => icons::lerp(CLOSE_HOVER, Color32::BLACK, 0.2),
        (true, false) => CLOSE_HOVER.gamma_multiply(k),
        (false, true) => t.pressed(),
        (false, false) => t.bg_hover.gamma_multiply(k),
    };
    if k > 0.0 {
        ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
    }
    super::motion::focus_ring(ui, rect, &resp, t.accent);
    icons::paint(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(size::ICON)),
        icon,
        color,
    );
    resp.on_hover_text(tip)
}

/// Resizes an undecorated window from its edges and corners. Does nothing
/// while maximised or full screen.
pub fn resize_edges(ctx: &egui::Context) {
    if maximized(ctx) || fullscreen(ctx) {
        return;
    }
    let screen = ctx.content_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let Some(dir) = edge_at(screen, pos, size::RESIZE_EDGE) else {
        return;
    };
    ctx.set_cursor_icon(match dir {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
    });
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
}

/// The resize direction for a pointer `edge` points (or less) inside the
/// window border; corners take 4 × `edge` along each side.
fn edge_at(screen: Rect, p: Pos2, edge: f32) -> Option<ResizeDirection> {
    if !screen.contains(p) {
        return None;
    }
    let corner = edge * 4.0;
    let left = p.x - screen.left() <= edge;
    let right = screen.right() - p.x <= edge;
    let top = p.y - screen.top() <= edge;
    let bottom = screen.bottom() - p.y <= edge;
    let near_left = p.x - screen.left() <= corner;
    let near_right = screen.right() - p.x <= corner;
    let near_top = p.y - screen.top() <= corner;
    let near_bottom = screen.bottom() - p.y <= corner;
    use ResizeDirection::*;
    Some(match () {
        _ if (top && near_left) || (left && near_top) => NorthWest,
        _ if (top && near_right) || (right && near_top) => NorthEast,
        _ if (bottom && near_left) || (left && near_bottom) => SouthWest,
        _ if (bottom && near_right) || (right && near_bottom) => SouthEast,
        _ if top => North,
        _ if bottom => South,
        _ if left => West,
        _ if right => East,
        _ => return None,
    })
}

/// Applies Settings › General › Use native window decorations when it
/// changes (the window starts with the right value).
pub fn sync_decorations(ctx: &egui::Context, native: bool, applied: &mut Option<bool>) {
    if *applied != Some(native) {
        if applied.is_some() {
            ctx.send_viewport_cmd(ViewportCommand::Decorations(native));
        }
        *applied = Some(native);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_and_corners() {
        let s = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let at = |x, y| edge_at(s, Pos2::new(x, y), 4.0);
        assert_eq!(at(400.0, 300.0), None);
        assert_eq!(at(400.0, 1.0), Some(ResizeDirection::North));
        assert_eq!(at(400.0, 599.0), Some(ResizeDirection::South));
        assert_eq!(at(1.0, 300.0), Some(ResizeDirection::West));
        assert_eq!(at(799.0, 300.0), Some(ResizeDirection::East));
        assert_eq!(at(1.0, 10.0), Some(ResizeDirection::NorthWest));
        assert_eq!(at(790.0, 2.0), Some(ResizeDirection::NorthEast));
        assert_eq!(at(2.0, 595.0), Some(ResizeDirection::SouthWest));
        assert_eq!(at(799.0, 599.0), Some(ResizeDirection::SouthEast));
        assert_eq!(at(900.0, 10.0), None);
    }
}

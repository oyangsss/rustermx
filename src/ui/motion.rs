//! Motion: how menus, dialogs, notes and rows move. Only opacity and small
//! transforms are animated, never layout. Everything here does nothing when
//! motion is reduced (the style's animation time is 0).

use super::style;
use super::tokens::{motion, radius, Tokens};
use eframe::egui::{
    self,
    emath::TSTransform,
    epaint::{ClippedShape, Shape},
    layers::ShapeIdx,
    Color32, CornerRadius, LayerId, Order, Pos2, Rect, Response, Stroke, StrokeKind, Ui, Vec2,
};
use std::collections::HashMap;

/// `cubic-bezier(x1, y1, x2, y2)` at `t` (0 to 1).
fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    if t <= 0.0 || t >= 1.0 {
        return t.clamp(0.0, 1.0);
    }
    let at = |a: f32, b: f32, s: f32| {
        let r = 1.0 - s;
        3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..16 {
        let mid = (lo + hi) / 2.0;
        if at(x1, x2, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    at(y1, y2, (lo + hi) / 2.0)
}

/// Things that appear: fast at first, then settling.
pub fn ease_out(t: f32) -> f32 {
    bezier(0.2, 0.0, 0.0, 1.0, t)
}

/// Things that leave.
pub fn ease_in(t: f32) -> f32 {
    bezier(0.4, 0.0, 1.0, 1.0, t)
}

pub fn reduced(ctx: &egui::Context) -> bool {
    ctx.global_style().animation_time <= 0.0
}

/// `secs`, or 0 with reduced motion.
pub fn time(ctx: &egui::Context, secs: f32) -> f32 {
    if reduced(ctx) {
        0.0
    } else {
        secs
    }
}

/// Background and focus ring of a painted row or list entry: fades to
/// `bg_hover`, darker while pressed, `bg_selected` when selected, and a
/// 1 px accent ring for keyboard focus.
pub fn row_background(ui: &Ui, rect: Rect, r: &Response, t: &Tokens, selected: bool) {
    let hot = r.hovered() || r.has_focus();
    let k = super::icons::hover_fade(ui, r.id, hot);
    let round = CornerRadius::same(radius::CONTROL);
    let p = ui.painter();
    if r.is_pointer_button_down_on() {
        p.rect_filled(rect, round, t.pressed());
    } else if selected {
        p.rect_filled(rect, round, t.bg_selected);
    } else if k > 0.0 {
        p.rect_filled(rect, round, t.bg_hover.gamma_multiply(k));
    }
    if r.has_focus() {
        p.rect_stroke(rect, round, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    }
}

/// The accent ring of a control that has keyboard focus.
pub fn focus_ring(ui: &Ui, rect: Rect, r: &Response, accent: Color32) {
    if r.has_focus() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(radius::CONTROL),
            Stroke::new(1.0, accent),
            StrokeKind::Inside,
        );
    }
}

/// The accent colour for widgets that do not get the tokens (set with the
/// style).
pub fn accent(ctx: &egui::Context) -> Color32 {
    ctx.data(|d| d.get_temp(egui::Id::unique("accent")))
        .unwrap_or(Color32::GRAY)
}

pub fn set_accent(ctx: &egui::Context, c: Color32) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("accent"), c));
}

/// 0 to 1 over `secs` since `id` was first shown.
pub fn appear(ctx: &egui::Context, id: egui::Id, secs: f32) -> f32 {
    let secs = time(ctx, secs);
    let now = ctx.input(|i| i.time);
    let since = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(id.with("appeared"), || now));
    let k = if secs > 0.0 {
        ((now - since) as f32 / secs).clamp(0.0, 1.0)
    } else {
        1.0
    };
    if k < 1.0 {
        ctx.request_repaint();
    }
    k
}

/// True in the frame a menu with this id is shown after not being shown.
pub fn first_shown(ui: &Ui, id: impl std::hash::Hash + std::fmt::Debug) -> bool {
    let pass = ui.ctx().cumulative_pass_nr();
    let id = egui::Id::unique((id, "shown"));
    // The first pass of a popup is an invisible one that measures it.
    if ui.is_sizing_pass() {
        return false;
    }
    let last = ui.data_mut(|d| {
        let last = d.get_temp::<u64>(id);
        d.insert_temp(id, pass);
        last
    });
    last.is_none_or(|l| l + 1 < pass || l == pass)
}

/// A small note over the top-right corner of `rect`; fades in and out.
/// `None` hides it (the last text fades out).
pub fn flash(
    ctx: &egui::Context,
    t: &Tokens,
    id: impl std::hash::Hash + std::fmt::Debug,
    text: Option<String>,
    rect: Rect,
) {
    let id = egui::Id::unique(id);
    let on = text.is_some();
    let a = ctx.animate_bool_with_time(id, on, time(ctx, motion::FAST));
    if let Some(text) = text {
        ctx.data_mut(|d| d.insert_temp(id, text));
    }
    if a <= 0.0 {
        return;
    }
    let Some(text) = ctx.data(|d| d.get_temp::<String>(id)) else {
        return;
    };
    let mut p = ctx.layer_painter(LayerId::new(Order::Tooltip, id));
    p.set_opacity(a);
    let font = style::font_body_of(&ctx.global_style());
    let galley = p.layout_no_wrap(text, font, t.text_primary);
    let pad = Vec2::new(10.0, 6.0);
    let size = galley.size() + pad * 2.0;
    let min = Pos2::new(rect.right() - size.x - 14.0, rect.top() + 10.0);
    let r = Rect::from_min_size(min, size);
    p.rect(
        r,
        CornerRadius::same(radius::MENU),
        t.bg_elevated,
        Stroke::new(1.0, t.border_subtle),
        StrokeKind::Inside,
    );
    p.galley(r.min + pad, galley, t.text_primary);
}

struct Open {
    since: f64,
    /// What it looked like in the last frame, to fade it out after closing.
    shapes: Vec<ClippedShape>,
}

struct Closing {
    layer: LayerId,
    since: f64,
    shapes: Vec<ClippedShape>,
}

/// Opening and closing of menus, popups and dialogs. egui fades them in;
/// this adds the scale and the fade out, by adjusting what was painted
/// (layout and hit testing are untouched).
#[derive(Default)]
pub struct Popups {
    open: HashMap<LayerId, Open>,
    closing: Vec<Closing>,
}

impl Popups {
    /// Forgets everything (locking must not leave content on screen).
    pub fn clear(&mut self) {
        self.open.clear();
        self.closing.clear();
    }

    /// Call at the end of the frame, after all menus and dialogs.
    pub fn run(&mut self, ctx: &egui::Context, skip: &[egui::Id]) {
        if reduced(ctx) {
            self.clear();
            return;
        }
        let now = ctx.input(|i| i.time);
        let screen = ctx.content_rect();
        let visible: Vec<LayerId> = ctx.memory(|m| {
            m.areas()
                .visible_layer_ids()
                .into_iter()
                .filter(|l| l.order == Order::Foreground && !skip.contains(&l.id))
                .collect()
        });
        // That list still has what closed in this frame: only what was painted
        // now is open.
        let visible: Vec<LayerId> = ctx.graphics(|g| {
            visible
                .into_iter()
                .filter(|l| g.get(*l).is_some_and(|p| !p.is_empty()))
                .collect()
        });
        self.open.retain(|layer, o| {
            let still = visible.contains(layer);
            if !still {
                self.closing.push(Closing {
                    layer: *layer,
                    since: now,
                    shapes: std::mem::take(&mut o.shapes),
                });
            }
            still
        });
        for layer in visible {
            let shapes: Vec<ClippedShape> = ctx.graphics(|g| {
                g.get(layer)
                    .map(|l| l.all_entries().cloned().collect())
                    .unwrap_or_default()
            });
            if shapes.is_empty() {
                continue;
            }
            let o = self.open.entry(layer).or_insert(Open {
                since: now,
                shapes: Vec::new(),
            });
            let k = ((now - o.since) as f32 / motion::BASE).clamp(0.0, 1.0);
            // A dialog paints its backdrop first; that only fades.
            let backdrop = shapes
                .iter()
                .take(4)
                .position(|s| matches!(&s.shape, Shape::Rect(r) if r.rect.contains_rect(screen)));
            o.shapes = shapes;
            if k >= 1.0 {
                continue;
            }
            let first = backdrop.map_or(0, |i| i + 1);
            let content = o.shapes[first..]
                .iter()
                .map(|s| s.shape.visual_bounding_rect())
                .filter(|r| r.is_positive() && r.is_finite())
                .fold(Rect::NOTHING, |a, b| a | b);
            if !content.is_positive() {
                continue;
            }
            let e = ease_out(k);
            // Menus grow from their top edge, dialogs from the middle.
            let anchor = if backdrop.is_some() {
                content.center()
            } else {
                content.center_top()
            };
            let scale = 0.98 + 0.02 * e;
            let up = Vec2::new(0.0, -2.0 * (1.0 - e));
            let tf = TSTransform::from_translation(anchor.to_vec2() + up)
                * TSTransform::from_scaling(scale)
                * TSTransform::from_translation(-anchor.to_vec2());
            ctx.graphics_mut(|g| {
                if let Some(l) = g.get_mut(layer) {
                    let end = l.next_idx();
                    l.transform_range(ShapeIdx(first), end, tf);
                }
            });
            ctx.request_repaint();
        }
        self.closing.retain(|c| {
            now - c.since < f64::from(motion::FAST) && !self.open.contains_key(&c.layer)
        });
        for c in &self.closing {
            let a = 1.0 - ease_in((now - c.since) as f32 / motion::FAST);
            let layer = LayerId::new(Order::Tooltip, c.layer.id.with("closing"));
            let mut p = ctx.layer_painter(layer);
            p.set_opacity(a);
            for s in &c.shapes {
                p.with_clip_rect(s.clip_rect).add(s.shape.clone());
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_start_and_end_in_place() {
        for f in [ease_out, ease_in] {
            assert_eq!(f(0.0), 0.0);
            assert_eq!(f(1.0), 1.0);
            let mut last = 0.0;
            for i in 1..=50 {
                let v = f(i as f32 / 50.0);
                assert!(v >= last - 1e-3 && v <= 1.001, "{i}: {v}");
                last = v;
            }
        }
        assert!(ease_out(0.3) > 0.5 && ease_in(0.3) < 0.3);
    }

    #[test]
    fn a_closed_menu_fades_and_then_is_gone() {
        let ctx = egui::Context::default();
        let mut popups = Popups::default();
        let frame = |popups: &mut Popups, t: f64, open: bool| {
            let input = egui::RawInput {
                time: Some(t),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                if open {
                    egui::Area::new(egui::Id::unique("m"))
                        .order(Order::Foreground)
                        .show(ui.ctx(), |ui| ui.label("Copy"));
                }
                popups.run(ui.ctx(), &[]);
            });
            out.textures_delta.clear();
        };
        for i in 0..5 {
            frame(&mut popups, i as f64 * 0.01, true);
        }
        assert_eq!(popups.open.len(), 1);
        frame(&mut popups, 0.06, false);
        assert_eq!((popups.open.len(), popups.closing.len()), (0, 1));
        frame(&mut popups, 0.30, false);
        assert!(popups.closing.is_empty());
    }
}

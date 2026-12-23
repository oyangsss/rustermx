//! Small reusable widgets shared by several views. Everything draws with
//! the design tokens; nothing here picks its own colour.

use super::icons::{self, Icon};
use super::style;
use super::tokens::{self, radius, size, Status, Tokens};
use crate::core::session::{OsKind, Protocol, SessionConfig};
use crate::themes::palette::TerminalTheme;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Response, RichText, Sense, Stroke, StrokeKind, Ui,
};

/// Neutral line icon for a protocol (used when the OS is unknown).
pub fn protocol_icon(p: Protocol) -> Icon {
    match p {
        Protocol::Ssh => Icon::Terminal,
        Protocol::Sftp | Protocol::Ftp | Protocol::FtpsExplicit | Protocol::FtpsImplicit => {
            Icon::Folder
        }
        Protocol::LocalShell => Icon::Monitor,
    }
}

/// The session's mark: its coloured OS icon, or the neutral protocol icon.
pub fn paint_session_icon(
    p: &egui::Painter,
    rect: egui::Rect,
    s: &SessionConfig,
    t: &Tokens,
    bg: Color32,
) {
    paint_kind_icon(p, rect, s.os(), s.protocol, t, bg);
}

pub fn paint_kind_icon(
    p: &egui::Painter,
    rect: egui::Rect,
    os: OsKind,
    protocol: Protocol,
    t: &Tokens,
    bg: Color32,
) {
    let os_rect =
        egui::Rect::from_center_size(rect.center(), egui::vec2(size::OS_ICON, size::OS_ICON));
    if !icons::paint_os(p, os_rect, os, bg) {
        icons::paint(p, rect, protocol_icon(protocol), t.text_secondary);
    }
}

/// The RustermX mark, the same drawing as the window icon.
pub fn logo(ui: &mut Ui, side: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(side, side), Sense::hover());
    if ui.is_rect_visible(rect) {
        let px = (side * ui.ctx().pixels_per_point())
            .round()
            .clamp(8.0, 512.0) as usize;
        let key = egui::Id::unique(("rustermx_logo", px));
        let cached = ui.data(|d| d.get_temp::<egui::TextureHandle>(key));
        let texture = cached.unwrap_or_else(|| {
            let img = egui::ColorImage::from_rgba_unmultiplied([px, px], &super::icon::render(px));
            let t = ui
                .ctx()
                .load_texture("rustermx-logo", img, egui::TextureOptions::LINEAR);
            ui.data_mut(|d| d.insert_temp(key, t.clone()));
            t
        });
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
    }
    resp
}

/// The protocol's short name as quiet mono text (no coloured pill).
pub fn protocol_badge(ui: &mut Ui, p: Protocol) -> Response {
    ui.label(RichText::new(p.short()).monospace().weak())
}

/// Technical data (host, path, size, port): mono, `--text-secondary`.
pub fn mono(text: impl Into<String>, t: &Tokens) -> RichText {
    RichText::new(text).monospace().color(t.text_secondary)
}

/// Meta text: 11 px, `--text-muted`.
pub fn meta(text: impl Into<String>, t: &Tokens) -> RichText {
    RichText::new(text).small().color(t.text_muted)
}

/// Section / group header: 11 px uppercase, letter-spaced, muted.
pub fn section_label(ui: &mut Ui, text: &str, t: &Tokens) -> Response {
    ui.label(header_text(text, t))
}

pub fn header_text(text: &str, t: &Tokens) -> RichText {
    RichText::new(text.to_uppercase())
        .small()
        .extra_letter_spacing(0.44)
        .color(t.text_muted)
}

/// A full-width section header with an optional count on the right and an
/// optional disclosure chevron. Returns the clickable row.
pub fn section_header(
    ui: &mut Ui,
    t: &Tokens,
    text: &str,
    count: Option<usize>,
    open: Option<bool>,
) -> Response {
    let mut truncated = false;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if open.is_some() {
            super::motion::row_background(ui, rect, &resp, t, false);
        }
        let p = ui.painter();
        let mut x = rect.left() + 4.0;
        if let Some(open) = open {
            let r = egui::Rect::from_center_size(
                egui::pos2(x + 6.0, rect.center().y),
                egui::vec2(12.0, 12.0),
            );
            let icon = if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            icons::paint(p, r, icon, t.text_muted);
            x += 16.0;
        }
        // Long names (nested groups) lose their middle, not their end, and
        // show in full on hover.
        let layout = |s: &str| {
            egui::WidgetText::from(header_text(s, t)).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Small,
            )
        };
        let avail = rect.width() - (x - rect.left()) - 30.0;
        let mut galley = layout(text);
        if galley.size().x > avail {
            let shown = middle_truncate_by(text, avail, |s| layout(s).size().x);
            galley = layout(&shown);
            truncated = true;
        }
        p.galley(
            egui::pos2(x, rect.center().y - galley.size().y / 2.0),
            galley,
            t.text_muted,
        );
        if let Some(n) = count {
            p.text(
                egui::pos2(rect.right() - 6.0, rect.center().y),
                Align2::RIGHT_CENTER,
                n.to_string(),
                style::font_meta(ui),
                t.text_muted,
            );
        }
    }
    if truncated {
        resp.on_hover_text(text)
    } else {
        resp
    }
}

/// A small status dot; nothing for idle connections.
pub fn status_dot(p: &egui::Painter, center: egui::Pos2, t: &Tokens, status: Status) {
    if let Some(c) = tokens::status_color(t, status) {
        p.circle_filled(center, size::STATUS_DOT / 2.0, c);
    }
}

/// Flat single-line input: `--bg-input`, no border, an optional leading
/// icon and an accent focus ring.
pub fn flat_input(
    ui: &mut Ui,
    t: &Tokens,
    text: &mut String,
    hint: &str,
    icon: Option<Icon>,
    id: &str,
) -> Response {
    let width = ui.available_width();
    let (outer, _) = ui.allocate_exact_size(egui::vec2(width, 26.0), Sense::hover());
    let pad_left = if icon.is_some() { 26.0 } else { 8.0 };
    let inner = egui::Rect::from_min_max(
        outer.min + egui::vec2(pad_left, 0.0),
        outer.max - egui::vec2(6.0, 0.0),
    );
    ui.painter()
        .rect_filled(outer, CornerRadius::same(radius::CONTROL), t.bg_input);
    if let Some(icon) = icon {
        let r = egui::Rect::from_center_size(
            egui::pos2(outer.left() + 14.0, outer.center().y),
            egui::vec2(14.0, 14.0),
        );
        icons::paint(ui.painter(), r, icon, t.text_muted);
    }
    let resp = ui.put(
        inner,
        egui::TextEdit::singleline(text)
            .id_salt(id)
            .frame(egui::Frame::NONE)
            .hint_text(RichText::new(hint).color(t.text_muted))
            .align(egui::Align2::LEFT_CENTER)
            .desired_width(inner.width()),
    );
    if resp.has_focus() {
        ui.painter().rect_stroke(
            outer,
            CornerRadius::same(radius::CONTROL),
            Stroke::new(1.0, t.accent),
            StrokeKind::Inside,
        );
    }
    resp
}

/// A quiet container: panel fill, subtle 1 px border, 6 px radius.
pub fn card<R>(ui: &mut Ui, t: &Tokens, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(t.bg_panel)
        .stroke(Stroke::new(1.0, t.border_subtle))
        .corner_radius(CornerRadius::same(radius::MENU))
        .inner_margin(egui::Margin::same(12))
        .show(ui, add)
        .inner
}

/// A dialog button: `fill` at rest, moving toward `hot` on hover, further
/// while pressed.
fn filled_button(ui: &mut Ui, text: RichText, fill: egui::Color32, hot: egui::Color32) -> Response {
    let id = ui.next_auto_id();
    let last = ui.ctx().read_response(id).filter(|_| ui.is_enabled());
    let k = icons::hover_fade(ui, id, last.as_ref().is_some_and(|r| r.hovered()));
    let down = last.is_some_and(|r| r.is_pointer_button_down_on());
    let fill = icons::lerp(fill, hot, if down { 1.0 } else { 0.55 * k });
    let r = ui.add(
        egui::Button::new(text)
            .fill(fill)
            .corner_radius(CornerRadius::same(radius::CONTROL))
            .min_size(egui::vec2(80.0, 26.0)),
    );
    if r.has_focus() {
        // Outside the button: the accent button is accent-coloured itself.
        ui.painter().rect_stroke(
            r.rect.expand(2.0),
            CornerRadius::same(radius::MENU),
            Stroke::new(1.0, super::motion::accent(ui.ctx())),
            StrokeKind::Inside,
        );
    }
    r
}

/// The one accent-filled button on a screen.
pub fn primary_button(ui: &mut Ui, t: &Tokens, text: &str) -> Response {
    let hot = icons::lerp(t.accent, t.text_primary, 0.25);
    filled_button(ui, RichText::new(text).color(t.on_accent), t.accent, hot)
}

/// Destructive action: error-coloured text on a quiet fill.
pub fn danger_button(ui: &mut Ui, t: &Tokens, text: &str) -> Response {
    let hot = icons::lerp(t.bg_hover, t.err, 0.25);
    filled_button(ui, RichText::new(text).color(t.err), t.bg_hover, hot)
}

pub fn secondary_button(ui: &mut Ui, text: &str) -> Response {
    let w = &ui.visuals().widgets;
    let (fill, hot) = (w.inactive.weak_bg_fill, w.active.weak_bg_fill);
    filled_button(ui, RichText::new(text), fill, hot)
}

/// Menu entry with a leading icon.
pub fn menu_item(ui: &mut Ui, icon: Icon, text: &str) -> Response {
    add_button(ui, egui::Button::new((icons::atom(icon), text)))
}

/// A button whose background fades in on hover, with the accent focus ring.
/// (egui's own buttons switch colour at once and show focus as pressed.)
pub fn add_button(ui: &mut Ui, b: egui::Button) -> Response {
    let id = ui.next_auto_id();
    let hot = ui.is_enabled() && ui.ctx().read_response(id).is_some_and(|r| r.hovered());
    let k = icons::hover_fade(ui, id, hot);
    let saved = ui.visuals().widgets.clone();
    let w = &mut ui.visuals_mut().widgets;
    // Menu entries have no background at rest: fade from transparent.
    w.hovered.weak_bg_fill = w.hovered.weak_bg_fill.gamma_multiply(0.35 + 0.65 * k);
    let r = ui.add(b);
    ui.visuals_mut().widgets = saved;
    super::motion::focus_ring(ui, r.rect, &r, super::motion::accent(ui.ctx()));
    r
}

/// [`add_button`] that may be disabled.
pub fn add_button_enabled(ui: &mut Ui, enabled: bool, b: egui::Button<'_>) -> Response {
    if enabled {
        add_button(ui, b)
    } else {
        ui.add_enabled(false, b)
    }
}

pub fn small_button<'a>(ui: &mut Ui, text: impl egui::IntoAtoms<'a>) -> Response {
    add_button(ui, egui::Button::new(text).small())
}

/// The surface of a dialog.
pub fn dialog_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin::same(16))
}

/// [`add_button`] with just a label (and icon).
pub fn button<'a>(ui: &mut Ui, text: impl egui::IntoAtoms<'a>) -> Response {
    add_button(ui, egui::Button::new(text))
}

/// Tiny theme swatch: background with foreground and a few ANSI colours.
pub fn theme_swatch(ui: &mut Ui, theme: &TerminalTheme, size: egui::Vec2) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_theme_swatch(ui.painter(), rect, theme);
    }
    resp
}

/// Paints a small preview of `theme` into `rect`.
pub fn paint_theme_swatch(p: &egui::Painter, rect: egui::Rect, theme: &TerminalTheme) {
    {
        p.rect_filled(rect, CornerRadius::same(2), theme.background.to_color32());
        let n = 6.0;
        let w = (rect.width() - 6.0) / n;
        for (i, idx) in [1usize, 2, 3, 4, 5, 6].iter().enumerate() {
            let x = rect.left() + 3.0 + i as f32 * w;
            let r = egui::Rect::from_min_size(
                egui::pos2(x, rect.bottom() - 5.0),
                egui::vec2(w - 1.0, 3.0),
            );
            p.rect_filled(r, 0.0, theme.ansi[*idx].to_color32());
        }
        p.rect_filled(
            egui::Rect::from_min_size(
                rect.min + egui::vec2(3.0, 3.0),
                egui::vec2(rect.width() * 0.5, 2.0),
            ),
            0.0,
            theme.foreground.to_color32(),
        );
        p.rect_stroke(
            rect,
            CornerRadius::same(2),
            egui::Stroke::new(1.0, theme.foreground.to_color32().gamma_multiply(0.25)),
            StrokeKind::Inside,
        );
    }
}

/// Two-column key/value row inside a `Grid`.
pub fn kv(ui: &mut Ui, t: &Tokens, key: &str, value: impl Into<String>) {
    ui.label(RichText::new(key).color(t.text_secondary));
    let v: String = value.into();
    if v.is_empty() {
        ui.label(RichText::new("—").color(t.text_muted));
    } else {
        ui.add(egui::Label::new(v).truncate());
    }
    ui.end_row();
}

/// `text` shortened in the middle ("/home/user/…/file.txt") to fit `width`
/// in `font`; unchanged when it fits.
pub fn middle_truncate(ui: &Ui, text: &str, font: &egui::FontId, width: f32) -> String {
    middle_truncate_by(text, width, |s| {
        ui.fonts_mut(|f| {
            f.layout_no_wrap(s.to_string(), font.clone(), egui::Color32::WHITE)
                .size()
                .x
        })
    })
}

/// [`middle_truncate`] with any way of measuring text.
pub fn middle_truncate_by(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> String {
    if measure(text) <= width {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    // Keep a little more of the end (the file name) than of the start.
    let (mut lo, mut hi) = (0usize, chars.len());
    let fits = |keep: usize| {
        let tail = (keep * 3).div_ceil(5);
        let head = keep - tail;
        let s: String = chars[..head]
            .iter()
            .chain(['…'].iter())
            .chain(chars[chars.len() - tail..].iter())
            .collect();
        (measure(&s) <= width, s)
    };
    let mut best = "…".to_string();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let (ok, s) = fits(mid);
        if ok {
            best = s;
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    best
}

//! Small reusable widgets shared by several views.

use super::style::Chrome;
use crate::core::session::Protocol;
use crate::themes::palette::TerminalTheme;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Response, RichText, Sense, Stroke, StrokeKind, Ui,
};

pub fn protocol_color(p: Protocol) -> Color32 {
    match p {
        Protocol::Ssh => Color32::from_rgb(0x3d, 0xc9, 0xa8),
        Protocol::Sftp => Color32::from_rgb(0x5e, 0xa8, 0xff),
        Protocol::Ftp => Color32::from_rgb(0xf0, 0x8c, 0x3c),
        Protocol::FtpsExplicit | Protocol::FtpsImplicit => Color32::from_rgb(0x9c, 0xc8, 0x4c),
        Protocol::LocalShell => Color32::from_rgb(0xa0, 0xa8, 0xb8),
    }
}

/// The NexTerm mark: a rounded tile with a `>_` prompt.
pub fn logo(ui: &mut Ui, size: f32, chrome: &Chrome) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let r = CornerRadius::same((size * 0.24) as u8);
        p.rect_filled(rect, r, chrome.accent);
        let inner = rect.shrink(size * 0.06);
        p.rect_filled(
            egui::Rect::from_min_max(inner.center_top(), inner.right_bottom()),
            r,
            chrome.accent.gamma_multiply(0.85),
        );
        p.text(
            rect.center() + egui::vec2(0.0, -size * 0.02),
            Align2::CENTER_CENTER,
            ">_",
            FontId::monospace(size * 0.48),
            chrome.on_accent,
        );
    }
    resp
}

/// A small coloured pill with the protocol's short name.
pub fn protocol_badge(ui: &mut Ui, p: Protocol) -> Response {
    let color = protocol_color(p);
    let font = FontId::proportional(10.5);
    let galley = ui
        .painter()
        .layout_no_wrap(p.short().to_string(), font, color);
    let size = galley.size() + egui::vec2(12.0, 4.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect(
            rect,
            CornerRadius::same(4),
            color.gamma_multiply(0.15),
            Stroke::new(1.0, color.gamma_multiply(0.6)),
            StrokeKind::Inside,
        );
        p.galley(rect.center() - galley.size() / 2.0, galley, color);
    }
    resp
}

/// Uppercase, dim section label.
pub fn section_label(ui: &mut Ui, text: &str, chrome: &Chrome) -> Response {
    ui.label(
        RichText::new(text.to_uppercase())
            .size(10.5)
            .strong()
            .color(chrome.text_dim),
    )
}

/// A framed card container.
pub fn card<R>(ui: &mut Ui, chrome: &Chrome, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(chrome.card_bg)
        .stroke(Stroke::new(1.0, chrome.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(14))
        .show(ui, add)
        .inner
}

/// Accent-filled primary button.
pub fn primary_button(ui: &mut Ui, chrome: &Chrome, text: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(chrome.on_accent).strong())
            .fill(chrome.accent)
            .corner_radius(CornerRadius::same(6))
            .min_size(egui::vec2(84.0, 28.0)),
    )
}

/// Red button for destructive actions.
pub fn danger_button(ui: &mut Ui, chrome: &Chrome, text: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(Color32::WHITE).strong())
            .fill(chrome.danger)
            .corner_radius(CornerRadius::same(6))
            .min_size(egui::vec2(84.0, 28.0)),
    )
}

pub fn secondary_button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(text).min_size(egui::vec2(84.0, 28.0)))
}

/// Large clickable card with icon, title and subtitle (welcome page).
pub fn action_card(
    ui: &mut Ui,
    chrome: &Chrome,
    icon: &str,
    title: &str,
    subtitle: &str,
    width: f32,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 86.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let hovered = resp.hovered();
        p.rect(
            rect,
            CornerRadius::same(10),
            if hovered {
                chrome.hover_bg
            } else {
                chrome.card_bg
            },
            Stroke::new(
                1.0,
                if hovered {
                    chrome.accent
                } else {
                    chrome.border
                },
            ),
            StrokeKind::Inside,
        );
        let left = rect.left() + 16.0;
        p.text(
            egui::pos2(left, rect.top() + 14.0),
            Align2::LEFT_TOP,
            icon,
            FontId::proportional(20.0),
            chrome.accent,
        );
        p.text(
            egui::pos2(left, rect.top() + 42.0),
            Align2::LEFT_TOP,
            title,
            FontId::proportional(14.0),
            chrome.text,
        );
        p.text(
            egui::pos2(left, rect.top() + 62.0),
            Align2::LEFT_TOP,
            subtitle,
            FontId::proportional(11.5),
            chrome.text_dim,
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Tiny theme swatch: background with foreground and a few ANSI colours.
pub fn theme_swatch(ui: &mut Ui, theme: &TerminalTheme, size: egui::Vec2) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(3), theme.background.to_color32());
        let n = 4.0;
        let w = (rect.width() - 6.0) / n;
        for (i, idx) in [1usize, 2, 4, 5].iter().enumerate() {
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
            CornerRadius::same(3),
            Stroke::new(1.0, Color32::from_gray(128).gamma_multiply(0.4)),
            StrokeKind::Inside,
        );
    }
    resp
}

/// Two-column key/value row inside a `Grid`.
pub fn kv(ui: &mut Ui, chrome: &Chrome, key: &str, value: impl Into<String>) {
    ui.label(RichText::new(key).color(chrome.text_dim));
    let v: String = value.into();
    if v.is_empty() {
        ui.label(RichText::new("—").color(chrome.text_dim));
    } else {
        ui.add(egui::Label::new(v).truncate());
    }
    ui.end_row();
}

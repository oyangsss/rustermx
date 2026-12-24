//! egui style built from the design tokens.
//!
//! [`Tokens`] are derived from the appearance settings and the active
//! terminal theme every frame (cheap), and pushed into egui only when they
//! change, so steady-state frames do no style work.

use super::tokens::{motion, radius, text, Tokens};
use crate::core::settings::AppearanceSettings;
use eframe::egui::{
    self, epaint::Shadow, style::ScrollStyle, Color32, CornerRadius, FontFamily, FontId, Stroke,
    TextStyle, Visuals,
};

/// Everything that influences the egui style; used to skip redundant work.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StyleKey {
    tokens: Tokens,
    font_size: f32,
    scale: f32,
    compact_mono: bool,
    reduce_motion: bool,
}

/// The user's setting, or the system's.
fn reduce_motion(appearance: &AppearanceSettings) -> bool {
    let by_system = !appearance.animate_anyway && crate::utils::system_motion::reduced();
    appearance.reduce_motion || by_system
}

pub fn style_key(tokens: Tokens, appearance: &AppearanceSettings) -> StyleKey {
    StyleKey {
        tokens,
        font_size: appearance.ui_font_size,
        scale: appearance.ui_scale,
        compact_mono: appearance.compact_mono_ui,
        reduce_motion: reduce_motion(appearance),
    }
}

pub fn apply(ctx: &egui::Context, t: &Tokens, appearance: &AppearanceSettings) {
    let t = *t;
    let base = appearance.ui_font_size;
    let reduce_motion = reduce_motion(appearance);
    super::fonts::set_compact_mono(ctx, appearance.compact_mono_ui);
    ctx.set_theme(if t.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    ctx.all_styles_mut(move |style| {
        let mut v = if t.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        v.override_text_color = Some(t.text_primary);
        v.weak_text_color = Some(t.text_secondary);
        v.panel_fill = t.bg_app;
        v.window_fill = t.bg_elevated;
        v.extreme_bg_color = t.bg_input;
        v.text_edit_bg_color = Some(t.bg_input);
        v.faint_bg_color = t.bg_hover;
        v.window_stroke = Stroke::new(1.0, t.border_subtle);
        v.hyperlink_color = t.text_primary;
        // Neutral selection; the accent is kept for the focus ring, the
        // active tab and one primary button.
        v.selection.bg_fill = t.bg_selected;
        v.selection.stroke = Stroke::new(1.0, t.text_primary);
        v.window_corner_radius = CornerRadius::same(radius::MENU);
        v.menu_corner_radius = CornerRadius::same(radius::MENU);
        // Floating menus get a subtle shadow; nothing else has one.
        let shadow = Shadow {
            offset: [0, 4],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(if t.dark { 70 } else { 28 }),
        };
        v.popup_shadow = shadow;
        v.window_shadow = shadow;
        v.warn_fg_color = t.warn;
        v.error_fg_color = t.err;
        v.indent_has_left_vline = false;
        v.collapsing_header_frame = false;
        v.button_frame = true;

        let r = CornerRadius::same(radius::CONTROL);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = t.bg_panel;
        w.noninteractive.weak_bg_fill = t.bg_panel;
        w.noninteractive.bg_stroke = Stroke::new(1.0, t.border_subtle);
        w.noninteractive.fg_stroke = Stroke::new(1.0, t.text_primary);
        w.noninteractive.corner_radius = r;

        // Flat controls: a quiet fill, no border.
        w.inactive.bg_fill = t.bg_control;
        w.inactive.weak_bg_fill = t.bg_hover;
        w.inactive.bg_stroke = Stroke::NONE;
        w.inactive.fg_stroke = Stroke::new(1.0, t.text_primary);
        w.inactive.corner_radius = r;

        w.hovered.bg_fill = t.control_hover();
        w.hovered.weak_bg_fill = t.bg_selected;
        w.hovered.bg_stroke = Stroke::NONE;
        w.hovered.fg_stroke = Stroke::new(1.5, t.text_primary);
        w.hovered.corner_radius = r;
        w.hovered.expansion = 0.0;

        w.active.bg_fill = t.control_hover();
        w.active.weak_bg_fill = t.pressed();
        w.active.bg_stroke = Stroke::NONE;
        w.active.fg_stroke = Stroke::new(1.5, t.text_primary);
        w.active.corner_radius = r;
        w.active.expansion = 0.0;

        w.open.bg_fill = t.bg_hover;
        w.open.weak_bg_fill = t.bg_hover;
        w.open.bg_stroke = Stroke::NONE;
        w.open.fg_stroke = Stroke::new(1.0, t.text_primary);
        w.open.corner_radius = r;

        style.visuals = v;
        style.animation_time = if reduce_motion { 0.0 } else { motion::BASE };
        style.interaction.tooltip_delay = 0.5;
        style.spacing.item_spacing = egui::vec2(8.0, 4.0);
        style.spacing.button_padding = egui::vec2(8.0, 3.0);
        style.spacing.interact_size.y = 24.0;
        style.spacing.window_margin = egui::Margin::same(12);
        style.spacing.menu_margin = egui::Margin::same(4);
        style.spacing.icon_width = 14.0;
        style.spacing.icon_width_inner = 8.0;
        let mut scroll = ScrollStyle::floating();
        scroll.bar_width = super::tokens::size::SCROLLBAR;
        scroll.floating_width = 2.0;
        style.spacing.scroll = scroll;
        style.text_styles = [
            (
                TextStyle::Heading,
                FontId::new(
                    base + text::TITLE_DELTA,
                    FontFamily::Name(super::fonts::UI_MEDIUM_FAMILY.into()),
                ),
            ),
            (TextStyle::Body, FontId::new(base, FontFamily::Proportional)),
            (
                TextStyle::Button,
                FontId::new(base, FontFamily::Proportional),
            ),
            (
                TextStyle::Small,
                FontId::new(base + text::META_DELTA, FontFamily::Proportional),
            ),
            (
                TextStyle::Monospace,
                FontId::new(base + text::DATA_DELTA, FontFamily::Monospace),
            ),
        ]
        .into();
    });
    super::motion::set_accent(ctx, t.accent);
    ctx.set_zoom_factor(appearance.ui_scale);
}

/// The three UI text sizes as fonts, for code that paints text itself.
pub fn font_body(ui: &egui::Ui) -> FontId {
    font_body_of(ui.style())
}
pub fn font_body_of(style: &egui::Style) -> FontId {
    TextStyle::Body.resolve(style)
}
pub fn font_meta(ui: &egui::Ui) -> FontId {
    TextStyle::Small.resolve(ui.style())
}
pub fn font_title(ui: &egui::Ui) -> FontId {
    TextStyle::Heading.resolve(ui.style())
}
/// Technical data (hosts, paths, sizes, ports): the mono face at 12 px.
pub fn font_data(ui: &egui::Ui) -> FontId {
    TextStyle::Monospace.resolve(ui.style())
}
/// Body size in the medium weight (active tab, emphasised labels).
pub fn font_medium(ui: &egui::Ui) -> FontId {
    super::fonts::ui_medium(font_body(ui).size)
}

/// Restyles `ui` (not the popups it opens, which use the context style) for
/// chrome drawn on the terminal background: text, hover and pressed colours
/// from `t`, usually [`Tokens::on_editor`].
pub fn on_surface(ui: &mut egui::Ui, t: &Tokens) {
    let v = ui.visuals_mut();
    v.override_text_color = Some(t.text_primary);
    v.weak_text_color = Some(t.text_secondary);
    v.selection.bg_fill = t.bg_selected;
    v.selection.stroke = Stroke::new(1.0, t.text_primary);
    let w = &mut v.widgets;
    w.noninteractive.fg_stroke = Stroke::new(1.0, t.text_primary);
    w.inactive.fg_stroke = Stroke::new(1.0, t.text_primary);
    w.inactive.weak_bg_fill = t.bg_hover;
    w.inactive.bg_fill = t.bg_control;
    for s in [&mut w.hovered, &mut w.active, &mut w.open] {
        s.fg_stroke = Stroke::new(s.fg_stroke.width, t.text_primary);
    }
    w.hovered.bg_fill = t.control_hover();
    w.hovered.weak_bg_fill = t.bg_hover;
    w.active.bg_fill = t.control_hover();
    w.active.weak_bg_fill = t.bg_selected;
    w.open.bg_fill = t.bg_hover;
    w.open.weak_bg_fill = t.bg_hover;
}

//! Application chrome colours and egui style.
//!
//! [`Chrome`] is derived from the appearance settings (dark / light / match
//! the active terminal theme) and applied to egui only when it changes, so
//! steady-state frames do no style work.

use crate::core::settings::{AppearanceSettings, UiMode};
use crate::themes::palette::{Rgb, TerminalTheme};
use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Visuals};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chrome {
    pub dark: bool,
    pub app_bg: Color32,
    pub sidebar_bg: Color32,
    pub toolbar_bg: Color32,
    pub status_bg: Color32,
    pub tab_bar_bg: Color32,
    pub tab_active_bg: Color32,
    pub card_bg: Color32,
    pub input_bg: Color32,
    pub hover_bg: Color32,
    pub selection: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
}

impl Chrome {
    pub fn build(appearance: &AppearanceSettings, terminal: &TerminalTheme) -> Self {
        match appearance.mode {
            UiMode::Dark => derive(
                Rgb::from_hex(0x14171e),
                Rgb::from_hex(0xd6dbe4),
                appearance.accent,
                true,
            ),
            UiMode::Light => derive(
                Rgb::from_hex(0xf6f7f9),
                Rgb::from_hex(0x1f2430),
                appearance.accent,
                false,
            ),
            UiMode::MatchTerminal => derive(
                terminal.background,
                terminal.foreground,
                terminal.ansi[4],
                terminal.is_dark(),
            ),
        }
    }
}

fn derive(bg: Rgb, fg: Rgb, accent: Rgb, dark: bool) -> Chrome {
    let c = Rgb::to_color32;
    let (sidebar, toolbar, tab_active, card, input, hover, border) = if dark {
        (
            bg.mix(Rgb::BLACK, 0.22),
            bg.mix(Rgb::WHITE, 0.025),
            bg,
            bg.mix(Rgb::WHITE, 0.05),
            bg.mix(Rgb::BLACK, 0.3),
            bg.mix(Rgb::WHITE, 0.09),
            bg.mix(Rgb::WHITE, 0.13),
        )
    } else {
        (
            bg.mix(Rgb::BLACK, 0.035),
            bg.mix(Rgb::WHITE, 0.5),
            bg.mix(Rgb::WHITE, 0.7),
            bg.mix(Rgb::WHITE, 0.75),
            Rgb::WHITE,
            bg.mix(Rgb::BLACK, 0.07),
            bg.mix(Rgb::BLACK, 0.14),
        )
    };
    let on_accent = if accent.luminance() > 0.62 {
        Rgb::from_hex(0x101318)
    } else {
        Rgb::WHITE
    };
    Chrome {
        dark,
        app_bg: c(bg),
        sidebar_bg: c(sidebar),
        toolbar_bg: c(toolbar),
        status_bg: c(sidebar),
        tab_bar_bg: c(sidebar),
        tab_active_bg: c(tab_active),
        card_bg: c(card),
        input_bg: c(input),
        hover_bg: c(hover),
        selection: c(bg.mix(accent, if dark { 0.32 } else { 0.22 })),
        border: c(border),
        text: c(fg),
        text_dim: c(fg.mix(bg, 0.42)),
        accent: c(accent),
        on_accent: c(on_accent),
        success: c(Rgb::from_hex(if dark { 0x4cc38a } else { 0x1f8a4c })),
        warning: c(Rgb::from_hex(if dark { 0xe5b450 } else { 0xa86b00 })),
        danger: c(Rgb::from_hex(if dark { 0xf0646e } else { 0xc62f3a })),
    }
}

/// Everything that influences the egui style; used to skip redundant work.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StyleKey {
    chrome: Chrome,
    font_size: f32,
    scale: f32,
}

pub fn style_key(chrome: Chrome, appearance: &AppearanceSettings) -> StyleKey {
    StyleKey {
        chrome,
        font_size: appearance.ui_font_size,
        scale: appearance.ui_scale,
    }
}

pub fn apply(ctx: &egui::Context, chrome: &Chrome, appearance: &AppearanceSettings) {
    let ch = *chrome;
    let base = appearance.ui_font_size;
    ctx.set_theme(if ch.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    ctx.all_styles_mut(move |style| {
        let mut v = if ch.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        v.override_text_color = Some(ch.text);
        v.weak_text_color = Some(ch.text_dim);
        v.panel_fill = ch.app_bg;
        v.window_fill = ch.card_bg;
        v.extreme_bg_color = ch.input_bg;
        v.text_edit_bg_color = Some(ch.input_bg);
        v.faint_bg_color = ch.hover_bg;
        v.window_stroke = Stroke::new(1.0, ch.border);
        v.hyperlink_color = ch.accent;
        v.selection.bg_fill = ch.selection;
        v.selection.stroke = Stroke::new(1.0, ch.text);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        v.warn_fg_color = ch.warning;
        v.error_fg_color = ch.danger;

        let r = CornerRadius::same(5);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = ch.card_bg;
        w.noninteractive.weak_bg_fill = ch.card_bg;
        w.noninteractive.bg_stroke = Stroke::new(1.0, ch.border);
        w.noninteractive.fg_stroke = Stroke::new(1.0, ch.text);
        w.noninteractive.corner_radius = r;

        w.inactive.bg_fill = ch.input_bg;
        w.inactive.weak_bg_fill = ch.hover_bg;
        w.inactive.bg_stroke = Stroke::new(1.0, ch.border);
        w.inactive.fg_stroke = Stroke::new(1.0, ch.text);
        w.inactive.corner_radius = r;

        w.hovered.bg_fill = ch.hover_bg;
        w.hovered.weak_bg_fill = ch.selection;
        w.hovered.bg_stroke = Stroke::new(1.0, ch.accent);
        w.hovered.fg_stroke = Stroke::new(1.5, ch.text);
        w.hovered.corner_radius = r;

        w.active.bg_fill = ch.accent;
        w.active.weak_bg_fill = ch.accent;
        w.active.bg_stroke = Stroke::new(1.0, ch.accent);
        w.active.fg_stroke = Stroke::new(1.5, ch.on_accent);
        w.active.corner_radius = r;

        w.open.bg_fill = ch.hover_bg;
        w.open.weak_bg_fill = ch.hover_bg;
        w.open.bg_stroke = Stroke::new(1.0, ch.border);
        w.open.fg_stroke = Stroke::new(1.0, ch.text);
        w.open.corner_radius = r;

        style.visuals = v;
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 4.0);
        style.spacing.interact_size.y = 24.0;
        style.spacing.window_margin = egui::Margin::same(16);
        style.spacing.menu_margin = egui::Margin::same(6);
        style.text_styles = [
            (
                TextStyle::Heading,
                FontId::new(base + 7.0, FontFamily::Proportional),
            ),
            (TextStyle::Body, FontId::new(base, FontFamily::Proportional)),
            (
                TextStyle::Button,
                FontId::new(base, FontFamily::Proportional),
            ),
            (
                TextStyle::Small,
                FontId::new(base - 2.5, FontFamily::Proportional),
            ),
            (
                TextStyle::Monospace,
                FontId::new(base, FontFamily::Monospace),
            ),
        ]
        .into();
    });
    ctx.set_zoom_factor(appearance.ui_scale);
}

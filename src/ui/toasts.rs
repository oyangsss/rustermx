//! Transient notifications in the bottom-right corner, above the status bar.
//!
//! Every notification of the application goes through here, so they look and
//! behave the same: information, success and warnings disappear after five
//! seconds (not while the pointer is on them); errors stay until closed. A
//! toast may carry actions, such as "Show in folder" after a download.

use super::icons::{self, Icon};
use super::motion;
use super::tokens::{
    motion::{FAST, SLOW},
    Tokens,
};
use crate::core::event::Level;
use eframe::egui::{self, Align2, CornerRadius, Id, Order, RichText, Stroke};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const MAX_TOASTS: usize = 5;
const LIFETIME: Duration = Duration::from_secs(5);

/// A button on a toast.
#[derive(Debug, Clone, PartialEq)]
pub enum ToastAction {
    ShowInFolder(PathBuf),
    Open(PathBuf),
    /// Go to this tab (done by the app).
    ShowTab(u64),
}

impl ToastAction {
    fn label(&self) -> &'static str {
        match self {
            ToastAction::ShowInFolder(_) => "Show in folder",
            ToastAction::Open(_) => "Open",
            ToastAction::ShowTab(_) => "Show",
        }
    }

    /// Runs the action; an error message when it could not be done.
    pub fn run(&self) -> Result<(), String> {
        let r = match self {
            ToastAction::ShowInFolder(p) => crate::utils::reveal::show_in_folder(p),
            ToastAction::Open(p) => crate::utils::reveal::open(p),
            ToastAction::ShowTab(_) => Ok(()),
        };
        r.map_err(|e| format!("Could not open the file manager: {e}"))
    }
}

/// The area the toasts are drawn in (they animate themselves).
pub fn area_id() -> Id {
    Id::unique("rustermx_toasts")
}

struct Toast {
    id: u64,
    level: Level,
    text: String,
    /// Shown below the text in the monospace font (a path), middle-truncated.
    detail: Option<String>,
    actions: Vec<ToastAction>,
    /// When it appeared (for the slide-in).
    born: Instant,
    shown: Instant,
    /// Dismissed: fading out since then.
    leaving: Option<Instant>,
}

impl Toast {
    fn expired(&self) -> bool {
        self.level != Level::Error && self.shown.elapsed() >= LIFETIME
    }

    /// 0 (gone) to 1 (fully shown) while leaving.
    fn remaining(&self, fade: f32) -> f32 {
        match self.leaving {
            Some(t) if fade > 0.0 => 1.0 - motion::ease_in(t.elapsed().as_secs_f32() / fade),
            Some(_) => 0.0,
            None => 1.0,
        }
    }
}

#[derive(Default)]
pub struct Toasts {
    items: VecDeque<Toast>,
    next_id: u64,
}

impl Toasts {
    pub fn push(&mut self, level: Level, text: impl Into<String>) {
        self.push_with(level, text, None, Vec::new());
    }

    /// A toast with a detail line (shown monospace, e.g. a path) and buttons.
    pub fn push_with(
        &mut self,
        level: Level,
        text: impl Into<String>,
        detail: Option<String>,
        actions: Vec<ToastAction>,
    ) {
        let text = text.into();
        match level {
            Level::Error => tracing::error!("{text}"),
            Level::Warning => tracing::warn!("{text}"),
            _ => tracing::info!("{text}"),
        }
        self.next_id += 1;
        self.items.push_back(Toast {
            id: self.next_id,
            level,
            text,
            detail,
            actions,
            born: Instant::now(),
            shown: Instant::now(),
            leaving: None,
        });
        while self.items.len() > MAX_TOASTS {
            // Drop the oldest, errors last.
            let i = self
                .items
                .iter()
                .position(|t| t.level != Level::Error)
                .unwrap_or(0);
            self.items.remove(i);
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Draws the toasts; returns the actions clicked this frame.
    pub fn show(&mut self, ctx: &egui::Context, chrome: &Tokens) -> Vec<ToastAction> {
        let fade = motion::time(ctx, FAST);
        let slide = motion::time(ctx, SLOW);
        for t in &mut self.items {
            if t.leaving.is_none() && t.expired() {
                t.leaving = Some(Instant::now());
            }
        }
        self.items.retain(|t| t.remaining(fade) > 0.0);
        let moving = self
            .items
            .iter()
            .any(|t| t.leaving.is_some() || t.born.elapsed().as_secs_f32() < slide);
        if moving {
            ctx.request_repaint();
        }
        let mut clicked = Vec::new();
        if self.items.is_empty() {
            return clicked;
        }
        let mut dismiss = None;
        let mut hovered = None;
        egui::Area::new(area_id())
            .anchor(Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -36.0))
            .order(Order::Foreground)
            .show(ctx, |ui| {
                ui.set_width(360.0);
                for t in &self.items {
                    let (color, icon) = match t.level {
                        Level::Info => (chrome.text_secondary, Icon::Info),
                        Level::Success => (chrome.ok, Icon::Check),
                        Level::Warning => (chrome.warn, Icon::Alert),
                        Level::Error => (chrome.err, Icon::Alert),
                    };
                    let k = if slide > 0.0 {
                        motion::ease_out(t.born.elapsed().as_secs_f32() / slide)
                    } else {
                        1.0
                    };
                    let layer = ui.layer_id();
                    let start = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx());
                    ui.set_opacity(k * t.remaining(fade));
                    let frame = egui::Frame::NONE
                        .fill(chrome.bg_elevated)
                        .stroke(Stroke::new(1.0, chrome.border_subtle))
                        .corner_radius(CornerRadius::same(super::tokens::radius::MENU))
                        .shadow(ui.visuals().popup_shadow)
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(336.0);
                            ui.horizontal_top(|ui| {
                                icons::show(ui, icon, color);
                                ui.vertical(|ui| {
                                    ui.set_width(286.0);
                                    ui.add(egui::Label::new(&t.text).wrap());
                                    if let Some(d) = &t.detail {
                                        let font = super::style::font_data(ui);
                                        let shown =
                                            super::widgets::middle_truncate(ui, d, &font, 286.0);
                                        ui.add(egui::Label::new(
                                            RichText::new(shown)
                                                .font(font)
                                                .color(chrome.text_muted),
                                        ))
                                        .on_hover_text(d);
                                    }
                                    if !t.actions.is_empty() {
                                        ui.add_space(2.0);
                                        ui.horizontal(|ui| {
                                            for a in &t.actions {
                                                if super::widgets::small_button(ui, a.label())
                                                    .clicked()
                                                {
                                                    clicked.push(a.clone());
                                                }
                                            }
                                        });
                                    }
                                });
                                if icons::icon_button(ui, chrome, Icon::Close, "Dismiss").clicked()
                                {
                                    dismiss = Some(t.id);
                                }
                            });
                        });
                    if k < 1.0 {
                        let off = egui::emath::TSTransform::from_translation(egui::vec2(
                            24.0 * (1.0 - k),
                            0.0,
                        ));
                        ui.ctx().graphics_mut(|g| {
                            let l = g.entry(layer);
                            let end = l.next_idx();
                            l.transform_range(start, end, off);
                        });
                    }
                    if frame.response.contains_pointer() {
                        hovered = Some(t.id);
                    }
                    ui.add_space(6.0);
                }
            });
        // Reading a toast keeps it: the timer restarts when the pointer leaves.
        if let Some(id) = hovered {
            if let Some(t) = self.items.iter_mut().find(|t| t.id == id) {
                t.shown = Instant::now();
            }
        }
        if let Some(id) = dismiss {
            if let Some(t) = self.items.iter_mut().find(|t| t.id == id) {
                t.leaving = Some(Instant::now());
                ctx.request_repaint();
            }
        }
        // Wake up again when the next toast expires (no busy repainting).
        if let Some(left) = self
            .items
            .iter()
            .filter(|t| t.level != Level::Error)
            .map(|t| LIFETIME.saturating_sub(t.shown.elapsed()))
            .min()
        {
            ctx.request_repaint_after(left + Duration::from_millis(20));
        }
        clicked
    }
}

//! Transient notifications in the bottom-right corner.

use super::style::Chrome;
use crate::core::event::Level;
use eframe::egui::{self, Align2, CornerRadius, Id, Order, RichText, Stroke};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const MAX_TOASTS: usize = 5;
const LIFETIME: Duration = Duration::from_secs(5);

/// Errors stay twice as long as other notifications.
fn lifetime(level: Level) -> Duration {
    if level == Level::Error {
        LIFETIME * 2
    } else {
        LIFETIME
    }
}

struct Toast {
    level: Level,
    text: String,
    created: Instant,
}

#[derive(Default)]
pub struct Toasts {
    items: VecDeque<Toast>,
}

impl Toasts {
    pub fn push(&mut self, level: Level, text: impl Into<String>) {
        let text = text.into();
        match level {
            Level::Error => tracing::error!("{text}"),
            Level::Warning => tracing::warn!("{text}"),
            _ => tracing::info!("{text}"),
        }
        self.items.push_back(Toast {
            level,
            text,
            created: Instant::now(),
        });
        while self.items.len() > MAX_TOASTS {
            self.items.pop_front();
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, chrome: &Chrome) {
        self.items
            .retain(|t| t.created.elapsed() < lifetime(t.level));
        if self.items.is_empty() {
            return;
        }
        let mut dismiss = None;
        egui::Area::new(Id::unique("nexterm_toasts"))
            .anchor(Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -36.0))
            .order(Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                for (i, t) in self.items.iter().enumerate() {
                    let (color, icon) = match t.level {
                        Level::Info => (chrome.accent, "ℹ"),
                        Level::Success => (chrome.success, "✔"),
                        Level::Warning => (chrome.warning, "⚠"),
                        Level::Error => (chrome.danger, "✖"),
                    };
                    let resp = egui::Frame::NONE
                        .fill(chrome.card_bg)
                        .stroke(Stroke::new(1.0, color.gamma_multiply(0.7)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(icon).color(color).strong());
                                ui.add(egui::Label::new(&t.text).wrap());
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if resp.clicked() {
                        dismiss = Some(i);
                    }
                    ui.add_space(6.0);
                }
            });
        if let Some(i) = dismiss {
            self.items.remove(i);
        }
        // Wake up again when the next toast expires (no busy repainting).
        if let Some(left) = self
            .items
            .iter()
            .map(|t| lifetime(t.level).saturating_sub(t.created.elapsed()))
            .min()
        {
            ctx.request_repaint_after(left + Duration::from_millis(20));
        }
    }
}

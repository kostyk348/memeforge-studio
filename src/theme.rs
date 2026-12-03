//! Визуальная тема: тёмная, контрастная, с золотым акцентом. Все размеры и цвета — здесь,
//! чтобы интерфейс не расползался по литералам в экранах.

use eframe::egui::{self, Color32, Stroke};

pub const BG: Color32 = Color32::from_rgb(10, 12, 16);
pub const PANEL: Color32 = Color32::from_rgb(16, 19, 25);
pub const CARD: Color32 = Color32::from_rgb(21, 25, 33);
pub const CARD_HI: Color32 = Color32::from_rgb(27, 32, 42);
pub const BORDER: Color32 = Color32::from_rgb(36, 42, 54);
pub const TEXT: Color32 = Color32::from_rgb(232, 235, 242);
pub const MUTED: Color32 = Color32::from_rgb(138, 147, 167);
pub const GOLD: Color32 = Color32::from_rgb(212, 175, 55);
pub const TEAL: Color32 = Color32::from_rgb(79, 209, 197);
pub const RED: Color32 = Color32::from_rgb(224, 108, 117);
pub const GREEN: Color32 = Color32::from_rgb(120, 200, 150);

pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(10.0, 10.0);
    style.spacing.button_padding = egui::vec2(14.0, 9.0);
    style.spacing.menu_margin = egui::Margin::same(8);
    style.visuals = egui::Visuals::dark();
    let v = &mut style.visuals;
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(12, 15, 20);
    v.faint_bg_color = Color32::from_rgb(18, 22, 29);
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(212, 175, 55, 60);
    v.selection.stroke = Stroke::new(1.0, GOLD);
    v.hyperlink_color = TEAL;
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, MUTED);
    v.widgets.inactive.bg_fill = CARD;
    v.widgets.inactive.weak_bg_fill = CARD;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.hovered.bg_fill = CARD_HI;
    v.widgets.hovered.weak_bg_fill = CARD_HI;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, GOLD.gamma_multiply(0.55));
    v.widgets.hovered.fg_stroke = Stroke::new(1.5, TEXT);
    v.widgets.active.bg_fill = Color32::from_rgb(34, 40, 52);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(34, 40, 52);
    v.widgets.active.bg_stroke = Stroke::new(1.0, GOLD);
    v.widgets.active.fg_stroke = Stroke::new(1.5, TEXT);
    v.window_corner_radius = 12.into();
    v.menu_corner_radius = 10.into();
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = 8.into();
    }
    ctx.set_style(style);
}

/// Карточка контента: тонкая рамка, мягкая заливка, воздух внутри.
pub fn card() -> egui::Frame {
    egui::Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(16, 14))
}

pub fn card_hi() -> egui::Frame {
    egui::Frame::none()
        .fill(CARD_HI)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(16, 14))
}

pub fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(26.0).strong().color(TEXT));
}

pub fn overline(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text.to_uppercase())
            .size(10.5)
            .color(MUTED)
            .extra_letter_spacing(1.4),
    );
}

pub fn badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::none()
        .fill(Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 26))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.5)))
        .rounding(999.0)
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(11.5).strong().color(color));
        });
}

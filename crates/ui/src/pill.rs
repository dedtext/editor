//! Boxes tinted behind a few words.

use crate::theme;
use egui::{Color32, Galley, Rect, Ui};
use std::sync::Arc;

/// Paints `galley` in `color` centered on the box `pill`.
pub(crate) fn pill(ui: &Ui, pill: Rect, galley: Arc<Galley>, color: Color32) {
    ui.painter().rect_filled(pill, theme(ui).radius, color.gamma_multiply(0.15));
    let text = egui::Align2::CENTER_CENTER.anchor_size(pill.center(), galley.size());
    ui.painter().galley(text.min, galley, color);
}

/// Paints a server's hint `galley` centered on the box `pill` in the look that its decorations choose.
///
/// A hint within a selection is a dashed outline on `shade`, the selection's color, where a fill would look like a hole.
pub(crate) fn inlay(
    ui: &Ui,
    painter: &egui::Painter,
    pill: Rect,
    galley: Arc<Galley>,
    shade: Option<Color32>,
) {
    let t = theme(ui);
    let text = egui::Align2::CENTER_CENTER.anchor_size(pill.center(), galley.size()).min;
    match shade {
        Some(shade) => {
            let (line, words) = t.selected_hint(shade);
            dashed(painter, pill, t.radius, line);
            painter.galley_with_override_text_color(text, galley, words);
        }
        None => {
            let ink = t.hint(crate::decorations(ui.ctx()).typehints);
            painter.rect_filled(pill, t.radius, ink.fill);
            painter.galley(text, galley, ink.words);
        }
    }
}

/// Paints a dashed line of `color` just inside the edge of `rect`.
fn dashed(painter: &egui::Painter, rect: Rect, radius: u8, color: Color32) {
    use egui::emath::GuiRounding as _;
    let edge = rect.round_to_pixels(painter.pixels_per_point()).shrink(0.5);
    let mut path = Vec::new();
    let corners = f32::from(radius) - 0.5;
    egui::epaint::tessellator::path::rounded_rectangle(
        &mut path,
        egui::epaint::RoundedRect::new(edge, corners),
    );
    path.extend(path.first().copied());
    let perimeter: f32 = path.windows(2).map(|ends| ends[0].distance(ends[1])).sum();
    let dash = perimeter / (perimeter / 6.0).round().max(1.0) / 2.0;
    painter.extend(egui::Shape::dashed_line(&path, egui::Stroke::new(1.0, color), dash, dash));
}

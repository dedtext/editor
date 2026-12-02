//! Rings that show work, and the delay before a load shows one.

use crate::layout::square;
use crate::text::{left_center, one_line};
use crate::theme::{HINT, SMALL, theme};
use egui::text::TextFormat;
use egui::{Color32, FontId, Rect, Response, Sense, Shape, Ui, Vec2};

/// A [`ring`] in `muted`, saying that work is on.
pub fn spinner(ui: &mut Ui) -> Response {
    let t = theme(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(SMALL), Sense::hover());
    ring(ui, rect, t.muted, None);
    ui.add_space(-t.gap * 0.5);
    response
}

/// Shows a muted ring and `words` in the middle of `ui` once a load has gone on for `delay`.
///
/// A load that ends sooner shows nothing, so that a quick one does not flash.
pub fn loading(ui: &mut Ui, words: &str, delay: std::time::Duration) {
    let rect = ui.available_rect_before_wrap();
    if !waited(ui, ui.scope_id().with(("loading", words)), delay) {
        return;
    }
    let t = theme(ui);
    let format = TextFormat::simple(FontId::proportional(HINT), t.muted);
    let galley = one_line(ui, words, format);
    let left = rect.center().x - (SMALL + t.gap * 0.5 + galley.size().x) * 0.5;
    ring(ui, square(left, rect.center().y, SMALL), t.muted, None);
    let at = left_center(left + SMALL + t.gap * 0.5, rect.center().y, &galley);
    ui.painter().galley(at, galley, t.muted);
}

/// Whether the load drawn under `id` has gone on for `delay`, and asks for a frame when it will have.
///
/// A load starts on the first frame that asks, and starts again after a frame that does not ask.
pub(crate) fn waited(ui: &Ui, id: egui::Id, delay: std::time::Duration) -> bool {
    let (now, pass) = (ui.input(|i| i.time), ui.ctx().cumulative_pass_nr());
    let (start, last) = ui.data(|d| d.get_temp::<(f64, u64)>(id)).unwrap_or((now, pass));
    let start = if last + 1 < pass { now } else { start };
    ui.data_mut(|d| d.insert_temp(id, (start, pass)));
    let left = start + delay.as_secs_f64() - now;
    if left > 0.0 {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left));
    }
    left <= 0.0
}

/// The time between the frames of a spinner, longer than a display's so that a spinner costs little while it shows.
pub(crate) const SPIN_STEP: std::time::Duration =
    std::time::Duration::from_nanos(1_000_000_000 / 15);

/// Measures the angle of a spinner that turns once a second, and asks for the frame of its next step.
pub(crate) fn turn(ui: &Ui) -> f32 {
    ui.ctx().request_repaint_after(SPIN_STEP);
    (ui.input(|i| i.time).fract() * std::f64::consts::TAU) as f32
}

/// The width of the line of a [`ring`].
const RING_LINE: f32 = 1.6;

/// Paints a ring in `line` within `rect`.
///
/// The arc fills the ring clockwise from its top as far as `percentage` says. It is never too short to see, so that
/// work which has just begun does not look idle. Without a percentage the arc is a quarter that turns once a second.
pub(crate) fn ring(ui: &Ui, rect: Rect, color: Color32, percentage: Option<u8>) {
    ui.painter().add(ring_shape(ui, rect, color, percentage));
}

/// Shapes a [`ring`].
pub(crate) fn ring_shape(ui: &Ui, rect: Rect, color: Color32, percentage: Option<u8>) -> Shape {
    use std::f32::consts::{FRAC_PI_2, TAU};
    let t = theme(ui);
    let (center, radius) = (rect.center(), (rect.width() - RING_LINE) * 0.5);
    let track = Shape::circle_stroke(center, radius, egui::Stroke::new(RING_LINE, t.line));
    let (start, sweep) = match percentage {
        Some(percentage) => (-FRAC_PI_2, TAU * f32::from(percentage.clamp(5, 100)) / 100.0),
        None => (turn(ui), FRAC_PI_2),
    };
    let steps = (sweep / TAU * 48.0).ceil();
    let angles = (0..=steps as usize).map(|k| start + sweep * k as f32 / steps);
    let points = angles.map(|angle| center + radius * Vec2::angled(angle)).collect();
    Shape::Vec(vec![track, Shape::line(points, egui::Stroke::new(RING_LINE, color))])
}

#[cfg(test)]
mod tests;

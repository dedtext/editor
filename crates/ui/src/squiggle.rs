//! A diagnostic's squiggle drawn under the text that it marks.

use egui::epaint::Shape;
use egui::{Color32, Stroke, pos2};

/// The distance in pixels that a squiggle rises above and falls below the line that it marks.
const WAVE: f32 = 1.0;
/// The width in pixels of one rise and fall, about one character wide at body size.
const PERIOD: f32 = 6.0;

/// Adds a squiggle of `color` between `left` and `right` under `under` to `shapes`.
pub(crate) fn shapes(shapes: &mut Vec<Shape>, left: f32, right: f32, under: f32, color: Color32) {
    let right = right.max(left + PERIOD);
    let line = under - WAVE;
    let mut points = Vec::new();
    let mut x = left;
    while x < right {
        points.push(pos2(x, line + WAVE * wave_phase(x - left)));
        x += 0.5;
    }
    points.push(pos2(right, line + WAVE * wave_phase(right - left)));
    shapes.push(Shape::line(points, Stroke::new(1.0, color)));
}

/// Paints a squiggle of `color` between `left` and `right` under `under`.
pub(crate) fn under(painter: &egui::Painter, left: f32, right: f32, under: f32, color: Color32) {
    let mut drawn = Vec::new();
    shapes(&mut drawn, left, right, under, color);
    painter.extend(drawn);
}

/// Measures a squiggle's wave height `width` along it.
fn wave_phase(width: f32) -> f32 {
    (width / PERIOD * std::f32::consts::TAU).cos()
}

//! Glyphs painted by their ink, and the ones that move.

use crate::spinner::ring_shape;
use crate::theme;
use egui::emath::Rot2;
use egui::epaint::TextShape;
use egui::{Color32, FontId, Galley, Pos2, Rect, Shape, Ui, Vec2};
use std::sync::Arc;

/// Paints a glyph centered in `rect` by its ink.
///
/// [`icon::HOURGLASS`](crate::icon::HOURGLASS) draws as an hourglass whose sand runs down and which flips.
pub(crate) fn glyph(ui: &Ui, rect: Rect, glyph: &str, size: f32, color: Color32) -> Rect {
    let sand = (glyph == crate::icon::HOURGLASS).then(|| sand(ui));
    let glyph = sand.map_or(glyph, |(level, _)| level);
    let font = FontId::new(size, theme::icons());
    let galley = ui.painter().layout_no_wrap(glyph.to_owned(), font, color);
    let ink = ink(&galley);
    let at = rect.center() - ink.center().to_vec2();
    let shape = match sand {
        Some((_, angle)) => turned(at, galley, color, angle),
        None => glyph_shape(ui, glyph, at, galley, color),
    };
    ui.painter().add(shape);
    ink.translate(at.to_vec2())
}

/// Shapes `galley` of `glyph` placed at `at`.
///
/// [`icon::CIRCLE_NOTCH`](crate::icon::CIRCLE_NOTCH) draws as a [`ring`](crate::spinner::ring) that spins
/// in the square of its ink.
pub(crate) fn glyph_shape(
    ui: &Ui,
    glyph: &str,
    at: Pos2,
    galley: Arc<Galley>,
    color: Color32,
) -> Shape {
    if glyph != crate::icon::CIRCLE_NOTCH {
        return Shape::galley(at, galley, color);
    }
    let ink = ink(&galley).translate(at.to_vec2());
    ring_shape(
        ui,
        Rect::from_center_size(ink.center(), Vec2::splat(ink.width().max(ink.height()))),
        color,
        None,
    )
}

/// `galley` placed at `at` and turned by `angle` about the center of its ink.
fn turned(at: Pos2, galley: Arc<Galley>, color: Color32, angle: f32) -> Shape {
    let center = at + ink(&galley).center().to_vec2();
    let pos = center + Rot2::from_angle(angle) * (at - center);
    Shape::Text(TextShape::new(pos, galley, color).with_angle(angle))
}

/// Measures the bounds of what `galley` paints, relative to where it is placed.
pub(crate) fn ink(galley: &egui::Galley) -> Rect {
    galley.rows.iter().fold(Rect::NOTHING, |ink, placed| {
        ink.union(placed.row.visuals.mesh_bounds.translate(placed.pos.to_vec2()))
    })
}

/// The time that each level of an hourglass's sand shows.
pub(crate) const SAND_STEP: std::time::Duration = std::time::Duration::from_secs(2);

/// The time of each frame of an hourglass's flip.
pub(crate) const FLIP_STEP: std::time::Duration = std::time::Duration::from_millis(80);

/// The count of frames that an hourglass turns through as it flips.
const FLIP_FRAMES: u32 = 3;

/// Picks the glyph of an hourglass and its angle, and asks for the frame of its next step.
///
/// The sand shows high, then medium, then low, and the hourglass turns a half turn back to high.
pub(crate) fn sand(ui: &Ui) -> (&'static str, f32) {
    use crate::icon::{HOURGLASS_HIGH, HOURGLASS_LOW, HOURGLASS_MEDIUM};
    let levels = [HOURGLASS_HIGH, HOURGLASS_MEDIUM, HOURGLASS_LOW];
    let run = SAND_STEP.as_secs_f64() * levels.len() as f64;
    let flip = FLIP_STEP.as_secs_f64();
    let at = ui.input(|i| i.time) % (run + flip * f64::from(FLIP_FRAMES));
    let (glyph, angle, end) = if at < run {
        let level = (at / SAND_STEP.as_secs_f64()) as usize;
        (levels[level], 0.0, SAND_STEP.as_secs_f64() * (level + 1) as f64)
    } else {
        let frame = ((at - run) / flip) as u32;
        let angle = std::f32::consts::PI * (frame + 1) as f32 / (FLIP_FRAMES + 1) as f32;
        (HOURGLASS_LOW, angle, run + flip * f64::from(frame + 1))
    };
    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((end - at).max(0.0)));
    (glyph, angle)
}

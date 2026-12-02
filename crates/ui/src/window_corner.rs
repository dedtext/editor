//! Controls that follow the round corners of the window.

use crate::theme;
use egui::{Color32, CornerRadius, Pos2, Rect, Shape, Stroke, StrokeKind, Ui, Vec2, pos2};

/// Sets the radius of the window's corners in points.
pub fn set_window_radius(ctx: &egui::Context, radius: f32) {
    let key = crate::window_id(ctx, WINDOW_RADIUS);
    ctx.data_mut(|d| d.insert_temp(key, radius));
}

fn window_radius(ctx: &egui::Context) -> f32 {
    let key = crate::window_id(ctx, WINDOW_RADIUS);
    ctx.data(|d| d.get_temp(key)).unwrap_or_default()
}

/// Measures the window's outline that `rect` stands under at the window's right edge.
///
/// The system draws the outline of a window with round corners over the edge of its content.
pub(crate) fn outline(ui: &Ui, rect: Rect) -> f32 {
    let edge = rect.right() >= ui.ctx().content_rect().right() - 0.5;
    if edge && window_radius(ui.ctx()) > 0.0 { 1.0 } else { 0.0 }
}

/// The key of the window's radius in the memory of egui.
const WINDOW_RADIUS: &str = "window radius";

/// A corner of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Corner {
    TopRight,
    BottomRight,
    BottomLeft,
}

/// Draws what `add` draws so that its outermost control follows `corner` of the window.
///
/// The outermost control is the rightmost one in a right corner and the leftmost one in a left corner. It is each rect
/// that `add` paints within half a gap of that one's outer edge. A key inset in the
/// control's frame then follows the corner as far in. Text and every other shape stay as they are drawn.
pub(crate) fn in_corner<R>(ui: &mut Ui, corner: Corner, add: impl FnOnce(&mut Ui) -> R) -> R {
    let layer = ui.layer_id();
    let first = ui.ctx().graphics(|g| g.get(layer).map_or(0, |list| list.next_idx().0));
    let inner = add(ui);
    let window = (ui.ctx().content_rect(), window_radius(ui.ctx()));
    let tolerance = theme(ui).gap * 0.5;
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        let rects: Vec<(usize, egui::epaint::RectShape)> = (list.all_entries().enumerate())
            .skip(first)
            .filter_map(|(k, clipped)| match &clipped.shape {
                Shape::Rect(rect) => Some((k, rect.clone())),
                _ => None,
            })
            .collect();
        // A left corner is measured from the left edge, negated so that the outermost edge is the greatest.
        let outer = |r: &Rect| match corner {
            Corner::BottomLeft => -r.left(),
            Corner::TopRight | Corner::BottomRight => r.right(),
        };
        let edge = rects.iter().map(|(_, r)| outer(&r.rect)).fold(f32::NEG_INFINITY, f32::max);
        for (k, rect) in rects.iter().filter(|(_, r)| outer(&r.rect) > edge - tolerance) {
            if let Some(shape) = cornered(window, corner, rect) {
                list.mutate_shape(egui::layers::ShapeIdx(*k), |clipped| clipped.shape = shape);
            }
        }
    });
    inner
}

/// Reshapes `face` so that its corner follows `corner` of `window`.
fn cornered(window: (Rect, f32), corner: Corner, face: &egui::epaint::RectShape) -> Option<Shape> {
    if face.brush.is_some() || face.blur_width > 0.0 || face.angle != 0.0 {
        return None;
    }
    let outline = cornered_face(window, corner, face.rect, face.corner_radius)?;
    let mut shapes = vec![Shape::convex_polygon(outline, face.fill, Stroke::NONE)];
    if face.stroke.width > 0.0 && face.stroke.color != Color32::TRANSPARENT {
        // The line runs down the middle of its path, so the path is moved to where the rect's own line would run.
        let half = face.stroke.width * 0.5;
        let inset = match face.stroke_kind {
            StrokeKind::Inside => half,
            StrokeKind::Middle => 0.0,
            StrokeKind::Outside => -half,
        };
        let path = cornered_face(window, corner, face.rect.shrink(inset), face.corner_radius)?;
        shapes.push(Shape::closed_line(path, face.stroke));
    }
    Some(Shape::Vec(shapes))
}

/// Outlines `face` so that its corner at `corner` follows that corner of `window`.
///
/// The window is its rect and the radius of its corners. The outline is none where the face does not stand in that
/// corner, which is where its own corner is not within the window's.
///
/// The face reaches right until it is as far from the window's right edge as from the window's edge above or below. Its
/// corner is then a quarter circle about the center of the window's corner. That radius may be more than half the face
/// is tall, which a rounded rectangle would clamp.
pub(crate) fn cornered_face(
    (window, window_radius): (Rect, f32),
    corner: Corner,
    face: Rect,
    corners: CornerRadius,
) -> Option<Vec<Pos2>> {
    // A face in another corner is outlined as its mirror in the bottom right corner and then mirrored back.
    let mirror = |p: Pos2| match corner {
        Corner::BottomRight => p,
        Corner::TopRight => pos2(p.x, window.min.y + window.max.y - p.y),
        Corner::BottomLeft => pos2(window.min.x + window.max.x - p.x, p.y),
    };
    let mut face = Rect::from_two_pos(mirror(face.min), mirror(face.max));
    let (nw, ne, sw) = match corner {
        Corner::BottomRight => (corners.nw, corners.ne, corners.sw),
        Corner::TopRight => (corners.sw, corners.se, corners.nw),
        Corner::BottomLeft => (corners.ne, corners.nw, corners.se),
    };
    let (nw, ne, sw) = (f32::from(nw), f32::from(ne), f32::from(sw));
    let center = window.max - Vec2::splat(window_radius);
    if face.max.x <= center.x {
        return None;
    }
    face.max.x = face.max.x.max(window.max.x - (window.max.y - face.max.y));
    let reach = face.max - center;
    let radius = nw.max(ne).max(sw);
    let room = center - (face.min + Vec2::splat(radius));
    let fits = reach.x > radius && reach.y > radius && room.x > 0.0 && room.y > 0.0;
    if !fits {
        return None;
    }
    let quarter = |center: Pos2, reach: Vec2, from: f32| {
        (0..=8_u8).map(move |step| {
            let angle = (from + f32::from(step) / 8.0) * std::f32::consts::FRAC_PI_2;
            center + Vec2::new(reach.x * angle.cos(), reach.y * angle.sin())
        })
    };
    let points = quarter(face.min + Vec2::splat(nw), Vec2::splat(nw), 2.0)
        .chain(quarter(pos2(face.max.x - ne, face.min.y + ne), Vec2::splat(ne), 3.0))
        .chain(quarter(center, reach, 0.0))
        .chain(quarter(pos2(face.min.x + sw, face.max.y - sw), Vec2::splat(sw), 1.0));
    let mut points: Vec<Pos2> = points.map(mirror).collect();
    // A square corner is one point rather than a quarter circle of none.
    points.dedup();
    Some(points)
}

#[cfg(test)]
mod tests;

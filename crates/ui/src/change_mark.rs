//! The marks of a change in the gutter of code and of a diff.
//!
//! A filled mark is an unstaged change and an outlined one is a staged change, in the same color.

use egui::{Color32, Painter, Pos2, Rangef, Rect, Shape, Stroke, Vec2, pos2};

/// The width of a mark at rest, and of one that is open or in a diff.
const REST: f32 = 3.0;
const WIDE: f32 = 5.0;

/// The width of the line around an outlined mark.
const LINE: f32 = 1.0;

/// The outline or the fill of a mark on one line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    Filled,
    /// Outlined, and closed at the top and the bottom where those are the ends of the change.
    Outlined(bool, bool),
}

impl Look {
    pub(crate) fn new(staged: bool, (first, last): (bool, bool)) -> Look {
        if staged { Look::Outlined(first, last) } else { Look::Filled }
    }
}

/// Draws the mark of a line that spans `y` around `x`.
pub(crate) fn bar(
    painter: &Painter,
    (x, y): (f32, Rangef),
    wide: bool,
    color: Color32,
    look: Look,
) {
    let width = if wide { WIDE } else { REST };
    let left = painter.round_to_pixel_center(x - width * 0.5) - 0.5 / painter.pixels_per_point();
    let mark = Rect::from_x_y_ranges(left..=left + width, y);
    let Look::Outlined(first, last) = look else {
        painter.rect_filled(mark, 0.0, color);
        return;
    };
    painter.rect_filled(mark.with_max_x(mark.left() + LINE), 0.0, color);
    painter.rect_filled(mark.with_min_x(mark.right() - LINE), 0.0, color);
    let inner = mark.shrink2(Vec2::new(LINE, 0.0));
    if first {
        painter.rect_filled(inner.with_max_y(inner.top() + LINE), 0.0, color);
    }
    if last {
        painter.rect_filled(inner.with_min_y(inner.bottom() - LINE), 0.0, color);
    }
}

/// Shapes the wedge of deleted lines around `at` on its flat side.
pub(crate) fn wedge(at: Pos2, (long, half): (f32, f32), color: Color32, staged: bool) -> Shape {
    let points = |inset: f32| {
        vec![
            pos2(at.x + inset, at.y - half + inset * 1.6),
            pos2(at.x + long - inset * 1.6, at.y),
            pos2(at.x + inset, at.y + half - inset * 1.6),
        ]
    };
    match staged {
        true => Shape::closed_line(points(LINE * 0.5), Stroke::new(LINE, color)),
        false => Shape::convex_polygon(points(0.0), color, Stroke::NONE),
    }
}

//! A field drawn as one block across its rows.
//!
//! Each row of the field is a box inset from its cells, as a field of one row is. The boxes of two rows join across
//! the gap between the rows only where they overlap, so that neighbouring fields keep a gutter everywhere. A field that
//! runs on past the rows in view stays open at the edge of the view.

use egui::{Color32, CornerRadius, Rangef, Rect, Stroke};

use super::{Column, Field, Row, run};

/// The points between a box and the next row's box.
const GAP: f32 = 1.0;

/// The part of a field's block in one row of one column.
struct RowBox {
    rect: Rect,
    /// The span that joins the box to the box of the row above.
    above: Option<Rangef>,
    /// The span that joins the box to the box of the row below.
    below: Option<Rangef>,
    /// The top of the gap above the box, and the bottom of the gap below it.
    reach: Rangef,
}

/// Measures the row_box of `field` in `row` in `column`.
fn measure(row: &Row, field: &Field, column: Column) -> Option<RowBox> {
    let inset = match column {
        Column::Hex => 2.0,
        Column::Text => 1.0,
    };
    let across = |r: u64| {
        let (first, last) = run(&field.range, r)?;
        let (left, right) = row.layout.span(column, first, last);
        Some(Rangef::new(left + inset, right - inset))
    };
    let x = across(row.row)?;
    let overlap = |other: Rangef| {
        let (min, max) = (other.min.max(x.min), other.max.min(x.max));
        (min < max).then(|| Rangef::new(min, max))
    };
    // A pinned row is out of its place, so it joins neither row beside it.
    let joins = !row.pinned;
    let above = row.row.checked_sub(1).and_then(across).and_then(overlap).filter(|_| joins);
    let below = across(row.row + 1).and_then(overlap).filter(|_| joins);
    let reach = Rangef::new(row.y, row.y + row.layout.row);
    let rect = Rect::from_x_y_ranges(x, reach.min + GAP..=reach.max - GAP);
    Some(RowBox { rect, above, below, reach })
}

/// Fills the block of `field` in a row with `fill` and outlines it with `stroke`, in both columns.
pub(super) fn block(row: &Row, field: &Field, fill: Option<Color32>, stroke: Option<Color32>) {
    for column in [Column::Hex, Column::Text] {
        let Some(row_box) = measure(row, field, column) else { continue };
        if let Some(fill) = fill {
            paint_fill(row, &row_box, fill);
        }
        if let Some(stroke) = stroke {
            paint_edges(row, &row_box, Stroke::new(1.0, stroke));
        }
    }
}

fn paint_fill(row: &Row, row_box: &RowBox, fill: Color32) {
    let RowBox { rect, above, below, reach } = row_box;
    row.painter.rect_filled(*rect, CornerRadius::ZERO, fill);
    let joins = [(above, reach.min..=rect.top()), (below, rect.bottom()..=reach.max)];
    for (span, ys) in joins {
        if let Some(span) = span {
            let join = Rect::from_x_y_ranges(*span, ys);
            row.painter.rect_filled(join, CornerRadius::ZERO, fill);
        }
    }
}

/// Draws the edges of a row's box on the half points inside it.
fn paint_edges(row: &Row, row_box: &RowBox, stroke: Stroke) {
    let RowBox { rect, above, below, reach } = row_box;
    let (left, right) = (rect.left() + 0.5, rect.right() - 0.5);
    let (top, bottom) = (rect.top() + 0.5, rect.bottom() - 0.5);
    let painter = row.painter;
    painter.vline(left, top..=bottom, stroke);
    painter.vline(right, top..=bottom, stroke);
    // The top and the bottom are drawn only where no join to the next box covers them, and each join has its sides.
    let ends = [(above, top, reach.min..=top), (below, bottom, bottom..=reach.max)];
    for (span, y, gap) in ends {
        match span {
            None => _ = painter.hline(left..=right, y, stroke),
            Some(span) => {
                let (a, b) = (span.min + 0.5, span.max - 0.5);
                if a > left {
                    painter.hline(left..=a, y, stroke);
                }
                if b < right {
                    painter.hline(b..=right, y, stroke);
                }
                painter.vline(a, gap.clone(), stroke);
                painter.vline(b, gap, stroke);
            }
        }
    }
}

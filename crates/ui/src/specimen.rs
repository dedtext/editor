//! A font shown as a specimen.

use egui::{Align2, FontFamily, FontId, Galley, Margin, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::theme::{SMALL, theme};

/// The sizes in points that the sample is set at.
const SIZES: [f32; 5] = [12.0, 18.0, 24.0, 36.0, 48.0];

/// The size in points of a char in the grid.
const GLYPH: f32 = 28.0;

/// The least width of a cell of the grid.
const CELL: f32 = 60.0;

/// The height of a row of the grid.
const ROW: f32 = 64.0;

/// The parts of a font that a [`specimen`] shows.
pub struct Specimen<'a> {
    pub title: &'a str,
    /// A line on its format and glyphs.
    pub facts: &'a str,
    pub sample: &'a str,
    /// The chars that it has glyphs for, in order.
    pub chars: &'a [char],
    pub family: FontFamily,
}

/// Shows the font of `specimen` and gives the char that is clicked.
pub fn specimen(ui: &mut Ui, specimen: &Specimen<'_>) -> Option<char> {
    let t = theme(ui);
    let mut clicked = None;
    let margin = Margin::symmetric((t.gap * 2.0) as i8, (t.gap * 2.0) as i8);
    crate::scrolled(ui).auto_shrink(false).show_viewport(ui, |ui, viewport| {
        egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
            let origin = ui.max_rect().top() - f32::from(margin.top);
            crate::title(ui, specimen.title);
            crate::hint(ui, specimen.facts);
            ui.add_space(t.gap * 2.0);
            for size in SIZES {
                sample(ui, specimen, size);
            }
            ui.add_space(t.gap * 3.0);
            let visible = viewport.translate(vec2(0.0, origin));
            clicked = grid(ui, specimen, visible);
        });
    });
    clicked
}

/// Measures how far the baseline of the first row of `galley` lies below its top.
fn baseline(galley: &Galley) -> f32 {
    crate::text::baseline(galley).unwrap_or(galley.size().y)
}

/// Draws a line of the sample at `size`.
fn sample(ui: &mut Ui, specimen: &Specimen<'_>, size: f32) {
    let t = theme(ui);
    let font = FontId::new(size, specimen.family.clone());
    let text = ui.painter().layout_no_wrap(specimen.sample.to_owned(), font, t.text);
    let label = ui.painter().layout_no_wrap(format!("{size}"), FontId::monospace(SMALL), t.subtle);
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), text.size().y), Sense::hover());
    let gutter = t.gap * 4.0;
    let line = rect.top() + baseline(&text);
    ui.painter().galley(pos2(rect.left(), line - baseline(&label)), label, t.subtle);
    let page = Rect::from_min_max(pos2(rect.left() + gutter, rect.top()), rect.max);
    ui.painter_at(page).galley(page.min, text, t.text);
}

/// Draws the grid of every char of `specimen` in the rows that cross `visible`, and finds the char that is clicked.
fn grid(ui: &mut Ui, specimen: &Specimen<'_>, visible: Rect) -> Option<char> {
    let t = theme(ui);
    let width = ui.available_width();
    let columns = ((width / CELL).floor() as usize).max(1);
    let cell = width / columns as f32;
    let rows = specimen.chars.len().div_ceil(columns);
    let (rect, _) = ui.allocate_exact_size(vec2(width, rows as f32 * ROW), Sense::hover());
    let first = (((visible.top() - rect.top()) / ROW).floor().max(0.0)) as usize;
    let last = ((((visible.bottom() - rect.top()) / ROW).ceil().max(0.0)) as usize).min(rows);
    let painter = ui.painter_at(rect);
    let hairline = Stroke::new(1.0, t.line);
    let glyph = FontId::new(GLYPH, specimen.family.clone());
    let pointer = ui.rect_contains_pointer(rect).then(|| ui.ctx().pointer_hover_pos()).flatten();
    let mut clicked = None;
    for row in first..last {
        let top = rect.top() + row as f32 * ROW;
        painter.hline(rect.x_range(), top, hairline);
        let start = row * columns;
        let chars = specimen
            .chars
            .get(start..(start + columns).min(specimen.chars.len()))
            .unwrap_or_default();
        for (column, &c) in chars.iter().enumerate() {
            let at =
                Rect::from_min_size(pos2(rect.left() + column as f32 * cell, top), vec2(cell, ROW));
            // The band goes under the char, so it is drawn first.
            if pointer.is_some_and(|pointer: Pos2| at.contains(pointer)) {
                clicked = clicked.or(cell_under_pointer(ui, at, c));
            }
            let middle = at.center() - vec2(0.0, t.gap * 0.5);
            painter.text(middle, Align2::CENTER_CENTER, c, glyph.clone(), t.text);
            let bottom = at.center_bottom() - vec2(0.0, t.gap * 0.75);
            painter.text(
                bottom,
                Align2::CENTER_BOTTOM,
                codepoint(c),
                FontId::monospace(SMALL),
                t.subtle,
            );
        }
    }
    if last == rows && rows > 0 {
        painter.hline(rect.x_range(), rect.bottom() - 1.0, hairline);
    }
    clicked
}

fn codepoint(c: char) -> String {
    format!("{:04X}", u32::from(c))
}

/// Highlights the cell `at` of `c` under the pointer and notes its codepoint, giving `c` where it is clicked.
fn cell_under_pointer(ui: &mut Ui, at: Rect, c: char) -> Option<char> {
    let t = theme(ui);
    let response = ui.interact(at, ui.scope_id().with(("specimen", c)), Sense::click());
    ui.painter().rect_filled(at.shrink(1.0), t.radius, t.line.gamma_multiply(0.5));
    let response = crate::note(response, &format!("U+{} · Click to copy", codepoint(c)));
    if !response.clicked() {
        return None;
    }
    Some(c)
}

//! A table at the right of the bytes that reads the bytes selected as values of each type.

use egui::{Align2, CornerRadius, FontId, Rect, Ui, pos2};

use super::{Columns, ROW};
use crate::theme::{self, CODE};

/// The widths in chars of the columns.
///
/// They fit `Unix time` and a date with a time in each byte order.
const WIDTHS: [f32; 3] = [9.0, 19.0, 19.0];

/// The chars between two columns.
const GAP: f32 = 2.0;

/// The least chars between the bytes as text and the table.
const MARGIN: f32 = 3.0;

/// One order of bytes read as a type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cell {
    Value(String),
    /// A char, drawn with its code point.
    Char(char),
    /// Muted words in place of a value.
    Note(&'static str),
}

/// The bytes selected read as one type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    /// The type, such as `u16`.
    pub name: &'static str,
    pub little: Cell,
    pub big: Cell,
}

/// Draws `values` in the margin of `area` to the right of the bytes, or nothing where the margin is too narrow.
///
/// The headings share the line of the view's column header, or stand under the find bar's `card` where it is open.
pub(super) fn draw(
    ui: &Ui,
    painter: &egui::Painter,
    (layout, area): (&Columns, Rect),
    card: Option<Rect>,
    values: &[Value],
) {
    let t = theme::theme(ui);
    let left = layout.text_x(ROW) + MARGIN * layout.char;
    let right = left + (WIDTHS.iter().sum::<f32>() + 2.0 * GAP) * layout.char;
    // The handle of the codemap reaches into the margin.
    let end = area.right() - crate::codemap::HANDLE_OUT - crate::codemap::HANDLE;
    if values.is_empty() || right > end {
        return;
    }
    let font = FontId::monospace(CODE);
    let header = area.top() + t.gap * 0.5;
    let rows = area.top() + t.gap + layout.row;
    let down = card.map_or(0.0, |card| card.bottom() + t.gap - header);
    let bottom = rows + down + values.len() as f32 * layout.row;
    // A row that a look pins draws a line across the margin, which the table covers.
    let ground = Rect::from_min_max(pos2(left - layout.char, rows + down), pos2(end, bottom));
    painter.rect_filled(ground, CornerRadius::ZERO, t.syntax.ground);
    let little = left + (WIDTHS[0] + GAP) * layout.char;
    let big = little + (WIDTHS[1] + GAP) * layout.char;
    let text = |x: f32, y: f32, words: &str, color| {
        painter.text(pos2(x, y), Align2::LEFT_TOP, words, font.clone(), color);
    };
    for (x, heading) in [(left, "Type"), (little, "Little-endian"), (big, "Big-endian")] {
        text(x, header + down, heading, t.subtle);
    }
    for (k, value) in values.iter().enumerate() {
        let y = rows + down + k as f32 * layout.row;
        text(left, y, value.name, t.muted);
        for (x, cell) in [(little, &value.little), (big, &value.big)] {
            match cell {
                Cell::Value(words) => text(x, y, words, t.text),
                Cell::Char(c) => text(x, y, &char_text(ui, &font, *c), t.text),
                Cell::Note(words) => text(x, y, words, t.subtle),
            }
        }
    }
}

/// Writes the code point of `c` and puts the char before it if the fonts can draw the char.
pub(super) fn char_text(ui: &Ui, font: &FontId, c: char) -> String {
    let code = format!("U+{:04X}", c as u32);
    // The fonts keep the editor's icons at private code points.
    let private = matches!(c as u32, 0xE000..=0xF8FF | 0xF_0000..);
    let blank = private || c.is_control() || (c.is_whitespace() && c != ' ');
    let drawn = !blank && ui.fonts_mut(|f| f.has_glyph(font, c));
    if drawn { format!("\"{c}\" {code}") } else { code }
}

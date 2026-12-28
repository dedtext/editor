//! The first rows of a value that is a table, such as a notebook's data frame.
//!
//! A card shows them under the head of the value's name, and a list of variables shows them in a band under the
//! value's row. Both draw the same rows in the code's font, without the grounds and rules of a table that fills a pane,
//! and count the rows left out under them.

use std::borrow::Cow;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Color32, CornerRadius, FontId, Frame, Id, Margin, Rect, Sense, Shape, Stroke, Ui, Vec2,
    pos2,
};

use super::Cell;
use crate::text::left_center;
use crate::theme;
use crate::theme::{HINT, SMALL};

/// The first rows of a value that is a table.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sample {
    pub columns: Vec<String>,
    /// The label and the cells of each row, such as a data frame's index and its cells.
    pub rows: Vec<(String, Vec<String>)>,
    /// The count of every row of the value.
    pub total: usize,
    /// A label as wide as that of any row.
    ///
    /// The label is empty where the rows here have the widest.
    pub widest: String,
    /// Whether each row is one item of a list, so that the items run on across a line.
    pub items: bool,
    /// The words that the value's language prints for its constants, such as [`lex::Lang::constants`].
    pub constants: &'static [&'static str],
}

impl Sample {
    /// Counts the rows left out, such as `1,199 more rows`.
    ///
    /// A sample of every row of its value has none.
    pub fn more(&self) -> Option<String> {
        let left = self.total.saturating_sub(self.rows.len());
        let unit = match (self.items, left) {
            (false, 1) => "row",
            (false, _) => "rows",
            (true, 1) => "item",
            (true, _) => "items",
        };
        (left > 0).then(|| format!("{} more {unit}", grouped(left)))
    }

    /// Picks the color of `text`, which is a constant, a number or plain.
    fn color(&self, t: &theme::Theme, text: &str) -> Color32 {
        let word = text.trim();
        match () {
            () if self.constants.contains(&word.strip_prefix('-').unwrap_or(word)) => {
                t.syntax.of(lex::Token::Keyword)
            }
            () if figure(text) => t.syntax.of(lex::Token::Number),
            () => t.text,
        }
    }
}

/// Makes a cell of `text`.
///
/// The cell is a figure where `text` is a number, so that the table sets the cell to the right, and empty where
/// `text` is blank.
pub fn cell(text: &str) -> Cell<'_> {
    match () {
        () if text.trim().is_empty() => Cell::Empty,
        () if figure(text) => Cell::Figure(Cow::Borrowed(text)),
        () => Cell::Label(Cow::Borrowed(text)),
    }
}

/// Whether `text` is a number.
fn figure(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty() && text.replace(',', "").parse::<f64>().is_ok()
}

/// Writes `n` with a comma between each group of three digits.
pub fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (k, digit) in digits.chars().enumerate() {
        if k > 0 && (digits.len() - k).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Draws `sample` in a sunken band across the whole width that `ui` shows.
///
/// A hairline runs above and below the band.
///
/// The rows start where the carets of a tree's first level do, so that a band under a row of a tree lines up with it.
///
/// A `faded` sample, of a value that may no longer match its code, recedes as a faded output does.
///
/// An `action`, such as `Open as Tab`, is a link after the count of the rows left out.
/// The band returns whether a click took the action.
pub fn sample(ui: &mut Ui, id: Id, sample: &Sample, faded: bool, action: Option<&str>) -> bool {
    let t = theme(ui);
    let across = ui.clip_rect().x_range();
    let ground = ui.painter().add(Shape::Noop);
    let (across_in, down) = (crate::tree::caret_inset(ui) as i8, (t.gap * 0.75) as i8);
    let margin = Margin { left: across_in, right: t.gap as i8, top: down, bottom: down };
    let band =
        Frame::NONE.inner_margin(margin).show(ui, |ui| rows(ui, id, sample, (faded, true), action));
    let rect = Rect::from_x_y_ranges(across, band.response.rect.y_range());
    ui.painter().set(ground, Shape::rect_filled(rect, CornerRadius::ZERO, t.sunken));
    let line = Stroke::new(1.0, t.line);
    ui.painter().hline(across, rect.top() + 0.5, line);
    ui.painter().hline(across, rect.bottom() - 0.5, line);
    band.inner
}

/// Draws the table of `sample`, and under it the count of the rows left out and the link of `action`.
///
/// The table fills the width of `ui` where `fill`, as across a band, and is as wide as its columns otherwise, as in a
/// card. The caller paints the ground under them. Returns whether a click took the action.
pub(crate) fn rows(
    ui: &mut Ui,
    id: Id,
    sample: &Sample,
    (faded, fill): (bool, bool),
    action: Option<&str>,
) -> bool {
    if faded {
        ui.multiply_opacity(theme(ui).stale);
    }
    let (gutter, width) =
        if sample.items { items(ui, sample) } else { table(ui, id, sample, fill) };
    let more = sample.more();
    if more.is_none() && action.is_none() {
        return false;
    }
    let t = theme(ui);
    // Across a band, the link keeps to the band's right edge even where the columns are narrow.
    let size = Vec2::new(if fill { ui.available_width() } else { width }, line(&t));
    let layout = egui::Layout::left_to_right(Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.add_space(gutter);
        if let Some(more) = &more {
            ui.label(egui::RichText::new(more).size(HINT).color(t.subtle));
        }
        let layout = egui::Layout::right_to_left(Align::Center);
        let action =
            action.map(|action| ui.with_layout(layout, |ui| crate::link::quiet_link(ui, action)));
        action.is_some_and(|action| action.inner.clicked())
    })
    .inner
}

/// Measures the height of a row of a sample.
fn line(t: &theme::Theme) -> f32 {
    t.row - (t.gap / 3.0).round()
}

/// The floor in rows' heights that a column of names is narrowed to.
const NARROWEST: f32 = 4.0;

/// The label that a gutter of items is at least as wide as, so that most lists share one width of gutter.
const NARROWEST_OFFSET: &str = "[00]";

/// Draws the items of `sample` in columns of one width.
///
/// A gutter shows the label of each line's first item in brackets. A figure is set to the right of its column and any other item to the left. Lines that wrap share the items as
/// evenly as they can.
///
/// Returns how far the items start in and how wide the gutter and the columns are.
fn items(ui: &mut Ui, sample: &Sample) -> (f32, f32) {
    let t = theme(ui);
    let (code, small) = (FontId::monospace(HINT), FontId::monospace(SMALL));
    let (gap, label_gap) = ((t.gap * 2.0).round(), t.gap);
    let room = ui.available_width();
    let painter = ui.painter().clone();
    let offset = |label: &str| painter.layout_no_wrap(format!("[{label}]"), small.clone(), t.muted);
    let narrowest = painter.layout_no_wrap(NARROWEST_OFFSET.into(), small.clone(), t.muted);
    let widest_offset = (sample.rows.iter())
        .map(|(label, _)| offset(label).size().x)
        .fold(narrowest.size().x, f32::max);
    let gutter = widest_offset.ceil() + label_gap;
    let texts: Vec<_> = (sample.rows.iter())
        .map(|(_, cells)| {
            let text = cells.first().map_or("", String::as_str);
            let color = sample.color(&t, text);
            let mut job = LayoutJob::simple_singleline(super::flat(text), code.clone(), color);
            job.wrap = TextWrapping::truncate_at_width((room - gutter).max(0.0));
            (figure(text), painter.layout_job(job))
        })
        .collect();
    let column = texts.iter().map(|(_, text)| text.size().x).fold(0.0, f32::max).ceil();
    let count = texts.len().max(1);
    let fit = (((room - gutter + gap) / (column + gap)) as usize).clamp(1, count);
    let across = count.div_ceil(count.div_ceil(fit));
    let width = gutter + column * across as f32 + gap * (across - 1) as f32;
    let height = line(&t) * texts.len().div_ceil(across) as f32;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    for (k, ((label, _), (figure, text))) in sample.rows.iter().zip(texts).enumerate() {
        let middle = rect.top() + line(&t) * ((k / across) as f32 + 0.5);
        if k % across == 0 {
            let label = offset(label);
            let at = left_center(rect.left() + gutter - label_gap - label.size().x, middle, &label);
            painter.galley(at, label, t.muted);
        }
        let left = rect.left() + gutter + (column + gap) * (k % across) as f32;
        let left = if figure { left + column - text.size().x } else { left };
        painter.galley(left_center(left, middle, &text), text, t.text);
    }
    (gutter, width)
}

/// Draws the headings and the rows of `sample` at the cursor.
///
/// The labels of the rows are subtle at the left, and a figure is in the color of numbers. The columns are set and
/// narrowed as those of a table that fills a pane are. Where `fill`, the last column of names takes the room that the
/// others leave. A table still wider than its room scrolls across.
///
/// Returns how far the first column starts in and how wide the table is in its room.
fn table(ui: &mut Ui, id: Id, sample: &Sample, fill: bool) -> (f32, f32) {
    let t = theme(ui);
    let (code, label) = (FontId::monospace(HINT), FontId::monospace(SMALL));
    let gap = (t.gap * 1.5).round();
    let width = |text: &str, font: &FontId| {
        ui.painter().layout_no_wrap(super::flat(text), font.clone(), t.text).size().x
    };
    let heads: Vec<_> =
        sample.columns.iter().map(|name| crate::text::eyebrow_job(ui, name)).collect();
    let cells: Vec<Vec<Cell>> =
        sample.rows.iter().map(|(_, row)| row.iter().map(|text| cell(text)).collect()).collect();
    let aligns = super::aligns(&cells, sample.columns.len());
    let mut widths: Vec<f32> = heads
        .iter()
        .enumerate()
        .map(|(c, head)| {
            let cells = sample.rows.iter().filter_map(|(_, cells)| cells.get(c));
            let widest = cells.map(|text| width(text, &code)).fold(0.0, f32::max);
            widest.max(ui.painter().layout_job(head.clone()).size().x).ceil()
        })
        .collect();
    let labels = sample.rows.iter().map(|(name, _)| width(name, &label)).fold(0.0, f32::max);
    let gutter = if labels > 0.0 { labels.ceil() + gap } else { 0.0 };
    let room = ui.available_width() - gutter - gap * widths.len().saturating_sub(1) as f32;
    let is_name = |c: usize| aligns[c] == Align::LEFT;
    let left = room - widths.iter().sum::<f32>();
    match (0..widths.len()).rfind(|&c| is_name(c)) {
        Some(last) if fill && left > 0.0 => widths[last] += left,
        _ => super::narrow(&mut widths, is_name, room, t.row * NARROWEST),
    }
    let total = gutter + widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32;
    let height = line(&t) * (sample.rows.len() + 1) as f32;
    super::sideways(ui, id.with("sample-across"), None, |ui, _| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(total, height), Sense::hover());
        let painter = ui.painter_at(rect);
        let lefts: Vec<f32> = (widths.iter())
            .scan(rect.left() + gutter, |x, w| Some(std::mem::replace(x, *x + w + gap)))
            .collect();
        let middle = |r: usize| rect.top() + line(&t) * (r as f32 + 0.5);
        let put = |mut job: LayoutJob, c: usize, r: usize, align: Align| {
            job.wrap = TextWrapping::truncate_at_width(widths[c]);
            let galley = painter.layout_job(job);
            let x = lefts[c] + (widths[c] - galley.size().x) * align.to_factor();
            painter.galley(left_center(x, middle(r), &galley), galley, t.text);
        };
        for (c, mut head) in heads.into_iter().enumerate() {
            head.sections.iter_mut().for_each(|section| section.format.color = t.subtle);
            put(head, c, 0, aligns[c]);
        }
        for (r, ((name, _), row)) in sample.rows.iter().zip(&cells).enumerate() {
            if gutter > 0.0 {
                let at = pos2(rect.left() + gutter - gap, middle(r + 1));
                painter.text(at, egui::Align2::RIGHT_CENTER, name, label.clone(), t.subtle);
            }
            for (c, cell) in row.iter().enumerate().take(widths.len()) {
                let Some(text) = cell.text() else { continue };
                let color = sample.color(&t, text);
                let job = LayoutJob::simple_singleline(super::flat(text), code.clone(), color);
                put(job, c, r + 1, aligns[c]);
            }
        }
    });
    (gutter, total.min(ui.available_width()))
}

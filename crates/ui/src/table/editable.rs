//! A table of rows that a person edits in place.

use std::ops::RangeInclusive;

use egui::{
    Align, FontFamily, FontId, Label, Layout, Margin, Rect, Response, RichText, Sense, Stroke,
    TextEdit, TextStyle, Ui, UiBuilder, pos2, vec2,
};

use super::hairline;
use crate::code::Severity;
use crate::text::left_center;
use crate::theme::{self, HINT, SMALL, theme};

/// The points between the edge of a column and what its cells show.
const PAD: f32 = 8.0;
/// The points that the face of a [`value`] reaches past its text on each side.
const FACE: f32 = 6.0;

#[derive(Default)]
pub struct Editable<'a> {
    /// The heading of each column and the share of the table's width that it takes.
    pub heads: &'a [(&'a str, f32)],
    pub rows: usize,
    /// The number of rows above a hairline, or zero for no hairline.
    pub lead: usize,
    /// The highlighted row.
    pub lit: Option<usize>,
    /// The row to scroll to on this frame.
    pub aim: Option<usize>,
}

/// A row of an [`editable`] table.
pub struct Row {
    pub index: usize,
    pub rect: Rect,
    columns: Vec<(f32, f32)>,
}

impl Row {
    /// Draws the cell of `column` by `add`.
    pub fn cell<R>(&self, ui: &mut Ui, column: usize, add: impl FnOnce(&mut Ui) -> R) -> R {
        self.span(ui, column..=column, add)
    }

    /// Draws one cell across `columns`.
    pub fn span<R>(
        &self,
        ui: &mut Ui,
        columns: RangeInclusive<usize>,
        add: impl FnOnce(&mut Ui) -> R,
    ) -> R {
        let (column, left, right) =
            (*columns.start(), self.columns[*columns.start()].0, self.columns[*columns.end()].1);
        let area = Rect::from_x_y_ranges(left..=right, self.rect.y_range());
        let room = area.shrink2(vec2(PAD, 0.0));
        let layout = Layout::left_to_right(Align::Center);
        let mut cell = ui.new_child(
            UiBuilder::new().id_salt((self.index, column)).max_rect(room).layout(layout),
        );
        cell.spacing_mut().item_spacing.x = FACE;
        cell.set_clip_rect(area.intersect(ui.clip_rect()));
        add(&mut cell)
    }

    /// Draws the heading of the group of rows under this one, across the row.
    pub fn heading(&self, ui: &mut Ui, text: &str) {
        eyebrow(ui, text, self.rect.left(), self.rect);
    }

    /// Draws the cell of `column` as plain `text`.
    pub fn text(&self, ui: &mut Ui, column: usize, text: &str, muted: bool) {
        self.label(ui, column, text, muted);
    }

    /// Draws the cell of `column` as plain `text`.
    ///
    /// A rest on the text shows `about` in a note.
    pub fn text_with_note(&self, ui: &mut Ui, column: usize, text: &str, about: &str) {
        crate::popover::note(self.label(ui, column, text, false), about);
    }

    fn label(&self, ui: &mut Ui, column: usize, text: &str, muted: bool) -> Response {
        let t = theme(ui);
        let text = RichText::new(text).size(HINT).color(if muted { t.muted } else { t.text });
        self.cell(ui, column, |ui| ui.add(Label::new(text).selectable(false).truncate()))
    }
}

fn eyebrow(ui: &Ui, text: &str, left: f32, row: Rect) {
    let galley = ui.painter().layout_job(crate::text::eyebrow_job(ui, text));
    let at = left_center(left + PAD, row.center().y, &galley);
    let cut = row.intersect(ui.clip_rect());
    ui.painter().with_clip_rect(cut).galley(at, galley, theme(ui).muted);
}

/// Draws `table` in the rest of the pane under pinned headings.
pub fn editable(ui: &mut Ui, table: &Editable, mut add: impl FnMut(&mut Ui, &Row)) {
    let t = theme(ui);
    ui.spacing_mut().item_spacing.y = 0.0;
    let (head, _) = crate::layout::allocate_row(ui, Sense::hover());
    let columns: Vec<(f32, f32)> = (table.heads.iter())
        .scan(head.left(), |left, (_, share)| {
            let from = std::mem::replace(left, *left + share * head.width());
            Some((from, *left))
        })
        .collect();
    for ((text, _), (left, right)) in table.heads.iter().zip(&columns) {
        eyebrow(ui, text, *left, head.with_max_x(*right));
    }
    hairline(ui.painter(), head.x_range(), head.bottom(), t.line);
    if table.rows == 0 {
        ui.allocate_space(vec2(0.0, t.gap));
        ui.horizontal(|ui| {
            ui.add_space(PAD);
            crate::hint(ui, "No matches");
        });
        return;
    }
    let scroll = egui::ScrollArea::vertical().id_salt("table-editable").auto_shrink(false);
    scroll.show_viewport(ui, |ui, viewport| {
        ui.set_height(t.row * table.rows as f32);
        let origin = ui.max_rect().left_top();
        let rect = |index: usize| {
            let top = origin.y + t.row * index as f32;
            Rect::from_min_size(pos2(head.left(), top), vec2(head.width(), t.row))
        };
        if let Some(aim) = table.aim {
            ui.scroll_to_rect(rect(aim).expand2(vec2(0.0, t.row * 2.0)), None);
        }
        let first = (viewport.top() / t.row).max(0.0) as usize;
        let last = (viewport.bottom() / t.row).ceil().max(0.0) as usize;
        for index in first..last.min(table.rows) {
            let row = Row { index, rect: rect(index), columns: columns.clone() };
            let ground = match index {
                _ if table.lit == Some(index) => Some(t.raised()),
                index if index % 2 == 1 => Some(t.stripe()),
                _ => None,
            };
            if let Some(ground) = ground {
                ui.painter().rect_filled(row.rect, 0.0, ground);
            }
            add(ui, &row);
            if index + 1 == table.lead && table.lead < table.rows {
                hairline(ui.painter(), row.rect.x_range(), row.rect.bottom(), t.line);
            }
        }
    });
}

/// Draws the filter of a table.
pub fn filter(ui: &mut Ui, query: &mut String, placeholder: &str) -> Response {
    let t = theme(ui);
    let margin = Margin::symmetric(FACE as i8, 5);
    let area = egui::Frame::new()
        .inner_margin(margin)
        .show(ui, |ui| crate::filter(ui, query, placeholder));
    hairline(ui.painter(), ui.max_rect().x_range(), area.response.rect.bottom(), t.line);
    ui.add_space(-ui.spacing().item_spacing.y);
    area.inner
}

/// Draws a value that a click edits.
///
/// The frame of a value that `listens` is drawn around the text, so that the text does not move.
pub fn value(ui: &mut Ui, text: &str, is_set: bool, listens: bool) -> Response {
    let t = theme(ui);
    let color = if is_set { t.text } else { t.muted };
    let galley = ui.painter().layout_no_wrap(text.into(), FontId::proportional(HINT), color);
    let height = face_height(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(galley.size().x + FACE, height), Sense::click());
    let text = rect.with_max_x(rect.right() - FACE);
    // The face of the first value reaches into the padding of its cell.
    paint_face(ui, text.expand2(vec2(FACE, 0.0)), listens, response.hovered());
    ui.painter().galley(left_center(text.left(), text.center().y, &galley), galley, color);
    response.on_hover_cursor(theme::key_cursor())
}

fn paint_face(ui: &Ui, face: Rect, listens: bool, hovered: bool) {
    let t = theme(ui);
    if listens {
        let stroke = Stroke::new(1.0, t.accent);
        ui.painter().rect(face, t.radius, t.sunken, stroke, egui::StrokeKind::Inside);
    } else if hovered {
        ui.painter().rect_filled(face, t.radius, t.raised_hover());
    }
}

/// Draws a problem as a chip.
pub fn problem(ui: &mut Ui, why: &str, severity: Severity) {
    let t = theme(ui);
    let color = crate::code::severity_color(&t, severity);
    let galley = ui.painter().layout_no_wrap(why.into(), FontId::monospace(SMALL), color);
    let size = galley.size() + vec2(FACE, 2.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    crate::pill::pill(ui, rect, galley, color);
}

/// Draws the button that solves a [`problem`], such as `Swap ↩`.
pub fn answer(ui: &mut Ui, text: &str) -> Response {
    let t = theme(ui);
    let font = FontId::new(HINT, theme::semibold());
    let galley = ui.painter().layout_no_wrap(text.into(), font, t.accent);
    let size = vec2(galley.size().x + 2.0 * PAD, face_height(ui));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let tint = if response.hovered() { t.tint_hover(t.accent) } else { t.tint(t.accent) };
    ui.painter().rect_filled(rect, t.radius, tint);
    let at = egui::Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size());
    ui.painter().galley(at.min, galley, t.accent);
    response.on_hover_cursor(theme::key_cursor())
}

/// Draws `text` as a muted link.
pub fn muted_link(ui: &mut Ui, text: &str, color: Option<egui::Color32>) -> Response {
    let rest = theme(ui).muted;
    clickable(ui, text, color, rest)
}

/// Draws `text` as a link in the accent.
pub fn link(ui: &mut Ui, text: &str) -> Response {
    let rest = theme(ui).accent;
    clickable(ui, text, None, rest)
}

/// Draws `text` in `rest`, and in the accent under the pointer.
fn clickable(
    ui: &mut Ui,
    text: &str,
    color: Option<egui::Color32>,
    rest: egui::Color32,
) -> Response {
    let t = theme(ui);
    let font = if color.is_some() { FontId::monospace(HINT) } else { FontId::proportional(HINT) };
    let galley = ui.painter().layout_no_wrap(text.into(), font, t.muted);
    let room = if color.is_some() { SWATCH } else { 0.0 };
    let size = vec2(room + galley.size().x, face_height(ui));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if let Some(color) = color {
        let swatch = swatch_in(rect);
        crate::code::swatch(ui.painter(), &t, swatch, color, response.hovered());
    }
    let ink = if response.hovered() { t.accent } else { rest };
    let at = left_center(rect.left() + room, rect.center().y, &galley);
    if response.hovered() {
        let line = at.x..=rect.right();
        ui.painter().hline(line, at.y + galley.size().y, Stroke::new(1.0, ink));
    }
    ui.painter().galley_with_override_text_color(at, galley, ink);
    response.on_hover_cursor(theme::key_cursor())
}

/// The points from the left of a swatch in a cell to the text after it.
const SWATCH: f32 = crate::code::SWATCH_SIDE + FACE + 1.0;

fn swatch_in(rect: Rect) -> Rect {
    let side = crate::code::SWATCH_SIDE;
    crate::layout::square(rect.left() + 1.0, rect.center().y, side)
}

/// Draws a swatch of `color` that opens its picker, and returns the color once one is picked.
pub fn swatch(ui: &mut Ui, color: egui::Color32) -> Option<egui::Color32> {
    let size = vec2(SWATCH - ui.spacing().item_spacing.x, face_height(ui));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    crate::code::picked_swatch(ui, swatch_in(rect), color)
}

/// Edits `text` in place, and returns the new text on Enter or a click elsewhere.
pub fn typed(ui: &mut Ui, text: &str, is_set: bool) -> Option<String> {
    typed_with_hint(ui, text, is_set, "")
}

/// A [`typed`] text that shows `hint` while it is empty.
pub fn typed_with_hint(ui: &mut Ui, text: &str, is_set: bool, hint: &str) -> Option<String> {
    let t = theme(ui);
    let id = ui.next_auto_id().with("typed");
    let draft = ui.data(|d| d.get_temp::<String>(id));
    let mut value = draft.unwrap_or_else(|| text.to_string());
    let width = ui.available_width().min(t.row * 4.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, face_height(ui)), Sense::hover());
    let face = rect.expand2(vec2(FACE - 1.0, 0.0));
    let focused = ui.memory(|m| m.has_focus(id));
    paint_face(ui, face, focused, ui.rect_contains_pointer(face));
    ui.style_mut().override_text_style = Some(TextStyle::Monospace);
    // Without a floor on its height, the field is as tall as its text, which shares a baseline with the row's labels.
    ui.spacing_mut().interact_size.y = 0.0;
    let font = FontId::new(HINT, FontFamily::Monospace);
    let label = FontId::proportional(HINT);
    let top = rect.center().y - ui.fonts_mut(|f| f.row_height(&label)) * 0.5 + baseline(ui, &label)
        - baseline(ui, &font);
    let height = ui.fonts_mut(|f| f.row_height(&font));
    let line = Rect::from_min_size(pos2(rect.left(), top), vec2(width, height));
    let field = TextEdit::singleline(&mut value)
        .id(id)
        .frame(egui::Frame::NONE)
        .margin(Margin::ZERO)
        .font(font)
        .text_color(if is_set || focused { t.text } else { t.muted })
        .hint_text(RichText::new(hint).color(t.muted))
        .desired_width(width);
    let response = ui.put(line, field);
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, value));
        return None;
    }
    ui.data_mut(|d| d.remove_temp::<String>(id))?;
    let escaped = ui.input(|i| i.key_pressed(egui::Key::Escape));
    (response.lost_focus() && !escaped && value != text).then_some(value)
}

/// Measures how far the baseline of a line in `font` lies below its top.
fn baseline(ui: &Ui, font: &FontId) -> f32 {
    let galley = ui.painter().layout_no_wrap("0".into(), font.clone(), egui::Color32::PLACEHOLDER);
    crate::text::baseline(&galley).unwrap_or(0.0)
}

fn face_height(ui: &Ui) -> f32 {
    theme(ui).row - 4.0
}

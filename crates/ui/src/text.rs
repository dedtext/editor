//! Words and the lines that they are laid out on.

use crate::markup::BacktickLabel;
use crate::theme::{self, CODE, HINT, SMALL, TITLE, TRACKING, theme};
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontFamily, FontId, Galley, Label, Pos2, Rect, Response, RichText, Ui};
use std::sync::Arc;

/// A heading.
pub(crate) fn title(ui: &mut Ui, text: &str) -> Response {
    let t = theme(ui);
    let rich = RichText::new(text).size(TITLE).family(theme::semibold()).color(t.text);
    ui.add(Label::new(rich).selectable(false).wrap())
}

/// Muted, smaller text for help under a control.
pub fn hint(ui: &mut Ui, text: &str) -> Response {
    ui.add(toned(text, theme(ui).muted))
}

/// Monospaced text, for numbers compared down a column and for ids.
pub(crate) fn mono(ui: &mut Ui, text: &str) -> Response {
    let t = theme(ui);
    ui.add(Label::new(RichText::new(text).size(CODE).monospace().color(t.text)))
}

pub(crate) fn hint_text(text: &str, color: Color32) -> RichText {
    RichText::new(text).size(HINT).monospace().color(color)
}

pub(crate) fn eyebrow_job(ui: &Ui, text: &str) -> LayoutJob {
    let t = theme(ui);
    let format = TextFormat {
        font_id: FontId::new(SMALL, FontFamily::Monospace),
        color: t.muted,
        extra_letter_spacing: TRACKING,
        ..Default::default()
    };
    LayoutJob::single_section(text.to_uppercase(), format)
}

pub fn danger(ui: &mut Ui, text: &str) -> Response {
    ui.add(toned(text, theme(ui).danger))
}

pub(crate) fn toned(text: &str, color: Color32) -> BacktickLabel {
    BacktickLabel::new(text, FontId::proportional(HINT), color)
}

/// Places `galley` with its left end at `left` and its middle at `middle`.
pub(crate) fn left_center(left: f32, middle: f32, galley: &Galley) -> Pos2 {
    Pos2::new(left, middle - galley.size().y * 0.5)
}

/// Measures how far the baseline of the first row of `galley` lies below its top.
pub(crate) fn baseline(galley: &Galley) -> Option<f32> {
    let placed = galley.rows.first()?;
    placed.row.glyphs.first().map(|glyph| placed.pos.y + glyph.pos.y)
}

pub(crate) fn one_line(ui: &Ui, text: &str, format: TextFormat) -> Arc<Galley> {
    ui.painter().layout_job(LayoutJob::single_section(text.to_owned(), format))
}

/// Lays out `text` on one line, cut to `width` and ended with `…` after no space.
pub(crate) fn elided(ui: &Ui, text: &str, format: TextFormat, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), format.clone());
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = ui.painter().layout_job(job);
    let glyphs = galley.rows.first().map_or(&[][..], |row| &row.row.glyphs[..]);
    // The last glyph of an elided row is the `…`.
    let shown_count = glyphs.len().saturating_sub(1);
    if !galley.elided
        || !glyphs[..shown_count].last().is_some_and(|glyph| glyph.chr.is_whitespace())
    {
        return galley;
    }
    let head: String = text.chars().take(shown_count).collect();
    one_line(ui, &format!("{}…", head.trim_end()), format)
}

/// Paints `galley` on one line and cuts it at `end` unless `hovered`.
///
/// A row too long for its width is never elided and never shown in a popover. Under the pointer the row runs on in
/// place, over the row's neighbor, on `fill` from the first char to past the last. The fill starts under the text
/// rather than at `end`, and reaches the right of `band` at least. The run is painted above the panels on a layer of
/// `id`. It gives whether the text runs past `end`.
pub(crate) fn run_on(
    ui: &Ui,
    id: egui::Id,
    hovered: bool,
    (at, galley, color): (Pos2, Arc<Galley>, Color32),
    (band, end): (Rect, f32),
    fill: Color32,
) -> bool {
    let t = theme(ui);
    let over = at.x + galley.size().x > end;
    if hovered && over {
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, id));
        let run = band
            .with_min_x(at.x.min(end))
            .with_max_x((at.x + galley.size().x + t.gap * 0.5).max(band.right()));
        painter.rect_filled(run, egui::CornerRadius::ZERO, fill);
        painter.galley(at, galley, color);
    } else {
        let clip = band.with_max_x(end).intersect(ui.clip_rect());
        ui.painter().with_clip_rect(clip).galley(at, galley, color);
    }
    over
}

/// Paints `galley` against the right of row `band`, cut at `start`.
///
/// It is [`run_on`] mirrored for text under the pointer that is set to the right, such as a figure in a column. A text
/// too wide runs back in place over the cells before it, on `fill` from before its first char to the right of `band`.
/// A run that would start past the left of what `ui` shows starts there instead, and runs on past `band` as far as it
/// needs. The run is painted above the panels on a layer of `id`.
pub(crate) fn run_back(
    ui: &Ui,
    id: egui::Id,
    (at, galley, color): (Pos2, Arc<Galley>, Color32),
    (band, start): (Rect, f32),
    fill: Color32,
) {
    let t = theme(ui);
    if at.x < start {
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, id));
        let at = egui::pos2(at.x.max(ui.clip_rect().left() + t.gap * 0.5), at.y);
        let run = band
            .with_min_x((at.x - t.gap * 0.5).min(band.left()))
            .with_max_x((at.x + galley.size().x + t.gap * 0.5).max(band.right()));
        painter.rect_filled(run, egui::CornerRadius::ZERO, fill);
        painter.galley(at, galley, color);
    } else {
        let clip = band.with_min_x(start).intersect(ui.clip_rect());
        ui.painter().with_clip_rect(clip).galley(at, galley, color);
    }
}

#[cfg(test)]
mod tests;

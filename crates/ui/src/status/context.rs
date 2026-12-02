//! The status line's item of the context that a file's tools run in.
//!
//! The card lists the candidates with a check on the one in use. Under a hairline, a note or two names where the
//! context came from and what runs from it. Reset ends the first note where a pick can be undone.

use egui::{FontId, Response, RichText, Ui};

use super::{CardRow, card_row, divider, opened};
use crate::theme::{HINT, theme};

/// The look of the item of a context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// A context that was found or picked, in the muted tone of its neighbours.
    Healthy,
    /// A picked context that is gone, struck through in the subtle tone.
    Gone,
    /// No context, in the subtle tone.
    None,
}

/// The item of a context, and the card that a click on it opens.
pub struct Context<'a> {
    /// The item's words, such as `.venv (3.12)` or `No venv`.
    pub item: &'a str,
    pub look: Look,
    pub rows: &'a [CardRow<'a>],
    /// The lines under the rows.
    pub notes: &'a [&'a str],
    /// Whether the first note offers Reset.
    pub reset: bool,
}

/// The choice that a click in the card makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// The row at this place.
    Row(usize),
    Reset,
}

/// Shows the item of `context` and its card and gives what was picked in the card.
pub fn context(ui: &mut Ui, context: &Context) -> Option<Pick> {
    let response = item(ui, context.item, context.look);
    card(ui, &response, context)
}

/// Draws the words of an item in `look` as a quiet button.
pub fn item(ui: &mut Ui, text: &str, look: Look) -> Response {
    let t = theme(ui);
    let words = RichText::new(text).size(HINT);
    let words = match look {
        Look::Healthy => words.color(t.muted),
        Look::Gone => words.color(t.subtle).strikethrough(),
        Look::None => words.color(t.subtle),
    };
    crate::button::quiet(ui, text, egui::Button::new(words))
}

/// Shows the card of `context` that a click on `response` opens.
pub fn card(ui: &Ui, response: &Response, context: &Context) -> Option<Pick> {
    let width = width(ui, context);
    opened(ui, response, (width, (theme(ui).gap * 0.5).round()), |_| true, |ui| body(ui, context))
}

/// Measures how wide the card must be for its widest row or note to stay on one line.
fn width(ui: &Ui, context: &Context) -> f32 {
    let t = theme(ui);
    let measure = |text: &str| {
        let job = crate::markup::coded(text, FontId::proportional(HINT), t.muted);
        ui.painter().layout_job(job).size().x
    };
    // A row has the check's cell and a gap on each side of it before the name, and a detail stands a row's height away.
    let lead = t.gap * 2.0 + t.cell();
    let detail_width =
        |row: &CardRow| if row.detail.is_empty() { 0.0 } else { measure(row.detail) + t.row };
    let rows =
        context.rows.iter().map(|row| lead + measure(row.name) + detail_width(row) + t.gap * 2.0);
    let reset = if context.reset { measure("Reset") + t.row } else { 0.0 };
    let notes = context.notes.iter().enumerate().map(|(at, note)| {
        let reset_width = if at == 0 { reset } else { 0.0 };
        lead + measure(note) + reset_width + t.gap * 2.0
    });
    let widest = rows.chain(notes).fold(t.row * 12.0, f32::max);
    (widest + t.gap).ceil()
}

/// Draws the rows, then a hairline and the notes, and gives what was picked.
fn body(ui: &mut Ui, context: &Context) -> Option<Pick> {
    let t = theme(ui);
    let mut picked = None;
    for (at, row) in context.rows.iter().enumerate() {
        if card_row(ui, row) {
            picked = Some(Pick::Row(at));
        }
    }
    if context.notes.is_empty() {
        return picked;
    }
    divider(ui);
    // The notes start where the rows' names do, and Reset ends where their asides do.
    let lead = t.gap * 2.0 + t.cell();
    let margin = egui::Margin {
        left: lead as i8,
        right: t.gap as i8,
        top: (t.gap * 0.5) as i8,
        bottom: (t.gap * 0.5) as i8,
    };
    egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = (t.gap * 0.5).round();
        for (at, note) in context.notes.iter().enumerate() {
            ui.horizontal(|ui| {
                crate::hint(ui, note);
                if at == 0 && context.reset {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::link::action_link(ui, "Reset").clicked() {
                            picked = Some(Pick::Reset);
                        }
                    });
                }
            });
        }
    });
    picked
}

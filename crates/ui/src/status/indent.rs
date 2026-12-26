//! The status line's item of a file's indent, such as `4 spaces`.
//!
//! The card lists the indents to pick from, with a check on the one in use. Where the file has a formatter, a switch
//! under a hairline turns formatting on save on or off.

use egui::{FontId, Sense, Ui, vec2};
use lex::lines::Indent;

use super::{divider, opened};
use crate::theme::{HINT, theme};

/// The indents that the card offers, in its order.
pub(crate) const INDENTS: [Indent; 4] =
    [Indent::Spaces(2), Indent::Spaces(4), Indent::Spaces(8), Indent::Tabs];

/// The choice that a click in the card makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Indent(Indent),
    FormatOnSave(bool),
}

/// Names `indent` as `4 spaces` or `Tabs`.
pub fn name(indent: Indent) -> String {
    match indent {
        Indent::Tabs => "Tabs".into(),
        Indent::Spaces(1) => "1 space".into(),
        Indent::Spaces(width) => format!("{width} spaces"),
    }
}

/// Shows the item of `indent` and returns what was picked in its card.
///
/// The card has the switch of formatting on save, set to `format_on_save`, only where the file has a formatter.
pub fn indent(ui: &mut Ui, indent: Indent, format_on_save: Option<bool>) -> Option<Pick> {
    let response = crate::button::status(ui, &name(indent));
    let t = theme(ui);
    let width = (t.row * 12.0).round();
    opened(
        ui,
        &response,
        (width, (t.gap * 0.5).round()),
        |pick| matches!(pick, Pick::Indent(_)),
        |ui| card(ui, indent, format_on_save),
    )
}

/// Draws the card's rows of indents, then a hairline and the switch where there is one, and gives what was picked.
fn card(ui: &mut Ui, current: Indent, format_on_save: Option<bool>) -> Option<Pick> {
    let mut picked = None;
    for indent in INDENTS {
        let name = name(indent);
        let row =
            super::CardRow { name: &name, detail: "", current: indent == current, gone: false };
        if super::card_row(ui, &row) {
            picked = Some(Pick::Indent(indent));
        }
    }
    let Some(on) = format_on_save else { return picked };
    divider(ui);
    picked.or(switch(ui, on))
}

/// Draws the row of formatting on save.
fn switch(ui: &mut Ui, on: bool) -> Option<Pick> {
    let t = theme(ui);
    let (rect, _) = crate::layout::allocate_row(ui, Sense::hover());
    let name =
        ui.painter().layout_no_wrap("Format on save".into(), FontId::proportional(HINT), t.text);
    let at = crate::text::left_center(rect.left() + t.gap * 2.0 + t.cell(), rect.center().y, &name);
    ui.painter().galley(at, name, t.text);
    let mut on = on;
    let edge = egui::Rect::from_min_max(rect.left_top(), rect.right_bottom() - vec2(t.gap, 0.0));
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    let toggled = ui.scope_builder(egui::UiBuilder::new().max_rect(edge).layout(layout), |ui| {
        crate::button::toggle(ui, &mut on).changed()
    });
    toggled.inner.then_some(Pick::FormatOnSave(on))
}

#[cfg(test)]
mod tests;

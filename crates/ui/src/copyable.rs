//! A command or an address in a box with keys that copy, run or open it.

use crate::theme::{self, HINT, SMALL, theme};
use egui::{
    Align, CornerRadius, FontId, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, Vec2,
};

/// The time in seconds that a [`copyable`] key shows its check after a click.
const COPIED: f64 = 1.0;

/// An offer of a [`copyable`] besides the key that copies it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer<T> {
    /// Nothing more than the copy.
    Copy,
    /// A key that gives back `value` when it is pressed.
    Run { value: T, running: bool },
    /// A key that opens the address in the browser.
    Open,
}

/// A selectable command or address that ends in keys that act on it.
///
/// The text is never wrapped, so the caller leaves room for one line. The copy key copies the text whole and shows a
/// check for [`COPIED`] seconds after its click. The other keys are those of `offer`. Returns the value of a run key
/// that was pressed.
pub(crate) fn copyable<T: Copy>(ui: &mut Ui, text: &str, offer: Offer<T>) -> Option<T> {
    let t = theme(ui);
    copyable_in(ui, text, offer, t.radius.into(), copyable_margin(&t), false)
}

/// A [`copyable`] whose box has `radius` and `margin`.
///
/// `margin` replaces the copyable's own inset. A box that `fills` takes the width of `ui`.
pub(crate) fn copyable_in<T: Copy>(
    ui: &mut Ui,
    text: &str,
    offer: Offer<T>,
    radius: CornerRadius,
    margin: Margin,
    fills: bool,
) -> Option<T> {
    let t = theme(ui);
    let id = ui.scope_id().with(("copyable", text));
    let frame = Frame::NONE.fill(t.sunken).corner_radius(radius).inner_margin(margin);
    frame
        .show(ui, |ui| {
            if fills {
                ui.set_min_width(ui.available_width());
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = t.gap * 0.5;
                // The row is as tall as a key before the text is placed, so that the text centers on the keys.
                ui.set_min_height(t.row);
                let words = RichText::new(text).size(HINT).monospace().color(t.text);
                ui.add(egui::Label::new(words).extend());
                separator(ui, &t);
                let now = ui.input(|i| i.time);
                let since = ui.data(|d| d.get_temp::<f64>(id)).map(|at| now - at);
                let fresh = since.filter(|&s| (0.0..COPIED).contains(&s));
                let glyph =
                    if fresh.is_some() { crate::icon::CHECK_CIRCLE } else { crate::icon::COPY };
                if let Some(since) = fresh {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs_f64(COPIED - since));
                }
                // Flat as a toast's close key is.
                let key = crate::button::bare(ui, glyph, "Copy");
                if key.clicked() {
                    ui.ctx().copy_text(text.to_owned());
                    ui.data_mut(|d| d.insert_temp(id, now));
                }
                match offer {
                    Offer::Copy => None,
                    Offer::Run { running: true, .. } => {
                        let (cell, _) = ui.allocate_exact_size(Vec2::splat(t.row), Sense::hover());
                        let ring = Rect::from_center_size(cell.center(), Vec2::splat(SMALL));
                        crate::spinner::ring(ui, ring, t.muted, None);
                        None
                    }
                    Offer::Run { value, running: false } => {
                        let key = crate::button::bare(ui, crate::icon::PLAY, "Run");
                        key.clicked().then_some(value)
                    }
                    Offer::Open => {
                        let key = crate::button::bare(
                            ui,
                            crate::icon::ARROW_SQUARE_OUT,
                            "Open in Browser",
                        );
                        if key.clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(text));
                        }
                        None
                    }
                }
            })
            .inner
        })
        .inner
}

/// Draws the rule that stands between a [`copyable`]'s text and its keys.
///
/// The text is as far from the rule as the first key's glyph is, which stands in a cell wider than itself.
fn separator(ui: &mut Ui, t: &theme::Theme) {
    ui.add_space(key_room(t));
    let (cell, _) = ui.allocate_exact_size(Vec2::new(1.0, t.row), Sense::hover());
    let y = egui::Rangef::new(cell.top() + t.row * 0.2, cell.bottom() - t.row * 0.2);
    ui.painter().vline(cell.center().x, y, Stroke::new(1.0, t.line));
}

/// Measures the room at each side of a key's glyph in its cell.
pub(crate) fn key_room(t: &theme::Theme) -> f32 {
    ((t.row - HINT) * 0.5).round()
}

/// Measures a [`copyable`] box's inset.
fn copyable_margin(t: &theme::Theme) -> Margin {
    Margin { left: t.gap as i8, right: 2, top: 2, bottom: 2 }
}

/// Measures the width of a [`copyable`] of `text` with `keys` keys at its end.
pub(crate) fn copyable_width(ui: &Ui, text: &str, keys: usize) -> f32 {
    copyable_width_in(ui, text, keys, copyable_margin(&theme(ui)))
}

/// Measures the width of a [`copyable_in`] of `text` with `keys` keys and the box's `margin`.
pub(crate) fn copyable_width_in(ui: &Ui, text: &str, keys: usize, margin: Margin) -> f32 {
    let t = theme(ui);
    let font = FontId::monospace(HINT);
    let natural = ui.fonts_mut(|f| f.layout_no_wrap(text.into(), font, t.text)).size().x.ceil();
    // The separator is one point wide, with room before and after.
    let separator = key_room(&t) + 1.0 + t.gap * 0.5;
    natural + separator + (t.gap * 0.5 + t.row) * keys as f32 + margin.sum().x
}

impl<T> Offer<T> {
    /// Counts the keys that a [`copyable`] of the offer ends in, including the copy key.
    pub(crate) fn keys(&self) -> usize {
        match self {
            Offer::Copy => 1,
            Offer::Run { .. } | Offer::Open => 2,
        }
    }
}

#[cfg(test)]
mod tests;

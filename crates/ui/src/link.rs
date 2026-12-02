//! Links, underlined under the pointer, in the accent or among muted words.

use crate::markup::{coded, message};
use crate::theme;
use crate::theme::{BODY, HINT, SMALL};
use egui::text::TextFormat;
use egui::{Color32, FontId, Response, Sense, Ui};

/// A hint-sized link underlined in `muted`, and in the accent under a pointing hand.
pub(crate) fn muted_link(ui: &mut Ui, text: &str) -> Response {
    let rest = theme(ui).muted;
    underlined(ui, text, (HINT, false), rest, true)
}

/// A hint-sized link in `muted` among a card's words, such as a note's location or a web address.
pub(crate) fn quiet_link(ui: &mut Ui, text: &str) -> Response {
    let rest = theme(ui).muted;
    underlined(ui, text, (HINT, false), rest, false)
}

/// A small link in `subtle` in a card's foot.
pub(crate) fn web_link(ui: &mut Ui, text: &str) -> Response {
    let rest = theme(ui).subtle;
    underlined(ui, text, (SMALL, true), rest, false)
}

/// A hint-sized [`link`], such as an action in a server's popover.
pub(crate) fn action_link(ui: &mut Ui, text: &str) -> Response {
    let rest = theme(ui).accent;
    underlined(ui, text, (HINT, false), rest, false)
}

/// A body-sized link in the accent, such as a toast's action.
///
/// It is underlined only under the pointer.
/// Its spans between backticks are code, as in a message.
pub(crate) fn link(ui: &mut Ui, text: &str) -> Response {
    let rest = theme(ui).accent;
    underlined(ui, text, (BODY, false), rest, false)
}

/// Measures how wide [`link`] draws `text` on one line.
pub(crate) fn link_width(ui: &Ui, text: &str) -> f32 {
    let job = coded(text, FontId::proportional(BODY), Color32::PLACEHOLDER);
    ui.fonts_mut(|fonts| fonts.layout_job(job)).size().x
}

/// Measures how far below its top [`link`] draws the first baseline of `text`.
///
/// A link with code in it is taller than one without, so a row of links lines them up by this rather than by their tops.
pub(crate) fn link_baseline(ui: &Ui, text: &str) -> f32 {
    let job = coded(text, FontId::proportional(BODY), Color32::PLACEHOLDER);
    crate::text::baseline(&ui.fonts_mut(|fonts| fonts.layout_job(job))).unwrap_or(0.0)
}

/// Draws a link of `text` at `size` in `rest`.
///
/// Where `ruled`, the link is also underlined at rest. Where `web`, a glyph after the text says that it opens a browser.
///
/// The label wraps.
fn underlined(
    ui: &mut Ui,
    text: &str,
    (size, web): (f32, bool),
    rest: Color32,
    ruled: bool,
) -> Response {
    let t = theme(ui);
    // Its words are in the placeholder, which the paint fills with the color of its state, and its backticks in `subtle`.
    let mut job = message(text, FontId::proportional(size), Color32::PLACEHOLDER, &t);
    if web {
        let glyph = TextFormat::simple(FontId::new(size, theme::icons()), Color32::PLACEHOLDER);
        job.append(crate::icon::ARROW_SQUARE_OUT, size * 0.25, glyph);
    }
    job.wrap.max_width = ui.available_width();
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());
    let color = if response.hovered() { t.accent } else { rest };
    for row in galley.rows.iter().filter(|_| ruled || response.hovered()) {
        let row = row.rect().translate(rect.min.to_vec2());
        ui.painter().hline(row.x_range(), row.bottom(), egui::Stroke::new(1.0, color));
    }
    ui.painter().galley(rect.min, galley, color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

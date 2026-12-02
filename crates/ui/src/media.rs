//! The card that stands for a sound or a video among a document's images or a notebook's outputs.
//!
//! The card shows the clip's name and the words that the caller gives, such as the codec and the length, on one
//! sunken line. A click on the card opens the clip.

use std::sync::Arc;

use egui::text::TextFormat;
use egui::{FontId, Galley, Rect, Response, Sense, Ui, Vec2, vec2};

use crate::theme::{self, HINT};

/// The kind of a clip that is heard or watched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Media {
    Audio,
    Video,
}

/// A media card laid out for its row.
pub(crate) struct MediaCard {
    name: Arc<Galley>,
    about: Option<Arc<Galley>>,
    pub(crate) size: Vec2,
}

/// Lays out the card of `name` and `about` on a row `room` points wide.
///
/// The name keeps its room first, and `about` is cut to the room left.
pub(crate) fn media_card_layout(ui: &Ui, name: &str, about: Option<&str>, room: f32) -> MediaCard {
    let t = theme::theme(ui);
    let inner = (room - t.gap * 2.0 - t.row - t.gap * 0.5).max(1.0);
    let body = FontId::new(HINT, theme::semibold());
    let name = crate::text::elided(ui, name, TextFormat::simple(body, t.text), inner);
    let left = inner - name.size().x - t.gap;
    let about = about.filter(|about| !about.is_empty() && left > t.row).map(|about| {
        let format = TextFormat::simple(FontId::proportional(HINT), t.muted);
        crate::text::elided(ui, about, format, left)
    });
    let text = name.size().x + about.as_ref().map_or(0.0, |about| t.gap + about.size().x);
    let width = (t.gap * 2.0 + t.row + t.gap * 0.5 + text).min(room.max(1.0));
    MediaCard { name, about, size: vec2(width, t.row + t.gap) }
}

/// Paints `card` in `rect`.
pub(crate) fn paint_media_card(ui: &Ui, rect: Rect, card: &MediaCard, hovered: bool) {
    let t = theme::theme(ui);
    let fill = if hovered { t.line } else { t.sunken };
    ui.painter().rect_filled(rect, t.radius, fill);
    let middle = rect.center().y;
    let glyph = crate::layout::square(rect.left() + t.gap, middle, t.row);
    crate::glyph::glyph(ui, glyph, crate::icon::PLAY, HINT, if hovered { t.text } else { t.muted });
    let x = glyph.right() + t.gap * 0.5;
    let name_at = crate::text::left_center(x, middle, &card.name);
    ui.painter().galley(name_at, Arc::clone(&card.name), t.text);
    if let Some(about) = &card.about {
        let at = crate::text::left_center(name_at.x + card.name.size().x + t.gap, middle, about);
        ui.painter().galley(at, Arc::clone(about), t.muted);
    }
}

/// Draws the card of a clip named `name` and the words `about` it.
///
/// Its response is clicked where the clip should open.
pub fn media_card(ui: &mut Ui, name: &str, about: Option<&str>) -> Response {
    let card = media_card_layout(ui, name, about, ui.available_width());
    let (rect, response) = ui.allocate_exact_size(card.size, Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    paint_media_card(ui, rect, &card, response.hovered());
    response
}

//! Rows, columns and scroll areas.

use crate::theme;
use egui::{Color32, Margin, Pos2, Rect, Response, Sense, Ui, UiBuilder, Vec2};

/// Allocates a row of a list across the width of `ui`.
pub(crate) fn allocate_row(ui: &mut Ui, sense: Sense) -> (Rect, Response) {
    ui.allocate_exact_size(Vec2::new(ui.available_width(), theme(ui).row), sense)
}

/// Fills the band of the row `rect` with `ground` across all that `ui` shows, and returns the band.
pub(crate) fn ground_row(ui: &Ui, rect: Rect, ground: Option<Color32>) -> Rect {
    let band = Rect::from_x_y_ranges(ui.clip_rect().x_range(), rect.y_range());
    if let Some(ground) = ground {
        ui.painter().rect_filled(band, egui::CornerRadius::ZERO, ground);
    }
    band
}

/// Returns a square of `side` with its left edge at `left` and its middle at height `middle`.
pub(crate) fn square(left: f32, middle: f32, side: f32) -> Rect {
    Rect::from_min_size(egui::pos2(left, middle - side * 0.5), Vec2::splat(side))
}

/// Lists the corners of `rect` clockwise from its top left.
pub(crate) fn corners(rect: Rect) -> [Pos2; 4] {
    [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()]
}

/// Draws what `add` draws in a column as wide as `ui`, set in from each side as far as from the top.
pub fn inset_column<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let t = theme(ui);
    let inset = t.gap * 4.0;
    let width = (ui.available_width() - inset * 2.0).max(0.0);
    ui.add_space(inset);
    let at = Rect::from_min_size(ui.cursor().min + Vec2::new(inset, 0.0), Vec2::new(width, 0.0));
    let column = ui.scope_builder(UiBuilder::new().max_rect(at), |ui| {
        ui.set_width(width);
        add(ui)
    });
    ui.add_space(inset);
    column.inner
}

/// A vertical scroll area with a gap at the right.
pub fn scrolled(ui: &Ui) -> egui::ScrollArea {
    let right = theme(ui).gap as i8;
    egui::ScrollArea::vertical().content_margin(Margin { right, ..Margin::ZERO })
}

/// Draws a column `width` wide centered in the rest of the page.
///
/// A pass whose contents change height is discarded, so the column never shows at the offset of its old height.
pub fn centered(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    let id = ui.scope_id().with("centered");
    let height: f32 = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let room = ui.available_size();
    let width = width.min(room.x);
    let offset = Vec2::new((room.x - width) * 0.5, ((room.y - height) * 0.5).max(0.0));
    let at = Rect::from_min_size(ui.cursor().min + offset, Vec2::new(width, room.y - offset.y));
    let inner = ui.scope_builder(UiBuilder::new().max_rect(at), |ui| {
        ui.set_width(width);
        add(ui);
    });
    let stood = inner.response.rect.height();
    if (stood - height).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, stood));
        ui.ctx().request_discard("a centered column changed height");
    }
}

#[cfg(test)]
mod tests;

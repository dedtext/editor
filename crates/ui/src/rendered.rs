//! Text and equations drawn from their source.

use crate::output::failure;
use crate::theme;
use egui::{Frame, Response, Sense, Ui};

/// Draws `add` as the rendering of a text that a click edits.
///
/// The response's rect is the box that a block's outline would take. The box is as wide as a block, and reaches as far
/// past the text above and below as the text is set in from the block's left edge. The caller outlines it with
/// [`crate::code::focus_ring`] under the pointer, as a block of code is outlined.
pub fn rendered(ui: &mut Ui, add: impl FnOnce(&mut Ui)) -> Response {
    let left = egui::Margin { left: crate::inset(ui).left, ..egui::Margin::ZERO };
    let inner = Frame::NONE.inner_margin(left).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    let response = inner.response.interact(Sense::click());
    let rect = response.rect.expand2(egui::vec2(0.0, f32::from(left.left)));
    response.with_new_rect(rect)
}

/// A typeset equation from `image`.
///
/// It is tinted rather than rendered in a color. A gap above the equation matches the gap that a block keeps below.
pub fn equation(ui: &mut Ui, image: &egui::TextureHandle) -> Response {
    let t = theme(ui);
    let size = image.resolution_vec2() / ui.ctx().pixels_per_point();
    displayed(ui, |ui| ui.add(egui::Image::new((image.id(), size)).tint(t.text)))
}

/// Why an equation could not be typeset, drawn in its place as a [`failure`] with the same gap above as an [`equation`].
pub fn unset(ui: &mut Ui, why: &str) -> Response {
    displayed(ui, |ui| failure(ui, why, false))
}

/// Draws `add` in a display's block.
fn displayed(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> Response) -> Response {
    let margin = egui::Margin { top: theme(ui).gap.round() as i8, ..egui::Margin::ZERO };
    Frame::NONE.inner_margin(margin).show(ui, add).inner
}

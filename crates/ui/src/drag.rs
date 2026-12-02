//! A drag and drop between the parts of one window, such as a tab along its band or a file onto a folder.

use std::any::Any;
use std::sync::Arc;

use egui::{CursorIcon, DragAndDrop, Order, Response, Stroke, Ui};

use crate::theme::theme;

mod picture;

pub use picture::{
    Picture, awaits_picture, ghost_picture, hide_overhanging_ghost, overhangs, window_picture,
};

/// The place where a payload lands on a target that accepts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Landing {
    /// Before the target in a row.
    Before,
    /// After the target in a row.
    After,
    /// Above the target in a column.
    Above,
    /// Below the target in a column.
    Below,
    /// Into the target, such as a folder.
    Onto,
}

/// The opacity of a ghost.
pub(crate) const SEE_THROUGH: f32 = 0.75;

/// The ghost that follows the pointer while a payload is dragged.
pub enum Ghost {
    /// A tree's row of the entry and the name `depth` folders deep, cut down to its glyph and name.
    Row { entry: crate::tree::Entry, name: String, depth: usize },
    /// The source itself.
    Lifted,
}

/// Makes `response` the source of a drag that carries the payload that `start` gives.
pub fn source<P: Any + Send + Sync>(
    ui: &Ui,
    response: &Response,
    start: impl FnOnce() -> Option<(P, Ghost)>,
) {
    let (ctx, id) = (ui.ctx(), response.id.with("ghost"));
    if response.drag_started()
        && let Some((payload, ghost)) = start()
    {
        DragAndDrop::set_payload(ctx, payload);
        picture::forget(ctx);
        ctx.data_mut(|d| d.insert_temp(id, Arc::new(ghost)));
    }
    if !response.dragged() || !DragAndDrop::has_payload_of_type::<P>(ctx) {
        return;
    }
    let ghost = ctx.data(|d| d.get_temp::<Arc<Ghost>>(id));
    let (Some(ghost), Some(at)) = (ghost, ctx.pointer_interact_pos()) else {
        return;
    };
    match &*ghost {
        Ghost::Row { entry, name, depth } => {
            let Some(from) = ctx.input(|i| i.pointer.press_origin()) else { return };
            let row = (response.rect, *depth);
            let poses = picture::poses(ctx);
            // The picture is taken of an opaque ghost over its row, wholly inside the window.
            let (at, opacity) = if poses { (from, 1.0) } else { (at, picture::opacity(ctx)) };
            let ghost =
                crate::tree::lifted_entry(ui, id, row, (*entry, name), (at - from, at), opacity);
            if poses {
                picture::take(ui, ghost);
            }
        }
        Ghost::Lifted => {}
    }
}

/// Draws `add` under the pointer while the source of `id` drags.
///
/// The source keeps its place, which stays empty while the source is lifted. The grabbed point stays under the
/// pointer, and whatever lies under the source shows through.
///
/// `add` is passed whether the source is lifted.
pub fn lifted<P: Any + Send + Sync, R>(
    ui: &mut Ui,
    id: egui::Id,
    add: impl FnOnce(&mut Ui, bool) -> R,
) -> R {
    let ctx = ui.ctx().clone();
    // The drag ends only after the frame of its release, which already draws the source in its place.
    let released = ctx.input(|i| i.pointer.any_released());
    if released || !ctx.is_being_dragged(id) || !DragAndDrop::has_payload_of_type::<P>(&ctx) {
        return add(ui, false);
    }
    // The picture is taken of an opaque source in its place, wholly inside the window.
    let poses = picture::poses(&ctx);
    let layer = egui::LayerId::new(Order::Tooltip, id.with("lifted"));
    let lifted = ui.scope_builder(egui::UiBuilder::new().layer_id(layer), |ui| {
        // The source may be cut off by a scrolled strip, which must not cut off its ghost.
        ui.set_clip_rect(ctx.content_rect());
        ui.set_opacity(if poses { 1.0 } else { picture::opacity(&ctx) });
        add(ui, true)
    });
    if poses {
        picture::take(ui, lifted.response.rect);
        return lifted.inner;
    }
    let (from, to) = ctx.input(|i| (i.pointer.press_origin(), i.pointer.interact_pos()));
    if let (Some(from), Some(to)) = (from, to) {
        ctx.transform_layer_shapes(layer, egui::emath::TSTransform::from_translation(to - from));
    }
    lifted.inner
}

/// Marks where a `P` payload over `response` lands and returns the payload on drop.
///
/// A target that `landing` refuses, by `None`, shows the cursor that forbids a drop and returns nothing.
pub fn target<P: Any + Send + Sync>(
    ui: &Ui,
    response: &Response,
    landing: impl FnOnce(&P) -> Option<Landing>,
) -> Option<(Arc<P>, Landing)> {
    target_in(ui, response, response.rect, landing)
}

/// Marks the part `rect` of `response` where a payload of type `P` lands.
pub fn target_in<P: Any + Send + Sync>(
    ui: &Ui,
    response: &Response,
    rect: egui::Rect,
    landing: impl FnOnce(&P) -> Option<Landing>,
) -> Option<(Arc<P>, Landing)> {
    let payload = response.dnd_hover_payload::<P>()?;
    let Some(landing) = landing(&payload) else {
        ui.ctx().set_cursor_icon(CursorIcon::NoDrop);
        return None;
    };
    let t = theme(ui);
    let stroke = Stroke::new(2.0, t.mark);
    let rule = |x: f32| _ = ui.painter().vline(x, rect.y_range(), stroke);
    // A line between rows of a column reaches the pane's edges, as the rows' bands do.
    let across = |y: f32| _ = ui.painter().hline(ui.clip_rect().x_range(), y, stroke);
    match landing {
        Landing::Before => rule(rect.left() + 1.0),
        Landing::After => rule(rect.right() - 1.0),
        Landing::Above => across(rect.top() + 1.0),
        Landing::Below => across(rect.bottom() - 1.0),
        Landing::Onto => onto(ui, rect),
    }
    Some((response.dnd_release_payload::<P>()?, landing))
}

/// Washes `rect` in the selection's tint for a drop that egui does not carry.
pub fn onto(ui: &Ui, rect: egui::Rect) {
    let (fill, stroke) = (ui.visuals().selection.bg_fill, ui.visuals().selection.stroke);
    ui.painter().rect(rect, theme(ui).radius, fill, stroke, egui::StrokeKind::Inside);
}

#[cfg(test)]
mod tests {
    use egui::Event;

    use crate::fixtures::WINDOW;
    use crate::testing::{Screen, button, drag_frames};
    use crate::*;

    #[test]
    fn a_file_row_dragged_lifts_its_name_and_badge_under_the_pointer_and_lets_them_go_on_release() {
        let screen = Screen::new(WINDOW);
        let tag = tree::Tag { mark: tree::Mark::Text("py"), hue: Hue::Blue };
        let entry = tree::Entry::File { tag: Some(tag) };
        let draw = |events: Vec<Event>| {
            screen.draw(events, |ui| {
                let marks = tree::Marks::default();
                let none = tree::Highlight::None;
                let (row, _) = tree::entry(ui, none, 1, entry, "main.py", marks);
                let row = row.interact(egui::Sense::drag());
                let name = "main.py".to_owned();
                drag::source(ui, &row, || Some(((), drag::Ghost::Row { entry, name, depth: 1 })));
            })
        };
        let from = draw(Vec::new()).find("main.py").rect.center();
        let to = from + egui::vec2(40.0, 120.0);
        let shot = drag_frames(from, to).into_iter().map(draw).reduce(|_, frame| frame).unwrap();
        assert_eq!(shot.count("main.py"), 2, "the row and its ghost");
        assert_eq!(shot.count("py"), 2, "the badge on the row and on its ghost");
        let lifted = shot.texts.iter().filter(|p| p.text == "main.py").map(|p| p.rect.center());
        assert!(
            lifted.clone().any(|at| at.distance(to) < 4.0),
            "the ghost's name under the pointer"
        );
        let shot = draw(vec![button(to, false)]);
        assert_eq!(shot.count("main.py"), 1, "no ghost once let go");
    }
}

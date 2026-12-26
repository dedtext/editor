//! A part of the window drawn in a borderless window over a native view.
//!
//! A native view in the window covers whatever egui draws there, but not another window. The overlay's window is
//! transparent, has room around its content for the content's shadow, and takes the size that its content last drew.
//! The overlay floats over other windows only while the editor is in front, so the overlay never covers another app.

use egui::{
    Align, Align2, Id, Pos2, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId, WindowLevel,
};

/// The placement and the names of an overlay's content.
pub struct Overlay {
    /// The id that keys the overlay's window and its remembered size.
    pub id: Id,
    /// The id of the area that the content draws.
    pub area: Id,
    /// The point of the window where the content's `pivot` sits.
    pub corner: Pos2,
    pub pivot: Align2,
    /// Whether the overlay's window takes the keys.
    pub focus: bool,
}

/// Titles the native window of each overlay over the window of `parent`.
pub fn title(parent: ViewportId) -> String {
    format!("Overlay of {:016x}", parent.0.value())
}

/// Draws the content of `add` in the overlay's own window.
///
/// `add` draws an area named [`Overlay::area`], with the area's `pivot` at the given point in the overlay's points.
/// The result is none where the platform does not say where the window is, as on Wayland, and the caller draws in the window.
pub fn show<R>(ui: &Ui, overlay: Overlay, add: impl FnOnce(&mut Ui, Pos2) -> R) -> Option<R> {
    let ctx = ui.ctx().clone();
    let (inner, focused) =
        ctx.input(|i| (i.viewport().inner_rect, i.viewport().focused.unwrap_or(false)));
    let inner = inner?;
    let Overlay { id, area, corner, pivot, focus } = overlay;
    // Each window of the process has an overlay of its own, under it.
    let (parent, id) = (ctx.viewport_id(), id.with(ctx.viewport_id()));
    let (size_id, focus_id, frame_id) = (id.with("size"), id.with("focused"), id.with("frame"));
    let frame = ctx.cumulative_frame_nr();
    // An overlay that was not shown on the last frame starts without the keys, whatever its window had when it closed.
    let (size, own_focus) = ctx.data_mut(|data| {
        let shown_last_frame = data.get_temp::<u64>(frame_id).is_some_and(|last| last + 1 >= frame);
        data.insert_temp(frame_id, frame);
        if !shown_last_frame {
            data.insert_temp(focus_id, false);
        }
        let size = data.get_temp::<Vec2>(size_id).unwrap_or(Vec2::splat(1.0));
        (size, data.get_temp::<bool>(focus_id).unwrap_or(false))
    });
    let level = if focused || own_focus { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal };
    let shadow = ctx.global_style().visuals.popup_shadow.margin();
    let content = pivot.anchor_size(inner.min + corner.to_vec2(), size);
    let builder = ViewportBuilder::default()
        .with_title(title(parent))
        .with_decorations(false)
        .with_transparent(true)
        // macOS would trace its own shadow around the content, a hard ring outside the shadow that egui draws.
        .with_has_shadow(false)
        .with_resizable(false)
        .with_taskbar(false)
        .with_active(false)
        .with_window_level(level)
        .with_position(content.min - shadow.left_top())
        .with_inner_size(size + shadow.sum());
    let viewport = ViewportId::from_hash_of(id);
    // egui takes a closure that it may call again, and the content draws once a frame.
    let mut add = Some(add);
    ctx.show_viewport_immediate(viewport, builder, |ui, _| {
        // The content's pivot moves in from each edge that it touches by the room for the shadow on that edge.
        let inset = |align: Align, before: f32, after: f32| match align {
            Align::Min => before,
            Align::Center => 0.0,
            Align::Max => -after,
        };
        let inset = Vec2::new(
            inset(pivot.x(), shadow.left, shadow.right),
            inset(pivot.y(), shadow.top, shadow.bottom),
        );
        let corner = pivot.pos_in_rect(&ui.ctx().content_rect()) + inset;
        let shown = add.take().map(|add| add(ui, corner));
        let drawn = ui.ctx().memory(|memory| memory.area_rect(area)).map(|rect| rect.size());
        let resized = drawn.filter(|drawn| *drawn != size);
        let now_focused = ui.input(|i| i.viewport().focused.unwrap_or(false));
        // Nothing in a closure of the context may call the context, whose lock the closure holds.
        ui.ctx().data_mut(|data| {
            if let Some(resized) = resized {
                data.insert_temp(size_id, resized);
            }
            data.insert_temp(focus_id, now_focused);
        });
        if resized.is_some() {
            ui.ctx().request_repaint_of(parent);
        }
        // The window takes the keys a few frames after it is made, and each of those frames is asked for here.
        if focus && !now_focused {
            ui.ctx().send_viewport_cmd(ViewportCommand::Focus);
            ui.ctx().request_repaint_of(parent);
        }
        shown
    })
}

/// Whether the window of the overlay `id` over the window drawing now had the keys on its last frame.
pub fn focused(ctx: &egui::Context, id: Id) -> bool {
    let focused = id.with(ctx.viewport_id()).with("focused");
    ctx.data(|data| data.get_temp::<bool>(focused)).unwrap_or(false)
}

/// Gives the keys back to the window that is drawing now.
pub(crate) fn give_back_keys(ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Focus);
}

#[cfg(test)]
mod tests {
    use egui::{Pos2, Rect, pos2};

    use super::*;
    use crate::fixtures::WINDOW;
    use crate::testing;

    /// Draws a frame of a window at `origin` with the overlay `id` at `corner`.
    fn draw(
        ctx: &egui::Context,
        id: Id,
        (origin, corner): (Pos2, Pos2),
        mut add: impl FnMut(&mut Ui, Pos2),
    ) {
        let mut input = testing::input_at(WINDOW, Vec::new());
        input.viewports.entry(ViewportId::ROOT).or_default().inner_rect =
            Some(Rect::from_min_size(origin, WINDOW));
        testing::draw(ctx, input, |ui| {
            let (area, pivot) = (id.with("area"), Align2::RIGHT_TOP);
            show(ui, Overlay { id, area, corner, pivot, focus: true }, &mut add);
        });
    }

    #[test]
    fn an_overlay_settles_its_size_without_waiting_on_the_window() {
        let (ctx, id) = (testing::context(), Id::unique("overlay"));
        for _ in 0..3 {
            draw(&ctx, id, (pos2(100.0, 100.0), pos2(400.0, 40.0)), |ui, corner| {
                egui::Area::new(id.with("area"))
                    .pivot(Align2::RIGHT_TOP)
                    .fixed_pos(corner)
                    .show(ui.ctx(), |ui| ui.label("content"));
            });
        }
        let size = ctx.data(|data| data.get_temp::<Vec2>(id.with(ViewportId::ROOT).with("size")));
        assert!(size.is_some_and(|size| size.x > 1.0 && size.y > 1.0), "{size:?}");
    }

    #[test]
    fn an_overlay_that_was_closed_forgets_that_its_window_had_the_keys() {
        let (ctx, id) = (testing::context(), Id::unique("overlay"));
        ctx.data_mut(|data| data.insert_temp(id.with(ViewportId::ROOT).with("focused"), true));
        assert!(focused(&ctx, id));
        draw(&ctx, id, (Pos2::ZERO, pos2(100.0, 100.0)), |_, _| ());
        assert!(!focused(&ctx, id));
    }
}

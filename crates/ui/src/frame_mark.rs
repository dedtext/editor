//! Marks of what each viewport drew on its latest frames.
//!
//! egui counts frames and passes for each viewport, but every viewport shares egui memory. A count from one viewport
//! means nothing in another, so store a count only under an id from [`id`].

use egui::{Context, Id};

/// Salts `name` with the viewport that draws now.
pub(crate) fn id(ctx: &Context, name: &'static str) -> Id {
    Id::unique(name).with(ctx.viewport_id())
}

/// Marks `name` on this frame of the viewport that draws now.
pub(crate) fn mark(ctx: &Context, name: &'static str) {
    let (id, frame) = (id(ctx, name), ctx.cumulative_frame_nr());
    ctx.data_mut(|d| d.insert_temp(id, frame));
}

/// Whether the viewport that draws now marked `name` on this frame or the last.
pub(crate) fn marked(ctx: &Context, name: &'static str) -> bool {
    let id = id(ctx, name);
    let frame = ctx.data(|d| d.get_temp::<u64>(id));
    frame.is_some_and(|frame| frame + 1 >= ctx.cumulative_frame_nr())
}

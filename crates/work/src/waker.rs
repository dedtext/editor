//! A handle that wakes one viewport from any thread.

use std::time::Duration;

/// Wakes the viewport that was drawing at its creation, or ROOT where none was.
///
/// A `request_repaint` from another thread wakes ROOT, so a window in another viewport would miss the wake.
#[derive(Clone)]
pub struct Waker {
    ctx: egui::Context,
    viewport: egui::ViewportId,
}

impl Waker {
    pub fn new(ctx: &egui::Context) -> Waker {
        Waker::with_viewport(ctx, ctx.viewport_id())
    }

    /// Makes a waker of `viewport`, whichever viewport is drawing now.
    pub fn with_viewport(ctx: &egui::Context, viewport: egui::ViewportId) -> Waker {
        Waker { ctx: ctx.clone(), viewport }
    }

    /// Requests a frame of its viewport.
    pub fn wake(&self) {
        self.ctx.request_repaint_of(self.viewport());
    }

    /// Requests a frame of its viewport within `after`.
    pub fn wake_after(&self, after: Duration) {
        self.ctx.request_repaint_after_for(after, self.viewport());
    }

    pub fn ctx(&self) -> &egui::Context {
        &self.ctx
    }

    /// Follows the moves of [`move_viewport`] to the viewport that the waker wakes now.
    pub fn viewport(&self) -> egui::ViewportId {
        let moved = MOVED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut viewport = self.viewport;
        while let Some(&(_, to)) = moved.iter().find(|(from, _)| *from == viewport) {
            viewport = to;
        }
        viewport
    }
}

/// The viewports whose wakes go to another viewport. A window that moves takes its wakes along.
static MOVED: std::sync::Mutex<Vec<(egui::ViewportId, egui::ViewportId)>> =
    std::sync::Mutex::new(Vec::new());

/// Sends the wakes of every waker of `from` to `to`.
pub fn move_viewport(from: egui::ViewportId, to: egui::ViewportId) {
    if from != to {
        MOVED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((from, to));
    }
}

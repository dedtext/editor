//! The strip down the right edge of a view that samples the whole of what the view scrolls through.
//!
//! A hex view and a table draw the same strip, each with the colors of its own samples.

use egui::{Color32, CornerRadius, Id, Painter, Rect, Response, Sense, Stroke, Ui, pos2, vec2};

use crate::theme::{Theme, theme};

/// The side in points of the handle on the strip.
pub(crate) const HANDLE: f32 = 6.0;

/// The width in points of the light edge around the handle and its line.
const EDGE: f32 = 0.75;

/// How far the center of the handle lies left of the strip.
///
/// The handle clears the strip by a point and a half of blue line.
pub(crate) const HANDLE_OUT: f32 = HANDLE / 2.0 + EDGE + 1.5;

/// Measures how wide the strip is.
pub(crate) fn width(t: &Theme) -> f32 {
    (t.gap * 1.5).round()
}

/// The height in points of a tick.
pub(crate) const TICK: f32 = 2.0;

/// Cuts the strip from the right edge of `page`.
pub(crate) fn strip(ui: &Ui, page: Rect) -> Rect {
    page.with_min_x(page.right() - width(&theme(ui)))
}

/// Fills `strip` with the color of each of `count` samples.
pub(crate) fn bands(
    painter: &Painter,
    strip: Rect,
    count: usize,
    color: impl Fn(usize) -> Color32,
) {
    if count == 0 {
        return;
    }
    let height = strip.height().max(1.0);
    // A band of at least a point for each sample, or a sample for each point where there are more of them.
    let bands = (height.floor() as usize).min(count).max(1);
    for b in 0..bands {
        let y0 = strip.top() + b as f32 * height / bands as f32;
        let y1 = strip.top() + (b + 1) as f32 * height / bands as f32;
        let rect = Rect::from_x_y_ranges(strip.x_range(), y0..=y1);
        painter.rect_filled(rect, CornerRadius::ZERO, color(b * count / bands));
    }
}

/// Marks the place `share` of the way down `strip`.
pub(crate) fn tick(painter: &Painter, strip: Rect, share: f32, color: Color32) {
    let y = strip.top() + share * strip.height().max(1.0);
    let rect = Rect::from_x_y_ranges(strip.x_range(), y..=y + TICK);
    painter.rect_filled(rect, CornerRadius::ZERO, color);
}

/// Draws a line across `strip` at the middle of the part in view.
///
/// `from` and `to` are the shares of the way down at which the part in view starts and ends.
pub(crate) fn handle(ui: &Ui, strip: Rect, (from, to): (f32, f32)) {
    let t = theme(ui);
    let height = strip.height().max(1.0);
    let y0 = strip.top() + from * height;
    let y1 = (strip.top() + to * height).min(strip.bottom());
    let radius = HANDLE / 2.0;
    // A strip shorter than the handle has the handle at its top.
    let middle = ((y0 + y1) / 2.0).min(strip.bottom() - radius).max(strip.top() + radius);
    let over = ui.painter().with_clip_rect(strip.expand2(vec2(2.0 * HANDLE, 0.0)));
    let handle = pos2(strip.left() - HANDLE_OUT, middle);
    // The handle and its line are drawn twice, in the light edge and then in the blue over it.
    let width = 2.0;
    for (color, grow) in [(t.handle_ring, EDGE), (t.handle, 0.0)] {
        let stroke = Stroke::new(width + 2.0 * grow, color);
        over.hline(handle.x..=strip.right(), middle, stroke);
        over.circle_filled(handle, radius + grow, color);
    }
}

/// Senses presses and drags on `strip` and its handle, and measures the share of the way down that is pressed.
///
/// The strip is never focused.
pub(crate) fn press(ui: &Ui, id: Id, strip: Rect) -> (Response, Option<f32>) {
    let reach = strip.with_min_x(strip.left() - HANDLE_OUT - HANDLE / 2.0 - EDGE);
    let response = ui.interact(reach, id, Sense::CLICK | Sense::DRAG);
    if response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    let pressed = response.is_pointer_button_down_on();
    let at = response.interact_pointer_pos().filter(|_| pressed).map(|pos| share(strip, pos.y));
    (response, at)
}

/// Measures the share of the way down `strip` at which `y` lies.
pub(crate) fn share(strip: Rect, y: f32) -> f32 {
    ((y - strip.top()) / strip.height().max(1.0)).clamp(0.0, 1.0)
}

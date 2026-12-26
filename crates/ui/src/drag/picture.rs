//! The pictures of a payload that is dragged out of the window.
//!
//! egui cannot draw outside the window. The window is captured once as a drag starts, and each picture is cut out of that capture.

use std::sync::{Arc, OnceLock};

use egui::{Color32, ColorImage, Pos2, Rect, Ui, Vec2, pos2, vec2};

use super::SEE_THROUGH;
use crate::theme::{Theme, theme};

/// The smallest size of the picture of a window, in points.
const WINDOW: Vec2 = vec2(240.0, 160.0);

/// The width at the left of the picture of a window for the dots of its buttons, in points.
const BUTTONS: f32 = 46.0;

/// The radius of the dot of a window's button, in points.
const DOT: f32 = 3.0;

/// The step from the center of one dot to the next, in points.
const DOT_STEP: f32 = 10.0;

/// The frames that a drag waits for its picture at the window's edge.
const PATIENCE: u64 = 15;

/// A picture that follows the pointer outside the window.
#[non_exhaustive]
pub struct Picture {
    pub image: ColorImage,
    /// The pixels in each point.
    pub scale: f32,
    /// The point of the picture that stays under the pointer, in points from its top left.
    pub grab: Vec2,
}

/// The capture of the window as a drag started.
#[derive(Clone)]
struct Capture {
    /// The ghost's place in the window.
    ghost: Rect,
    /// The point where the pointer pressed.
    press: Pos2,
    /// The number of the frame that requested the capture.
    frame: u64,
    scale: f32,
    theme: Theme,
    /// The color of a tab band.
    band: Color32,
    /// The pixels of the window. They arrive after the frame.
    window: Arc<OnceLock<Arc<ColorImage>>>,
}

fn id() -> egui::Id {
    egui::Id::unique("drag capture")
}

/// Drops the capture of the last drag.
pub(super) fn forget(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Capture>(id()));
    hide_overhanging_ghost(ctx, false);
}

/// Whether the ghost stays in its place for the capture.
///
/// The platform captures the frame after the one that asks for it, so the ghost poses for both.
pub(super) fn poses(ctx: &egui::Context) -> bool {
    capture(ctx).is_none_or(|capture| ctx.cumulative_frame_nr() <= capture.frame + 1)
}

/// Whether the picture of the drag in progress is still to arrive.
///
/// It gives up after [`PATIENCE`] frames, as where the platform does not capture the window.
pub fn awaits_picture(ctx: &egui::Context) -> bool {
    let awaits = capture(ctx).is_some_and(|capture| {
        let waited = ctx.cumulative_frame_nr().saturating_sub(capture.frame);
        capture.window.get().is_none() && waited < PATIENCE
    });
    if awaits {
        ctx.request_repaint();
    }
    awaits
}

fn capture(ctx: &egui::Context) -> Option<Capture> {
    ctx.data(|d| d.get_temp(id()))
}

/// Whether the ghost of a drag in this viewport reaches past the window's edge.
pub fn overhangs(ctx: &egui::Context) -> bool {
    let moved = ctx.input(|i| {
        let at = i.pointer.interact_pos().filter(|_| i.pointer.primary_down())?;
        Some(at - i.pointer.press_origin()?)
    });
    let ghost = moved.zip(capture(ctx)).map(|(moved, capture)| capture.ghost.translate(moved));
    egui::DragAndDrop::has_any_payload(ctx)
        && ghost.is_some_and(|ghost| !ctx.content_rect().contains_rect(ghost))
}

/// Sets whether egui hides a ghost that [`overhangs`] because the platform draws it.
pub fn hide_overhanging_ghost(ctx: &egui::Context, hidden: bool) {
    ctx.data_mut(|d| d.insert_temp(id(), hidden));
}

/// Hides the ghost that egui draws while the platform draws it.
pub(super) fn opacity(ctx: &egui::Context) -> f32 {
    let hidden = ctx.data(|d| d.get_temp::<bool>(id())).unwrap_or(false);
    if hidden && overhangs(ctx) { 0.0 } else { SEE_THROUGH }
}

/// Captures the window once for each drag. The ghost at `ghost` is opaque.
pub(super) fn take(ui: &Ui, ghost: Rect) {
    let ctx = ui.ctx();
    if capture(ctx).is_some() {
        return;
    }
    let Some(press) = ctx.input(|i| i.pointer.press_origin()) else { return };
    let window = Arc::new(OnceLock::new());
    let arrived = Arc::clone(&window);
    ctx.request_screenshot(move |image| _ = arrived.set(image));
    let (scale, band) = (ctx.pixels_per_point(), ui.visuals().panel_fill);
    let frame = ctx.cumulative_frame_nr();
    let capture = Capture { ghost, press, frame, scale, theme: theme(ui), band, window };
    ctx.data_mut(|d| d.insert_temp(id(), capture));
}

/// Cuts out the ghost of the drag in progress, or none where the capture has not arrived.
pub fn ghost_picture(ctx: &egui::Context) -> Option<Picture> {
    let capture = capture(ctx)?;
    let (mut image, grab) = capture.ghost()?;
    fade(&mut image);
    Some(Picture { image, scale: capture.scale, grab })
}

/// Draws a small window with the dragged tab over the page of `pane`.
///
/// The page is empty where `pane` is none, as for a tab that is not shown. The tab keeps its size, so the pointer
/// keeps it at the same point as in [`ghost_picture`].
pub fn window_picture(ctx: &egui::Context, pane: Option<Rect>) -> Option<Picture> {
    let capture = capture(ctx)?;
    let (tab, grab) = capture.ghost()?;
    let window = capture.window.get()?;
    let (scale, t) = (capture.scale, &capture.theme);
    let px = |points: f32| (points * scale).round() as usize;
    let [tab_width, band] = tab.resolution();
    let left = px(BUTTONS);
    let size = [px(WINDOW.x).max(left + tab_width + px(t.gap * 2.0)), px(WINDOW.y).max(band * 2)];
    let mut image = ColorImage::filled(size, t.bg);
    let hairline = px(1.0).max(1);
    for y in 0..band {
        let color = if y + hairline >= band { t.line } else { capture.band };
        row(&mut image, y).fill(color);
        row(&mut image, y)[left..left + tab_width].copy_from_slice(source_row(&tab, y));
    }
    let page = pane.map(|pane| pane.with_min_y(capture.ghost.bottom().max(pane.top())));
    if let Some(page) = page.and_then(|page| pixels(page, scale, window)) {
        shrink(window, page, &mut image, band);
    }
    for n in 0..3 {
        let x = BUTTONS * 0.5 + (n as f32 - 1.0) * DOT_STEP;
        let center = pos2(x * scale, band as f32 * 0.5);
        shade(&mut image, |at, color| {
            color.lerp_to_gamma(t.muted, covered(at.distance(center) - DOT * scale))
        });
    }
    let radius = f32::from(t.card_radius) * scale;
    let half = vec2(size[0] as f32, size[1] as f32) * 0.5;
    shade(&mut image, |at, color| {
        let past = (at - half.to_pos2()).abs() - half + Vec2::splat(radius);
        let edge = past.max(Vec2::ZERO).length() + past.x.max(past.y).min(0.0) - radius;
        let inside = covered(edge + hairline as f32);
        t.line.lerp_to_gamma(color, inside).gamma_multiply(covered(edge))
    });
    fade(&mut image);
    Some(Picture { image, scale, grab: grab + vec2(left as f32 / scale, 0.0) })
}

impl Capture {
    /// Cuts out the ghost and finds the point of it under the pointer.
    fn ghost(&self) -> Option<(ColorImage, Vec2)> {
        let window = self.window.get()?;
        let [min, size] = pixels(self.ghost, self.scale, window)?;
        let corner = pos2(min[0] as f32, min[1] as f32) / self.scale;
        Some((window.region_by_pixels(min, size), self.press - corner))
    }
}

/// Finds the first pixel and the size of the part of `image` under `rect`, or none where `rect` is outside of it.
fn pixels(rect: Rect, scale: f32, image: &ColorImage) -> Option<[[usize; 2]; 2]> {
    let [width, height] = image.resolution();
    let whole = Rect::from_min_size(Pos2::ZERO, vec2(width as f32, height as f32));
    let rect = (rect * scale).round().intersect(whole);
    let size = [rect.width().max(0.0) as usize, rect.height().max(0.0) as usize];
    (size[0] > 0 && size[1] > 0).then_some([[rect.min.x as usize, rect.min.y as usize], size])
}

fn row(image: &mut ColorImage, y: usize) -> &mut [Color32] {
    let width = image.width();
    &mut image.pixels_mut()[y * width..][..width]
}

fn source_row(image: &ColorImage, y: usize) -> &[Color32] {
    &image.pixels()[y * image.width()..][..image.width()]
}

/// Fits the part of `from` to the width of `to` below the row `top`.
///
/// Each pixel is the mean of those that it covers.
///
/// A part smaller than `to` keeps its size.
fn shrink(from: &ColorImage, [min, size]: [[usize; 2]; 2], to: &mut ColorImage, top: usize) {
    let ratio = (size[0] as f32 / to.width() as f32).max(1.0);
    let span = |n: usize, min: usize, size: usize| {
        let start = (n as f32 * ratio) as usize;
        let end = (((n + 1) as f32 * ratio) as usize).max(start + 1);
        (end <= size).then_some(min + start..min + end)
    };
    for y in top..to.height() {
        let Some(rows) = span(y - top, min[1], size[1]) else { break };
        for x in 0..to.width() {
            let Some(columns) = span(x, min[0], size[0]) else { break };
            let mut sum = [0u32; 4];
            for y in rows.clone() {
                for color in &source_row(from, y)[columns.clone()] {
                    sum.iter_mut().zip(color.to_array()).for_each(|(sum, c)| *sum += u32::from(c));
                }
            }
            let count = (rows.len() * columns.len()) as u32;
            let [r, g, b, a] = sum.map(|sum| (sum / count) as u8);
            row(to, y)[x] = Color32::from_rgba_premultiplied(r, g, b, a);
        }
    }
}

/// How much of a pixel lies inside an edge that is `distance` pixels away, negative inside.
fn covered(distance: f32) -> f32 {
    (0.5 - distance).clamp(0.0, 1.0)
}

/// Changes each pixel of `image` by its center and color.
fn shade(image: &mut ColorImage, change: impl Fn(Pos2, Color32) -> Color32) {
    for y in 0..image.height() {
        for (x, color) in row(image, y).iter_mut().enumerate() {
            *color = change(pos2(x as f32 + 0.5, y as f32 + 0.5), *color);
        }
    }
}

/// Makes `image` as see-through as a ghost in the window.
fn fade(image: &mut ColorImage) {
    image.pixels_mut().iter_mut().for_each(|color| *color = color.gamma_multiply(SEE_THROUGH));
}

#[cfg(test)]
mod tests {
    use egui::{Event, ViewportCommand};

    use super::*;
    use crate::fixtures::WINDOW as SIZE;
    use crate::testing::Screenshot;
    use crate::{band, testing};

    /// Draws a band of one tab.
    fn draw_band(ctx: &egui::Context, events: Vec<Event>) -> (Screenshot, Vec<ViewportCommand>) {
        let tab = band::Tab { label: "a.py", ..band::Tab::default() };
        let (shot, viewports) = testing::pass(ctx, testing::input_at(SIZE, events), |ui| {
            band::tabs_with_leading(ui, &mut 0, &[tab], band::Over::Code, |_| {}, |_| {});
        });
        (shot, viewports.into_values().flat_map(|viewport| viewport.commands).collect())
    }

    /// Drags the first tab of a band and answers each capture of the window with `color`.
    fn dragged(color: Color32) -> (egui::Context, usize) {
        let ctx = testing::context();
        let captures = std::cell::Cell::new(0);
        let draw = |events| {
            let (shot, commands) = draw_band(&ctx, events);
            for command in commands {
                if let ViewportCommand::Screenshot(callback) = command {
                    captures.set(captures.get() + 1);
                    let size = [SIZE.x as usize, SIZE.y as usize];
                    callback.complete(Arc::new(ColorImage::filled(size, color)));
                }
            }
            shot
        };
        let from = draw(Vec::new()).find("a.py").rect.center();
        draw(vec![Event::PointerMoved(from)]);
        draw(vec![testing::button(from, true)]);
        for n in 1..=5 {
            draw(vec![Event::PointerMoved(from + vec2(0.0, 20.0 * n as f32))]);
        }
        (ctx, captures.get())
    }

    #[test]
    fn a_ghost_stays_in_its_place_through_the_frame_after_the_capture_is_asked_for() {
        let ctx = testing::context();
        let draw = |events| {
            let (shot, commands) = draw_band(&ctx, events);
            let captures = commands.iter().filter(|c| matches!(c, ViewportCommand::Screenshot(_)));
            (shot.find("a.py").rect.center(), captures.count())
        };
        let from = draw(Vec::new()).0;
        draw(vec![Event::PointerMoved(from)]);
        draw(vec![testing::button(from, true)]);
        let step = vec2(0.0, 20.0);
        let mut frames = (1..=6).map(|n| draw(vec![Event::PointerMoved(from + step * n as f32)]));
        let request = frames.find(|(_, captures)| *captures > 0).unwrap();
        assert_eq!(request.0, from);
        assert_eq!(frames.next().unwrap().0, from, "the frame that is captured");
        assert!(frames.next().unwrap().0.y > from.y + step.y, "the ghost under the pointer");
    }

    #[test]
    fn a_drag_captures_the_window_once() {
        assert_eq!(dragged(Color32::RED).1, 1);
    }

    #[test]
    fn a_window_holds_the_tab_at_the_point_where_the_ghost_is_held() {
        let (ctx, _) = dragged(Color32::RED);
        let ghost = ghost_picture(&ctx).unwrap();
        let window = window_picture(&ctx, None).unwrap();
        let red = Color32::RED.gamma_multiply(SEE_THROUGH);
        assert!(ghost.image.pixels().iter().all(|color| *color == red));
        assert_eq!(window.grab - ghost.grab, vec2(BUTTONS, 0.0));
        let reds = window.image.pixels().iter().filter(|color| **color == red).count();
        assert!(reds > ghost.image.pixels().len() * 9 / 10, "{reds} pixels of the tab");
        assert_eq!(window.image.pixels()[0], Color32::TRANSPARENT, "a round corner");
    }

    #[test]
    fn a_window_shows_the_page_under_the_band_only_for_a_shown_tab() {
        let (ctx, _) = dragged(Color32::RED);
        let red = Color32::RED.gamma_multiply(SEE_THROUGH);
        let middle = |pane| {
            let image = window_picture(&ctx, pane).unwrap().image;
            source_row(&image, image.height() / 2)[image.width() / 2]
        };
        assert_eq!(middle(Some(Rect::from_min_size(Pos2::ZERO, SIZE))), red);
        assert_ne!(middle(None), red);
    }

    #[test]
    fn a_ghost_past_the_edge_is_left_to_the_platform_once_it_draws_it() {
        let (ctx, _) = dragged(Color32::RED);
        let input = |y| testing::input_at(SIZE, vec![Event::PointerMoved(pos2(60.0, y))]);
        let opacity_at = |y| {
            let mut seen = None;
            testing::draw(&ctx, input(y), |ui| {
                seen = Some((overhangs(ui.ctx()), opacity(ui.ctx())))
            });
            seen.unwrap()
        };
        assert_eq!(opacity_at(SIZE.y - 2.0), (true, SEE_THROUGH));
        hide_overhanging_ghost(&ctx, true);
        assert_eq!(opacity_at(SIZE.y - 2.0), (true, 0.0));
        assert_eq!(opacity_at(SIZE.y / 2.0), (false, SEE_THROUGH));
    }

    #[test]
    fn a_shrunk_page_averages_the_pixels_it_covers() {
        let mut from = ColorImage::filled([4, 2], Color32::BLACK);
        from.pixels_mut()[..2].fill(Color32::WHITE);
        let mut to = ColorImage::filled([2, 1], Color32::RED);
        shrink(&from, [[0, 0], [4, 2]], &mut to, 0);
        assert_eq!(to.pixels(), [Color32::from_gray(127), Color32::BLACK]);
    }
}

//! An image file shown whole in its tab, and an SVG shown as the other view of its text.

use std::time::Duration;

use egui::{Ui, Vec2};

use crate::media::images::{Image, Marquee, Svg};
use crate::media::is_image;
use crate::media::raster::is_heic;
use crate::window::Command;
use crate::workspace::paths::extension;

/// Whether the file at `path` shows as an image.
pub fn shows_image(path: &str) -> bool {
    is_image(path) || is_heic(path) || extension(path).is_some_and(|e| e == "svg")
}

/// Shows the page of an image that is not ready, blank for `delay` after `since`.
///
/// An image ready within this time shows at once, without a flash of "Opening…" or of a quick image first.
pub fn opening(ui: &mut Ui, since: f64, delay: Duration) {
    let left = since + delay.as_secs_f64() - ui.input(|i| i.time);
    match left > 0.0 {
        true => ui.ctx().request_repaint_after(Duration::from_secs_f64(left)),
        false => ui::loading(ui, "Opening…", Duration::ZERO),
    }
}

/// The scales that Zoom In and Zoom Out step through.
const ZOOMS: [f32; 13] = [0.0625, 0.125, 0.25, 0.33, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 8.0, 16.0];

/// The size at which a tab shows its image.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Zoom {
    pub scale: ui::Scale,
    /// The scale that the image was last drawn at.
    pub shown_scale: f32,
}

impl Zoom {
    /// Steps the scale to the next of [`ZOOMS`] in the direction of `larger`.
    pub fn step(&mut self, larger: bool) {
        let current = if self.shown_scale > 0.0 { self.shown_scale } else { 1.0 };
        let next = match larger {
            true => ZOOMS.iter().find(|&&z| z > current * 1.001).unwrap_or(&ZOOMS[ZOOMS.len() - 1]),
            false => ZOOMS.iter().rev().find(|&&z| z < current / 1.001).unwrap_or(&ZOOMS[0]),
        };
        self.scale = ui::Scale::Factor(*next);
    }

    /// The factor that an SVG is drawn at.
    pub fn drawing_factor(&self) -> f32 {
        let factor = match self.scale {
            ui::Scale::Auto => 1.0,
            ui::Scale::Fit => self.shown_scale,
            ui::Scale::Factor(factor) => factor,
        };
        let next = ZOOMS.iter().find(|&&z| z >= factor * 0.999);
        next.copied().unwrap_or(ZOOMS[ZOOMS.len() - 1]).max(1.0)
    }

    /// Zooms by the pinch factor `by` within the first and the last of [`ZOOMS`].
    pub fn pinch(&mut self, by: f32) {
        let current = if self.shown_scale > 0.0 { self.shown_scale } else { 1.0 };
        let scale = (current * by).clamp(ZOOMS[0], ZOOMS[ZOOMS.len() - 1]);
        self.scale = ui::Scale::Factor(scale);
        // The next step of a pinch, before this one is drawn, goes on from this one.
        self.shown_scale = scale;
    }

    /// Whether a step of zoom in the direction of `larger` changes the scale.
    pub fn steps(&self, larger: bool) -> bool {
        match larger {
            true => self.shown_scale < ZOOMS[ZOOMS.len() - 1] / 1.001,
            false => self.shown_scale > ZOOMS[0] * 1.001,
        }
    }
}

/// A tab's zoom, selection and animation start.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ViewState {
    pub zoom: Zoom,
    pub selection: Marquee,
    /// The time in seconds at which the animation started.
    pub start: Option<f64>,
}

/// A picker of the shape that the shape tool draws, or of the way that marks are drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Picker {
    Shape,
    Width,
    Stroke,
    Fill,
}

/// The drawing of marks on an image in a tab.
#[derive(Clone, Debug)]
pub(crate) struct Markup {
    /// The index in [`ui::sketch::WIDTHS`] of the width of the line.
    width: usize,
    /// The sketch. Its tool says what a drag does.
    pub(crate) sketch: ui::sketch::Sketch,
    /// The shape that the shape tool drew last.
    shape: ui::sketch::ShapeKind,
    /// The picker that is open and the rect that it opens from.
    open: Option<(Picker, egui::Rect)>,
    /// The width of a line in pixels for each width of [`ui::sketch::WIDTHS`].
    ///
    /// It is for the image that was drawn on last.
    scale: f32,
    /// The mark that was selected on the last frame.
    ///
    /// The next stroke takes the style of a mark once the mark is selected.
    chosen: Option<usize>,
}

impl Default for Markup {
    fn default() -> Markup {
        let sketch = ui::sketch::Sketch::default();
        let shape = ui::sketch::ShapeKind::default();
        Markup { width: 2, sketch, shape, open: None, scale: 1.0, chosen: None }
    }
}

/// The side of an image in pixels for which a line of each width is as wide as [`ui::sketch::WIDTHS`] says.
///
/// A larger image draws wider lines in proportion, so that a mark looks the same on any photo.
const MARKED_SIDE: f32 = 1000.0;

impl Markup {
    /// Whether a drag draws a mark rather than selects.
    pub(crate) fn draws(&self) -> bool {
        self.sketch.tool != ui::sketch::Tool::Select
    }

    /// Opens `picker` from the key clicked or else at the pointer, or closes `picker` where it is open.
    pub(crate) fn open(&mut self, ctx: &egui::Context, picker: Picker) {
        let pointer = || ctx.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
        let at = ui::button::opened_menu(ctx).or_else(|| pointer().map(egui::Rect::from_pos));
        self.open = match (self.open, at) {
            (Some((open, _)), _) if open == picker => None,
            (_, Some(at)) => Some((picker, at)),
            (_, None) => None,
        };
    }

    /// How the key of `command` shows the tool and the colors.
    pub(crate) fn key_state(&self, command: Command) -> ui::button::KeyState {
        use ui::button::{KeyFace, KeyState};
        use ui::sketch::Tool;
        let (style, tool) = (self.sketch.style, self.sketch.tool);
        let segment = |on: bool| KeyState { on, segment: true, ..KeyState::default() };
        let picker = |face| KeyState { menu: true, face: Some(face), ..KeyState::default() };
        match command {
            Command::Select => segment(tool == Tool::Select),
            Command::Sketch => segment(tool == Tool::Sketch),
            Command::Shape => {
                let kind = match tool {
                    Tool::Shape(kind) => Some(kind),
                    _ => None,
                };
                KeyState {
                    menu: true,
                    glyph: kind.map(|kind| kind.glyph()),
                    ..segment(kind.is_some())
                }
            }
            Command::LineWidth => picker(KeyFace::Widths),
            Command::LineColor => picker(KeyFace::Outline(style.stroke)),
            Command::FillColor => picker(KeyFace::Fill(style.fill)),
            _ => KeyState::default(),
        }
    }

    /// Runs the key of a tool or of a picker.
    ///
    /// Returns whether `command` is one of them. The shape key opens the picker of shapes, which picks the tool.
    pub(crate) fn run(&mut self, ctx: &egui::Context, command: Command) -> bool {
        match command {
            Command::Select => self.set_tool(ui::sketch::Tool::Select),
            Command::Sketch => self.set_tool(ui::sketch::Tool::Sketch),
            Command::Shape => self.open(ctx, Picker::Shape),
            Command::LineWidth => self.open(ctx, Picker::Width),
            Command::LineColor => self.open(ctx, Picker::Stroke),
            Command::FillColor => self.open(ctx, Picker::Fill),
            _ => return false,
        }
        true
    }

    fn set_tool(&mut self, tool: ui::sketch::Tool) {
        self.sketch.tool = tool;
        self.sketch.points.clear();
    }

    /// Lets go of the selected mark, or goes back to selecting where no mark is selected.
    ///
    /// Returns whether there was a mark or a tool to let go of.
    pub(crate) fn escape(&mut self) -> bool {
        match self.sketch.selected {
            Some(_) => self.sketch.selected = None,
            None if self.draws() => self.set_tool(ui::sketch::Tool::Select),
            None => return false,
        }
        true
    }

    /// Shows the picker that is open, and sets the tool or the style of the next mark to what it picks.
    ///
    /// A pick of a style restyles the selected mark too. A pick in the picker of any color leaves the picker open.
    pub(crate) fn pickers(&mut self, ui: &Ui) {
        let Some((picker, at)) = self.open else { return };
        let (style, width) = (&mut self.sketch.style, &mut self.width);
        let mut open = true;
        let mut shape = None;
        let mut picked = false;
        let id = ui.scope_id().with("markup picker");
        ui::sketch::popover(ui, id, at, &mut open, |ui| match picker {
            Picker::Shape => {
                shape = ui::sketch::shapes(ui, self.shape);
                shape.is_some()
            }
            Picker::Width => {
                let k = ui::sketch::widths(ui, *width);
                if let Some(k) = k {
                    (*width, picked) = (k, true);
                }
                k.is_some()
            }
            Picker::Stroke => {
                let pick = ui::sketch::swatches(ui, Some(style.stroke), false);
                if let Some(pick) = pick {
                    (style.stroke, picked) = (pick.color.unwrap_or(style.stroke), true);
                }
                pick.is_some_and(|pick| pick.done)
            }
            Picker::Fill => {
                let pick = ui::sketch::swatches(ui, style.fill, true);
                if let Some(pick) = pick {
                    (style.fill, picked) = (pick.color, true);
                }
                pick.is_some_and(|pick| pick.done)
            }
        });
        if !open {
            self.open = None;
        }
        if let Some(kind) = shape {
            self.shape = kind;
            self.set_tool(ui::sketch::Tool::Shape(kind));
            return;
        }
        let Some(index) = self.sketch.selected.filter(|_| picked) else { return };
        let style = ui::sketch::Style {
            width: ui::sketch::WIDTHS[self.width] * self.scale,
            ..self.sketch.style
        };
        if let Some(mark) = self.sketch.marks.get(index).filter(|mark| mark.style != style) {
            self.sketch.edit = Some((index, Some(ui::sketch::Mark { style, ..mark.clone() })));
        }
    }

    /// Readies the stroke for an image of `size` pixels.
    pub(crate) fn ready(&mut self, size: Vec2) {
        self.scale = (size.max_elem() / MARKED_SIDE).max(1.0);
        self.sketch.style.width = ui::sketch::WIDTHS[self.width] * self.scale;
    }

    /// Hands on the change to a mark from this frame.
    ///
    /// The change is the mark's index and the new mark.
    ///
    /// A mark that is newly selected gives the next stroke its style. A figure has no style to give.
    pub(crate) fn edited(&mut self) -> Option<(usize, Option<ui::sketch::Mark>)> {
        let selected = self.sketch.selected;
        let styled = |mark: &&ui::sketch::Mark| !matches!(mark.shape, ui::sketch::Shape::Figure(_));
        if let Some(mark) = (selected.filter(|_| selected != self.chosen))
            .and_then(|k| self.sketch.marks.get(k))
            .filter(styled)
        {
            let style = mark.style;
            let widths =
                ui::sketch::WIDTHS.iter().map(|width| (width * self.scale - style.width).abs());
            let nearest = widths.enumerate().min_by(|(_, a), (_, b)| a.total_cmp(b));
            self.width = nearest.map_or(self.width, |(k, _)| k);
            // A mark without a line keeps the color of the line that was chosen before.
            let stroke =
                if style.stroke.a() == 0 { self.sketch.style.stroke } else { style.stroke };
            self.sketch.style = ui::sketch::Style { stroke, ..style };
        }
        self.chosen = selected;
        self.sketch.edit.take()
    }

    /// Draws the stroke finished on this frame on `image`.
    pub(crate) fn finish(&mut self, image: &mut Image, before: Marquee) {
        if let Some(mark) = self.finished() {
            image.mark(&mark.shape, mark.style, before);
        }
    }

    /// Hands on the mark that a stroke or a copy finished on this frame.
    pub(crate) fn finished(&mut self) -> Option<ui::sketch::Mark> {
        self.sketch.done.take()
    }
}

/// The factor by which a quick image of an SVG is coarser on each side than its full one.
const QUICK_DIVISOR: f32 = 4.0;

/// Sends to `send` the image of `svg` at `scale` pixels to a point.
///
/// If `quick` is true, an image at a quarter of the scale is sent first, with true for being quick. A send that returns
/// false ends the drawing.
pub fn draw_svg(
    svg: Result<Svg, String>,
    scale: f32,
    max_side: usize,
    quick: bool,
    mut send: impl FnMut(Result<Image, String>, bool) -> bool,
) {
    let svg = match svg {
        Ok(svg) => svg,
        Err(why) => {
            send(Err(why), false);
            return;
        }
    };
    if !quick || send(svg.draw(scale / QUICK_DIVISOR, max_side), true) {
        send(svg.draw(scale, max_side), false);
    }
}

pub(crate) mod file;
pub(crate) mod vector;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pinch_zooms_from_the_scale_shown_and_each_step_goes_on_from_the_last() {
        let mut zoom = Zoom { scale: ui::Scale::Fit, shown_scale: 0.5 };
        zoom.pinch(1.5);
        assert_eq!(zoom.scale, ui::Scale::Factor(0.75));
        zoom.pinch(2.0);
        assert_eq!(zoom.scale, ui::Scale::Factor(1.5));
    }

    #[test]
    fn a_pinch_stops_at_the_smallest_and_the_largest_zoom() {
        let mut zoom = Zoom { scale: ui::Scale::Auto, shown_scale: 12.0 };
        zoom.pinch(4.0);
        assert_eq!(zoom.scale, ui::Scale::Factor(ZOOMS[ZOOMS.len() - 1]));
        zoom.pinch(0.0001);
        assert_eq!(zoom.scale, ui::Scale::Factor(ZOOMS[0]));
    }
}

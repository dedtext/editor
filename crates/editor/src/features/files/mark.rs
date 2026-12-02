//! The editor's mark.

use std::sync::OnceLock;

use egui::{Color32, ColorImage, Ui, Vec2, vec2};
use resvg::{tiny_skia, usvg};

/// The mark in white for a tint to color.
///
/// Each part is a path of its own. The cuts are the gaps around the paws, which are cleared from the skull.
const SVG: &str = include_str!("../../../icon/mark.svg");

/// The left and top of the SVG's view box, in the units of the SVG.
const ORIGIN: Vec2 = vec2(176.0, 168.0);

/// The size of the SVG's view box.
const SIZE: Vec2 = vec2(672.0, 566.0);

/// The room around the view box that a pose may reach into.
///
/// Nothing is drawn under the view box, so that a part moved down sinks out of sight behind the ledge.
const MARGIN: Vec2 = vec2(200.0, 90.0);

/// The share of the mark's height above the line across its paws, in their lower half.
const LEDGE: f32 = 525.0 / 566.0;

/// The points that each part turns about.
const SKULL_PIVOT: Vec2 = vec2(512.0, 734.0);
const PAW_PIVOTS: [Vec2; 2] = [vec2(254.0, 732.0), vec2(770.0, 732.0)];

/// The move of a part away from its rest, in the units of the SVG.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Place {
    /// The move of the part, down where it is positive.
    pub(crate) shift: Vec2,
    /// The turn of the part about its pivot in radians, clockwise where it is positive.
    pub(crate) turn: f32,
}

/// The places of the mark's parts with the left paw first.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Pose {
    pub(crate) skull: Place,
    pub(crate) paws: [Place; 2],
}

/// The paths of the mark's parts.
struct Parts {
    skull: tiny_skia::Path,
    cuts: [tiny_skia::Path; 2],
    paws: [tiny_skia::Path; 2],
}

/// Reads the parts of the mark unless the SVG does not read.
fn parts() -> Option<&'static Parts> {
    static PARTS: OnceLock<Option<Parts>> = OnceLock::new();
    PARTS
        .get_or_init(|| {
            let tree =
                usvg::Tree::from_str(SVG, &usvg::Options::default(), &usvg::Resolvers::default())
                    .ok()?;
            let path = |id: &str| match tree.node_by_id(id)? {
                usvg::Node::Path(path) => Some(path.data().clone()),
                _ => None,
            };
            Some(Parts {
                skull: path("skull")?,
                cuts: [path("cut-left")?, path("cut-right")?],
                paws: [path("paw-left")?, path("paw-right")?],
            })
        })
        .as_ref()
}

/// Measures the mark's height so that its paws stand on the strip's floor.
///
/// The floor is the one that [`ui::band::band_floor`] gives for a filter that is `clear` of the window's buttons.
pub(crate) fn height(ui: &Ui, clear: bool) -> f32 {
    (ui::band::band_floor(ui, clear) - ui::theme(ui).gap) / LEDGE
}

/// Measures the width of the mark at rest, for a mark `height` points tall.
pub(crate) fn width(height: f32) -> f32 {
    height * SIZE.x / SIZE.y
}

/// Measures the size of the picture of a pose for a mark `height` tall and the offset of the mark at rest in it.
pub(crate) fn frame(height: f32) -> (Vec2, Vec2) {
    let unit = height / SIZE.y;
    (vec2(SIZE.x + MARGIN.x * 2.0, SIZE.y + MARGIN.y) * unit, MARGIN * unit)
}

/// Measures where the mark's top at rest lies, for a mark `height` tall whose paws lie across the line at `ledge`.
pub(crate) fn top(height: f32, ledge: f32) -> f32 {
    ledge - LEDGE * height
}

/// Draws the mark in `pose` with the mark at rest `height` points tall.
///
/// The picture reaches past the mark at rest by [`MARGIN`] at the sides and over the top, and cuts off what lies under.
/// With `line`, the row of pixels at the top of the hairline, a part moved down is cut off there too, so that the part
/// sinks behind the line. A clear pixel stands in where the mark cannot be drawn.
pub(crate) fn raster(height: f32, scale: f32, pose: &Pose, line: Option<f32>) -> ColorImage {
    let clear = || ColorImage::new([1, 1], vec![Color32::TRANSPARENT]);
    let Some(parts) = parts() else { return clear() };
    let unit = height * scale / SIZE.y;
    let (size, _) = frame(height * scale);
    let Some(mut pixmap) = tiny_skia::Pixmap::new(size.x.ceil() as u32, size.y.ceil() as u32)
    else {
        return clear();
    };
    let base = tiny_skia::Transform::from_translate(MARGIN.x - ORIGIN.x, MARGIN.y - ORIGIN.y)
        .post_scale(unit, unit);
    let placed = |place: Place, pivot: Vec2| {
        tiny_skia::Transform::from_rotate_at(place.turn.to_degrees(), pivot.x, pivot.y)
            .post_translate(place.shift.x, place.shift.y)
            .post_concat(base)
    };
    let mut paint = tiny_skia::Paint::default();
    paint.set_color(tiny_skia::Color::WHITE);
    let skull = placed(pose.skull, SKULL_PIVOT);
    pixmap.fill_path(&parts.skull, &paint, tiny_skia::FillRule::EvenOdd, skull, None);
    let mut cut = paint.clone();
    cut.blend_mode = tiny_skia::BlendMode::Clear;
    let (width, depth) = (pixmap.width() as f32, pixmap.height() as f32);
    // A part reaches over the line at rest, and slips behind the line once it sinks by as much as it reaches.
    let edge = |line: f32, bottom: f32, place: Place| {
        let sunk = place.shift.y.max(0.0);
        line.max(((bottom - sunk - ORIGIN.y + MARGIN.y) * unit).round())
    };
    if let Some(line) = line {
        let edge = edge(line, parts.skull.bounds().bottom(), pose.skull);
        if let Some(under) = tiny_skia::Rect::from_ltrb(0.0, edge, width, depth.max(edge + 1.0)) {
            pixmap.fill_rect(under, &cut, tiny_skia::Transform::identity(), None);
        }
    }
    // The gaps around the paws are cleared from the skull wherever the paws are, so that each paw stands apart.
    for side in [0, 1] {
        let at = placed(pose.paws[side], PAW_PIVOTS[side]);
        let above = line.and_then(|line| {
            let edge = edge(line, parts.paws[side].bounds().bottom(), pose.paws[side]);
            let mut mask = tiny_skia::Mask::new(pixmap.width(), pixmap.height())?;
            if let Some(over) = tiny_skia::Rect::from_ltrb(0.0, 0.0, width, edge) {
                let over = tiny_skia::PathBuilder::from_rect(over);
                let identity = tiny_skia::Transform::identity();
                mask.fill_path(&over, tiny_skia::FillRule::Winding, false, identity);
            }
            Some(mask)
        });
        let (rule, mask) = (tiny_skia::FillRule::Winding, above.as_ref());
        pixmap.fill_path(&parts.cuts[side], &cut, rule, at, mask);
        pixmap.fill_path(&parts.paws[side], &paint, rule, at, mask);
    }
    ColorImage::from_rgba_premultiplied(
        [pixmap.width() as usize, pixmap.height() as usize],
        pixmap.data(),
    )
}

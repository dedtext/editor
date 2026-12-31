//! Marks drawn over an image, and the strokes and shapes that a drag draws to make them.

use egui::epaint::PathShape;
use egui::{Color32, Pos2, Rect, Stroke, Ui, Vec2, pos2, vec2};

use egui::ecolor::HsvaGamma;

use crate::theme::{self, theme};

/// The colors that a mark can be drawn in.
pub const COLORS: [Color32; 8] = [
    Color32::from_rgb(0xe5, 0x48, 0x4d),
    Color32::from_rgb(0xf7, 0x6b, 0x15),
    Color32::from_rgb(0xff, 0xc5, 0x3d),
    Color32::from_rgb(0x30, 0xa4, 0x6c),
    Color32::from_rgb(0x00, 0x90, 0xff),
    Color32::from_rgb(0x8e, 0x4e, 0xc6),
    Color32::from_rgb(0x1c, 0x1c, 0x1c),
    Color32::from_rgb(0xff, 0xff, 0xff),
];

/// The names of [`COLORS`], in the same order.
pub(crate) const COLOR_NAMES: [&str; 8] =
    ["Red", "Orange", "Yellow", "Green", "Blue", "Purple", "Black", "White"];

/// The widths of a line that a mark can be drawn in, in points of an image shown at its own size.
pub const WIDTHS: [f32; 5] = [1.0, 2.0, 4.0, 6.0, 10.0];

/// A tool that decides what a drag over an image does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// A drag selects as it does without marks, and a click selects a mark.
    #[default]
    Select,
    /// A drag draws a stroke as drawn.
    Sketch,
    /// A drag draws the shape from the drag's start to the drag's end.
    Shape(ShapeKind),
}

/// A shape that the shape tool draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShapeKind {
    Line,
    Arrow,
    #[default]
    Rect,
    Oval,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 4] =
        [ShapeKind::Line, ShapeKind::Arrow, ShapeKind::Rect, ShapeKind::Oval];

    pub fn glyph(self) -> &'static str {
        match self {
            ShapeKind::Line => crate::icon::LINE_SEGMENT,
            ShapeKind::Arrow => crate::icon::ARROW_UP_RIGHT,
            ShapeKind::Rect => crate::icon::RECTANGLE,
            ShapeKind::Oval => crate::icon::CIRCLE,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ShapeKind::Line => "Line",
            ShapeKind::Arrow => "Arrow",
            ShapeKind::Rect => "Rectangle",
            ShapeKind::Oval => "Oval",
        }
    }

    /// Spans a shape of this kind from `a` to `b`.
    ///
    /// Shift keeps a line to steps of 45° and makes a rectangle or an oval square. Option centers the shape on `a`.
    pub fn between(self, a: Pos2, b: Pos2, modifiers: egui::Modifiers) -> Shape {
        let (square, (from, to)) = (Vec2::splat(1.0), ends(a, b, modifiers));
        match self {
            ShapeKind::Line => Shape::Line(from, to),
            ShapeKind::Arrow => Shape::Arrow(from, to),
            ShapeKind::Rect => Shape::Rect(spanned(a, b, square, modifiers)),
            ShapeKind::Oval => Shape::Oval(spanned(a, b, square, modifiers)),
        }
    }
}

/// Aims a line from `a` toward `b` and returns its ends.
///
/// Shift keeps the line to steps of 45°, and Option centers the line on `a`.
fn ends(a: Pos2, b: Pos2, modifiers: egui::Modifiers) -> (Pos2, Pos2) {
    let mut reach = b - a;
    if modifiers.shift {
        let step = std::f32::consts::FRAC_PI_4;
        reach = Vec2::angled((reach.angle() / step).round() * step) * reach.length();
    }
    (if modifiers.alt { a - reach } else { a }, a + reach)
}

/// Spans a rectangle from `a` toward `b`.
///
/// Shift keeps the sides in the proportion of `aspect`, and Option centers the rectangle on `a`.
fn spanned(a: Pos2, b: Pos2, aspect: Vec2, modifiers: egui::Modifiers) -> Rect {
    let mut reach = b - a;
    if modifiers.shift && aspect.min_elem() > 0.0 {
        let scale = (reach.x.abs() / aspect.x).max(reach.y.abs() / aspect.y);
        reach = vec2((aspect.x * scale).copysign(reach.x), (aspect.y * scale).copysign(reach.y));
    }
    Rect::from_two_pos(if modifiers.alt { a - reach } else { a }, a + reach)
}

/// The way that a mark is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// The width of its line in the image's pixels.
    pub width: f32,
    pub stroke: Color32,
    /// The color inside a rectangle or an oval.
    pub fill: Option<Color32>,
}

impl Default for Style {
    fn default() -> Style {
        Style { width: WIDTHS[2], stroke: COLORS[0], fill: None }
    }
}

/// The shape of a mark.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Line(Pos2, Pos2),
    /// A line with its head at the second point.
    Arrow(Pos2, Pos2),
    Rect(Rect),
    Oval(Rect),
    /// A line through each point.
    Ink(Vec<Pos2>),
    /// A part of an image that only moves, drawn in the image itself.
    ///
    /// Its paths outline its parts, and each path has at least two points.
    Figure(Vec<Path>),
}

/// A shape drawn over an image.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub shape: Shape,
    pub style: Style,
}

/// A line through points.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub points: Vec<Pos2>,
    pub closed: bool,
    /// Whether its inside takes the mark's fill.
    pub filled: bool,
}

/// The segments that an oval is drawn with.
const OVAL_SEGMENTS: usize = 72;

/// The angle between an arrow's line and each side of its head.
const HEAD_ANGLE: f32 = 0.45;

impl Shape {
    /// Moves each point of the shape by `to`.
    ///
    /// A rectangle and an oval keep their sides upright.
    /// So `to` may only scale, mirror, move and turn by quarter turns.
    #[must_use]
    pub fn map(&self, to: impl Fn(Pos2) -> Pos2) -> Shape {
        let rect = |r: &Rect| Rect::from_two_pos(to(r.min), to(r.max));
        match self {
            Shape::Line(a, b) => Shape::Line(to(*a), to(*b)),
            Shape::Arrow(a, b) => Shape::Arrow(to(*a), to(*b)),
            Shape::Rect(r) => Shape::Rect(rect(r)),
            Shape::Oval(r) => Shape::Oval(rect(r)),
            Shape::Ink(points) => Shape::Ink(points.iter().map(|p| to(*p)).collect()),
            Shape::Figure(paths) => Shape::Figure(
                (paths.iter())
                    .map(|path| Path {
                        points: path.points.iter().map(|p| to(*p)).collect(),
                        ..*path
                    })
                    .collect(),
            ),
        }
    }

    /// Lists the dots that reshape the shape.
    ///
    /// A line has a dot at both ends, and a rectangle or an oval has one at each corner.
    pub fn handles(&self) -> Vec<Pos2> {
        match self {
            Shape::Line(a, b) | Shape::Arrow(a, b) => vec![*a, *b],
            Shape::Rect(r) | Shape::Oval(r) => crate::layout::corners(*r).to_vec(),
            Shape::Ink(_) | Shape::Figure(_) => Vec::new(),
        }
    }

    /// The shape with the dot `handle` of [`Shape::handles`] brought to `to`.
    ///
    /// The other end of a line stays, as does the corner across from a moved corner. Shift keeps a line to steps of 45°
    /// and a rectangle or an oval in proportion. Option keeps the shape's center in place instead.
    #[must_use]
    pub(crate) fn reshaped(&self, handle: usize, to: Pos2, modifiers: egui::Modifiers) -> Shape {
        let line = |a: Pos2, b: Pos2| {
            let (fixed, moved) = if handle == 0 { (b, a) } else { (a, b) };
            let anchor = if modifiers.alt { fixed.lerp(moved, 0.5) } else { fixed };
            let (from, to) = ends(anchor, to, modifiers);
            if handle == 0 { (to, from) } else { (from, to) }
        };
        let corner = |r: &Rect| {
            let anchor = if modifiers.alt { r.center() } else { self.handles()[(handle + 2) % 4] };
            spanned(anchor, to, r.size(), modifiers)
        };
        match self {
            Shape::Line(a, b) => {
                let (a, b) = line(*a, *b);
                Shape::Line(a, b)
            }
            Shape::Arrow(a, b) => {
                let (a, b) = line(*a, *b);
                Shape::Arrow(a, b)
            }
            Shape::Rect(r) => Shape::Rect(corner(r)),
            Shape::Oval(r) => Shape::Oval(corner(r)),
            Shape::Ink(_) | Shape::Figure(_) => self.clone(),
        }
    }
}

impl Mark {
    /// The lines that draw the mark.
    ///
    /// An arrow's head is a second line, as long as its line is wide and at most a third of the arrow.
    pub fn paths(&self) -> Vec<Path> {
        let open = |points: Vec<Pos2>| Path { points, closed: false, filled: false };
        let filled = self.style.fill.is_some();
        match &self.shape {
            Shape::Line(a, b) => vec![open(vec![*a, *b])],
            Shape::Arrow(a, b) => {
                let along = *b - *a;
                let length = along.length();
                let head = (self.style.width * 3.0 + 8.0).min(length / 3.0);
                let back = -along.normalized() * head;
                let side = |angle: f32| *b + Vec2::angled(back.angle() + angle) * head;
                vec![open(vec![*a, *b]), open(vec![side(HEAD_ANGLE), *b, side(-HEAD_ANGLE)])]
            }
            Shape::Rect(r) => {
                vec![Path { points: crate::layout::corners(*r).to_vec(), closed: true, filled }]
            }
            Shape::Oval(r) => {
                let (center, radius) = (r.center(), r.size() / 2.0);
                let points = (0..OVAL_SEGMENTS)
                    .map(|k| {
                        let angle = std::f32::consts::TAU * k as f32 / OVAL_SEGMENTS as f32;
                        center + vec2(angle.cos() * radius.x, angle.sin() * radius.y)
                    })
                    .collect();
                vec![Path { points, closed: true, filled }]
            }
            Shape::Ink(points) => vec![open(points.clone())],
            Shape::Figure(paths) => paths.clone(),
        }
    }

    /// Whether `p` lies on the mark's line, within `reach` of it, or inside its fill.
    ///
    /// A figure is filled where its paths say, whatever its style.
    pub fn hit(&self, p: Pos2, reach: f32) -> bool {
        let reach = reach + self.style.width / 2.0;
        let figure = matches!(self.shape, Shape::Figure(_));
        // A figure's paths are many, so they are borrowed rather than drawn again.
        let drawn;
        let paths = match &self.shape {
            Shape::Figure(paths) => paths,
            _ => {
                drawn = self.paths();
                &drawn
            }
        };
        paths.iter().any(|path| {
            let points = &path.points;
            let closing = path.closed.then(|| [points[points.len() - 1], points[0]]);
            let on_line = (points.windows(2).map(|pair| [pair[0], pair[1]]))
                .chain(closing)
                .any(|[a, b]| from_segment(a, b, p) <= reach);
            let fill = figure || self.style.fill.is_some_and(|fill| fill.a() > 0);
            on_line || (path.filled && fill && inside(points, p))
        })
    }

    /// The rectangle around the mark's line.
    pub fn bounds(&self) -> Rect {
        let points = self.paths().into_iter().flat_map(|path| path.points);
        Rect::from_points(&points.collect::<Vec<_>>()).expand(self.style.width / 2.0)
    }
}

/// Measures how far `p` lies from the segment from `a` to `b`.
fn from_segment(a: Pos2, b: Pos2, p: Pos2) -> f32 {
    let along = b - a;
    let t = ((p - a).dot(along) / along.length_sq().max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
    p.distance(a + along * t)
}

/// Whether `p` lies inside the polygon through `points`.
///
/// It counts the crossings of the polygon's edges, by the even-odd rule.
fn inside(points: &[Pos2], p: Pos2) -> bool {
    let edges = points.iter().zip(points.iter().cycle().skip(1));
    let crossings = edges.filter(|(a, b)| {
        let spans = (a.y > p.y) != (b.y > p.y);
        spans && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x)
    });
    crossings.count() % 2 == 1
}

/// The stroke that a drag across an image draws in the image's points, and the mark that a click selects.
#[derive(Clone, Debug, Default)]
pub struct Sketch {
    pub style: Style,
    pub tool: Tool,
    /// The modifier keys that are down during the drag.
    pub modifiers: egui::Modifiers,
    /// The points of the stroke that is being drawn.
    pub points: Vec<Pos2>,
    /// The mark that a stroke or a copy finished on this frame.
    ///
    /// The caller adds the mark at the end of `marks`, and the sketch selects that index.
    pub done: Option<Mark>,
    /// The marks that a click can select. The first is at the bottom.
    pub marks: Vec<Mark>,
    /// The index in `marks` of the mark that is selected.
    pub selected: Option<usize>,
    /// The drag that moves or reshapes the selected mark.
    ///
    /// The mark is as the drag leaves it.
    grab: Option<(Grab, Mark)>,
    /// The change to a mark that ended on this frame.
    ///
    /// It is the mark's index in `marks` and its new mark. A mark that was deleted has none.
    pub edit: Option<(usize, Option<Mark>)>,
}

/// A drag on the selected mark.
#[derive(Clone, Copy, Debug)]
enum Grab {
    /// It moves the mark with the pointer from this point of the image.
    Moves(Pos2),
    /// It brings this dot of the mark's shape to the pointer.
    Reshapes(usize),
}

impl Sketch {
    /// A sketch that draws its next stroke in `style`.
    pub fn new(style: Style) -> Sketch {
        Sketch { style, ..Sketch::default() }
    }

    /// Points to the mark in `marks` that a drag moves or reshapes.
    ///
    /// The image hides that mark, and the sketch draws the mark where the drag takes the pointer. A drag that copies the
    /// mark leaves it in place.
    pub fn grabbed(&self) -> Option<usize> {
        let selected = self.selected.filter(|&k| k < self.marks.len());
        self.grab.as_ref().filter(|_| !self.copies()).and(selected)
    }

    /// Whether a drag moves, copies or reshapes the selected mark.
    pub fn dragging(&self) -> bool {
        self.grab.is_some()
    }

    /// Whether a drag selects and moves marks instead of drawing.
    ///
    /// The tool that selects does, and so does any tool while ⌘ is down.
    pub fn selects(&self) -> bool {
        self.tool == Tool::Select || self.modifiers.command
    }

    /// Whether the drag that moves the selected mark makes a copy while Option is down.
    ///
    /// A figure is never copied, because the editor can only write a figure again in its place.
    fn copies(&self) -> bool {
        let moves = |(grab, mark): &(Grab, Mark)| {
            matches!(grab, Grab::Moves(_)) && !matches!(mark.shape, Shape::Figure(_))
        };
        self.modifiers.alt && self.grab.as_ref().is_some_and(moves)
    }

    /// Points to the selected mark.
    ///
    /// While a drag moves the mark, the mark is where the drag takes it.
    pub fn selected_mark(&self) -> Option<&Mark> {
        match (&self.grab, self.selected) {
            (Some((_, dragged)), _) => Some(dragged),
            (None, Some(k)) => self.marks.get(k),
            (None, None) => None,
        }
    }

    /// The shape that the drag draws so far.
    pub fn pending(&self) -> Option<Shape> {
        let (&first, &last) = (self.points.first()?, self.points.last()?);
        match self.tool {
            _ if self.points.len() < 2 => None,
            Tool::Shape(kind) => Some(kind.between(first, last, self.modifiers)),
            _ => Some(Shape::Ink(self.points.clone())),
        }
    }

    /// Whether a drag from `p` would move or reshape a mark.
    pub(crate) fn grabs(&self, p: Pos2, scale: f32) -> bool {
        self.dot(p, scale).is_some() || self.grabbed_at(p, scale).is_some()
    }

    /// Points to the mark that a drag from `p` moves.
    ///
    /// While the sketch selects, a drag moves any mark under `p`. Otherwise a drag moves only the selected mark, so that
    /// a drawing tool draws over the other marks.
    fn grabbed_at(&self, p: Pos2, scale: f32) -> Option<usize> {
        let on = |k: &usize| self.marks.get(*k).is_some_and(|mark| mark.hit(p, REACH / scale));
        let any = || self.selects().then(|| self.hit(p, scale)).flatten();
        self.selected.filter(on).or_else(any)
    }

    /// Points to the topmost mark under `p`.
    ///
    /// One point of the image is `scale` points of the screen, and the reach of a click is in points of the screen.
    fn hit(&self, p: Pos2, scale: f32) -> Option<usize> {
        self.marks.iter().rposition(|mark| mark.hit(p, REACH / scale))
    }

    /// Points to the dot of the selected mark under `p`.
    fn dot(&self, p: Pos2, scale: f32) -> Option<usize> {
        let mark = self.marks.get(self.selected?)?;
        let reach = crate::image::HANDLE_REACH / scale;
        mark.shape.handles().iter().position(|dot| dot.distance(p) <= reach)
    }

    /// Selects the mark under `p`, or lets go of the selected mark where none is there.
    pub fn click(&mut self, p: Pos2, scale: f32) {
        self.selected = self.hit(p, scale);
    }

    /// Starts a drag from `p`.
    ///
    /// A drag from the selected mark moves the mark, and a drag from one of the mark's dots reshapes the mark. While the
    /// sketch selects, a drag from any mark selects and moves that mark. Any other drag draws, even over a mark, so that a
    /// mark that fills the image never stops a drawing.
    pub fn press(&mut self, p: Pos2, scale: f32) {
        self.points.clear();
        self.selected = self.selected.filter(|&k| k < self.marks.len());
        let grab = match (self.dot(p, scale), self.grabbed_at(p, scale)) {
            (Some(handle), _) => self.selected.map(|k| (k, Grab::Reshapes(handle))),
            (None, Some(k)) => Some((k, Grab::Moves(p))),
            (None, None) => None,
        };
        self.selected = grab.map(|(k, _)| k);
        self.grab = grab.map(|(k, grab)| (grab, self.marks[k].clone()));
        if self.grab.is_none() && !self.selects() {
            self.points.push(p);
        }
    }

    /// Moves the drag to `p`.
    pub fn drag(&mut self, p: Pos2, scale: f32) {
        match (&mut self.grab, self.selected) {
            (Some((grab, dragged)), Some(k)) => {
                let Some(mark) = self.marks.get(k) else { return };
                let shape = match *grab {
                    Grab::Moves(from) => mark.shape.map(|q| q + (p - from)),
                    Grab::Reshapes(handle) => mark.shape.reshaped(handle, p, self.modifiers),
                };
                *dragged = Mark { shape, style: mark.style };
            }
            _ if self.points.is_empty() => {}
            _ => {
                let far = self.points.last().is_none_or(|last| last.distance(p) * scale >= STEP);
                match self.tool {
                    // A shape needs only where the drag started and where the drag is.
                    Tool::Shape(_) => self.points.truncate(1),
                    _ if !far => return,
                    _ => {}
                }
                self.points.push(p);
            }
        }
    }

    /// Ends the drag.
    ///
    /// The drag edits the mark that the drag moved, or else finishes and selects a stroke or a copy.
    pub fn release(&mut self) {
        let copies = self.copies();
        // The marks may have been read again during the drag, without the mark that it holds.
        let changes =
            |k: usize, dragged: &Mark| self.marks.get(k).is_some_and(|mark| mark != dragged);
        match (self.grab.take(), self.selected) {
            (Some((_, dragged)), Some(k)) if changes(k, &dragged) && copies => {
                (self.done, self.selected) = (Some(dragged), Some(self.marks.len()));
            }
            (Some((_, dragged)), Some(k)) if changes(k, &dragged) => {
                self.edit = Some((k, Some(dragged)));
            }
            (Some(_), _) => {}
            (None, _) if self.points.len() > 1 => {
                let style = self.style;
                self.done = self.pending().map(|shape| Mark { shape, style });
                self.selected = self.done.as_ref().map(|_| self.marks.len());
                self.points.clear();
            }
            (None, _) => self.points.clear(),
        }
    }

    /// Moves the selected mark by `by` and returns whether a mark moved.
    pub fn nudge(&mut self, by: Vec2) -> bool {
        let k = self.selected.filter(|_| self.grab.is_none() && by != Vec2::ZERO);
        let Some((k, mark)) = k.and_then(|k| Some((k, self.marks.get(k)?))) else { return false };
        let shape = mark.shape.map(|p| p + by);
        self.edit = Some((k, Some(Mark { shape, style: mark.style })));
        true
    }

    /// Deletes the selected mark and returns whether a mark was deleted.
    ///
    /// A mark that a drag moves stays.
    pub fn delete(&mut self) -> bool {
        let Some(k) = self.selected.filter(|&k| self.grab.is_none() && k < self.marks.len()) else {
            return false;
        };
        self.edit = Some((k, None));
        self.selected = None;
        true
    }
}

/// Paints `mark` with the image's point `p` at `to(p)` on the page.
///
/// One point of the image is `scale` points of the page. A figure is not painted, because the image draws it.
pub(crate) fn paint(painter: &egui::Painter, mark: &Mark, to: impl Fn(Pos2) -> Pos2, scale: f32) {
    if matches!(mark.shape, Shape::Figure(_)) {
        return;
    }
    let style = mark.style;
    let width = (style.width * scale).max(1.0);
    let stroke = Stroke::new(width, style.stroke);
    for path in mark.paths() {
        let points: Vec<Pos2> = path.points.iter().map(|p| to(*p)).collect();
        if let (true, Some(fill)) = (path.filled, style.fill) {
            painter.add(egui::Shape::convex_polygon(points.clone(), fill, Stroke::NONE));
        }
        match path.closed {
            true => _ = painter.add(PathShape::closed_line(points, stroke)),
            false => {
                // Round joins and ends, as the line is drawn in the file.
                if width > 2.0 {
                    for p in &points {
                        painter.circle_filled(*p, width / 2.0, style.stroke);
                    }
                }
                painter.add(PathShape::line(points, stroke));
            }
        }
    }
}

/// The least distance in points of the page between two points of a stroke.
const STEP: f32 = 1.5;

/// The distance in points of the page within which a click hits a mark.
const REACH: f32 = 5.0;

/// Draws a stroke with a drag across `area`, or selects, moves and reshapes a mark of the sketch.
///
/// The image of `size` points is drawn at `place`. A click selects the mark under the pointer. A drag from the selected
/// mark moves the mark, and a drag from one of the mark's dots reshapes the mark. Any other drag draws a stroke,
/// even over a mark, so that a mark that fills the image never stops a drawing. While ⌘ is down, a drag selects as
/// the tool that selects does.
pub(crate) fn draw(ui: &mut Ui, area: Rect, place: Rect, size: Vec2, sketch: &mut Sketch) {
    let id = ui.scope_id().with("sketch");
    let response = ui.interact(area, id, egui::Sense::click_and_drag());
    let scale = place.width() / size.x;
    let at = |p: Pos2| ((p - place.min) / scale).to_pos2();
    let to = |p: Pos2| place.min + p.to_vec2() * scale;
    sketch.selected = sketch.selected.filter(|&k| k < sketch.marks.len());
    sketch.modifiers = ui.input(|i| i.modifiers);
    let cursor = match (response.hover_pos().map(at), &sketch.grab) {
        (_, Some(_)) => egui::CursorIcon::Move,
        (Some(p), None) if sketch.dot(p, scale).is_some() => egui::CursorIcon::Crosshair,
        (Some(p), None) if sketch.grabbed_at(p, scale).is_some() => egui::CursorIcon::Move,
        _ if sketch.selects() => egui::CursorIcon::Default,
        _ => egui::CursorIcon::Crosshair,
    };
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(cursor);
    }
    keys(ui, sketch);
    if let Some(p) = response.clicked().then(|| response.interact_pointer_pos()).flatten() {
        sketch.click(at(p), scale);
    }
    if response.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(area.center());
        sketch.press(at(origin), scale);
    }
    if let (true, Some(now)) = (response.dragged(), response.interact_pointer_pos()) {
        sketch.drag(at(now), scale);
    }
    if response.drag_stopped() {
        sketch.release();
    }
    let painter = ui.painter().with_clip_rect(place);
    if let Some(shape) = sketch.pending() {
        paint(&painter, &Mark { shape, style: sketch.style }, to, scale);
    }
    if let Some(mark) = sketch.selected_mark() {
        selection(ui, place, mark, to, scale, sketch.grab.is_some());
    }
}

/// Deletes the selected mark on Delete or Backspace and moves the mark on an arrow key.
///
/// An arrow key moves the mark one point, or ten points with Shift.
fn keys(ui: &Ui, sketch: &mut Sketch) {
    use egui::{Key, Modifiers};
    if sketch.selected.is_none() || sketch.grab.is_some() {
        return;
    }
    let deletes = |i: &mut egui::InputState| {
        i.consume_key(Modifiers::NONE, Key::Delete)
            || i.consume_key(Modifiers::NONE, Key::Backspace)
    };
    if ui.input_mut(deletes) {
        sketch.delete();
        return;
    }
    let arrows = [
        (Key::ArrowLeft, vec2(-1.0, 0.0)),
        (Key::ArrowRight, vec2(1.0, 0.0)),
        (Key::ArrowUp, vec2(0.0, -1.0)),
        (Key::ArrowDown, vec2(0.0, 1.0)),
    ];
    // Shift is matched first, because a key without modifiers also matches one with Shift.
    let by = ui.input_mut(|i| {
        let mut by = Vec2::ZERO;
        for (key, step) in arrows {
            let far = i.count_and_consume_key(Modifiers::SHIFT, key) as f32;
            by += step * (10.0 * far + i.count_and_consume_key(Modifiers::NONE, key) as f32);
        }
        by
    });
    sketch.nudge(by);
}

/// Lets the marks of `sketch` take the drags and clicks of `response` while the sketch selects.
///
/// A drag from the selected mark or one of its dots moves or reshapes the mark, and the caller's own drag waits. A
/// click selects the mark under it, or lets go of the selected one. The image of `size` points is drawn at `place`.
/// Returns whether the marks took the drag.
pub(crate) fn select(
    ui: &Ui,
    response: &egui::Response,
    place: Rect,
    size: Vec2,
    sketch: &mut Sketch,
) -> bool {
    let scale = place.width() / size.x;
    let at = |p: Pos2| ((p - place.min) / scale).to_pos2();
    let to = |p: Pos2| place.min + p.to_vec2() * scale;
    sketch.selected = sketch.selected.filter(|&k| k < sketch.marks.len());
    sketch.modifiers = ui.input(|i| i.modifiers);
    keys(ui, sketch);
    if let Some(p) = response.clicked().then(|| response.interact_pointer_pos()).flatten() {
        sketch.click(at(p), scale);
    }
    if response.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin());
        match origin.map(at).filter(|&origin| sketch.grabs(origin, scale)) {
            Some(origin) => sketch.press(origin, scale),
            // A drag that selects a rectangle lets go of the mark.
            None => sketch.selected = None,
        }
    }
    let grabbed = sketch.grab.is_some();
    if grabbed {
        if let (true, Some(now)) = (response.dragged(), response.interact_pointer_pos()) {
            sketch.drag(at(now), scale);
        }
        if response.drag_stopped() {
            sketch.release();
        }
    }
    if grabbed || response.hover_pos().is_some_and(|p| sketch.grabs(at(p), scale)) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Move);
    }
    if let Some(mark) = sketch.selected_mark() {
        selection(ui, place, mark, to, scale, sketch.grab.is_some());
    }
    grabbed
}

/// The colors and the size of a selected mark's dots and outline, for a page that egui cannot draw over.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct SelectionLook {
    pub dot: Color32,
    /// The ring around each dot.
    pub ring: Color32,
    /// The outline of a mark without dots.
    pub outline: Color32,
    pub radius: f32,
}

/// Reads the look of a selected mark from the theme of `ui`.
pub fn selection_look(ui: &Ui) -> SelectionLook {
    let t = theme(ui);
    let radius = crate::image::HANDLE / 2.0;
    SelectionLook { dot: t.handle, ring: t.handle_ring, outline: t.accent, radius }
}

/// Paints the outline and the dots of the selected `mark`.
///
/// A mark that is `dragged` is painted too, because the image hides the mark while a drag moves it. A dragged figure
/// is painted as an outline, because the image still draws the figure at its old place. The mark is clipped to the
/// image at `place`, but its outline and dots are not.
fn selection(
    ui: &Ui,
    place: Rect,
    mark: &Mark,
    to: impl Fn(Pos2) -> Pos2,
    scale: f32,
    dragged: bool,
) {
    let t = theme(ui);
    let painter = &ui.painter().with_clip_rect(place);
    if dragged {
        paint(painter, mark, &to, scale);
    }
    if let (true, Shape::Figure(paths)) = (dragged, &mark.shape) {
        for path in paths {
            let points = path.points.iter().map(|p| to(*p)).collect();
            let stroke = Stroke::new(1.0, t.accent);
            match path.closed {
                true => _ = painter.add(PathShape::closed_line(points, stroke)),
                false => _ = painter.add(PathShape::line(points, stroke)),
            }
        }
    }
    let bounds = mark.bounds();
    let outline = Rect::from_two_pos(to(bounds.min), to(bounds.max)).expand(2.0);
    let painter = ui.painter();
    if mark.shape.handles().is_empty() {
        painter.rect_stroke(outline, 0.0, Stroke::new(1.0, t.accent), egui::StrokeKind::Outside);
    }
    for dot in mark.shape.handles() {
        let radius = crate::image::HANDLE / 2.0;
        painter.circle(to(dot), radius, t.handle, Stroke::new(1.5, t.handle_ring));
    }
}

/// The side of a swatch in a picker.
const SWATCH: f32 = 22.0;

/// Allocates an option of a picker over its fill and notes its `name`.
fn option(ui: &mut Ui, size: Vec2, chosen: bool, name: &str) -> (Rect, egui::Response) {
    let t = theme(ui);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let response = crate::note(response.on_hover_cursor(theme::key_cursor()), name);
    let fill = match (chosen, response.hovered()) {
        (true, _) => t.thumb,
        (false, true) => ui.visuals().widgets.hovered.weak_bg_fill,
        (false, false) => Color32::TRANSPARENT,
    };
    ui.painter().rect_filled(rect, t.radius, fill);
    (rect, response)
}

/// Shows the shapes of [`ShapeKind::ALL`] two to a row, and returns the one clicked.
///
/// The shape that was `chosen` last is on a thumb.
pub fn shapes(ui: &mut Ui, chosen: ShapeKind) -> Option<ShapeKind> {
    let t = theme(ui);
    let mut clicked = None;
    ui.spacing_mut().item_spacing = Vec2::splat(t.gap);
    for row in ShapeKind::ALL.chunks(2) {
        ui.horizontal(|ui| {
            for &kind in row {
                let size = Vec2::splat(t.row * 1.25);
                let (rect, response) = option(ui, size, kind == chosen, kind.name());
                crate::glyph::glyph(ui, rect, kind.glyph(), crate::theme::KEY_GLYPH * 1.25, t.text);
                if response.clicked() {
                    clicked = Some(kind);
                }
            }
        });
    }
    clicked
}

/// Shows the widths of [`WIDTHS`] as lines, one a row, and returns the one clicked.
pub fn widths(ui: &mut Ui, chosen: usize) -> Option<usize> {
    let t = theme(ui);
    let mut clicked = None;
    for (k, width) in WIDTHS.iter().enumerate() {
        let size = vec2(t.row * 5.0, t.row);
        let (rect, response) = option(ui, size, k == chosen, "");
        let line = rect.shrink2(vec2(t.gap * 1.5, 0.0));
        let y = rect.center().y;
        ui.painter().line_segment(
            [pos2(line.left(), y), pos2(line.right(), y)],
            Stroke::new(*width, t.text),
        );
        if response.clicked() {
            clicked = Some(k);
        }
    }
    clicked
}

/// The colors that the picker of [`swatches`] keeps, newest first.
pub(crate) const RECENT_COLORS: usize = 4;

/// A color picked among [`swatches`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Pick {
    /// The color, or none for no color.
    pub color: Option<Color32>,
    /// Whether the pick ends the choice. A pick in the open picker of any color leaves the picker open.
    pub done: bool,
}

/// The picker of any color under [`swatches`] while it is open.
#[derive(Clone, Copy)]
struct Custom {
    hsva: HsvaGamma,
    /// Whether the color changed during a drag that has not ended.
    pending: bool,
    /// Whether a color of this opening of the picker leads the recent colors, so that the next one takes its place.
    leads: bool,
    /// The frame that showed the picker last, so that a picker that was closed with its popover opens closed.
    frame: u64,
}

/// Names the colors that the picker of [`swatches`] picked.
///
/// Every window shares them.
fn recents_id() -> egui::Id {
    egui::Id::unique("ui::sketch recent colors")
}

/// Puts `color` first among `recents` and keeps [`RECENT_COLORS`] of them.
///
/// The first color is dropped where `replaces`, as it is for a color that the picker moved on from.
fn remember(recents: &mut Vec<Color32>, color: Color32, replaces: bool) {
    if replaces && !recents.is_empty() {
        recents.remove(0);
    }
    recents.retain(|&recent| recent != color);
    recents.insert(0, color);
    recents.truncate(RECENT_COLORS);
}

/// Shows a swatch of each of [`COLORS`] over the colors picked of late and a band that opens a picker of any color.
///
/// A swatch of no color leads the band where `none`. The swatch of `chosen` is ringed, and no color is `None`.
/// The band is ringed where its picker is open, or where `chosen` has no swatch.
pub fn swatches(ui: &mut Ui, chosen: Option<Color32>, none: bool) -> Option<Pick> {
    let t = theme(ui);
    let id = ui.scope_id().with("custom color");
    let frame = ui.ctx().cumulative_frame_nr();
    let mut custom =
        ui.data(|d| d.get_temp::<Custom>(id)).filter(|custom| custom.frame + 1 >= frame);
    let mut recents: Vec<Color32> = ui.data(|d| d.get_temp(recents_id())).unwrap_or_default();
    let mut clicked = None;
    let gap = t.gap * 1.25;
    ui.spacing_mut().item_spacing = Vec2::splat(gap);
    // The band and the picker are as wide as a row of swatches.
    let row_width = SWATCH * 4.0 + gap * 3.0;
    let rows = COLORS.chunks(4).map(<[Color32]>::to_vec);
    for row in rows.chain((!recents.is_empty()).then(|| recents.clone())) {
        ui.horizontal(|ui| {
            for color in row {
                if swatch(ui, Some(color), Some(color) == chosen).clicked() {
                    clicked = Some(Some(color));
                }
            }
        });
    }
    let offered = COLORS.iter().chain(&recents).any(|&color| Some(color) == chosen);
    ui.horizontal(|ui| {
        if none && swatch(ui, None, chosen.is_none()).clicked() {
            clicked = Some(None);
        }
        let width = if none { row_width - SWATCH - gap } else { row_width };
        let (rect, response) = ui.allocate_exact_size(vec2(width, SWATCH), egui::Sense::click());
        let response = crate::note(response.on_hover_cursor(theme::key_cursor()), "Any Color");
        let ringed = custom.is_some() || chosen.is_some_and(|_| !offered);
        hues(ui.painter(), &t, rect, response.hovered(), ringed);
        if response.clicked() {
            custom = match custom {
                Some(_) => None,
                None => {
                    let [r, g, b, a] = chosen.unwrap_or(COLORS[0]).to_srgba_unmultiplied();
                    let css =
                        crate::code::color::Css { rgb: [r, g, b], alpha: f32::from(a) / 255.0 };
                    Some(Custom { hsva: css.hsva(), pending: false, leads: false, frame })
                }
            };
        }
    });
    let mut picked = clicked.map(|color| Pick { color, done: true });
    if let Some(open) = custom.as_mut() {
        ui.set_max_width(row_width);
        let changed = crate::code::color::picker(ui, &mut open.hsva);
        if crate::code::color::settles(ui, &mut open.pending, Some(changed)) {
            let color = crate::code::color::Css::from_hsva(open.hsva).color32();
            remember(&mut recents, color, open.leads);
            open.leads = true;
            picked = Some(Pick { color: Some(color), done: false });
        }
        open.frame = frame;
    }
    if let Some(Pick { color: Some(color), done: true }) = picked
        && recents.contains(&color)
    {
        remember(&mut recents, color, false);
    }
    ui.data_mut(|d| d.insert_temp(recents_id(), recents));
    crate::window_memory::put(ui.ctx(), id, custom);
    picked
}
/// Draws a swatch of `color`, or of no color where `color` is none.
fn swatch(ui: &mut Ui, color: Option<Color32>, chosen: bool) -> egui::Response {
    let t = theme(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(SWATCH), egui::Sense::click());
    let name = color.and_then(|c| COLORS.iter().position(|&known| known == c));
    let note = match (name, color) {
        (Some(k), _) => COLOR_NAMES[k].to_string(),
        (None, Some(color)) => crate::hex_text(color),
        (None, None) => "No Fill".to_string(),
    };
    let response = crate::note(response.on_hover_cursor(theme::key_cursor()), &note);
    let painter = ui.painter();
    let corners = t.radius + 1;
    chip(painter, &t, (rect, corners), color, t.line);
    if chosen {
        accent_ring(painter, &t, rect, corners);
    }
    response
}

/// Paints a ring of the accent around a swatch in `rect` that has round `corners`.
fn accent_ring(painter: &egui::Painter, t: &crate::Theme, rect: Rect, corners: u8) {
    let stroke = Stroke::new(2.0, t.accent);
    painter.rect_stroke(rect.expand(3.0), corners + 3, stroke, egui::StrokeKind::Inside);
}

/// Paints the band of every hue in `rect`.
///
/// The band has the corners of a swatch. Its edge is the text's color under the pointer, and a ring of the accent
/// goes around the band where `ringed`.
fn hues(painter: &egui::Painter, t: &crate::Theme, rect: Rect, hovered: bool, ringed: bool) {
    /// The columns across each round end, and across the rest of the band.
    const END_COLUMNS: usize = 8;
    const COLUMNS: usize = 32;
    let corners = t.radius + 1;
    let radius = f32::from(corners).min(rect.height() / 2.0);
    let width = rect.width();
    let ends = (0..=END_COLUMNS).map(|k| radius * k as f32 / END_COLUMNS as f32);
    let middle = (1..COLUMNS).map(|k| width * k as f32 / COLUMNS as f32);
    let mut xs: Vec<f32> = ends.clone().chain(ends.map(|x| width - x)).chain(middle).collect();
    xs.sort_by(f32::total_cmp);
    xs.dedup();
    // Each column is cut short at the ends so that the band's corners are round.
    let inset = |x: f32| {
        let from_end = x.min(rect.width() - x);
        let into = (radius - from_end).max(0.0);
        radius - (radius * radius - into * into).max(0.0).sqrt()
    };
    let mut mesh = egui::Mesh::default();
    for (column, &x) in xs.iter().enumerate() {
        let color = HsvaGamma { h: x / width, s: 0.85, v: 0.95, a: 1.0 }.into();
        mesh.colored_vertex(pos2(rect.left() + x, rect.top() + inset(x)), color);
        mesh.colored_vertex(pos2(rect.left() + x, rect.bottom() - inset(x)), color);
        if column + 1 < xs.len() {
            let k = column as u32 * 2;
            mesh.add_triangle(k, k + 1, k + 2);
            mesh.add_triangle(k + 1, k + 3, k + 2);
        }
    }
    painter.add(mesh);
    let edge = if hovered { t.text } else { t.line };
    painter.rect_stroke(rect, corners, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    if ringed {
        accent_ring(painter, t, rect, corners);
    }
}

/// Paints a rounded square filled with `color`, or struck through in `danger` where `color` is none.
///
/// The square's edge is `t.line`, or `edge` where `color` is none.
pub(crate) fn chip(
    painter: &egui::Painter,
    t: &crate::Theme,
    (rect, corners): (Rect, u8),
    color: Option<Color32>,
    edge: Color32,
) {
    match color {
        Some(color) => _ = painter.rect_filled(rect, corners, color),
        None => {
            let inset = (rect.width() * 0.18).round();
            let slash =
                [rect.left_bottom() + vec2(inset, -inset), rect.right_top() + vec2(-inset, inset)];
            painter.line_segment(slash, Stroke::new(1.5, t.danger));
        }
    }
    let edge = if color.is_some() { t.line } else { edge };
    painter.rect_stroke(rect, corners, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
}

/// Shows `add` in a popover that opens from `under` as a menu does while `open`, and returns its result.
///
/// [`crate::button::opened_menu`] gives `under` for the key that opens it.
/// A press outside the popover closes the popover. Escape closes it too, and so does a call of `add` that returns true.
/// The notes and cards of the page stay down while the popover is open.
pub fn popover(
    ui: &Ui,
    id: egui::Id,
    under: Rect,
    open: &mut bool,
    add: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    if !*open {
        return false;
    }
    crate::popover::cover(ui.ctx());
    let t = theme(ui);
    let frame = crate::popover::framed(&ui.ctx().global_style(), t.card_radius, t.gap);
    let popup = egui::Popup::new(id, ui.ctx().clone(), under, ui.layer_id())
        .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
        .frame(frame);
    let Some(area) = popup.show(add) else { return false };
    let pressed_outside = ui.input(|i| {
        i.pointer.any_pressed()
            && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p))
    });
    let escaped = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    if area.inner || pressed_outside || escaped {
        *open = false;
    }
    area.inner
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIFT: egui::Modifiers = egui::Modifiers::SHIFT;
    const ALT: egui::Modifiers = egui::Modifiers::ALT;

    #[test]
    fn shift_makes_a_rectangle_or_an_oval_square_toward_the_drag() {
        let square = Rect::from_min_max(pos2(-40.0, 10.0), pos2(10.0, 60.0));
        let (a, b) = (pos2(10.0, 10.0), pos2(-40.0, 30.0));
        assert_eq!(ShapeKind::Rect.between(a, b, SHIFT), Shape::Rect(square));
        assert_eq!(ShapeKind::Oval.between(a, b, SHIFT), Shape::Oval(square));
    }

    #[test]
    fn shift_keeps_a_line_to_steps_of_45_degrees_at_the_length_of_the_drag() {
        let Shape::Arrow(a, b) = ShapeKind::Arrow.between(Pos2::ZERO, pos2(30.0, 40.0), SHIFT)
        else {
            panic!("not an arrow");
        };
        assert_eq!(a, Pos2::ZERO);
        assert!((b.x - b.y).abs() < 1e-3 && (b.to_vec2().length() - 50.0).abs() < 1e-3, "{b:?}");
        let flat = ShapeKind::Line.between(Pos2::ZERO, pos2(40.0, 3.0), SHIFT);
        let Shape::Line(_, b) = flat else { panic!("not a line") };
        assert!(b.y.abs() < 1e-3 && (b.x - 40.0_f32.hypot(3.0)).abs() < 1e-3, "{b:?}");
    }

    #[test]
    fn option_draws_a_shape_from_its_center() {
        let (a, b) = (pos2(50.0, 50.0), pos2(70.0, 60.0));
        let centered = Rect::from_min_max(pos2(30.0, 40.0), pos2(70.0, 60.0));
        assert_eq!(ShapeKind::Rect.between(a, b, ALT), Shape::Rect(centered));
        assert_eq!(ShapeKind::Line.between(a, b, ALT), Shape::Line(pos2(30.0, 40.0), b));
        let circle = Rect::from_min_max(pos2(30.0, 30.0), pos2(70.0, 70.0));
        assert_eq!(ShapeKind::Oval.between(a, b, SHIFT | ALT), Shape::Oval(circle));
    }

    #[test]
    fn a_shape_follows_the_modifiers_down_when_the_drag_ends() {
        let mut sketch = Sketch { tool: Tool::Shape(ShapeKind::Rect), ..Sketch::default() };
        sketch.press(Pos2::ZERO, 1.0);
        sketch.drag(pos2(40.0, 10.0), 1.0);
        sketch.modifiers = SHIFT;
        sketch.release();
        let square = Rect::from_min_max(Pos2::ZERO, pos2(40.0, 40.0));
        assert_eq!(sketch.done.map(|mark| mark.shape), Some(Shape::Rect(square)));
        assert_eq!(sketch.selected, Some(0));
    }

    #[test]
    fn shift_keeps_a_reshaped_rectangle_in_proportion_and_option_keeps_its_center() {
        let rect = Shape::Rect(Rect::from_min_max(pos2(0.0, 0.0), pos2(40.0, 20.0)));
        let wider = Rect::from_min_max(pos2(0.0, 0.0), pos2(80.0, 40.0));
        assert_eq!(rect.reshaped(2, pos2(80.0, 25.0), SHIFT), Shape::Rect(wider));
        let centered = Rect::from_min_max(pos2(-10.0, -5.0), pos2(50.0, 25.0));
        assert_eq!(rect.reshaped(2, pos2(50.0, 25.0), ALT), Shape::Rect(centered));
    }

    #[test]
    fn shift_keeps_a_reshaped_line_to_steps_of_45_degrees_from_its_other_end() {
        let line = Shape::Line(pos2(10.0, 10.0), pos2(50.0, 10.0));
        let Shape::Line(a, b) = line.reshaped(0, pos2(-30.0, 12.0), SHIFT) else { panic!() };
        assert_eq!(b, pos2(50.0, 10.0));
        assert!((a.y - 10.0).abs() < 1e-3 && a.x < -29.0, "{a:?}");
    }

    #[test]
    fn while_command_is_down_a_drawing_tool_moves_any_mark_and_draws_nothing() {
        let line = Shape::Line(pos2(0.0, 0.0), pos2(40.0, 0.0));
        let mut sketch = Sketch { tool: Tool::Shape(ShapeKind::Rect), ..Sketch::default() };
        sketch.marks = vec![Mark { shape: line.clone(), style: Style::default() }];
        sketch.modifiers = egui::Modifiers::COMMAND;
        sketch.press(pos2(20.0, 0.0), 1.0);
        sketch.drag(pos2(20.0, 10.0), 1.0);
        sketch.release();
        let moved = line.map(|p| p + vec2(0.0, 10.0));
        assert_eq!(sketch.edit.take().and_then(|(_, mark)| mark).map(|m| m.shape), Some(moved));
        sketch.press(pos2(100.0, 100.0), 1.0);
        sketch.drag(pos2(140.0, 140.0), 1.0);
        sketch.release();
        assert!(sketch.done.is_none() && sketch.selected.is_none());
    }

    #[test]
    fn option_drag_copies_the_mark_and_selects_the_copy() {
        let line = Shape::Line(pos2(0.0, 0.0), pos2(40.0, 0.0));
        let style = Style { stroke: COLORS[4], ..Style::default() };
        let mut sketch =
            Sketch { marks: vec![Mark { shape: line.clone(), style }], ..Sketch::default() };
        sketch.modifiers = ALT;
        sketch.press(pos2(20.0, 0.0), 1.0);
        sketch.drag(pos2(20.0, 10.0), 1.0);
        assert_eq!(sketch.grabbed(), None);
        sketch.release();
        let copy = Mark { shape: line.map(|p| p + vec2(0.0, 10.0)), style };
        assert_eq!((sketch.done, sketch.edit, sketch.selected), (Some(copy), None, Some(1)));
    }

    #[test]
    fn a_nudge_moves_the_selected_mark() {
        let line = Shape::Line(pos2(0.0, 0.0), pos2(40.0, 0.0));
        let marks = vec![Mark { shape: line.clone(), style: Style::default() }];
        let mut sketch = Sketch { marks, ..Sketch::default() };
        assert!(!sketch.nudge(vec2(1.0, 0.0)));
        sketch.selected = Some(0);
        assert!(sketch.nudge(vec2(-10.0, 1.0)));
        let moved = line.map(|p| p + vec2(-10.0, 1.0));
        assert_eq!(sketch.edit.and_then(|(_, mark)| mark).map(|m| m.shape), Some(moved));
    }

    #[test]
    fn an_arrows_head_ends_at_its_tip_and_points_back_along_it() {
        let mark =
            Mark { shape: Shape::Arrow(pos2(0.0, 0.0), pos2(100.0, 0.0)), style: Style::default() };
        let paths = mark.paths();
        let head = &paths[1].points;
        assert_eq!(head[1], pos2(100.0, 0.0));
        assert!(head[0].x < 100.0 && head[2].x < 100.0 && head[0].y * head[2].y < 0.0);
    }

    fn mark(shape: Shape, fill: Option<Color32>) -> Mark {
        Mark { shape, style: Style { width: 2.0, stroke: COLORS[0], fill } }
    }

    #[test]
    fn a_line_is_hit_within_reach_of_its_edge_and_missed_past_it() {
        let line = mark(Shape::Line(pos2(0.0, 0.0), pos2(100.0, 0.0)), None);
        assert!(line.hit(pos2(50.0, 5.0), 5.0));
        assert!(!line.hit(pos2(50.0, 7.0), 5.0));
        assert!(!line.hit(pos2(110.0, 0.0), 5.0));
    }

    #[test]
    fn a_rectangle_is_hit_inside_only_where_it_is_filled() {
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 50.0));
        assert!(!mark(Shape::Rect(rect), None).hit(pos2(50.0, 25.0), 2.0));
        assert!(mark(Shape::Rect(rect), Some(COLORS[1])).hit(pos2(50.0, 25.0), 2.0));
        assert!(mark(Shape::Rect(rect), None).hit(pos2(100.0, 25.0), 2.0));
    }

    #[test]
    fn a_drag_of_a_mark_that_is_gone_changes_nothing() {
        let line = mark(Shape::Line(pos2(0.0, 0.0), pos2(100.0, 0.0)), None);
        let mut sketch = Sketch { marks: vec![line], selected: Some(0), ..Sketch::default() };
        sketch.press(pos2(50.0, 0.0), 1.0);
        assert!(sketch.dragging());
        sketch.marks.clear();
        assert_eq!(sketch.grabbed(), None);
        sketch.drag(pos2(60.0, 10.0), 1.0);
        sketch.release();
        assert!(sketch.edit.is_none() && sketch.done.is_none());
    }

    #[test]
    fn a_figure_is_hit_inside_its_filled_paths_whatever_its_style_and_has_no_dots() {
        let square = vec![pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 10.0), pos2(0.0, 10.0)];
        let paths = |filled| vec![Path { points: square.clone(), closed: true, filled }];
        let figure = |filled| mark(Shape::Figure(paths(filled)), None);
        assert!(figure(true).hit(pos2(5.0, 5.0), 1.0));
        assert!(!figure(false).hit(pos2(5.0, 5.0), 1.0));
        assert!(figure(true).shape.handles().is_empty());
        let moved = figure(true).shape.map(|p| p + vec2(20.0, 0.0));
        assert!(mark(moved, None).hit(pos2(25.0, 5.0), 1.0));
    }

    #[test]
    fn recent_colors_are_the_newest_four_and_a_moved_pick_replaces_its_last() {
        let mut recents = Vec::new();
        for color in [COLORS[0], COLORS[1], COLORS[2], COLORS[3], COLORS[4], COLORS[2]] {
            remember(&mut recents, color, false);
        }
        assert_eq!(recents, [COLORS[2], COLORS[4], COLORS[3], COLORS[1]]);
        remember(&mut recents, COLORS[5], true);
        assert_eq!(recents, [COLORS[5], COLORS[4], COLORS[3], COLORS[1]]);
    }

    #[test]
    fn a_dragged_corner_reshapes_a_rectangle_around_the_corner_across_from_it() {
        let rect = Shape::Rect(Rect::from_min_max(pos2(10.0, 10.0), pos2(50.0, 30.0)));
        let reshaped = rect.reshaped(2, pos2(80.0, 60.0), egui::Modifiers::NONE);
        assert_eq!(reshaped, Shape::Rect(Rect::from_min_max(pos2(10.0, 10.0), pos2(80.0, 60.0))));
        let flipped = rect.reshaped(0, pos2(70.0, 40.0), egui::Modifiers::NONE);
        assert_eq!(flipped, Shape::Rect(Rect::from_min_max(pos2(50.0, 30.0), pos2(70.0, 40.0))));
    }

    #[test]
    fn a_dragged_end_moves_only_that_end_of_an_arrow_and_a_scribble_has_no_dots() {
        let arrow = Shape::Arrow(pos2(0.0, 0.0), pos2(10.0, 0.0));
        assert_eq!(
            arrow.reshaped(1, pos2(20.0, 5.0), egui::Modifiers::NONE),
            Shape::Arrow(pos2(0.0, 0.0), pos2(20.0, 5.0))
        );
        assert!(Shape::Ink(vec![pos2(0.0, 0.0), pos2(1.0, 1.0)]).handles().is_empty());
    }
}

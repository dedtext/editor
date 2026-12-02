//! Paints the marks drawn over an image into its pixels for a save or a copy.

use resvg::tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};
use std::ops::Range;

use egui::Color32;
use ui::sketch::{Mark, Shape, Style};

/// Paints `marks` on a clear image of `width` by `height` pixels.
///
/// Returns none where `marks` is empty.
pub(super) fn drawn(
    marks: &[Mark],
    width: u32,
    height: u32,
) -> Result<Option<image::RgbaImage>, String> {
    if marks.is_empty() {
        return Ok(None);
    }
    let mut pixmap = Pixmap::new(width, height)
        .ok_or_else(|| format!("it is {width} × {height} pixels, too large to draw on"))?;
    for mark in marks {
        paint(&mut pixmap, mark);
    }
    let rgba = pixmap.pixels().iter().flat_map(|p| {
        let p = p.demultiply();
        [p.red(), p.green(), p.blue(), p.alpha()]
    });
    let image = image::RgbaImage::from_raw(width, height, rgba.collect());
    Ok(Some(image.ok_or("the marks do not fill the image")?))
}

/// Paints `mark` on `pixmap` in the image's upright stored pixels.
fn paint(pixmap: &mut Pixmap, mark: &Mark) {
    let style = mark.style;
    let paint = |color: egui::Color32| {
        let [r, g, b, a] = color.to_srgba_unmultiplied();
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(r, g, b, a));
        paint.anti_alias = true;
        paint
    };
    for path in mark.paths() {
        let mut builder = PathBuilder::new();
        for (k, point) in path.points.iter().enumerate() {
            match k {
                0 => builder.move_to(point.x, point.y),
                _ => builder.line_to(point.x, point.y),
            }
        }
        if path.closed {
            builder.close();
        }
        let Some(line) = builder.finish() else { continue };
        if let (true, Some(fill)) = (path.filled, style.fill) {
            pixmap.fill_path(&line, &paint(fill), FillRule::Winding, Transform::identity(), None);
        }
        // A closed outline keeps its corners sharp, and an open line is round at its ends and bends.
        let (line_cap, line_join) = match path.closed {
            true => (LineCap::Butt, LineJoin::Miter),
            false => (LineCap::Round, LineJoin::Round),
        };
        let stroke = Stroke { width: style.width, line_cap, line_join, ..Stroke::default() };
        pixmap.stroke_path(&line, &paint(style.stroke), &stroke, Transform::identity(), None);
    }
}

/// The transform from the points of the image of the SVG `text` to the units of its root.
///
/// The root's `viewBox` and `transform` map its units onto an image of `size` points, as resvg maps them.
pub(super) fn units(text: &str, size: resvg::usvg::Size) -> Option<Transform> {
    let document = resvg::usvg::roxmltree::Document::parse(text).ok()?;
    let root = document.root_element();
    let attribute = |name: &str| root.attribute(name);
    let transform = match attribute("transform") {
        Some(value) => {
            let t: svgtypes::Transform = value.parse().ok()?;
            Transform::from_row(
                t.a as f32, t.b as f32, t.c as f32, t.d as f32, t.e as f32, t.f as f32,
            )
        }
        None => Transform::identity(),
    };
    let view_box = match attribute("viewBox") {
        Some(value) => {
            let v: svgtypes::ViewBox = value.parse().ok()?;
            let aspect: svgtypes::AspectRatio = match attribute("preserveAspectRatio") {
                Some(value) => value.parse().ok()?,
                None => svgtypes::AspectRatio::default(),
            };
            viewed(v, aspect, size)?
        }
        None => Transform::identity(),
    };
    transform.pre_concat(view_box).invert()
}

/// Maps the units of `view_box` onto an image of `size` points.
///
/// It aligns them by `aspect` the same way that usvg's own `ViewBox` does.
fn viewed(
    view_box: svgtypes::ViewBox,
    aspect: svgtypes::AspectRatio,
    size: resvg::usvg::Size,
) -> Option<Transform> {
    use svgtypes::Align;
    let [x, y, w, h] = [view_box.x, view_box.y, view_box.w, view_box.h].map(|side| side as f32);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let (sx, sy) = (size.width() / w, size.height() / h);
    let (sx, sy) = match (aspect.align, aspect.slice) {
        (Align::None, _) => (sx, sy),
        (_, true) => (sx.max(sy), sx.max(sy)),
        (_, false) => (sx.min(sy), sx.min(sy)),
    };
    let (left, top) = (-x * sx, -y * sy);
    let (spare_x, spare_y) = (size.width() - w * sx, size.height() - h * sy);
    let (across, down) = match aspect.align {
        Align::None | Align::XMinYMin => (0.0, 0.0),
        Align::XMidYMin => (0.5, 0.0),
        Align::XMaxYMin => (1.0, 0.0),
        Align::XMinYMid => (0.0, 0.5),
        Align::XMidYMid => (0.5, 0.5),
        Align::XMaxYMid => (1.0, 0.5),
        Align::XMinYMax => (0.0, 1.0),
        Align::XMidYMax => (0.5, 1.0),
        Align::XMaxYMax => (1.0, 1.0),
    };
    Some(Transform::from_row(sx, 0.0, 0.0, sy, left + spare_x * across, top + spare_y * down))
}

/// Writes `mark` as an SVG element in the units that `units` maps its points to.
///
/// A mark keeps its shape where `units` only scales and moves. Otherwise a group around the element maps its points.
fn element(mark: &Mark, units: Transform, id: Option<&str>) -> String {
    let straight = units.kx == 0.0 && units.ky == 0.0;
    let (to, group) = match straight {
        true => (units, None),
        false => (Transform::identity(), Some(units)),
    };
    let map = |p: egui::Pos2| {
        let mut point = resvg::tiny_skia::Point::from_xy(p.x, p.y);
        to.map_point(&mut point);
        egui::pos2(point.x, point.y)
    };
    let width = mark.style.width * (to.sx * to.sy).abs().sqrt();
    // An SVG draws no line where the element names none.
    let stroke = match mark.style.stroke.a() {
        0 => String::new(),
        _ => format!(r#" stroke="{}" stroke-width="{}""#, color(mark.style.stroke), number(width)),
    };
    let fill = mark.style.fill.map_or("none".into(), color);
    let round = r#"stroke-linecap="round" stroke-linejoin="round""#;
    let element = match &mark.shape {
        Shape::Line(a, b) => {
            let (a, b) = (map(*a), map(*b));
            let [x1, y1, x2, y2] = [a.x, a.y, b.x, b.y].map(number);
            format!(
                r#"<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}"{stroke} stroke-linecap="round"/>"#
            )
        }
        Shape::Arrow(..) => {
            let d: Vec<String> = (mark.paths().iter())
                .flat_map(|path| {
                    let points = path.points.iter().map(|p| map(*p));
                    points.enumerate().map(|(at, p)| {
                        let step = if at == 0 { 'M' } else { 'L' };
                        format!("{step}{} {}", number(p.x), number(p.y))
                    })
                })
                .collect();
            format!(r#"<path d="{}" fill="none"{stroke} {round}/>"#, d.join(" "))
        }
        Shape::Rect(rect) => {
            let rect = egui::Rect::from_two_pos(map(rect.min), map(rect.max));
            let [x, y, w, h] = [rect.min.x, rect.min.y, rect.width(), rect.height()].map(number);
            format!(r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{fill}"{stroke}/>"#)
        }
        Shape::Oval(rect) => {
            let rect = egui::Rect::from_two_pos(map(rect.min), map(rect.max));
            let [cx, cy] = [rect.center().x, rect.center().y].map(number);
            let [rx, ry] = [rect.width() / 2.0, rect.height() / 2.0].map(number);
            match rx == ry {
                true => format!(r#"<circle cx="{cx}" cy="{cy}" r="{rx}" fill="{fill}"{stroke}/>"#),
                false => format!(
                    r#"<ellipse cx="{cx}" cy="{cy}" rx="{rx}" ry="{ry}" fill="{fill}"{stroke}/>"#
                ),
            }
        }
        Shape::Ink(points) => {
            let points: Vec<String> = points
                .iter()
                .map(|p| map(*p))
                .map(|p| format!("{},{}", number(p.x), number(p.y)))
                .collect();
            format!(r#"<polyline points="{}" fill="none"{stroke} {round}/>"#, points.join(" "))
        }
        // A figure is written again in place, so only its outline can be written as a new element.
        Shape::Figure(paths) => {
            let lines = paths.iter().map(|path| {
                let points = path.points.iter().map(|p| map(*p)).enumerate();
                let mut line: Vec<String> = points
                    .map(|(at, p)| {
                        let step = if at == 0 { 'M' } else { 'L' };
                        format!("{step}{} {}", number(p.x), number(p.y))
                    })
                    .collect();
                if path.closed {
                    line.push("Z".into());
                }
                line.join(" ")
            });
            let d = lines.collect::<Vec<_>>().join(" ");
            format!(r#"<path d="{d}" fill="{fill}"{stroke} {round}/>"#)
        }
    };
    // An id goes right after the name of the element, as it often does in a file.
    let element = match (id, element.find(' ')) {
        (Some(id), Some(space)) => {
            format!(r#"{} id="{id}"{}"#, &element[..space], &element[space..])
        }
        _ => element,
    };
    match group {
        None => element,
        Some(t) => {
            let [a, b, c, d, e, f] = [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty].map(number);
            format!(r#"<g transform="matrix({a} {b} {c} {d} {e} {f})">{element}</g>"#)
        }
    }
}

/// Writes `mark` as the last child of the root of the SVG `text`, in the units that `units` maps its points to.
///
/// Returns the byte where the element goes and the text to put there. An element on a line of its own is indented
/// past the line of the root's end tag by two spaces.
pub(crate) fn inserted(text: &str, mark: &Mark, units: Transform) -> Option<(usize, String)> {
    let element = element(mark, units, None);
    let end = text.rfind("</svg>")?;
    let line = text[..end].rfind('\n').map_or(0, |at| at + 1);
    let indent = &text[line..end];
    match indent.chars().all(|c| c == ' ' || c == '\t') && line > 0 {
        true => Some((line, format!("{indent}  {element}\n"))),
        false => Some((end, element)),
    }
}

/// Writes `color` as `#rrggbb`, or as `#rrggbbaa` where it is see-through.
fn color(color: egui::Color32) -> String {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    match a {
        255 => format!("#{r:02x}{g:02x}{b:02x}"),
        _ => format!("#{r:02x}{g:02x}{b:02x}{a:02x}"),
    }
}

/// The SVG of a file, and the marks that a click can select in it.
#[derive(Clone, Debug)]
pub struct Marking {
    /// The transform from the points of the image to the units of the root.
    pub units: Transform,
    /// The shapes among the root's children that the editor can write again as they were.
    pub elements: Vec<Element>,
}

impl Marking {
    /// Reads the SVG `text`, which `tree` draws.
    ///
    /// The tree is read from the text that [`with_ids`] writes. Returns none where the root's units cannot be read.
    pub(super) fn read(text: &str, tree: &resvg::usvg::Tree) -> Option<Marking> {
        let units = units(text, tree.size())?;
        Some(Marking { units, elements: elements(text, units, tree) })
    }

    /// Writes `mark` in place of the element at `index`.
    ///
    /// It returns the bytes that the mark replaces and the new text. A mark that is none deletes the element, and the
    /// element's line too where the element is alone on it.
    pub fn rewritten(
        &self,
        text: &str,
        index: usize,
        mark: Option<&Mark>,
    ) -> Option<(Range<usize>, String)> {
        let old = self.elements.get(index)?;
        let range = old.range.clone();
        // An element of a text that changed since it was read may lie past the end.
        text.get(range.clone())?;
        if let (Some(mark), Some(moves)) = (mark, &old.moves) {
            let start = |mark: &Mark| match &mark.shape {
                Shape::Figure(paths) => paths.first().map(|path| path.points[0]),
                _ => None,
            };
            let mut moved = start(mark)? - start(&old.mark)?;
            // A move in the points of the image is a move in the units of the root, as `units` scales them.
            moved = egui::vec2(moved.x * self.units.sx, moved.y * self.units.sy);
            let [dx, dy] = [moved.x, moved.y].map(|side| f64::from((side * 10.0).round() / 10.0));
            if dx == 0.0 && dy == 0.0 {
                return None;
            }
            let at = moves.range();
            let (from, to) = (at.start - range.start, at.end - range.start);
            let mut written = text[range.clone()].to_string();
            written.replace_range(from..to, &moves.written(&text[at], dx, dy)?);
            return Some((range, written));
        }
        let Some(mark) = mark else {
            let line = text[..range.start].rfind('\n').map_or(0, |at| at + 1);
            let rest = &text[range.end..];
            let after = rest.find('\n').filter(|&at| rest[..at].trim().is_empty());
            return Some(match (text[line..range.start].trim().is_empty(), after) {
                (true, Some(at)) => (line..range.end + at + 1, String::new()),
                _ => (range, String::new()),
            });
        };
        Some((range, element(mark, self.units, old.id.as_deref())))
    }
}

/// A shape of an SVG that the editor can select and write again.
#[derive(Clone, Debug)]
pub struct Element {
    /// The bytes of the element in the text.
    range: Range<usize>,
    /// The shape in the points of the image.
    pub mark: Mark,
    id: Option<String>,
    /// Where the text of a figure changes when the figure moves, for an element that is a figure.
    moves: Option<Moves>,
}

/// The part of the text of a figure that a move writes again.
///
/// A move shifts the points of a path's data, or puts a translation before a `transform`, or adds a `transform` after
/// the element's name.
#[derive(Clone, Debug)]
enum Moves {
    /// The bytes of the path's data.
    Data(Range<usize>),
    /// The bytes of the value of its `transform`.
    Transform(Range<usize>),
    /// The byte after the name of the element.
    Name(usize),
}

impl Moves {
    fn range(&self) -> Range<usize> {
        match self {
            Moves::Data(range) | Moves::Transform(range) => range.clone(),
            Moves::Name(at) => *at..*at,
        }
    }

    /// Writes `old` again with the figure moved by `dx` and `dy`.
    ///
    /// `old` is the text at [`Moves::range`].
    fn written(&self, old: &str, dx: f64, dy: f64) -> Option<String> {
        match self {
            Moves::Data(_) => shifted(old, dx, dy),
            Moves::Transform(_) => Some(translated(old, dx, dy)),
            Moves::Name(_) => {
                Some(format!(r#" transform="translate({} {})""#, coordinate(dx), coordinate(dy)))
            }
        }
    }
}

/// The names of the elements that move as a whole where the editor cannot write them as a mark.
const FIGURES: [&str; 4] = ["path", "g", "text", "use"];

/// Finds the id by which the tree knows the root's child `node`.
///
/// A node without an id of its own has the one that [`with_ids`] writes into the text.
fn figure_id(node: resvg::usvg::roxmltree::Node) -> String {
    let id = node.attribute("id").map(String::from);
    id.unwrap_or_else(|| format!("ded-figure-{}", node.range().start))
}

/// Writes an id into each child of the root of the SVG `text` that can be a figure and has none.
///
/// Returns none where each such child has an id already, or where `text` is not XML.
pub(super) fn with_ids(text: &str) -> Option<String> {
    let document = resvg::usvg::roxmltree::Document::parse(text).ok()?;
    let nameless = (document.root_element().children())
        .filter(|node| FIGURES.contains(&node.tag_name().name()) && node.attribute("id").is_none());
    let ids: Vec<(usize, String)> =
        nameless.map(|node| (name_end(text, node.range().start), figure_id(node))).collect();
    if ids.is_empty() {
        return None;
    }
    let mut copy = String::with_capacity(text.len() + ids.len() * 24);
    let mut from = 0;
    for (at, id) in ids {
        copy.push_str(&text[from..at]);
        copy.push_str(&format!(r#" id="{id}""#));
        from = at;
    }
    copy.push_str(&text[from..]);
    Some(copy)
}

/// The byte after the name of the tag that starts at `start` in `text`.
fn name_end(text: &str, start: usize) -> usize {
    let name = &text[start + 1..];
    let length = name.find(|c: char| c.is_whitespace() || c == '/' || c == '>');
    start + 1 + length.unwrap_or(name.len())
}

/// Reads the root's child `node` as a figure with its outline from `tree`.
///
/// Returns none where `tree` does not draw the node.
fn figure(
    text: &str,
    node: resvg::usvg::roxmltree::Node,
    tree: &resvg::usvg::Tree,
) -> Option<(Mark, Moves)> {
    let name = node.tag_name().name();
    if !FIGURES.contains(&name) {
        return None;
    }
    let paths = outline(tree.node_by_id(&figure_id(node))?);
    if paths.is_empty() {
        return None;
    }
    // The data of a path moves where it can be read, so that a move adds no transform.
    let data = node.attribute_node("d").map(|d| d.range_value());
    let moves = match (node.attribute_node("transform"), data) {
        (Some(transform), _) => Moves::Transform(transform.range_value()),
        (None, Some(d)) if name == "path" && shifted(&text[d.clone()], 0.0, 0.0).is_some() => {
            Moves::Data(d)
        }
        (None, _) => Moves::Name(name_end(text, node.range().start)),
    };
    let style = Style { width: 0.0, stroke: Color32::TRANSPARENT, fill: None };
    Some((Mark { shape: Shape::Figure(paths), style }, moves))
}

/// The segments into which a curve of an outline is cut.
const CURVE_STEPS: usize = 12;

/// Lists the lines around each part that `node` draws, in the points of the image.
///
/// A text or a picture is the rectangle around it.
fn outline(node: &resvg::usvg::Node) -> Vec<ui::sketch::Path> {
    use resvg::tiny_skia::PathSegment;
    use resvg::usvg::Node;
    let rectangle = |rect: resvg::usvg::Rect| {
        let [left, top, right, bottom] = [rect.left(), rect.top(), rect.right(), rect.bottom()];
        let corners = [(left, top), (right, top), (right, bottom), (left, bottom)];
        let points = corners.into_iter().map(|(x, y)| egui::pos2(x, y)).collect();
        ui::sketch::Path { points, closed: true, filled: true }
    };
    let path = match node {
        Node::Group(group) => return group.children().iter().flat_map(outline).collect(),
        Node::Text(_) | Node::Image(_) => {
            return node.abs_bounding_box().map(rectangle).into_iter().collect();
        }
        Node::Path(path) if path.is_visible() => path,
        Node::Path(_) => return Vec::new(),
    };
    let Some(data) = path.data().clone().transform(path.abs_transform()) else { return Vec::new() };
    let filled = path.fill().is_some();
    let mut lines: Vec<ui::sketch::Path> = Vec::new();
    let mut at = egui::Pos2::ZERO;
    let to = |lines: &mut Vec<ui::sketch::Path>, at: egui::Pos2, p: egui::Pos2| {
        if lines.last().is_none_or(|line| line.closed) {
            lines.push(ui::sketch::Path { points: vec![at], closed: false, filled });
        }
        lines.last_mut().into_iter().for_each(|line| line.points.push(p));
    };
    let pos = |p: resvg::tiny_skia::Point| egui::pos2(p.x, p.y);
    for segment in data.segments() {
        let end = match segment {
            PathSegment::MoveTo(p) => {
                lines.push(ui::sketch::Path { points: vec![pos(p)], closed: false, filled });
                pos(p)
            }
            PathSegment::LineTo(p) => {
                to(&mut lines, at, pos(p));
                pos(p)
            }
            PathSegment::QuadTo(c, p) => {
                let (c, p) = (pos(c), pos(p));
                for step in 1..=CURVE_STEPS {
                    let t = step as f32 / CURVE_STEPS as f32;
                    let u = 1.0 - t;
                    let q = at.to_vec2() * u * u + c.to_vec2() * 2.0 * u * t + p.to_vec2() * t * t;
                    to(&mut lines, at, q.to_pos2());
                }
                p
            }
            PathSegment::CubicTo(c, d, p) => {
                let (c, d, p) = (pos(c), pos(d), pos(p));
                for step in 1..=CURVE_STEPS {
                    let t = step as f32 / CURVE_STEPS as f32;
                    let u = 1.0 - t;
                    let q = at.to_vec2() * u * u * u
                        + c.to_vec2() * 3.0 * u * u * t
                        + d.to_vec2() * 3.0 * u * t * t
                        + p.to_vec2() * t * t * t;
                    to(&mut lines, at, q.to_pos2());
                }
                p
            }
            PathSegment::Close => {
                let line = lines.last_mut().filter(|line| !line.closed);
                let start = line.map(|line| {
                    line.closed = true;
                    line.points[0]
                });
                start.unwrap_or(at)
            }
        };
        at = end;
    }
    lines.retain(|line| line.points.len() >= 2);
    lines
}

/// Puts a move by `dx` and `dy` before the transform list `value`.
///
/// A list that starts with a translation has the move added to that translation.
fn translated(value: &str, dx: f64, dy: f64) -> String {
    let start = value.trim_start();
    let first = start.strip_prefix("translate(").and_then(|inside| {
        let end = inside.find(')')?;
        let numbers: Vec<f64> =
            svgtypes::NumberListParser::from(&inside[..end]).collect::<Result<_, _>>().ok()?;
        let (x, y) = match numbers.as_slice() {
            [x] => (*x, 0.0),
            [x, y] => (*x, *y),
            _ => return None,
        };
        Some((x, y, inside[end + 1..].trim_start()))
    });
    let (x, y, rest) = match first {
        Some((x, y, rest)) => (x + dx, y + dy, rest),
        None => (dx, dy, start),
    };
    let translation = format!("translate({} {})", coordinate(x), coordinate(y));
    match rest.is_empty() {
        true => translation,
        false => format!("{translation} {rest}"),
    }
}

/// Counts the arguments that `command` of path data takes.
///
/// Returns none for a letter that is not a command.
fn arity(command: u8) -> Option<usize> {
    match command.to_ascii_uppercase() {
        b'M' | b'L' | b'T' => Some(2),
        b'H' | b'V' => Some(1),
        b'S' | b'Q' => Some(4),
        b'C' => Some(6),
        b'A' => Some(7),
        b'Z' => Some(0),
        _ => None,
    }
}

/// Picks out the argument `slot` of `command` as an x or a y given in full.
///
/// Returns true for an x, false for a y, and none for any other argument. The first point of a path is given in full even where its command is relative.
fn axis(command: u8, slot: usize, starts: bool) -> Option<bool> {
    if command.is_ascii_lowercase() && !(starts && command == b'm') {
        return None;
    }
    match (command.to_ascii_uppercase(), slot) {
        (b'H', _) => Some(true),
        (b'V', _) => Some(false),
        (b'A', 5) => Some(true),
        (b'A', 6) => Some(false),
        (b'A', _) => None,
        (_, slot) => Some(slot % 2 == 0),
    }
}

/// Measures the number at the start of `text` in bytes.
///
/// Returns none where no number starts the text.
fn number_length(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let digits = |from: usize| bytes[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let mut at = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let whole = digits(at);
    at += whole;
    let mut fraction = 0;
    if bytes.get(at) == Some(&b'.') {
        fraction = digits(at + 1);
        at += 1 + fraction;
    }
    if whole + fraction == 0 {
        return None;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(at + 1), Some(b'+' | b'-')));
        let power = digits(at + 1 + sign);
        if power > 0 {
            at += 1 + sign + power;
        }
    }
    Some(at)
}

/// Moves each point that the path data `d` gives in full by `dx` and `dy`.
///
/// A point given from the one before it moves with that point. The rest of the text stays as it was, and so does each
/// number on an axis that does not move. Returns none where `d` cannot be read.
fn shifted(d: &str, dx: f64, dy: f64) -> Option<String> {
    let mut written = String::with_capacity(d.len() + 16);
    let (mut command, mut argument, mut commands) = (None, 0, 0);
    let mut at = 0;
    while let Some(c) = d[at..].chars().next() {
        if c.is_whitespace() || c == ',' {
            written.push(c);
            at += c.len_utf8();
            continue;
        }
        if c.is_ascii_alphabetic() {
            arity(c as u8)?;
            (command, argument, commands) = (Some(c as u8), 0, commands + 1);
            written.push(c);
            at += 1;
            continue;
        }
        let command = command?;
        let slot = argument % arity(command).filter(|&arity| arity > 0)?;
        let flag = command.eq_ignore_ascii_case(&b'a') && matches!(slot, 3 | 4);
        let length = match flag {
            true => matches!(c, '0' | '1').then_some(1)?,
            false => number_length(&d[at..])?,
        };
        let token = &d[at..at + length];
        let by = axis(command, slot, commands == 1 && argument < 2)
            .map(|across| if across { dx } else { dy });
        match by {
            // A number that does not move keeps its text, even where it cannot be read.
            None | Some(0.0) => written.push_str(token),
            Some(by) => {
                let value: f64 = token.parse().ok()?;
                let moved = coordinate(value + by);
                // A number that lost its sign or its point is kept apart from the numbers on each side.
                let joins = |c: char| c.is_ascii_digit() || c == '.';
                if !moved.starts_with('-') && written.ends_with(joins) {
                    written.push(' ');
                }
                written.push_str(&moved);
                if !moved.contains('.') && d[at + length..].starts_with('.') {
                    written.push(' ');
                }
            }
        }
        argument += 1;
        at += length;
    }
    Some(written)
}

/// Writes `value` to a thousandth, without a trailing zero.
fn coordinate(value: f64) -> String {
    // Adding zero turns a negative zero positive.
    format!("{}", (value * 1000.0).round() / 1000.0 + 0.0)
}

/// The attributes that the editor can write again as they were.
const WRITTEN: [&str; 21] = [
    "x",
    "y",
    "width",
    "height",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "points",
    "d",
    "stroke",
    "stroke-width",
    "fill",
    "stroke-linecap",
    "stroke-linejoin",
    "id",
];

/// Lists the children of the root of the SVG `text` that the editor can write again as they were, or move.
///
/// They are in the points of the image that `units` maps to the units of the root. A root that `units` turns or
/// skews has none, since a mark written into it is wrapped in a group. Each figure has its outline from `tree`.
///
/// A rectangle that covers the whole image is the image's ground, so it is not listed.
fn elements(text: &str, units: Transform, tree: &resvg::usvg::Tree) -> Vec<Element> {
    let size = tree.size();
    let whole =
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.width(), size.height()));
    let ground =
        |mark: &Mark| matches!(mark.shape, Shape::Rect(r) if r.expand(0.5).contains_rect(whole));
    let straight = units.kx == 0.0 && units.ky == 0.0;
    let (Ok(document), Some(to_points)) =
        (resvg::usvg::roxmltree::Document::parse(text), units.invert().filter(|_| straight))
    else {
        return Vec::new();
    };
    let to_points = |p: egui::Pos2| {
        let mut point = resvg::tiny_skia::Point::from_xy(p.x, p.y);
        to_points.map_point(&mut point);
        egui::pos2(point.x, point.y)
    };
    let scale = (units.sx * units.sy).abs().sqrt();
    let shapes = document.root_element().children().filter(|node| node.is_element());
    shapes
        .filter_map(|node| {
            let (range, id) = (node.range(), node.attribute("id").map(String::from));
            let Some(mark) = parsed(node) else {
                let (mark, moves) = figure(text, node, tree)?;
                return Some(Element { range, mark, id, moves: Some(moves) });
            };
            let style = Style { width: mark.style.width / scale, ..mark.style };
            let mark = Mark { shape: mark.shape.map(to_points), style };
            if ground(&mark) {
                return None;
            }
            Some(Element { range, mark, id, moves: None })
        })
        .collect()
}

/// Reads `node` as a mark in the units of its SVG.
///
/// Returns none where the editor cannot write the node again as it was.
fn parsed(node: resvg::usvg::roxmltree::Node) -> Option<Mark> {
    let plain = node.attributes().all(|a| a.namespace().is_none() && WRITTEN.contains(&a.name()));
    let empty = node.children().all(|child| child.text().is_some_and(|t| t.trim().is_empty()));
    if !plain || !empty {
        return None;
    }
    let number =
        |name: &str| node.attribute(name).map_or(Some(0.0), |v| v.trim().parse::<f32>().ok());
    let point = |x: &str, y: &str| Some(egui::pos2(number(x)?, number(y)?));
    let paint = |name: &str| match node.attribute(name)?.trim() {
        "none" => Some(None),
        value => value
            .parse::<svgtypes::Color>()
            .ok()
            .map(|c| Some(Color32::from_rgba_unmultiplied(c.red, c.green, c.blue, c.alpha))),
    };
    let stroke = match node.attribute("stroke") {
        None => Color32::TRANSPARENT,
        Some(_) => paint("stroke")?.unwrap_or(Color32::TRANSPARENT),
    };
    let width = match node.attribute("stroke-width") {
        None => 1.0,
        Some(_) => number("stroke-width")?,
    };
    // A shape without a fill is filled black, and an open line is written without one.
    let fill = match node.attribute("fill") {
        None => Some(Color32::BLACK),
        Some(_) => paint("fill")?,
    };
    let open = fill.is_none();
    let shape = match node.tag_name().name() {
        "line" => Shape::Line(point("x1", "y1")?, point("x2", "y2")?),
        "rect" if node.attribute("rx").is_none() && node.attribute("ry").is_none() => {
            let size = egui::vec2(number("width")?, number("height")?);
            let min = point("x", "y")?;
            (size.min_elem() > 0.0).then(|| Shape::Rect(egui::Rect::from_min_size(min, size)))?
        }
        "ellipse" => {
            let radius = egui::vec2(number("rx")?, number("ry")?);
            let center = point("cx", "cy")?;
            let oval = Shape::Oval(egui::Rect::from_center_size(center, radius * 2.0));
            (radius.min_elem() > 0.0).then_some(oval)?
        }
        "circle" => {
            let r = number("r")?;
            let center = point("cx", "cy")?;
            let oval =
                Shape::Oval(egui::Rect::from_center_size(center, egui::Vec2::splat(r * 2.0)));
            (r > 0.0).then_some(oval)?
        }
        "polyline" if open => Shape::Ink(polyline(node.attribute("points")?)?),
        "path" if open => path(node.attribute("d")?)?,
        _ => return None,
    };
    let fill = match shape {
        Shape::Line(..) | Shape::Arrow(..) | Shape::Ink(_) | Shape::Figure(_) => None,
        Shape::Rect(_) | Shape::Oval(_) => fill,
    };
    let visible = stroke.a() > 0 || fill.is_some();
    visible.then_some(Mark { shape, style: Style { width, stroke, fill } })
}

/// Reads the `points` of a polyline of at least two points.
fn polyline(points: &str) -> Option<Vec<egui::Pos2>> {
    let points: Vec<egui::Pos2> =
        svgtypes::PointsParser::from(points).map(|(x, y)| egui::pos2(x as f32, y as f32)).collect();
    (points.len() >= 2).then_some(points)
}

/// Reads the path `d` as a line through its points, or as an arrow as [`element`] writes one.
///
/// The path may only move and draw lines to points given in full.
fn path(d: &str) -> Option<Shape> {
    let mut lines: Vec<Vec<egui::Pos2>> = Vec::new();
    for segment in svgtypes::PathParser::from(d) {
        match segment.ok()? {
            svgtypes::PathSegment::MoveTo { abs: true, x, y } => {
                lines.push(vec![egui::pos2(x as f32, y as f32)])
            }
            svgtypes::PathSegment::LineTo { abs: true, x, y } => {
                lines.last_mut()?.push(egui::pos2(x as f32, y as f32))
            }
            _ => return None,
        }
    }
    match lines.as_slice() {
        [line] if line.len() >= 2 => Some(Shape::Ink(line.clone())),
        [shaft, head] if shaft.len() == 2 && head.len() == 3 && head[1] == shaft[1] => {
            Some(Shape::Arrow(shaft[0], shaft[1]))
        }
        _ => None,
    }
}

/// Writes `value` to a tenth, without a trailing zero.
fn number(value: f32) -> String {
    // Adding zero turns a negative zero positive.
    format!("{}", (value * 10.0).round() / 10.0 + 0.0)
}

#[cfg(test)]
mod tests {
    use egui::{Color32, pos2};
    use resvg::usvg::Size;
    use ui::sketch::{COLORS, Style};

    use super::*;

    const SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"360\" viewBox=\"0 0 200 120\">\n  <rect width=\"200\" height=\"120\"/>\n</svg>\n";

    fn style(fill: Option<Color32>) -> Style {
        Style { width: 3.0, stroke: COLORS[0], fill }
    }

    fn point(units: Transform, x: f32, y: f32) -> (f32, f32) {
        let mut p = resvg::tiny_skia::Point::from_xy(x, y);
        units.map_point(&mut p);
        (p.x, p.y)
    }

    #[test]
    fn the_points_of_an_svg_map_into_its_view_box() {
        let units = units(SVG, Size::from_wh(600.0, 360.0).unwrap()).unwrap();
        assert_eq!(point(units, 300.0, 180.0), (100.0, 60.0));
    }

    #[test]
    fn a_view_box_of_another_shape_is_centered_as_resvg_centers_it() {
        let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="100" viewBox="0 0 100 100"/>"#;
        let units = units(text, Size::from_wh(300.0, 100.0).unwrap()).unwrap();
        assert_eq!(point(units, 100.0, 0.0), (0.0, 0.0));
        assert_eq!(point(units, 150.0, 50.0), (50.0, 50.0));
    }

    #[test]
    fn a_root_transform_is_undone_before_its_view_box() {
        let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" transform="translate(10 0)"/>"#;
        let units = units(text, Size::from_wh(100.0, 100.0).unwrap()).unwrap();
        assert_eq!(point(units, 10.0, 5.0), (0.0, 5.0));
    }

    #[test]
    fn text_that_is_not_xml_has_no_units() {
        assert!(units("not svg", Size::from_wh(1.0, 1.0).unwrap()).is_none());
    }

    #[test]
    fn each_shape_is_written_as_its_own_element_in_the_units_of_the_root() {
        let third = Transform::from_scale(1.0 / 3.0, 1.0 / 3.0);
        let rect = egui::Rect::from_min_max(pos2(30.0, 60.0), pos2(90.0, 0.0));
        let written = |shape, fill| element(&Mark { shape, style: style(fill) }, third, None);
        assert_eq!(
            written(Shape::Line(pos2(0.0, 0.0), pos2(30.0, 3.0)), None),
            r##"<line x1="0" y1="0" x2="10" y2="1" stroke="#e5484d" stroke-width="1" stroke-linecap="round"/>"##
        );
        assert_eq!(
            written(Shape::Rect(rect), Some(COLORS[4])),
            r##"<rect x="10" y="0" width="20" height="20" fill="#0090ff" stroke="#e5484d" stroke-width="1"/>"##
        );
        assert_eq!(
            written(Shape::Oval(rect), None),
            r##"<circle cx="20" cy="10" r="10" fill="none" stroke="#e5484d" stroke-width="1"/>"##
        );
        assert!(
            written(Shape::Ink(vec![pos2(0.0, 0.0), pos2(1.0, 2.0)]), None)
                .starts_with(r#"<polyline points="0,0 0.3,0.7" fill="none""#)
        );
        assert!(
            written(Shape::Arrow(pos2(0.0, 0.0), pos2(60.0, 0.0)), None)
                .starts_with(r#"<path d="M0 0 L20 0 M"#)
        );
    }

    #[test]
    fn a_turned_root_wraps_a_mark_in_a_group_that_maps_its_points() {
        let units = Transform::from_rotate(90.0);
        let line = Mark { shape: Shape::Line(pos2(0.0, 0.0), pos2(4.0, 0.0)), style: style(None) };
        let written = element(&line, units, None);
        assert!(
            written
                .starts_with(r#"<g transform="matrix(0 1 -1 0 0 0)"><line x1="0" y1="0" x2="4""#)
        );
    }

    #[test]
    fn a_mark_goes_on_its_own_line_before_the_end_of_the_root_indented_past_it() {
        let line = Mark { shape: Shape::Line(pos2(0.0, 0.0), pos2(3.0, 0.0)), style: style(None) };
        let (at, put) = inserted(SVG, &line, Transform::identity()).unwrap();
        assert_eq!(&SVG[at..], "</svg>\n");
        assert!(put.starts_with("  <line ") && put.ends_with("/>\n"));
    }

    #[test]
    fn a_mark_in_an_svg_of_one_line_goes_just_before_the_end_tag() {
        let text = r#"<svg xmlns="http://www.w3.org/2000/svg"></svg>"#;
        let line = Mark { shape: Shape::Line(pos2(0.0, 0.0), pos2(3.0, 0.0)), style: style(None) };
        let (at, put) = inserted(text, &line, Transform::identity()).unwrap();
        assert_eq!((&text[at..], put.starts_with("<line ")), ("</svg>", true));
    }

    const SHAPES: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120" viewBox="0 0 200 120">
  <rect x="0" y="0" width="200" height="120" rx="8" fill="#eee"/>
  <circle id="dot" cx="60" cy="60" r="30" fill="#7aa7d8"/>
  <line x1="0" y1="0" x2="10" y2="0" stroke="red" stroke-width="2"/>
  <path d="M0 0 L20 0 M15 -3 L20 0 L15 3" fill="none" stroke="#e5484d"/>
  <path d="m0 0 l20 0" fill="none" stroke="#e5484d"/>
  <polyline points="0,0 5,5 10,0" stroke="blue"/>
  <rect x="1" y="1" width="2" height="2" style="fill: red"/>
  <text x="110" y="66">badge</text>
</svg>
"##;

    fn read(text: &str) -> Marking {
        let svg = super::super::Svg::parse(text, None).unwrap();
        Marking::clone(svg.marking().unwrap())
    }

    #[test]
    fn only_the_shapes_that_the_editor_can_write_again_are_read_from_an_svg() {
        let marks = read(SHAPES).elements.into_iter().filter(|e| e.moves.is_none());
        let shapes: Vec<Shape> = marks.map(|e| e.mark.shape).collect();
        let circle = egui::Rect::from_center_size(pos2(60.0, 60.0), egui::Vec2::splat(60.0));
        assert_eq!(
            shapes,
            vec![
                Shape::Oval(circle),
                Shape::Line(pos2(0.0, 0.0), pos2(10.0, 0.0)),
                Shape::Arrow(pos2(0.0, 0.0), pos2(20.0, 0.0)),
            ]
        );
    }

    #[test]
    fn a_rectangle_that_covers_the_whole_image_is_its_ground_and_is_not_read() {
        let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120"><rect width="200" height="120" fill="white"/><rect x="5" y="5" width="20" height="10"/></svg>"#;
        let shapes: Vec<Shape> = read(text).elements.into_iter().map(|e| e.mark.shape).collect();
        let small = egui::Rect::from_min_size(pos2(5.0, 5.0), egui::vec2(20.0, 10.0));
        assert_eq!(shapes, vec![Shape::Rect(small)]);
    }

    #[test]
    fn a_shape_without_a_stroke_or_a_fill_takes_the_defaults_of_svg() {
        let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120"><circle r="5"/></svg>"#;
        let style = read(text).elements[0].mark.style;
        assert_eq!((style.stroke, style.fill), (Color32::TRANSPARENT, Some(Color32::BLACK)));
    }

    #[test]
    fn a_moved_shape_is_written_in_place_with_its_id() {
        let marking = read(SHAPES);
        let moved = Mark {
            shape: marking.elements[0].mark.shape.map(|p| p + egui::vec2(10.0, 0.0)),
            ..marking.elements[0].mark.clone()
        };
        let (range, written) = marking.rewritten(SHAPES, 0, Some(&moved)).unwrap();
        assert!(SHAPES[range].starts_with("<circle id=\"dot\""));
        assert_eq!(written, r##"<circle id="dot" cx="70" cy="60" r="30" fill="#7aa7d8"/>"##);
    }

    #[test]
    fn a_deleted_shape_takes_its_line_with_it() {
        let marking = read(SHAPES);
        let (range, written) = marking.rewritten(SHAPES, 1, None).unwrap();
        assert_eq!(
            (&SHAPES[range], written.as_str()),
            (
                "  <line x1=\"0\" y1=\"0\" x2=\"10\" y2=\"0\" stroke=\"red\" stroke-width=\"2\"/>\n",
                ""
            )
        );
    }

    #[test]
    fn each_mark_that_the_editor_writes_is_read_back_as_it_was() {
        let style = Style { width: 3.0, stroke: COLORS[0], fill: None };
        let rect = egui::Rect::from_min_max(pos2(10.0, 20.0), pos2(40.0, 30.0));
        let marks = [
            Mark { shape: Shape::Line(pos2(1.0, 2.0), pos2(30.0, 4.0)), style },
            Mark { shape: Shape::Arrow(pos2(1.0, 2.0), pos2(60.0, 2.0)), style },
            Mark { shape: Shape::Rect(rect), style: Style { fill: Some(COLORS[4]), ..style } },
            Mark { shape: Shape::Oval(rect), style },
            Mark { shape: Shape::Ink(vec![pos2(1.0, 2.0), pos2(3.5, 4.0)]), style },
        ];
        let mut text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">
</svg>"#
            .to_string();
        for mark in &marks {
            let (at, put) = inserted(&text, mark, Transform::identity()).unwrap();
            text.insert_str(at, &put);
        }
        let read: Vec<Mark> = read(&text).elements.into_iter().map(|e| e.mark).collect();
        assert_eq!(read, marks);
    }

    const FIGURES_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="120" viewBox="0 0 200 120">
  <defs><circle id="dot" r="5"/></defs>
  <path id="paw" fill-rule="evenodd" fill="#fff" d="M10 20C10 10 30 10 30 20A10 10 0 0 1 10 20Z"/>
  <path fill="#000" fill-opacity="0.2" d="m40 40 h20 v20 h-20 z"/>
  <g transform="translate(5 0) scale(2)"><rect x="50" y="10" width="10" height="10"/></g>
  <use xlink:href="#dot" x="150" y="100"/>
</svg>
"##;

    fn figures(text: &str) -> Vec<Element> {
        read(text).elements.into_iter().filter(|e| e.moves.is_some()).collect()
    }

    fn moved(text: &str, index: usize, by: egui::Vec2) -> String {
        let marking = read(text);
        let old = &marking.elements[index].mark;
        let mark = Mark { shape: old.shape.map(|p| p + by), ..old.clone() };
        let (range, written) = marking.rewritten(text, index, Some(&mark)).unwrap();
        let mut text = text.to_string();
        text.replace_range(range, &written);
        text
    }

    #[test]
    fn each_filled_or_curved_path_group_and_use_is_read_as_a_figure_around_what_it_draws() {
        let figures = figures(FIGURES_SVG);
        assert_eq!(figures.len(), 4);
        let bounds: Vec<egui::Rect> = figures.iter().map(|e| e.mark.bounds()).collect();
        assert_eq!(bounds[0], egui::Rect::from_min_max(pos2(10.0, 12.5), pos2(30.0, 30.0)));
        assert_eq!(bounds[1], egui::Rect::from_min_max(pos2(40.0, 40.0), pos2(60.0, 60.0)));
        assert_eq!(bounds[2], egui::Rect::from_min_max(pos2(105.0, 20.0), pos2(125.0, 40.0)));
        assert_eq!(bounds[3], egui::Rect::from_min_max(pos2(145.0, 95.0), pos2(155.0, 105.0)));
        assert!(figures[0].mark.hit(pos2(20.0, 25.0), 0.5));
        assert!(figures[0].mark.shape.handles().is_empty());
    }

    #[test]
    fn a_moved_path_moves_each_point_given_in_full_and_keeps_the_rest_of_its_text() {
        let text = moved(FIGURES_SVG, 0, egui::vec2(10.0, -2.5));
        assert!(text.contains(
            r##"<path id="paw" fill-rule="evenodd" fill="#fff" d="M20 17.5C20 7.5 40 7.5 40 17.5A10 10 0 0 1 20 17.5Z"/>"##
        ));
    }

    #[test]
    fn a_moved_path_that_starts_with_a_relative_move_moves_only_its_first_point() {
        let text = moved(FIGURES_SVG, 1, egui::vec2(1.0, 2.0));
        assert!(text.contains(r#"d="m41 42 h20 v20 h-20 z""#), "{text}");
    }

    #[test]
    fn a_moved_group_adds_the_move_to_the_translation_that_starts_its_transform() {
        let text = moved(FIGURES_SVG, 2, egui::vec2(3.0, 4.0));
        assert!(text.contains(r#"<g transform="translate(8 4) scale(2)">"#), "{text}");
    }

    #[test]
    fn a_moved_use_gains_a_transform_after_its_name() {
        let text = moved(FIGURES_SVG, 3, egui::vec2(-5.0, 0.0));
        assert!(text.contains(r##"<use transform="translate(-5 0)" xlink:href="#dot""##), "{text}");
    }

    #[test]
    fn a_figure_that_is_restyled_but_not_moved_is_not_written() {
        let marking = read(FIGURES_SVG);
        let old = &marking.elements[0].mark;
        let mark = Mark { style: style(Some(COLORS[1])), ..old.clone() };
        assert!(marking.rewritten(FIGURES_SVG, 0, Some(&mark)).is_none());
        assert!(marking.rewritten(FIGURES_SVG, 0, None).unwrap().1.is_empty());
    }

    #[test]
    fn path_data_keeps_its_numbers_apart_where_a_move_drops_a_sign_or_a_point() {
        assert_eq!(shifted("M1-5L.5.5", 0.0, 5.0).unwrap(), "M1 0L.5 5.5");
        assert_eq!(
            shifted("M0 0A1 1 0 0 1 1 1.5.5 1 0 0 1 2 2", 0.0, 1.5).unwrap(),
            "M0 1.5A1 1 0 0 1 1 3 .5 1 0 0 1 2 3.5"
        );
        assert_eq!(shifted("M0 0A5 5 0 01 10 10", 1.0, 1.0).unwrap(), "M1 1A5 5 0 01 11 11");
        assert_eq!(shifted("M0,0 H4 V3 1e1 2", 1.0, 2.0).unwrap(), "M1,2 H5 V5 12 4");
        assert!(shifted("M0 0 &#10; L1 1", 1.0, 1.0).is_none());
        assert!(shifted("Z 1", 1.0, 1.0).is_none());
    }

    #[test]
    fn only_a_figure_without_an_id_gains_one_for_the_tree() {
        let text =
            r#"<svg xmlns="http://www.w3.org/2000/svg"><path id="a" d="M0 0"/><g/><circle/></svg>"#;
        let ids = with_ids(text).unwrap();
        let start = text.find("<g").unwrap();
        assert_eq!(
            ids,
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg"><path id="a" d="M0 0"/><g id="ded-figure-{start}"/><circle/></svg>"#
            )
        );
        assert!(
            with_ids(r#"<svg xmlns="http://www.w3.org/2000/svg"><path id="a"/></svg>"#).is_none()
        );
    }
}

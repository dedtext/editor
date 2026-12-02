//! An image shown in its page.
//!
//! At a scale, an image larger than its page scrolls, and a change of scale keeps the point at the page's center fixed.

use egui::epaint::{Mesh, Vertex};
use egui::{
    Color32, CursorIcon, Pos2, Rect, ScrollArea, Sense, Stroke, StrokeKind, TextureHandle,
    TextureId, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::theme::theme;

/// The side in points of a square of the checkerboard under the image.
const SQUARE: f32 = 8.0;

/// The size that an image is shown at in its page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Scale {
    /// Scaled down to fit a smaller page and shown at its own size otherwise.
    ///
    /// A pixel of the image is a point of the page, so the image grows with the page up to that size and never past it.
    #[default]
    Auto,
    /// Scaled up or down to fit its page.
    Fit,
    /// At this many times its size.
    Factor(f32),
}

/// The turn and mirroring of an image from its stored orientation.
///
/// The image is mirrored left to right first, where `mirrored`, and then turned `turns` quarter turns to the left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Orientation {
    pub mirrored: bool,
    /// The quarter turns to the left up to 3.
    pub turns: u8,
}

impl Orientation {
    /// It turned a further quarter turn to the left, or to the right where `right`.
    #[must_use]
    pub fn turned(self, right: bool) -> Orientation {
        Orientation { turns: (self.turns + if right { 3 } else { 1 }) % 4, ..self }
    }

    /// It mirrored across the axis that `vertical` picks.
    ///
    /// A mirror after a turn is a mirror before the opposite turn, and a mirror top to bottom is a mirror left to right
    /// and then a half turn.
    #[must_use]
    pub fn flipped(self, vertical: bool) -> Orientation {
        let half = if vertical { 2 } else { 0 };
        Orientation { mirrored: !self.mirrored, turns: (half + 4 - self.turns % 4) % 4 }
    }

    /// Applies `self` after `first`.
    #[must_use]
    pub fn after(self, first: Orientation) -> Orientation {
        let turns = if self.mirrored { 4 - first.turns % 4 } else { first.turns % 4 };
        Orientation { mirrored: self.mirrored != first.mirrored, turns: (self.turns + turns) % 4 }
    }

    /// Whether it lies on its side.
    pub fn sideways(self) -> bool {
        self.turns % 2 == 1
    }

    /// Maps the rectangle `oriented` back onto the image as stored, undoing [`Orientation::oriented`].
    ///
    /// The image as stored is `size` large, and both rectangles are measured from its top left.
    #[must_use]
    pub fn stored(self, oriented: Rect, size: Vec2) -> Rect {
        // The size of the image as it shows, which each step back from a turn swaps.
        let mut sides = if self.sideways() { vec2(size.y, size.x) } else { size };
        let mut corners = [oriented.min, oriented.max];
        for _ in 0..self.turns % 4 {
            // A turn to the left took the point (x, y) of an image of width w to (y, w - x).
            corners = corners.map(|p| pos2(sides.y - p.y, p.x));
            sides = vec2(sides.y, sides.x);
        }
        if self.mirrored {
            corners = corners.map(|p| pos2(sides.x - p.x, p.y));
        }
        Rect::from_two_pos(corners[0], corners[1])
    }

    /// Maps the rectangle `stored` of the stored image onto the oriented image.
    ///
    /// The image as stored is `size` large, and both rectangles are measured from its top left.
    #[must_use]
    pub fn oriented(self, stored: Rect, size: Vec2) -> Rect {
        let mut corners = [stored.min, stored.max];
        if self.mirrored {
            corners = corners.map(|p| pos2(size.x - p.x, p.y));
        }
        let mut sides = size;
        for _ in 0..self.turns % 4 {
            // A turn to the left takes the point (x, y) of an image of width w to (y, w - x).
            corners = corners.map(|p| pos2(p.y, sides.x - p.x));
            sides = vec2(sides.y, sides.x);
        }
        Rect::from_two_pos(corners[0], corners[1])
    }

    /// Maps the point `stored` of the stored image of `size` onto the oriented image.
    #[must_use]
    pub fn oriented_point(self, stored: Pos2, size: Vec2) -> Pos2 {
        self.oriented(Rect::from_min_max(stored, stored), size).min
    }

    /// Maps the point `oriented` back onto the stored image of `size`.
    #[must_use]
    pub fn stored_point(self, oriented: Pos2, size: Vec2) -> Pos2 {
        self.stored(Rect::from_min_max(oriented, oriented), size).min
    }
}

/// The last frame's view of an image.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    scale: f32,
    /// The scroll of its page.
    offset: Vec2,
    /// The size of its page.
    room: Vec2,
}

/// An image to show in its page.
pub struct Raster<'a> {
    pub texture: Option<&'a TextureHandle>,
    /// The shown size in points, oriented.
    pub size: Vec2,
    /// The part of the texture that shows, in fractions of its sides, so that the whole of it is the rect from 0 to 1.
    pub part: Rect,
    pub orientation: Orientation,
    /// The images pasted on top of it in the order that they were pasted.
    pub layers: &'a [Layer],
    /// The marks drawn over the image and its layers.
    pub marks: &'a [crate::sketch::Mark],
}

/// An image pasted on top of another.
pub struct Layer {
    /// The texture, or none where the layer erases the image under it.
    pub texture: Option<TextureId>,
    /// The place where the layer shows, in the points of the image below as that image shows.
    pub rect: Rect,
    /// The part of the texture that shows, in fractions of its sides.
    pub part: Rect,
}

/// The values that a drag across an image changes.
pub struct Edits<'a> {
    /// The rectangle selected in the image's points as it shows.
    pub selection: &'a mut Option<Rect>,
    /// The place in the image's points where the layer that floats shows.
    pub floating: Option<&'a mut Rect>,
    /// The stroke that a drag draws in place of a selection.
    pub sketch: Option<&'a mut crate::sketch::Sketch>,
    /// Whether a drag that the marks do not take selects a rectangle.
    pub marquee: bool,
}

/// Finds how much a pinch zooms the page `room` on this frame.
///
/// The zoom is egui's for the frame. That is a trackpad's pinch on macOS, a touchpad's on Windows, two fingers on a
/// touch screen, and ⌘ or Ctrl with the wheel. It is none where nothing zooms.
pub fn pinch(ui: &Ui, room: Rect) -> Option<f32> {
    let (by, at) = ui.input(|i| (i.zoom_delta(), i.pointer.hover_pos()));
    (by != 1.0 && at.is_some_and(|at| room.contains(at))).then_some(by)
}

/// Shows `raster` in the page at `scale`.
///
/// It returns the factor that the image is drawn at. An image smaller than its page is centered. Without a
/// texture the place is left empty. A change of scale keeps the point under a pinch where it is, and else the point
/// at the page's middle.
///
/// Where `edits` is given, a drag across the image selects a rectangle of it or moves the layer that floats, which
/// [`select`] describes. Where `edits` has a sketch, its tool decides what a drag does.
pub fn image(ui: &mut Ui, raster: &Raster, scale: Scale, mut edits: Option<Edits>) -> f32 {
    let size = raster.size;
    let room = page(ui);
    let id = ui.scope_id().with("image");
    let factor = match scale {
        Scale::Factor(factor) => Some(factor),
        Scale::Auto | Scale::Fit => None,
    };
    let Some(scale) = factor.filter(|f| *f > 0.0 && size.x > 0.0 && size.y > 0.0) else {
        ui.allocate_rect(room, Sense::hover());
        let place = fit(room, size, scale == Scale::Fit);
        draw(ui, raster, place);
        if let Some(edits) = edits.as_mut() {
            select(ui, room, place, size, edits);
        }
        let scale = if size.x > 0.0 { place.width() / size.x } else { 1.0 };
        let view = View { scale, offset: Vec2::ZERO, room: room.size() };
        crate::window_memory::store(ui.ctx(), id, view);
        return scale;
    };
    let before: Option<View> = ui.data(|d| d.get_temp(id));
    let at = pinch(ui, room)
        .and(ui.input(|i| i.pointer.hover_pos()))
        .map_or(room.size() / 2.0, |at| at - room.min);
    let offset = before
        .filter(|before| before.scale != scale || before.room != room.size())
        .map(|before| anchored(before, size, scale, room.size(), at));
    let content = (size * scale).round();
    let mut page = ui.new_child(UiBuilder::new().max_rect(room));
    let mut area = ScrollArea::both().id_salt(id).auto_shrink(false);
    if let Some(offset) = offset {
        area = area.scroll_offset(offset);
    }
    let output = area.show(&mut page, |ui| {
        let (whole, _) = ui.allocate_exact_size(content.max(room.size()), Sense::hover());
        let place = Rect::from_min_size((whole.center() - content / 2.0).round(), content);
        draw(ui, raster, place);
        if let Some(edits) = edits.as_mut() {
            select(ui, whole, place, size, edits);
        }
    });
    ui.allocate_rect(room, Sense::hover());
    let view = View { scale, offset: output.state.clamped_offset(), room: room.size() };
    crate::window_memory::store(ui.ctx(), id, view);
    scale
}

/// The side in points of the dots that resize a selection.
pub(crate) const HANDLE: f32 = 10.0;

/// The distance in points from the center of a selection's dot within which a press still takes the dot.
pub(crate) const HANDLE_REACH: f32 = 8.0;

/// The length in points of a dash of a selection's outline, and of the gap after it.
const DASH: [f32; 2] = [6.0, 4.0];

/// Which edges of a selection a dot moves.
///
/// Each side is -1 for the left or top edge, 1 for the right or bottom and 0 for neither.
type Handle = [i8; 2];

/// The dots of a selection, clockwise from its top left corner.
const HANDLES: [Handle; 8] = [[-1, -1], [0, -1], [1, -1], [1, 0], [1, 1], [0, 1], [-1, 1], [-1, 0]];

/// The start of a drag across an image.
#[derive(Clone, Copy, Debug)]
enum Drag {
    /// It selects from this corner.
    Selects(Pos2),
    /// A drag from this point moves the floating layer from this rect.
    Moves(Pos2, Rect),
    /// A drag from this point moves this dot's edges of the selection from this rect.
    Resizes(Handle, Pos2, Rect),
}

/// Locates the dot `handle` on `rect`.
fn handle_at(rect: Rect, handle: Handle) -> Pos2 {
    let along = |min: f32, max: f32, side: i8| match side {
        -1 => min,
        1 => max,
        _ => f32::midpoint(min, max),
    };
    pos2(along(rect.min.x, rect.max.x, handle[0]), along(rect.min.y, rect.max.y, handle[1]))
}

/// The cursor over the dot `handle`.
fn handle_cursor(handle: Handle) -> CursorIcon {
    match handle {
        [0, _] => CursorIcon::ResizeVertical,
        [_, 0] => CursorIcon::ResizeHorizontal,
        [x, y] if x == y => CursorIcon::ResizeNwSe,
        _ => CursorIcon::ResizeNeSw,
    }
}

/// `rect` with the edges that `handle` moves brought to `to`.
///
/// An edge dragged past the opposite edge swaps with that edge, as the corners of a new selection do.
fn resized(rect: Rect, handle: Handle, to: Pos2) -> Rect {
    let [mut min, mut max] = [rect.min, rect.max];
    match handle[0] {
        -1 => min.x = to.x,
        1 => max.x = to.x,
        _ => {}
    }
    match handle[1] {
        -1 => min.y = to.y,
        1 => max.y = to.y,
        _ => {}
    }
    Rect::from_two_pos(min, max)
}

/// Lets a drag select, resize the selection or move the floating layer.
///
/// A drag that starts on a dot of the selection moves the edges at that dot. One that starts on the layer that floats
/// moves the layer by whole points, up to half of it past the image's edge. Any other drag selects, even one that
/// starts off the image.
///
/// The rectangle selected is in the image's own points, from its top left, `size` being the whole. Its corners are on
/// whole points within the page, so it may run past the image's edge as far as the page goes. Only the part on the
/// image is the selection that its caller acts on, which a second outline shows where it differs. A click without a
/// drag selects nothing.
fn select(ui: &mut Ui, area: Rect, place: Rect, size: Vec2, edits: &mut Edits) {
    if size.x <= 0.0 || size.y <= 0.0 || !place.is_positive() {
        return;
    }
    if let Some(sketch) =
        edits.sketch.as_deref_mut().filter(|s| s.tool != crate::sketch::Tool::Select)
    {
        crate::sketch::draw(ui, area, place, size, sketch);
        return;
    }
    let id = ui.scope_id().with("selection");
    let response = ui.interact(area, id, Sense::click_and_drag());
    let marks = edits.sketch.as_deref_mut();
    if marks.is_some_and(|sketch| crate::sketch::select(ui, &response, place, size, sketch))
        || !edits.marquee
    {
        return;
    }
    let at = |at: Pos2| ((at - place.min) / place.size() * size).round().to_pos2();
    // A selection reaches as far as the page goes.
    let page = Rect::from_min_max(at(area.min), at(area.max));
    let point = |p: Pos2| at(p).clamp(page.min, page.max);
    let to_place = |r: Rect| {
        let corner = |p: Pos2| place.min + (p.to_vec2() / size) * place.size();
        Rect::from_min_max(corner(r.min), corner(r.max))
    };
    let selection = *edits.selection;
    let handle = |p: Option<Pos2>| {
        let (p, selected) = (p?, to_place(selection?));
        HANDLES.into_iter().find(|&h| handle_at(selected, h).distance(p) <= HANDLE_REACH)
    };
    let floating = edits.floating.as_deref().copied();
    let over = |p: Option<Pos2>| p.zip(floating).is_some_and(|(p, f)| f.contains(at(p)));
    let drag: Option<Drag> = ui.data(|d| d.get_temp(id)).flatten();
    let cursor = match (drag.filter(|_| response.dragged()), handle(response.hover_pos())) {
        (Some(Drag::Moves(..)), _) => Some(CursorIcon::Move),
        (Some(Drag::Resizes(handle, ..)), _) | (None, Some(handle)) => Some(handle_cursor(handle)),
        (Some(Drag::Selects(_)), _) => Some(CursorIcon::Crosshair),
        (None, None) if over(response.hover_pos()) => Some(CursorIcon::Move),
        (None, None) => response.hovered().then_some(CursorIcon::Crosshair),
    };
    if let Some(cursor) = cursor {
        ui.ctx().set_cursor_icon(cursor);
    }
    if response.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin());
        let drag = match (handle(origin), origin, floating) {
            (Some(handle), Some(origin), _) => {
                selection.map(|selected| Drag::Resizes(handle, at(origin), selected))
            }
            (None, Some(origin), Some(floating)) if over(Some(origin)) => {
                Some(Drag::Moves(at(origin), floating))
            }
            (_, origin, _) => origin.map(|origin| Drag::Selects(point(origin))),
        };
        ui.data_mut(|d| d.insert_temp(id, drag));
    }
    if response.dragged() {
        let drag: Option<Drag> = ui.data(|d| d.get_temp(id)).flatten();
        let now = response.interact_pointer_pos();
        match (drag, now) {
            (Some(Drag::Selects(anchor)), Some(now)) => {
                *edits.selection =
                    Some(Rect::from_two_pos(anchor, point(now))).filter(|r| r.is_positive());
            }
            (Some(Drag::Resizes(handle, from, rect)), Some(now)) => {
                // The dot moves as far as the pointer does, wherever on the dot the drag took it.
                let to = handle_at(rect, handle) + (at(now) - from);
                let to = to.clamp(page.min, page.max);
                // A selection resized to no width or height keeps the size that it had last.
                let rect = resized(rect, handle, to);
                if rect.is_positive() {
                    *edits.selection = Some(rect);
                }
            }
            (Some(Drag::Moves(from, rect)), Some(now)) => {
                if let Some(floating) = edits.floating.as_deref_mut() {
                    // Half of the layer stays on the image.
                    let half = (rect.size() / 2.0).floor();
                    let lowest = -half;
                    let highest = (size - (rect.size() - half)).max(lowest);
                    let min = (rect.min + (at(now) - from)).to_vec2().clamp(lowest, highest);
                    *floating = Rect::from_min_size(min.to_pos2(), rect.size());
                }
            }
            _ => {}
        }
    }
    if response.clicked() && handle(response.interact_pointer_pos()).is_none() {
        *edits.selection = None;
    }
    let t = theme(ui);
    let painter = ui.painter();
    if let Some(floating) = edits.floating.as_deref() {
        let outline = to_place(*floating);
        painter.rect_stroke(outline, 0.0, Stroke::new(1.0, t.accent), StrokeKind::Outside);
    }
    let Some(selected) = *edits.selection else { return };
    // The dashes run just inside a rectangle, so that they cover its outermost pixels and none beyond.
    let dashed = |rect: Rect, color: Color32| {
        let outline = to_place(rect).shrink(0.5);
        let corners = crate::layout::corners(outline);
        let path = [&corners[..], &corners[..1]].concat();
        painter.extend(egui::Shape::dashed_line(&path, Stroke::new(1.0, color), DASH[0], DASH[1]));
    };
    dashed(selected, t.handle);
    let on_image = selected.intersect(Rect::from_min_size(Pos2::ZERO, size));
    if on_image.is_positive() && on_image != selected {
        dashed(on_image, t.text);
    }
    // A dot is centered on the dashes, which run half a point inside the selection's edge.
    for handle in HANDLES {
        let center = handle_at(to_place(selected).shrink(0.5), handle);
        painter.circle(center, HANDLE / 2.0, t.handle, Stroke::new(1.5, t.handle_ring));
    }
}

/// The room that an image fills.
pub fn page(ui: &Ui) -> Rect {
    ui.available_rect_before_wrap()
}

/// Paints `raster` and its layers over a checkerboard at `place`.
fn draw(ui: &Ui, raster: &Raster, place: Rect) {
    let Some(texture) = raster.texture else { return };
    let t = theme(ui);
    let painter = ui.painter();
    let (ground, clip) = ([t.bg, t.sunken], |at: Rect| painter.with_clip_rect(at.intersect(place)));
    checkerboard(painter, place, ground, SQUARE);
    let quad = |texture: TextureId, at: Rect, part: Rect| {
        let mut mesh = Mesh::with_texture(texture);
        for (pos, uv) in corners(at, part, raster.orientation) {
            mesh.vertices.push(Vertex { pos, uv, color: Color32::WHITE });
        }
        mesh.indices = vec![0, 1, 2, 0, 2, 3];
        painter.add(mesh);
    };
    quad(texture.id(), place, raster.part);
    let scale = place.size() / raster.size.max(Vec2::splat(f32::MIN_POSITIVE));
    for layer in raster.layers {
        let min = place.min + layer.rect.min.to_vec2() * scale;
        let at = Rect::from_min_size(min, layer.rect.size() * scale);
        match layer.texture {
            Some(texture) => quad(texture, at, layer.part),
            // The squares line up with those under the whole image.
            None => checkerboard(&clip(at), place, ground, SQUARE),
        }
    }
    let to = |p: Pos2| place.min + p.to_vec2() * scale;
    for mark in raster.marks {
        crate::sketch::paint(&clip(place), mark, to, scale.x);
    }
}

/// Lists the corners of `place` clockwise from its top left.
fn corners(place: Rect, part: Rect, orientation: Orientation) -> [(Pos2, Pos2); 4] {
    let at = crate::layout::corners(place);
    // The corners of the texture clockwise from the one that shows at the top left once it is mirrored.
    let uv = match orientation.mirrored {
        false => [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)],
        true => [pos2(1.0, 0.0), pos2(0.0, 0.0), pos2(0.0, 1.0), pos2(1.0, 1.0)],
    };
    // A turn to the left brings the top right to the top left.
    let uv = uv.map(|uv| part.min + uv.to_vec2() * part.size());
    std::array::from_fn(|k| (at[k], uv[(k + usize::from(orientation.turns)) % 4]))
}

/// Scales `size` to fit `room`.
fn fit(room: Rect, size: Vec2, enlarge: bool) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return Rect::from_center_size(room.center(), Vec2::ZERO);
    }
    let largest = if enlarge { f32::INFINITY } else { 1.0 };
    let scale = (room.width() / size.x).min(room.height() / size.y).clamp(0.0, largest);
    let scaled = (size * scale).round();
    // Rounding the corner rather than the center keeps an image as large as its room flush with each of its edges.
    Rect::from_min_size((room.center() - scaled / 2.0).round(), scaled)
}

/// The offset that keeps the point `at` in place as the scale changes.
///
/// The image is `size` points large, its page is `room`, and `at` is from the page's top left corner.
///
/// The offset stays within the image, so an image smaller than its page is not scrolled.
fn anchored(before: View, size: Vec2, scale: f32, room: Vec2, at: Vec2) -> Vec2 {
    let margin = |scale: f32, room: Vec2| ((room - size * scale) / 2.0).max(Vec2::ZERO);
    let point = (before.offset + at - margin(before.scale, before.room)) / before.scale;
    let overflow = (size * scale - room).max(Vec2::ZERO);
    (point * scale + margin(scale, room) - at).clamp(Vec2::ZERO, overflow)
}

/// Paints `rect` in squares as wide as `side` of the two colors of `colors`, only where the painter's clip shows them.
pub(crate) fn checkerboard(painter: &egui::Painter, rect: Rect, colors: [Color32; 2], side: f32) {
    let visible = rect.intersect(painter.clip_rect());
    if !visible.is_positive() {
        return;
    }
    painter.rect_filled(visible, 0.0, colors[0]);
    let first = ((visible.min - rect.min) / side).floor();
    let last = ((visible.max - rect.min) / side).ceil();
    let (first_column, first_row) = (first.x as usize, first.y as usize);
    for row in first_row..last.y as usize {
        // The squares of the second color are those whose row and column are both even or both odd.
        let start = first_column + (first_column + row) % 2;
        for column in (start..last.x as usize).step_by(2) {
            let min = rect.min + vec2(column as f32, row as f32) * side;
            let square = Rect::from_min_size(min, Vec2::splat(side)).intersect(rect);
            painter.rect_filled(square, 0.0, colors[1]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));

    #[test]
    fn an_image_smaller_than_its_room_keeps_its_size() {
        let room = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        assert_eq!(fit(room, vec2(100.0, 50.0), false).size(), vec2(100.0, 50.0));
    }

    #[test]
    fn an_image_larger_than_its_room_is_scaled_down_to_fit_it_keeping_its_shape() {
        let room = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        let place = fit(room, vec2(1600.0, 600.0), false);
        assert_eq!(place.size(), vec2(400.0, 150.0));
        assert_eq!(place.center(), room.center());
    }

    #[test]
    fn an_image_smaller_than_its_room_fitted_to_it_is_enlarged_keeping_its_shape() {
        let room = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        let place = fit(room, vec2(100.0, 50.0), true);
        assert_eq!(place.size(), vec2(400.0, 200.0));
        assert_eq!(place.center(), room.center());
    }

    #[test]
    fn an_image_turned_left_shows_its_top_right_at_its_top_left() {
        let place = Rect::from_min_size(pos2(0.0, 0.0), vec2(30.0, 40.0));
        let turned = |turns| Orientation { mirrored: false, turns };
        assert_eq!(corners(place, WHOLE, turned(0))[0], (pos2(0.0, 0.0), pos2(0.0, 0.0)));
        assert_eq!(corners(place, WHOLE, turned(1))[0], (pos2(0.0, 0.0), pos2(1.0, 0.0)));
        assert_eq!(corners(place, WHOLE, turned(2))[0], (pos2(0.0, 0.0), pos2(1.0, 1.0)));
        assert_eq!(corners(place, WHOLE, turned(3))[3], (pos2(0.0, 40.0), pos2(1.0, 1.0)));
    }

    #[test]
    fn an_image_flipped_either_way_shows_the_corner_across_that_way_from_its_top_left() {
        let place = Rect::from_min_size(pos2(0.0, 0.0), vec2(30.0, 40.0));
        let stored = Orientation::default();
        assert_eq!(corners(place, WHOLE, stored.flipped(false))[0].1, pos2(1.0, 0.0));
        assert_eq!(corners(place, WHOLE, stored.flipped(true))[0].1, pos2(0.0, 1.0));
        assert_eq!(corners(place, WHOLE, stored.flipped(true).flipped(false))[0].1, pos2(1.0, 1.0));
    }

    #[test]
    fn a_flip_after_a_turn_shows_what_the_flip_does_to_the_image_as_it_shows() {
        let place = Rect::from_min_size(pos2(0.0, 0.0), vec2(30.0, 40.0));
        // Turned left, the texture's bottom right shows at the top right and its top left at the bottom left.
        let turned = Orientation::default().turned(false);
        assert_eq!(corners(place, WHOLE, turned.flipped(false))[0].1, pos2(1.0, 1.0));
        assert_eq!(corners(place, WHOLE, turned.flipped(true))[0].1, pos2(0.0, 0.0));
    }

    #[test]
    fn two_flips_of_the_same_way_and_four_turns_each_leave_an_image_as_stored() {
        let stored = Orientation::default();
        for start in [stored, stored.turned(true), stored.flipped(false).turned(false)] {
            assert_eq!(start.flipped(false).flipped(false), start);
            assert_eq!(start.flipped(true).flipped(true), start);
            assert_eq!(start.turned(false).turned(true), start);
        }
        assert_eq!(stored.flipped(false).flipped(true), stored.turned(true).turned(true));
    }

    #[test]
    fn an_orientation_after_another_is_the_one_that_does_both_in_turn() {
        let stored = Orientation::default();
        let steps = [stored.turned(false), stored.flipped(false), stored.flipped(true)];
        for first in [stored, stored.turned(true), stored.flipped(false).turned(false)] {
            assert_eq!(steps[0].after(first), first.turned(false));
            assert_eq!(steps[1].after(first), first.flipped(false));
            assert_eq!(steps[2].after(first), first.flipped(true));
        }
    }

    #[test]
    fn a_part_of_an_image_shows_only_that_part_of_its_texture() {
        let place = Rect::from_min_size(pos2(0.0, 0.0), vec2(30.0, 40.0));
        let part = Rect::from_min_max(pos2(0.25, 0.5), pos2(0.75, 1.0));
        let uvs = corners(place, part, Orientation::default()).map(|(_, uv)| uv);
        assert_eq!((uvs[0], uvs[2]), (pos2(0.25, 0.5), pos2(0.75, 1.0)));
        let turned = corners(place, part, Orientation::default().turned(false));
        assert_eq!(turned[0].1, pos2(0.75, 0.5));
    }

    #[test]
    fn a_rectangle_of_an_oriented_image_maps_back_to_the_stored_one() {
        // An image of 40 by 30 with its pixel (10, 5) marked, as a rect of one pixel.
        let size = vec2(40.0, 30.0);
        let pixel = Rect::from_min_size(pos2(10.0, 5.0), vec2(1.0, 1.0));
        let stored = Orientation::default();
        let cases = [
            (stored, pos2(10.0, 5.0)),
            (stored.turned(false), pos2(5.0, 29.0)),
            (stored.turned(true), pos2(24.0, 10.0)),
            (stored.turned(true).turned(true), pos2(29.0, 24.0)),
            (stored.flipped(false), pos2(29.0, 5.0)),
            (stored.flipped(true), pos2(10.0, 24.0)),
            (stored.flipped(false).turned(false), pos2(5.0, 10.0)),
        ];
        for (orientation, at) in cases {
            let oriented = Rect::from_min_size(at, vec2(1.0, 1.0));
            assert_eq!(orientation.stored(oriented, size), pixel, "{orientation:?}");
        }
    }

    /// Makes an image of `size` without a texture.
    fn raster(size: Vec2) -> Raster<'static> {
        Raster {
            texture: None,
            size,
            part: WHOLE,
            orientation: Orientation::default(),
            layers: &[],
            marks: &[],
        }
    }

    /// Drags across an image from `from` to `to` and returns what it selected.
    ///
    /// The page is 400 by 300 points, and each step of the drag is a frame of its own.
    fn dragged(size: Vec2, scale: Scale, from: Pos2, to: Pos2) -> Option<Rect> {
        dragged_with(size, scale, None, from, to).0
    }

    /// Drags as [`dragged`] does with `selection` selected and returns what it selected.
    fn resized_from(selection: Rect, from: Pos2, to: Pos2) -> Option<Rect> {
        drag_frames(from, to, Some(selection), |ui, selection| {
            image(
                ui,
                &raster(vec2(100.0, 50.0)),
                Scale::Auto,
                Some(Edits { selection, floating: None, sketch: None, marquee: true }),
            );
        })
    }

    /// Plays a drag from `from` to `to` over an image of 100 by 50 points that `sketch` draws on.
    ///
    /// The image is centered in the page from (150, 125), at its own size. Returns the rectangle that the drag selected.
    fn sketched(sketch: &mut crate::sketch::Sketch, from: Pos2, to: Pos2) -> Option<Rect> {
        drag_frames(from, to, None, |ui, selection| {
            let edits =
                Edits { selection, floating: None, sketch: Some(&mut *sketch), marquee: true };
            image(ui, &raster(vec2(100.0, 50.0)), Scale::Auto, Some(edits));
        })
    }

    #[test]
    fn a_drag_over_a_mark_that_is_not_selected_draws_and_one_over_the_selected_mark_moves_it() {
        use crate::sketch::{Mark, Shape, Sketch, Style, Tool};
        let whole = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 50.0));
        let fill = Style { fill: Some(Color32::WHITE), ..Style::default() };
        let mut sketch = Sketch::default();
        sketch.tool = Tool::Sketch;
        sketch.marks = vec![Mark { shape: Shape::Rect(whole), style: fill }];
        sketched(&mut sketch, pos2(170.0, 140.0), pos2(220.0, 160.0));
        assert!(sketch.done.is_some() && sketch.edit.is_none() && sketch.selected == Some(1));
        sketch.selected = Some(0);
        sketched(&mut sketch, pos2(170.0, 140.0), pos2(180.0, 145.0));
        let moved = Shape::Rect(whole.translate(vec2(10.0, 5.0)));
        assert_eq!(sketch.edit.map(|(k, mark)| (k, mark.map(|m| m.shape))), Some((0, Some(moved))));
    }

    #[test]
    fn a_drag_moves_the_selected_mark_or_else_selects_a_rectangle() {
        use crate::sketch::{Mark, Shape, Sketch, Style};
        let line = Shape::Line(pos2(10.0, 10.0), pos2(90.0, 10.0));
        let mut sketch = Sketch::default();
        sketch.marks = vec![Mark { shape: line.clone(), style: Style::default() }];
        sketch.selected = Some(0);
        let selected = sketched(&mut sketch, pos2(200.0, 135.0), pos2(210.0, 145.0));
        let moved = line.map(|p| p + vec2(10.0, 10.0));
        assert_eq!(
            sketch.edit.take().map(|(k, mark)| (k, mark.map(|m| m.shape))),
            Some((0, Some(moved)))
        );
        assert!(selected.is_none() && sketch.done.is_none());
        let selected = sketched(&mut sketch, pos2(160.0, 150.0), pos2(190.0, 170.0));
        assert!(selected.is_some() && sketch.edit.is_none() && sketch.done.is_none());
        assert_eq!(sketch.selected, None);
    }

    #[test]
    fn while_selecting_a_drag_from_a_mark_that_is_not_selected_selects_and_moves_it() {
        use crate::sketch::{Mark, Shape, Sketch, Style};
        let line = Shape::Line(pos2(10.0, 10.0), pos2(90.0, 10.0));
        let mut sketch = Sketch::default();
        sketch.marks = vec![Mark { shape: line.clone(), style: Style::default() }];
        let selected = sketched(&mut sketch, pos2(200.0, 135.0), pos2(210.0, 145.0));
        let moved = line.map(|p| p + vec2(10.0, 10.0));
        assert_eq!(sketch.edit.map(|(k, mark)| (k, mark.map(|m| m.shape))), Some((0, Some(moved))));
        assert!(selected.is_none() && sketch.selected == Some(0));
    }

    #[test]
    fn a_sketch_keeps_a_straight_stroke_as_drawn() {
        use crate::sketch::{Shape, Sketch, Tool};
        let mut sketch = Sketch::default();
        sketch.tool = Tool::Sketch;
        sketched(&mut sketch, pos2(160.0, 130.0), pos2(200.0, 130.0));
        assert!(matches!(sketch.done.as_ref().map(|m| &m.shape), Some(Shape::Ink(_))));
    }

    #[test]
    fn the_shape_tool_draws_its_shape_from_where_a_drag_starts_to_where_it_ends() {
        use crate::sketch::{Shape, ShapeKind, Sketch, Tool};
        let mut sketch = Sketch::default();
        sketch.tool = Tool::Shape(ShapeKind::Oval);
        sketched(&mut sketch, pos2(160.0, 130.0), pos2(200.0, 160.0));
        let oval = Rect::from_min_max(pos2(10.0, 5.0), pos2(50.0, 35.0));
        assert_eq!(sketch.done.map(|mark| mark.shape), Some(Shape::Oval(oval)));
    }

    /// Plays a drag from `from` to `to` and returns the selection at its end.
    ///
    /// The page is 400 by 300 points. The selection starts as `selection`, and `show` draws the page with it.
    fn drag_frames(
        from: Pos2,
        to: Pos2,
        mut selection: Option<Rect>,
        mut show: impl FnMut(&mut Ui, &mut Option<Rect>),
    ) -> Option<Rect> {
        let screen = crate::testing::Screen::new(vec2(400.0, 300.0));
        let middle = from + (to - from) / 2.0;
        let frames = [
            vec![egui::Event::PointerMoved(from)],
            vec![crate::testing::button(from, true)],
            vec![egui::Event::PointerMoved(middle)],
            vec![egui::Event::PointerMoved(to)],
            vec![crate::testing::button(to, false)],
        ];
        for events in frames {
            screen.draw(events, |ui| show(ui, &mut selection));
        }
        selection
    }

    #[test]
    fn a_drag_that_starts_off_an_image_selects_past_its_edge_and_its_part_on_it_from_the_edge() {
        // The image of 100 by 50 points is centered in the page from (150, 125).
        let selected =
            dragged(vec2(100.0, 50.0), Scale::Auto, pos2(100.0, 100.0), pos2(190.0, 150.0))
                .unwrap();
        assert_eq!(selected, Rect::from_min_max(pos2(-50.0, -25.0), pos2(40.0, 25.0)));
        let image = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 50.0));
        assert_eq!(selected.intersect(image), Rect::from_min_max(pos2(0.0, 0.0), pos2(40.0, 25.0)));
    }

    #[test]
    fn a_drag_of_the_dot_at_a_corner_of_a_selection_moves_that_corner() {
        // The selection from (10, 5) to (40, 25) shows from (160, 130) to (190, 150).
        let selection = Rect::from_min_max(pos2(10.0, 5.0), pos2(40.0, 25.0));
        let resized = resized_from(selection, pos2(191.0, 151.0), pos2(201.0, 161.0));
        assert_eq!(resized, Some(Rect::from_min_max(pos2(10.0, 5.0), pos2(50.0, 35.0))));
    }

    #[test]
    fn a_drag_of_the_dot_in_the_middle_of_a_side_moves_only_that_side_and_may_cross_the_other() {
        let selection = Rect::from_min_max(pos2(10.0, 5.0), pos2(40.0, 25.0));
        // The dot of the right side is at (190, 140), and a drag to x 150 takes it past the left side to 0.
        let resized = resized_from(selection, pos2(190.0, 140.0), pos2(150.0, 100.0));
        assert_eq!(resized, Some(Rect::from_min_max(pos2(0.0, 5.0), pos2(10.0, 25.0))));
    }

    #[test]
    fn a_dot_dragged_past_the_edge_of_an_image_lands_off_the_image() {
        let selection = Rect::from_min_max(pos2(10.0, 5.0), pos2(40.0, 25.0));
        let resized = resized_from(selection, pos2(160.0, 130.0), pos2(120.0, 110.0));
        assert_eq!(resized, Some(Rect::from_min_max(pos2(-30.0, -15.0), pos2(40.0, 25.0))));
    }

    #[test]
    fn a_click_on_a_dot_of_a_selection_keeps_the_selection() {
        let selection = Rect::from_min_max(pos2(10.0, 5.0), pos2(40.0, 25.0));
        let after = resized_from(selection, pos2(160.0, 130.0), pos2(160.0, 130.0));
        assert_eq!(after, Some(selection));
    }

    /// Drags with a layer floating at `floating` and returns the selection and layer.
    fn dragged_with(
        size: Vec2,
        scale: Scale,
        mut floating: Option<Rect>,
        from: Pos2,
        to: Pos2,
    ) -> (Option<Rect>, Option<Rect>) {
        let selected = Rect::from_min_size(pos2(1.0, 1.0), vec2(1.0, 1.0));
        let selection = drag_frames(from, to, Some(selected), |ui, selection| {
            let floating = floating.as_mut();
            let edits = Edits { selection, floating, sketch: None, marquee: true };
            image(ui, &raster(size), scale, Some(edits));
        });
        (selection, floating)
    }

    #[test]
    fn a_drag_that_starts_on_the_layer_that_floats_moves_it_and_keeps_the_selection() {
        // The image of 100 by 50 points is centered in the page from (150, 125), and its layer floats from (10, 10).
        let layer = Rect::from_min_size(pos2(10.0, 10.0), vec2(20.0, 20.0));
        let (selected, floating) = dragged_with(
            vec2(100.0, 50.0),
            Scale::Auto,
            Some(layer),
            pos2(165.0, 140.0),
            pos2(205.0, 130.0),
        );
        assert_eq!(floating, Some(layer.translate(vec2(40.0, -10.0))));
        assert_eq!(selected, Some(Rect::from_min_size(pos2(1.0, 1.0), vec2(1.0, 1.0))));
    }

    #[test]
    fn a_layer_dragged_far_past_the_edge_of_an_image_keeps_half_of_itself_on_it() {
        let layer = Rect::from_min_size(pos2(10.0, 10.0), vec2(20.0, 20.0));
        let (_, floating) = dragged_with(
            vec2(100.0, 50.0),
            Scale::Auto,
            Some(layer),
            pos2(165.0, 140.0),
            pos2(395.0, 295.0),
        );
        assert_eq!(floating, Some(Rect::from_min_size(pos2(90.0, 40.0), vec2(20.0, 20.0))));
    }

    #[test]
    fn a_drag_that_starts_off_the_layer_that_floats_selects_and_leaves_it_in_place() {
        let layer = Rect::from_min_size(pos2(10.0, 10.0), vec2(20.0, 20.0));
        let (selected, floating) = dragged_with(
            vec2(100.0, 50.0),
            Scale::Auto,
            Some(layer),
            pos2(190.0, 130.0),
            pos2(200.0, 150.0),
        );
        assert_eq!(floating, Some(layer));
        assert_eq!(selected, Some(Rect::from_min_max(pos2(40.0, 5.0), pos2(50.0, 25.0))));
    }

    #[test]
    fn a_rectangle_oriented_and_then_stored_again_is_the_rectangle_that_it_was() {
        let size = vec2(40.0, 30.0);
        let rect = Rect::from_min_size(pos2(10.0, 5.0), vec2(7.0, 3.0));
        for mirrored in [false, true] {
            for turns in 0..4 {
                let orientation = Orientation { mirrored, turns };
                let oriented = orientation.oriented(rect, size);
                assert_eq!(orientation.stored(oriented, size), rect, "{orientation:?}");
            }
        }
        let left = Orientation::default().turned(false);
        let pixel = Rect::from_min_size(pos2(10.0, 5.0), vec2(1.0, 1.0));
        assert_eq!(
            left.oriented(pixel, size),
            Rect::from_min_size(pos2(5.0, 29.0), vec2(1.0, 1.0))
        );
    }

    #[test]
    fn a_drag_across_an_image_selects_the_rectangle_of_its_points_between_its_ends() {
        // The image of 100 by 50 points is centered in the page, from (150, 125).
        let selected =
            dragged(vec2(100.0, 50.0), Scale::Auto, pos2(160.0, 130.0), pos2(190.0, 150.0));
        assert_eq!(selected, Some(Rect::from_min_max(pos2(10.0, 5.0), pos2(40.0, 25.0))));
    }

    #[test]
    fn a_drag_past_the_page_selects_only_as_far_as_the_page_goes() {
        // The page from (0, 0) to (400, 300) is from (-150, -125) to (250, 175) in the image's points.
        let selected =
            dragged(vec2(100.0, 50.0), Scale::Auto, pos2(190.0, 150.0), pos2(-30.0, 500.0));
        assert_eq!(selected, Some(Rect::from_min_max(pos2(-150.0, 25.0), pos2(40.0, 175.0))));
    }

    #[test]
    fn a_drag_across_a_fitted_image_selects_in_its_own_points() {
        // The image of 800 by 600 points is fitted at a half to 400 by 300.
        let selected = dragged(vec2(800.0, 600.0), Scale::Fit, pos2(10.0, 10.0), pos2(110.0, 60.0));
        assert_eq!(selected, Some(Rect::from_min_max(pos2(20.0, 20.0), pos2(220.0, 120.0))));
    }

    #[test]
    fn a_drag_across_an_image_zoomed_in_selects_rather_than_scrolls() {
        // At 2 the image of 100 by 50 points is 200 by 100, centered in the page from (100, 100).
        let selected =
            dragged(vec2(100.0, 50.0), Scale::Factor(2.0), pos2(120.0, 110.0), pos2(160.0, 150.0));
        assert_eq!(selected, Some(Rect::from_min_max(pos2(10.0, 5.0), pos2(30.0, 25.0))));
    }

    #[test]
    fn a_click_on_an_image_selects_nothing() {
        let selected =
            dragged(vec2(100.0, 50.0), Scale::Auto, pos2(160.0, 130.0), pos2(160.0, 130.0));
        assert_eq!(selected, None);
    }

    #[test]
    fn a_fitted_image_zoomed_in_keeps_its_center_at_the_center_of_its_page() {
        let (size, room) = (vec2(800.0, 600.0), vec2(400.0, 300.0));
        let before = View { scale: 0.5, offset: Vec2::ZERO, room };
        assert_eq!(anchored(before, size, 2.0, room, room / 2.0), vec2(600.0, 450.0));
    }

    #[test]
    fn a_scrolled_image_zoomed_keeps_the_point_at_the_center_of_its_page() {
        let (size, room) = (vec2(800.0, 600.0), vec2(400.0, 300.0));
        // The page's center shows the point (300, 250) of the image at 1.
        let before = View { scale: 1.0, offset: vec2(100.0, 100.0), room };
        assert_eq!(anchored(before, size, 2.0, room, room / 2.0), vec2(400.0, 350.0));
    }

    #[test]
    fn a_pinch_keeps_the_point_under_the_pointer_where_it_is() {
        let (size, room) = (vec2(800.0, 600.0), vec2(400.0, 300.0));
        // The pointer at (100, 50) of the page shows the point (200, 150) of the image at 1.
        let before = View { scale: 1.0, offset: vec2(100.0, 100.0), room };
        let offset = anchored(before, size, 2.0, room, vec2(100.0, 50.0));
        assert_eq!(offset + vec2(100.0, 50.0), vec2(200.0, 150.0) * 2.0);
    }

    #[test]
    fn an_image_zoomed_out_smaller_than_its_page_is_not_scrolled() {
        let (size, room) = (vec2(800.0, 600.0), vec2(400.0, 300.0));
        let before = View { scale: 2.0, offset: vec2(1200.0, 900.0), room };
        assert_eq!(anchored(before, size, 0.25, room, room / 2.0), Vec2::ZERO);
    }

    #[test]
    fn an_image_scrolled_to_its_corner_and_zoomed_out_scrolls_no_further_than_its_corner() {
        let (size, room) = (vec2(800.0, 600.0), vec2(400.0, 300.0));
        let before = View { scale: 1.0, offset: vec2(400.0, 300.0), room };
        assert_eq!(anchored(before, size, 0.75, room, room / 2.0), vec2(200.0, 150.0));
    }
}

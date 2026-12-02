use super::Corner::{BottomLeft, BottomRight, TopRight};
use super::cornered_face;
use egui::{CornerRadius, Pos2, Rect, pos2};

/// A window with round corners and their radius.
const ROUNDED: (Rect, f32) = (Rect::from_min_max(Pos2::ZERO, pos2(600.0, 400.0)), 16.0);

/// Asserts that `outline` has the points of `mirrored` in any order.
fn assert_mirrored(mut outline: Vec<Pos2>, mut mirrored: Vec<Pos2>) {
    for points in [&mut mirrored, &mut outline] {
        points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    }
    assert_eq!(outline.len(), mirrored.len());
    for (a, m) in outline.iter().zip(&mirrored) {
        assert!(a.distance(*m) < 1e-3, "{a:?} is not {m:?}");
    }
}

#[test]
fn theme_face_follows_the_window_corner_where_it_is_round() {
    let corner = Rect::from_min_max(pos2(550.0, 378.5), pos2(594.5, 395.5));
    let middle = Rect::from_min_max(pos2(200.0, 100.0), pos2(244.0, 115.0));
    let round = CornerRadius::same(4);
    let outline = cornered_face(ROUNDED, BottomRight, corner, round);
    assert!(outline.is_some());
    assert!(cornered_face((ROUNDED.0, 0.0), BottomRight, corner, round).is_none());
    let center = pos2(584.0, 384.0);
    for point in outline.iter().flatten().copied().filter(|p| p.x > center.x && p.y > center.y) {
        let margin = 16.0 - point.distance(center);
        assert!((margin - 4.5).abs() < 1e-4, "{point:?} is {margin} from the window's arc");
    }
    let right = outline.iter().flatten().map(|p| p.x).fold(f32::MIN, f32::max);
    assert!((600.0 - right - 4.5).abs() < 1e-4, "the face's right margin is {}", 600.0 - right);
    assert!(cornered_face(ROUNDED, BottomRight, middle, round).is_none());
}

#[test]
fn a_face_in_the_top_corner_follows_it_as_its_mirror_in_the_bottom_corner_does() {
    let top = Rect::from_min_max(pos2(550.0, 4.5), pos2(594.5, 21.5));
    let bottom = Rect::from_min_max(pos2(550.0, 378.5), pos2(594.5, 395.5));
    let round = CornerRadius::same(4);
    let below = cornered_face(ROUNDED, BottomRight, bottom, round).unwrap();
    let above = cornered_face(ROUNDED, TopRight, top, round).unwrap();
    assert_mirrored(above, below.iter().map(|p| pos2(p.x, 400.0 - p.y)).collect());
}

#[test]
fn a_face_in_the_bottom_left_corner_follows_it_as_its_mirror_on_the_right_does() {
    let left = Rect::from_min_max(pos2(5.5, 378.5), pos2(50.0, 395.5));
    let right = Rect::from_min_max(pos2(550.0, 378.5), pos2(594.5, 395.5));
    let round = CornerRadius::same(4);
    let mirror = cornered_face(ROUNDED, BottomRight, right, round).unwrap();
    let outline = cornered_face(ROUNDED, BottomLeft, left, round).unwrap();
    assert_mirrored(outline, mirror.iter().map(|p| pos2(600.0 - p.x, p.y)).collect());
    let middle = Rect::from_min_max(pos2(200.0, 378.5), pos2(244.0, 395.5));
    assert!(cornered_face(ROUNDED, BottomLeft, middle, round).is_none());
}

#[test]
fn a_face_short_of_the_window_corner_keeps_its_own_corners() {
    let left_pane = Rect::from_min_max(pos2(250.0, 4.5), pos2(294.5, 21.5));
    let round = CornerRadius::same(4);
    assert!(cornered_face(ROUNDED, TopRight, left_pane, round).is_none());
}

#[test]
fn a_square_corner_of_a_face_is_one_point_of_its_outline() {
    let key = Rect::from_min_max(pos2(570.0, 5.5), pos2(594.0, 27.5));
    let corners = CornerRadius { nw: 0, sw: 0, ne: 4, se: 4 };
    let outline = cornered_face(ROUNDED, TopRight, key, corners).unwrap();
    let at = |p: Pos2| outline.iter().filter(|q| q.distance(p) < 1e-3).count();
    assert_eq!((at(key.left_top()), at(key.left_bottom())), (1, 1));
}

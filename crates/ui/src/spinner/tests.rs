use crate::fixtures::WINDOW;
use crate::testing::{Screen, Screenshot};
use crate::*;

/// Measures the ring in `shot`.
fn arc(shot: &Screenshot) -> (egui::Vec2, f32) {
    let points = &shot.paths().next().expect("an arc").points;
    let center = shot.circles().next().expect("a ring").center;
    (points[0] - center, points.windows(2).map(|pair| pair[0].distance(pair[1])).sum())
}

#[test]
fn a_spinner_turns_a_quarter_of_its_ring_once_a_second_and_asks_to_be_drawn_again() {
    let screen = Screen::new(WINDOW);
    let at = |time: f64| arc(&screen.draw_at(time, Vec::new(), |ui| _ = spinner(ui)));
    let (quarter, length) = at(0.25);
    assert!(screen.ctx.has_requested_repaint());
    let (half, same) = at(0.5);
    assert!((quarter.angle() - std::f32::consts::FRAC_PI_2).abs() < 1e-3, "{quarter:?}");
    assert!((half.angle().abs() - std::f32::consts::PI).abs() < 1e-3, "{half:?}");
    assert!((length - same).abs() < 1e-3, "{length} {same}");
}

#[test]
fn a_ring_with_a_percentage_fills_from_its_top_stays_still_and_shows_at_nothing_done() {
    let screen = Screen::new(WINDOW);
    let rect = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::Vec2::splat(10.0));
    let at = |time: f64, percentage| {
        let draw = |ui: &mut egui::Ui| {
            crate::spinner::ring(ui, rect, crate::theme(ui).warn, Some(percentage));
        };
        arc(&screen.draw_at(time, Vec::new(), draw))
    };
    let (start, whole) = at(0.25, 100);
    assert!(start.x.abs() < 1e-3 && start.y < 0.0, "{start:?}");
    let (later, half) = at(0.5, 50);
    assert!((later - start).length() < 1e-3, "{start:?} {later:?}");
    assert!((half * 2.0 - whole).abs() < 0.1, "{half} {whole}");
    assert!(at(0.75, 0).1 > 1.0, "a ring at 0% shows an arc");
}

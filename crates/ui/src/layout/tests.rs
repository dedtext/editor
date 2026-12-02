use crate::testing;
use egui::{Rect, vec2};

#[test]
fn a_reading_column_is_set_in_from_the_left_as_far_as_from_the_top_at_any_width() {
    let column = |width: f32| {
        let mut rect = Rect::NOTHING;
        testing::frame(vec2(width, 400.0), |ui| {
            let top = ui.cursor().top();
            let left = ui.cursor().left();
            let inner = crate::inset_column(ui, |ui| ui.max_rect());
            rect = inner.translate(-vec2(left, top));
        });
        rect
    };
    for width in [300.0, 2400.0] {
        let rect = column(width);
        assert!((rect.left() - rect.top()).abs() < 1.0, "{rect:?} at {width}");
        assert!((width - rect.right() - rect.left()).abs() < 1.0, "{rect:?} at {width}");
    }
}

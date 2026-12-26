use crate::fixtures::WINDOW;
use crate::testing::Screen;
use crate::*;
use egui::{Event, Ui, vec2};
use std::cell::Cell;

#[test]
fn a_failure_is_clicked_without_a_drag_and_selected_and_copied_by_one_under_the_text_cursor() {
    let screen = Screen::new(WINDOW);
    let (clicks, cursor) = (Cell::new(0), Cell::new(egui::CursorIcon::Default));
    let add = |ui: &mut Ui| {
        clicks.set(clicks.get() + usize::from(failure(ui, "math is not defined", false).clicked()));
        cursor.set(ui.ctx().output(|o| o.cursor_icon));
    };
    let rect = screen.draw(Vec::new(), add).find("math is not defined").rect;
    let (from, to) = (rect.left_center() + vec2(1.0, 0.0), rect.right_center() - vec2(1.0, 0.0));
    screen.draw(vec![Event::PointerMoved(from)], add);
    assert_eq!(cursor.get(), egui::CursorIcon::Text);
    screen.click(rect.center(), add);
    assert_eq!(clicks.get(), 1);
    let (press, release) = (testing::button(from, true), testing::button(to, false));
    for events in
        [vec![Event::PointerMoved(from), press], vec![Event::PointerMoved(to)], vec![release]]
    {
        screen.draw(events, add);
    }
    assert_eq!(clicks.get(), 1, "a drag is not a click");
    let copied = egui::OutputCommand::CopyText("math is not defined".into());
    assert!(screen.output(vec![Event::Copy], add).commands.contains(&copied));
}

#[test]
fn output_scrolls_a_line_that_wraps_past_its_rows_as_it_scrolls_many_lines() {
    let height = |text: &str| {
        let (ctx, _) = testing::frame(egui::vec2(400.0, 2000.0), |ui| {
            let scoped = ui.scope(|ui| {
                crate::output(ui, egui::Id::unique("out"), text, (&[], &[]), false, 0.0)
            });
            ui.data_mut(|d| {
                d.insert_temp(egui::Id::unique("height"), scoped.response.rect.height())
            });
        });
        ctx.data(|d| d.get_temp::<f32>(egui::Id::unique("height"))).unwrap()
    };
    let (wrapped, lines) = (height(&"word ".repeat(2000)), height(&"word\n".repeat(200)));
    assert!(wrapped < 600.0, "a wrapped line is cut to the rows that scroll, not {wrapped}");
    assert!((wrapped - lines).abs() < 2.0, "{wrapped} against {lines}");
    assert!(height("one\ntwo") < 60.0);
}

#[test]
fn an_output_has_a_close_key_at_the_right_of_its_expand_key_and_says_when_it_is_pressed() {
    let screen = Screen::new(WINDOW);
    let text = "line\n".repeat(100);
    let mut closed = false;
    let mut draw = |ui: &mut Ui| {
        closed |= crate::output(ui, egui::Id::unique("out"), &text, (&[], &[]), false, 0.0)
    };
    let shot = screen.draw(Vec::new(), &mut draw);
    let (expand, close) = (shot.find(icon::ARROWS_OUT_SIMPLE).rect, shot.find(icon::X).rect);
    assert!(close.left() > expand.right(), "{expand:?} {close:?}");
    assert!((close.center().y - expand.center().y).abs() < 1.0);
    screen.draw(testing::click(close.center()), &mut draw);
    assert!(closed);
    let short = screen.draw(Vec::new(), |ui| {
        _ = crate::output(ui, egui::Id::unique("short"), "one", (&[], &[]), false, 0.0)
    });
    assert!(short.has(icon::X), "a short output has its close key");
    assert!(!short.has(icon::ARROWS_OUT_SIMPLE), "a short output is already whole");
}

#[test]
fn a_key_over_an_output_shows_the_key_cursor_and_the_output_its_text_cursor() {
    let screen = Screen::new(WINDOW);
    let text = "line\n".repeat(100);
    let mut draw =
        |ui: &mut Ui| _ = crate::output(ui, egui::Id::unique("out"), &text, (&[], &[]), false, 0.0);
    let shot = screen.draw(Vec::new(), &mut draw);
    let (close, line) = (shot.find(icon::X).rect.center(), shot.find(icon::X).rect.left_center());
    let mut cursor = |at: egui::Pos2| {
        let moved = vec![egui::Event::PointerMoved(at)];
        screen.draw(moved.clone(), &mut draw);
        screen.output(moved, &mut draw).cursor_icon
    };
    assert_eq!(cursor(close), crate::theme::key_cursor());
    assert_eq!(cursor(line - egui::vec2(200.0, 0.0)), egui::CursorIcon::Text);
}

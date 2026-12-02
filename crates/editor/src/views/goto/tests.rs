use egui::Modifiers;
use ui::testing::press;

use super::*;
use crate::testing::{draw_until, frames, going_to, keyed, opened, opened_in, selection};
use crate::window::{On, Root};

fn place(at: u64) -> Option<Place> {
    Some(Place { at, column: None, clamped: false })
}

#[test]
fn a_line_counts_from_one() {
    assert_eq!(resolve("42", Unit::Line, 0, 100), place(41));
    assert_eq!(resolve(" 1 ", Unit::Line, 9, 100), place(0));
}

#[test]
fn a_line_may_name_a_column() {
    let found = resolve("42:7", Unit::Line, 0, 100);
    assert_eq!(found, Some(Place { at: 41, column: Some(6), clamped: false }));
}

#[test]
fn a_step_counts_from_the_caret() {
    assert_eq!(resolve("+10", Unit::Line, 5, 100), place(15));
    assert_eq!(resolve("-3", Unit::Line, 5, 100), place(2));
}

#[test]
fn the_end_counts_back_from_the_last_place() {
    assert_eq!(resolve("end", Unit::Line, 0, 100), place(99));
    assert_eq!(resolve("END-9", Unit::Row, 0, 100), place(90));
    assert_eq!(resolve("end-0x10", Unit::Byte, 0, 256), place(239));
}

#[test]
fn a_place_past_either_end_goes_to_that_end() {
    let clamped = |at| Some(Place { at, column: None, clamped: true });
    assert_eq!(resolve("500", Unit::Line, 0, 100), clamped(99));
    assert_eq!(resolve("-50", Unit::Line, 5, 100), clamped(0));
    assert_eq!(resolve("0", Unit::Line, 5, 100), clamped(0));
}

#[test]
fn a_byte_counts_from_zero_in_either_base() {
    assert_eq!(resolve("0x3a08", Unit::Byte, 0, 1 << 20), place(0x3a08));
    assert_eq!(resolve("3A08h", Unit::Byte, 0, 1 << 20), place(0x3a08));
    assert_eq!(resolve("14856", Unit::Byte, 0, 1 << 20), place(14856));
    assert_eq!(resolve("+0x40", Unit::Byte, 0x10, 1 << 20), place(0x50));
}

#[test]
fn a_query_that_names_no_place_resolves_to_none() {
    for query in ["", "  ", "x", "0x", "4 2", "+", "end-", "42:x", "+1:2"] {
        assert_eq!(resolve(query, Unit::Line, 0, 100), None, "{query:?}");
    }
    assert_eq!(resolve("0x10", Unit::Line, 0, 100), None);
    assert_eq!(resolve("+1", Unit::Row, 0, 100), None);
    assert_eq!(resolve("1:2", Unit::Byte, 0, 100), None);
}

#[test]
fn an_empty_file_has_one_place() {
    assert_eq!(resolve("end", Unit::Byte, 0, 0), place(0));
}

#[test]
fn cmd_colon_goes_to_a_line_and_column_of_the_text_shown() {
    let text: String = (1..=50).map(|n| format!("line {n}\n")).collect();
    let (screen, mut app) = opened_in("go-to-line", &[("a.txt", &text)], "a.txt");
    let shot = frames(&screen, &mut app, going_to("30:3"));
    assert!(shot.has("30:3") && shot.has("line 30"), "{shot:?}");
    assert!(shot.has("a line and a column"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![]]);
    let path = app.at("a.txt");
    let doc = app.tabs.doc(&path).unwrap();
    let at = doc.text().line_to_char(29) + 2;
    assert_eq!(selection(&app, &path), (at, at));
}

#[test]
fn go_to_line_steps_from_the_caret_and_holds_a_place_past_the_end_at_the_last_line() {
    let text: String = (1..=20).map(|n| format!("row {n}\n")).collect();
    let (screen, mut app) = opened_in("go-to-step", &[("a.txt", &text)], "a.txt");
    frames(&screen, &mut app, going_to("5"));
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![]]);
    frames(&screen, &mut app, going_to("+3"));
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![]]);
    let path = app.at("a.txt");
    let line = |app: &Root| {
        let doc = app.tabs.doc(&path).unwrap();
        doc.text().char_to_line(selection(app, &path).1)
    };
    assert_eq!(line(&app), 7);
    let shot = frames(&screen, &mut app, going_to("900"));
    assert!(shot.has("past the end, so the last line"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![]]);
    assert_eq!(line(&app), 20);
}

#[test]
fn go_to_line_says_what_a_query_should_look_like_and_does_not_move_on_one_that_names_no_line() {
    let (screen, mut app) = opened_in("go-to-wrong", &[("a.txt", "a\nb\n")], "a.txt");
    let shot = frames(&screen, &mut app, going_to("x"));
    assert!(shot.has("Not a line, such as 42 or 42:7"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![]]);
    assert_eq!(selection(&app, &app.at("a.txt")), (0, 0));
}

#[test]
fn go_to_in_a_csv_table_scrolls_to_a_row() {
    let text: String =
        std::iter::once("name\n".to_string()).chain((1..=300).map(|n| format!("r{n}\n"))).collect();
    let (screen, mut app) = opened_in("go-to-row", &[("d.csv", &text)], "d.csv");
    app.run_command(&screen.ctx, crate::window::Command::ShowTable, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("300 rows"));
    let shot = frames(&screen, &mut app, going_to("250"));
    assert!(shot.has("of 300 rows"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Enter)], vec![]]);
    draw_until(&screen, &mut app, |shot| shot.has("r250") && !shot.has("r2"));
}

#[test]
fn go_to_line_is_offered_only_where_the_file_shown_has_places() {
    use crate::window::Command;
    let (screen, mut app) =
        opened_in("go-to-offered", &[("a.md", "# a\n"), ("b.txt", "b\n")], "a.md");
    app.run_command(&screen.ctx, Command::ShowDocument, On::Shown);
    assert!(!app.runs(Command::GoTo, On::Shown));
    let opener = ui::testing::key(egui::Key::P, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![opener], vec![egui::Event::Text(":".into())]]);
    assert!(shot.has("The file shown has no lines to go to"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    opened(&screen, &mut app, "b.txt");
    assert!(app.runs(Command::GoTo, On::Shown));
}

#[test]
fn cmd_colon_opens_go_to_line_from_a_text_with_the_keys_and_as_shift_cmd_semicolon() {
    let (screen, mut app) = opened_in("go-to-keys", &[("a.txt", "a\nb\n")], "a.txt");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    // A click in the text gives it the keys, as typing in it would.
    frames(&screen, &mut app, ui::testing::click_frames(shot.at("b")).into());
    let semicolon = ui::testing::key(egui::Key::Semicolon, Modifiers::COMMAND | Modifiers::SHIFT);
    let shot = frames(&screen, &mut app, vec![vec![semicolon]]);
    assert!(shot.has("Go to line"), "{shot:?}");
    frames(&screen, &mut app, vec![vec![press(egui::Key::Escape)]]);
    let colon = ui::testing::key(egui::Key::Colon, Modifiers::COMMAND);
    let shot = frames(&screen, &mut app, vec![vec![colon]]);
    assert!(shot.has("Go to line"), "{shot:?}");
    assert_eq!(app.tabs.doc(&app.at("a.txt")).unwrap().text(), "a\nb\n", "the key types nothing");
}

#[test]
fn ctrl_g_opens_go_to_line_too_and_menus_show_cmd_colon_on_macos_and_ctrl_g_elsewhere() {
    let (screen, mut app) = opened_in("go-to-ctrl-g", &[("a.txt", "a\nb\n")], "a.txt");
    let control = if cfg!(target_os = "macos") { Modifiers::CTRL } else { Modifiers::COMMAND };
    let shot = keyed(&screen, &mut app, &[egui::Key::G], control);
    assert!(shot.has("Go to line"), "{shot:?}");
    let (_, _, first) = crate::window::bar::item(crate::window::Command::GoTo);
    let key = if cfg!(target_os = "macos") { egui::Key::Colon } else { egui::Key::G };
    assert_eq!(first.map(|k| k.logical_key), Some(key));
}

#[test]
fn a_window_with_the_palette_open_stays_idle() {
    let (screen, mut app) = opened_in("rest-palette", &[("a.txt", "one\ntwo\n")], "a.txt");
    let palette = ui::testing::key(egui::Key::P, Modifiers::COMMAND | Modifiers::SHIFT);
    frames(&screen, &mut app, vec![vec![palette], vec![egui::Event::Text("go".into())]]);
    crate::testing::assert_window_idle(&screen, &mut app);
    assert!(screen.draw(Vec::new(), |ui| app.draw(ui)).has("Go to Line…"), "the palette closed");
}

#[test]
fn a_window_with_go_to_line_open_stays_idle() {
    let (screen, mut app) = opened_in("rest-go-to-line", &[("a.txt", "one\ntwo\n")], "a.txt");
    frames(&screen, &mut app, going_to("2"));
    crate::testing::assert_window_idle(&screen, &mut app);
}

use std::cell::Cell;

use super::*;
use crate::fixtures::WINDOW;
use crate::testing::Screen;

const FORMATS: Option<bool> = Some(true);

#[test]
fn the_item_names_the_indent_and_its_card_checks_the_one_in_use() {
    let screen = Screen::new(WINDOW);
    let draw = |events| screen.draw(events, |ui| _ = indent(ui, Indent::Spaces(4), FORMATS));
    let shot = draw(Vec::new());
    assert!(shot.has("4 spaces") && !shot.has("Tabs"));
    draw(shot.click("4 spaces"));
    let open = draw(Vec::new());
    for name in ["2 spaces", "8 spaces", "Tabs", "Format on save"] {
        assert!(open.has(name), "{name} is missing from {open:?}");
    }
    let check = open.texts.iter().find(|text| text.text == crate::icon::CHECK).expect("a check");
    let four = open.texts.iter().rfind(|text| text.text == "4 spaces").unwrap();
    assert!((check.rect.center().y - four.rect.center().y).abs() < 2.0, "{open:?}");
}

#[test]
fn the_switch_stands_right_of_a_name_in_line_with_the_indents_and_turns_formatting_off() {
    let screen = Screen::new(WINDOW);
    let picked = Cell::new(None);
    let add = |ui: &mut Ui| {
        picked.set(indent(ui, Indent::Tabs, FORMATS).or(picked.take()));
    };
    screen.draw(screen.draw(Vec::new(), add).click("Tabs"), add);
    let open = screen.draw(Vec::new(), add);
    let name = open.find("Format on save").rect;
    let knob = open.circles().last().expect("a knob");
    let two = open.texts.iter().rfind(|text| text.text == "2 spaces").unwrap().rect;
    assert!((name.left() - two.left()).abs() < 0.5, "{name:?} {two:?}");
    assert!(knob.center.x > name.right(), "the switch stands right of its name");
    assert!((knob.center.y - name.center().y).abs() < 1.5, "{knob:?} {name:?}");
    screen.click(knob.center, add);
    assert_eq!(picked.take(), Some(Pick::FormatOnSave(false)));
}

#[test]
fn a_file_without_a_formatter_has_no_switch() {
    let screen = Screen::new(WINDOW);
    let add = |ui: &mut Ui| _ = indent(ui, Indent::Spaces(2), None);
    screen.draw(screen.draw(Vec::new(), add).click("2 spaces"), add);
    let open = screen.draw(Vec::new(), add);
    assert!(open.has("Tabs") && !open.has("Format on save"), "{open:?}");
}

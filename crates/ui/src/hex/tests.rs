use std::time::Duration;

use egui::{Event, Key, Modifiers, Pos2, pos2, vec2};

use super::*;
use crate::code::recall;
use crate::testing::{self, Screen, Screenshot, key, press};

/// Bytes kept whole.
struct Whole(Vec<u8>);

impl Bytes for Whole {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn byte(&self, at: u64) -> Option<u8> {
        self.0.get(at as usize).copied()
    }

    fn values(&self, selection: Range<u64>) -> Vec<Value> {
        let little = Cell::Value(format!("{} selected", selection.end - selection.start));
        vec![Value { name: "u16", little, big: Cell::Note("—") }]
    }
}

/// Bytes kept whole that take writes.
struct Typed {
    bytes: Vec<u8>,
    joins: Vec<bool>,
}

impl Bytes for Typed {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn byte(&self, at: u64) -> Option<u8> {
        self.bytes.get(at as usize).copied()
    }

    fn changed(&self, at: u64) -> bool {
        self.bytes.get(at as usize) != gnu().get(at as usize)
    }

    fn write(&mut self, at: u64, byte: u8, joined: bool) -> bool {
        self.bytes[at as usize] = byte;
        self.joins.push(joined);
        true
    }

    fn revert(&mut self, range: Range<u64>) -> bool {
        let (start, end) = (range.start as usize, range.end as usize);
        self.bytes[start..end].copy_from_slice(&gnu()[start..end]);
        true
    }
}

fn typed() -> Typed {
    Typed { bytes: gnu(), joins: Vec::new() }
}

fn text(typed: &str) -> Event {
    Event::Text(typed.into())
}

/// As many bytes as `len` names.
struct Vast(u64);

impl Bytes for Vast {
    fn len(&self) -> u64 {
        self.0
    }

    fn byte(&self, at: u64) -> Option<u8> {
        (at < self.0).then_some(at as u8)
    }
}

/// A screen that draws the view of `bytes` on each call.
struct HexScreen<B: Bytes> {
    screen: Screen,
    hex: Hex,
    bytes: B,
    fields: Option<Field>,
}

impl<B: Bytes> HexScreen<B> {
    /// Draws a view of `bytes`.
    ///
    /// It is drawn twice first, since egui keeps the arrows for a widget only from its second frame with the focus.
    fn new(bytes: B) -> HexScreen<B> {
        let mut hex = Hex::default();
        hex.focus();
        let screen = Screen::new(vec2(1100.0, 600.0));
        let mut drawn = HexScreen { screen, hex, bytes, fields: None };
        drawn.frame(Vec::new(), None);
        drawn.frame(Vec::new(), None);
        drawn
    }

    fn frame(&mut self, events: Vec<Event>, found: Option<Found>) -> (Screenshot, Vec<Request>) {
        let mut asks = Vec::new();
        let shot = self.screen.draw(events, |ui| {
            asks = view(ui, &mut self.hex, &mut self.bytes, &[], (found, self.fields.as_ref()));
        });
        (shot, asks)
    }
}

fn gnu() -> Vec<u8> {
    let mut bytes = b"\x7fELF\x02\x01\x01\x00".to_vec();
    bytes.extend([0; 8]);
    bytes.extend(b"GNU\x00\t\n \x80GNU\x00");
    bytes
}

/// Presses the byte `00` at the left of row `row` of a view of [`Vast`] and drags to `to`.
fn dragged(drawn: &mut HexScreen<Vast>, row: usize, to: impl Fn(Pos2) -> Pos2) {
    let (shot, _) = drawn.frame(Vec::new(), None);
    let from = shot.text_starting("00 01 02").pos + vec2(4.0, 4.0);
    let from = from + vec2(0.0, row as f32 * Theme::dark().row);
    for events in testing::drag_frames(from, to(from)) {
        drawn.frame(events, None);
    }
}

#[test]
fn a_drag_held_past_the_foot_or_the_header_of_the_rows_scrolls_on_and_selects_to_the_end() {
    let len = 200 * ROW;
    let mut drawn = HexScreen::new(Vast(len));
    dragged(&mut drawn, 2, |from| pos2(from.x, 640.0));
    let (anchor, top) = (drawn.hex.anchor, drawn.hex.top);
    assert!(top > 0, "the drag did not scroll");
    drawn.frame(Vec::new(), None);
    assert_eq!(
        drawn.hex.top,
        top + 1,
        "the pointer at rest past the foot scrolls by a row a frame"
    );
    (0..200).for_each(|_| _ = drawn.frame(Vec::new(), None));
    assert_eq!((drawn.hex.anchor, drawn.hex.head / ROW), (anchor, len / ROW - 1));
    let bottom = drawn.hex.top;
    drawn.frame(vec![Event::PointerMoved(pos2(200.0, -20.0))], None);
    drawn.frame(Vec::new(), None);
    assert!(drawn.hex.top < bottom, "the drag did not scroll back");
    (0..200).for_each(|_| _ = drawn.frame(Vec::new(), None));
    assert_eq!((drawn.hex.anchor, drawn.hex.top, drawn.hex.head / ROW), (anchor, 0, 0));
}

#[test]
fn a_drag_beside_the_columns_selects_to_the_nearest_byte_of_the_row() {
    let mut drawn = HexScreen::new(Vast(64 * ROW));
    dragged(&mut drawn, 1, |from| pos2(1060.0, from.y));
    assert_eq!(drawn.hex.head - drawn.hex.anchor, ROW - 1);
    drawn.frame(vec![Event::PointerMoved(pos2(2.0, 300.0))], None);
    assert!(drawn.hex.head > drawn.hex.anchor && drawn.hex.head.is_multiple_of(ROW));
}

#[test]
fn a_drag_that_starts_beside_the_columns_keeps_the_selection() {
    let mut drawn = HexScreen::new(Vast(64 * ROW));
    drawn.hex.select(3..9);
    for events in testing::drag_frames(pos2(2.0, 200.0), pos2(300.0, 300.0)) {
        drawn.frame(events, None);
    }
    assert_eq!(drawn.hex.selection(64 * ROW), 3..9);
}

#[test]
fn a_row_shows_its_offset_its_bytes_in_hexadecimal_and_its_bytes_as_text() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    let (shot, _) = drawn.frame(Vec::new(), None);
    assert!(shot.has("00000000") && shot.has("00000010"), "{shot:?}");
    assert!(shot.starts("7F 45 4C 46 02 01 01 00  00 00"), "{shot:?}");
    assert!(shot.has("·ELF············"), "{shot:?}");
    assert!(shot.has("GNU·····GNU·"), "{shot:?}");
}

#[test]
fn an_offset_has_as_many_digits_as_the_last_byte_needs_and_at_least_eight() {
    let mut drawn = HexScreen::new(Vast(1 << 40));
    drawn.hex.select((1 << 40) - 1..1 << 40);
    let (shot, _) = drawn.frame(Vec::new(), None);
    assert!(shot.has("FFFFFFFFF0"), "{shot:?}");
}

#[test]
fn a_byte_is_classed_as_null_printable_whitespace_control_or_high() {
    let classes = [0u8, b'A', b' ', b'\n', 0x04, 0x7f, 0x80, 0xff].map(Class::from);
    let expected = [
        Class::Null,
        Class::Printable,
        Class::Whitespace,
        Class::Whitespace,
        Class::Control,
        Class::Control,
        Class::High,
        Class::High,
    ];
    assert_eq!(classes, expected);
}

#[test]
fn arrows_move_the_cursor_and_shift_extends_the_selection_from_the_anchor() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    drawn.frame(vec![press(Key::ArrowRight), press(Key::ArrowDown)], None);
    assert_eq!(drawn.hex.selection(drawn.bytes.len()), 17..18);
    let shift_right = key(Key::ArrowRight, Modifiers::SHIFT);
    drawn.frame(vec![shift_right.clone(), shift_right], None);
    assert_eq!(drawn.hex.selection(drawn.bytes.len()), 17..20);
    drawn.frame(vec![key(Key::ArrowDown, Modifiers::COMMAND)], None);
    assert_eq!(drawn.hex.selection(drawn.bytes.len()), 27..28);
}

#[test]
fn a_copy_writes_the_form_of_the_column_that_the_selection_was_made_in() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    drawn.frame(Vec::new(), None);
    assert!(drawn.hex.has_focus(&drawn.screen.ctx));
    assert_eq!(drawn.hex.form(), Form::Hex);
    drawn.frame(vec![press(Key::Tab)], None);
    assert_eq!(drawn.hex.form(), Form::Text);
}

#[test]
fn a_far_selection_scrolls_into_the_middle_of_the_view() {
    let mut drawn = HexScreen::new(Vast(1 << 20));
    drawn.hex.select(0x8_0000..0x8_0004);
    let (shot, _) = drawn.frame(Vec::new(), None);
    assert!(shot.has("00080000") && !shot.has("00000000"), "{shot:?}");
    let rows: Vec<&str> =
        shot.texts().into_iter().filter(|w| w.len() == 8 && w.starts_with("000")).collect();
    let at = rows.iter().position(|r| *r == "00080000").unwrap();
    assert!(at > 5 && at + 5 < rows.len(), "{rows:?}");
}

#[test]
fn cmd_f_opens_the_find_bar_and_a_typed_query_asks_for_a_search() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    drawn.frame(vec![key(Key::F, Modifiers::COMMAND)], None);
    assert!(drawn.hex.find.open);
    let (shot, _) = drawn.frame(Vec::new(), None);
    assert!(shot.has("0x") && shot.has("Aa"), "{shot:?}");
    let (_, asks) = drawn.frame(vec![Event::Text("GNU".into())], None);
    assert!(asks.contains(&Request::Seek), "{asks:?}");
}

#[test]
fn the_first_match_is_selected_once_its_search_ends_and_enter_steps_to_the_next() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    drawn.frame(vec![key(Key::F, Modifiers::COMMAND)], None);
    drawn.frame(Vec::new(), None);
    drawn.frame(vec![Event::Text("GNU".into())], None);
    let matches = [16..19, 24..27];
    let found = |searching| Found { matches: &matches, total: 2, searching, wrong: None };
    drawn.frame(Vec::new(), Some(found(true)));
    let selection = drawn.hex.selection(drawn.bytes.len());
    assert_eq!(selection, 0..1, "a search still going on moves nothing");
    let (shot, _) = drawn.frame(Vec::new(), Some(found(false)));
    assert_eq!(drawn.hex.selection(drawn.bytes.len()), 16..19);
    assert!(shot.has("1 of 2"), "{shot:?}");
    drawn.frame(vec![press(Key::Enter)], Some(found(false)));
    assert_eq!(drawn.hex.selection(drawn.bytes.len()), 24..27);
    drawn.frame(vec![press(Key::Enter)], Some(found(false)));
    assert_eq!(drawn.hex.selection(drawn.bytes.len()), 16..19, "a step past the last wraps");
}

#[test]
fn a_query_that_cannot_be_searched_says_why_in_the_bar() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    drawn.hex.find.focus();
    let found =
        Found { matches: &[], total: 0, searching: false, wrong: Some("Not bytes in hexadecimal") };
    drawn.frame(Vec::new(), Some(found));
    let (shot, _) = drawn.frame(Vec::new(), Some(found));
    assert!(testing::is_danger(shot.find("Not bytes in hexadecimal").color), "{shot:?}");
}

#[test]
fn the_codemap_modes_brighten_a_random_sample_above_a_null_one() {
    let t = Theme::dark();
    let null = Sample { class: Class::Null, entropy: 0.0 };
    let random = Sample { class: Class::High, entropy: 1.0 };
    let lightness = |c: Color32| u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b());
    for mode in [Codemap::Entropy, Codemap::Auto] {
        assert!(lightness(mode.color(random, &t)) > lightness(mode.color(null, &t)), "{mode:?}");
    }
    assert_ne!(Codemap::Class.color(null, &t), Codemap::Class.color(random, &t));
}

#[test]
fn an_arrow_in_a_focused_view_moves_its_cursor_and_not_the_focus_to_the_box_beside_it() {
    let screen = Screen::new(vec2(1100.0, 600.0));
    let (mut hex, mut bytes, mut text) = (Hex::default(), Whole(gnu()), String::new());
    hex.focus();
    let mut frame = |events: Vec<Event>, hex: &mut Hex| {
        screen.draw(events, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut text).desired_width(200.0));
                _ = view(ui, hex, &mut bytes, &[], (None, None));
            });
        });
    };
    frame(Vec::new(), &mut hex);
    frame(Vec::new(), &mut hex);
    frame(vec![press(Key::ArrowRight), press(Key::ArrowRight)], &mut hex);
    frame(vec![press(Key::ArrowLeft)], &mut hex);
    frame(vec![press(Key::ArrowRight), press(Key::ArrowDown)], &mut hex);
    assert_eq!(hex.selection(gnu().len() as u64), 18..19);
    assert!(text.is_empty());
}

#[test]
fn a_view_without_the_focus_leaves_the_keys_to_the_rest_of_the_page() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    drawn.screen.ctx.memory_mut(|m| m.surrender_focus(m.focused().unwrap()));
    let (_, asks) = drawn.frame(vec![press(Key::ArrowRight), Event::Copy], None);
    assert_eq!(drawn.hex.selection(drawn.bytes.len()), 0..1);
    assert!(asks.is_empty(), "{asks:?}");
}

#[test]
fn a_header_names_the_columns_and_sets_the_cursors_place_in_the_texts_color() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    drawn.frame(vec![press(Key::ArrowRight), press(Key::ArrowRight)], None);
    let (shot, _) = drawn.frame(Vec::new(), None);
    assert!(shot.has("Offset") && shot.has("0123456789ABCDEF"), "{shot:?}");
    let header = shot.texts().into_iter().find(|w| w.starts_with("00 01 02")).unwrap().to_string();
    assert!(header.trim_end().ends_with("0E 0F"), "{header}");
    let shape = shot.text_shape(&header);
    let t = Theme::dark();
    let lit = testing::sections(&shape.galley.job).filter(|(_, format)| format.color == t.text);
    let lit: Vec<&str> = lit.map(|(text, _)| text).collect();
    assert_eq!(lit, vec!["02 "]);
}

#[test]
fn the_header_stays_at_the_top_as_the_rows_scroll() {
    let mut drawn = HexScreen::new(Vast(1 << 20));
    drawn.hex.select(0x8_0000..0x8_0001);
    let (shot, _) = drawn.frame(Vec::new(), None);
    let offsets = shot.texts().into_iter().filter(|w| w.len() == 8 && w.starts_with('0'));
    let first = offsets.map(|w| shot.find(w).pos.y).fold(f32::MAX, f32::min);
    let header = shot.find("Offset").pos.y;
    assert!(header < first, "{header} {first}");
}

#[test]
fn a_press_on_the_strips_handle_outside_the_strip_scrolls_as_a_press_on_the_strip_does() {
    let mut drawn = HexScreen::new(Vast(1 << 20));
    let strip = 1100.0 - (Theme::dark().gap * 1.5).round();
    let outside = egui::pos2(strip - crate::codemap::HANDLE_OUT, 300.0);
    drawn.frame(vec![Event::PointerMoved(outside), testing::button(outside, true)], None);
    drawn.frame(vec![testing::button(outside, false)], None);
    assert!(drawn.hex.top > 0, "{}", drawn.hex.top);
}

#[test]
fn the_strip_has_a_line_across_it_and_no_frame_only_where_the_rows_scroll() {
    let handle = Theme::dark().handle;
    for (len, lines) in [(16 * 60, 1), (16 * 4, 0)] {
        let mut drawn = HexScreen::new(Vast(len));
        let (shot, _) = drawn.frame(Vec::new(), None);
        let drawn_lines: Vec<_> =
            shot.segments().filter(|(_, stroke)| stroke.color == handle).collect();
        assert_eq!(drawn_lines.len(), lines, "{len} bytes");
        assert!(drawn_lines.iter().all(|(ends, _)| ends[0].y == ends[1].y));
        assert!(!shot.rects().any(|r| r.stroke.color == handle), "{len} bytes");
    }
}

#[test]
fn a_find_opened_in_the_view_takes_the_toggles_of_the_find_used_last_and_then_keeps_its_own() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    let last = recall::Toggles { case: true, word: true, regex: true };
    recall::use_toggles(&drawn.screen.ctx, last);
    drawn.hex.find.focus();
    drawn.frame(Vec::new(), None);
    assert!(drawn.hex.find.query.case && drawn.hex.find.query.regex);
    recall::use_toggles(&drawn.screen.ctx, recall::Toggles::default());
    drawn.hex.find.focus();
    drawn.frame(Vec::new(), None);
    assert!(drawn.hex.find.query.case && drawn.hex.find.query.regex, "the open bar keeps its own");
}

#[test]
fn a_digit_writes_the_high_half_of_the_cursors_byte_and_a_second_digit_the_low_half_and_moves_on() {
    let mut drawn = HexScreen::new(typed());
    drawn.frame(vec![text("a")], None);
    assert_eq!((drawn.bytes.bytes[0], drawn.hex.head), (0xAF, 0));
    drawn.frame(vec![text("B")], None);
    assert_eq!((drawn.bytes.bytes[0], drawn.hex.head), (0xAB, 1));
    assert_eq!(drawn.bytes.joins, [false, true]);
}

#[test]
fn a_move_between_a_bytes_two_digits_starts_the_next_byte_at_its_high_half() {
    let mut drawn = HexScreen::new(typed());
    drawn.frame(vec![text("1"), press(Key::ArrowRight), text("2")], None);
    assert_eq!(&drawn.bytes.bytes[..2], [0x1F, 0x25]);
    assert_eq!(drawn.bytes.joins, [false, false]);
}

#[test]
fn a_char_that_is_not_a_digit_writes_nothing_in_the_hex_column() {
    let mut drawn = HexScreen::new(typed());
    drawn.frame(vec![text("g z")], None);
    assert_eq!(drawn.bytes.bytes, gnu());
    assert_eq!(drawn.hex.head, 0);
}

#[test]
fn an_ascii_char_in_the_text_column_writes_its_byte_and_moves_on() {
    let mut drawn = HexScreen::new(typed());
    drawn.frame(vec![press(Key::Tab), text("Z é")], None);
    assert_eq!(&drawn.bytes.bytes[..3], b"Z L");
    assert_eq!(drawn.hex.head, 2);
}

#[test]
fn a_write_at_the_last_byte_keeps_the_cursor_on_it() {
    let mut drawn = HexScreen::new(typed());
    let last = drawn.bytes.len() - 1;
    drawn.hex.select(last..last + 1);
    drawn.frame(vec![text("0102")], None);
    assert_eq!((drawn.bytes.bytes[last as usize], drawn.hex.head), (0x02, last));
}

#[test]
fn bytes_that_take_no_writes_leave_the_cursor_in_place() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    drawn.frame(vec![text("ab")], None);
    assert_eq!((drawn.bytes.0.clone(), drawn.hex.head), (gnu(), 0));
}

#[test]
fn cmd_z_asks_for_an_undo_and_shift_cmd_z_for_a_redo() {
    let mut drawn = HexScreen::new(typed());
    let (_, asks) = drawn.frame(vec![key(Key::Z, Modifiers::COMMAND)], None);
    assert_eq!(asks, [Request::Undo]);
    let (_, asks) = drawn.frame(vec![key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT)], None);
    assert_eq!(asks, [Request::Redo]);
}

#[test]
fn a_changed_byte_is_set_in_the_accent_and_underlined_in_both_columns() {
    let mut drawn = HexScreen::new(typed());
    drawn.frame(vec![text("41")], None);
    let (shot, _) = drawn.frame(Vec::new(), None);
    let accent = Theme::dark().accent;
    let lit = |start: &str| -> Vec<String> {
        let word = shot.texts().into_iter().find(|w| w.starts_with(start)).unwrap().to_string();
        let shape = shot.text_shape(&word);
        let sections = testing::sections(&shape.galley.job);
        let marked = |f: &TextFormat| f.color == accent && f.underline.color == accent;
        sections.filter(|(_, f)| marked(f)).map(|(text, _)| text.to_string()).collect()
    };
    assert_eq!(lit("41 45 4C"), ["41"]);
    assert_eq!(lit("AELF"), ["A"]);
}

#[test]
fn backspace_gives_the_byte_before_the_cursor_back_its_byte_and_moves_back() {
    let mut drawn = HexScreen::new(typed());
    drawn.frame(vec![text("4142")], None);
    drawn.frame(vec![press(Key::Backspace)], None);
    assert_eq!((&drawn.bytes.bytes[..2], drawn.hex.head), (&[0x41, 0x45][..], 1));
    drawn.frame(vec![press(Key::Backspace), press(Key::Backspace)], None);
    assert_eq!((drawn.bytes.bytes.clone(), drawn.hex.head), (gnu(), 0));
}

#[test]
fn backspace_between_a_bytes_two_digits_gives_the_cursors_byte_back_and_keeps_the_cursor() {
    let mut drawn = HexScreen::new(typed());
    drawn.hex.select(1..2);
    drawn.frame(vec![text("4"), press(Key::Backspace)], None);
    assert_eq!((drawn.bytes.bytes.clone(), drawn.hex.head), (gnu(), 1));
    drawn.frame(vec![text("4")], None);
    assert_eq!(drawn.bytes.bytes[1], 0x45, "the next digit writes the high half again");
}

#[test]
fn backspace_over_a_selection_gives_each_of_its_bytes_back_and_leaves_the_cursor_at_its_start() {
    let mut drawn = HexScreen::new(typed());
    drawn.frame(vec![text("414243")], None);
    let shift_left = key(Key::ArrowLeft, Modifiers::SHIFT);
    drawn.frame(vec![shift_left.clone(), shift_left.clone(), shift_left], None);
    drawn.frame(vec![press(Key::Backspace)], None);
    assert_eq!(drawn.bytes.bytes, gnu());
    assert_eq!(drawn.hex.selection(drawn.bytes.len()), 0..1);
}

#[test]
fn backspace_in_bytes_that_take_no_writes_leaves_the_cursor_in_place() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    drawn.hex.select(2..3);
    drawn.frame(vec![press(Key::Backspace)], None);
    assert_eq!(drawn.hex.head, 2);
}

/// The bytes 0 through 0x5F in order.
fn sequence() -> Whole {
    Whole((0..0x60).collect())
}

/// Lays out fields over [`sequence`].
///
/// `B` has five fields from `0x08`, and `D` runs from `0x21` to `end`.
fn structure(end: u64) -> Field {
    let b = Field::new("B", "25 bytes", 0x08..0x21).with(vec![
        Field::new("L", "13", 0x08..0x0C),
        Field::new("T", "IHDR", 0x0C..0x10),
        Field::new("W", "640", 0x10..0x14),
        Field::new("H", "480", 0x14..0x18),
        Field::new("C", "0", 0x18..0x21),
    ]);
    let children = vec![Field::new("A", "8 bytes", 0..8), b, Field::new("D", "data", 0x21..end)];
    Field::new("Root", "", 0..end).with(children)
}

/// Draws [`sequence`] and the fields of [`structure`] in the look `fields` and puts the cursor at `head`.
fn marked(look: crate::Structure, end: u64, head: u64) -> HexScreen<Whole> {
    let mut drawn = HexScreen::new(sequence());
    crate::install_decorations(
        &drawn.screen.ctx,
        crate::Decorations { structure: look, ..Default::default() },
    );
    drawn.fields = Some(structure(end));
    drawn.hex.select(head..head + 1);
    drawn
}

#[test]
fn a_field_is_found_by_its_bytes_and_a_selection_of_exactly_its_bytes_is_in_it() {
    let root = structure(0x60);
    assert_eq!(root.path_to(0x11), [1, 2]);
    assert_eq!(root.path_to(0x60), Vec::<usize>::new());
    assert_eq!(root.focus(&(0x08..0x21), 0x20), [1], "the selection of B is in B, not in C");
    assert_eq!(root.focus(&(0x10..0x11), 0x10), [1, 2]);
    let names: Vec<&str> = root.trail(&[1, 2]).iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["B", "W"]);
}

#[test]
fn boxes_outline_the_fields_beside_the_cursors_in_subtle_and_its_own_in_the_accent() {
    let mut drawn = marked(crate::Structure::Boxes, 0x60, 0x11);
    let (shot, _) = drawn.frame(Vec::new(), None);
    let t = crate::Theme::dark();
    let edges = |color| shot.segments().filter(|(_, stroke)| stroke.color == color).count();
    // W is one box in each column, of four edges each.
    assert_eq!(edges(t.accent), 8);
    assert!(edges(t.subtle) >= 16, "{}", edges(t.subtle));
}

#[test]
fn a_field_across_rows_is_one_block_with_no_edge_between_rows_that_it_fills() {
    let mut drawn = marked(crate::Structure::Boxes, 0x60, 0x02);
    let (shot, _) = drawn.frame(Vec::new(), None);
    let subtle = crate::Theme::dark().subtle;
    // The cursor is in A, so A, B and D are boxed, and D fills the rows from 0x30 down.
    let between = shot.find("00000040").rect.top();
    let across = |(points, stroke): &(&[egui::Pos2; 2], &egui::Stroke)| {
        stroke.color == subtle && points[0].y == points[1].y && (points[0].y - between).abs() < 3.0
    };
    assert!(!shot.segments().any(|segment| across(&segment)), "D's rows join");
    let walls = shot.segments().filter(|(points, stroke)| {
        let (low, high) = (points[0].y.min(points[1].y), points[0].y.max(points[1].y));
        stroke.color == subtle && points[0].x == points[1].x && low <= between && high >= between
    });
    assert!(walls.count() >= 2, "D keeps its sides through the gap between its rows");
}

#[test]
fn a_spotlight_fades_the_bytes_outside_the_parent_of_the_cursors_field() {
    let mut drawn = marked(crate::Structure::Spotlight, 0x60, 0x11);
    let (shot, _) = drawn.frame(Vec::new(), None);
    let job = &shot.text_starting("00 01 02").galley.job;
    // A byte's digits start at three chars a byte, past the gap between the halves of the row.
    let color = |at: usize| testing::format_at(job, 3 * at + at / 8).color;
    let (outside, inside) = (color(0), color(8));
    assert!(outside.a() < inside.a(), "{outside:?} {inside:?}");
}

#[test]
fn a_lens_opens_a_strip_that_names_the_fields_in_a_row_and_a_click_below_finds_its_row() {
    let mut drawn = marked(crate::Structure::Lens, 0x60, 0x11);
    let (plain, _) = marked(crate::Structure::Boxes, 0x60, 0x11).frame(Vec::new(), None);
    let (shot, _) = drawn.frame(Vec::new(), None);
    let gap = |shot: &Screenshot| shot.at("00000020").y - shot.at("00000010").y;
    assert!(gap(&shot) > gap(&plain) * 1.5, "{} {}", gap(&shot), gap(&plain));
    assert!(shot.has("W 640") && shot.has("H 480"), "{shot:?}");
    let pos = shot.text_starting("20 21 22").pos + vec2(2.0, 4.0);
    for events in testing::click_frames(pos) {
        drawn.frame(events, None);
    }
    assert_eq!(drawn.hex.head, 0x20);
}

#[test]
fn a_lens_pins_the_row_where_a_long_field_starts_while_the_rest_of_it_fills_the_view() {
    let mut drawn = marked(crate::Structure::Lens, 0x4000, 0x3000);
    drawn.bytes = Whole((0..0x4000).map(|at| at as u8).collect());
    drawn.frame(Vec::new(), None);
    let (shot, _) = drawn.frame(Vec::new(), None);
    assert!(shot.has("00000020") && shot.has("00003000"), "{shot:?}");
    assert!(shot.starts("74% through"), "{shot:?}");
    assert!(shot.at("00000020").y < shot.at("00003000").y);
}

#[test]
fn the_tree_selects_the_cursors_field_opens_the_rows_above_it_and_a_click_picks_a_field() {
    let screen = Screen::new(vec2(500.0, 400.0));
    let (root, mut tree) = (structure(0x60), tree::Tree::default());
    let mut picked = None;
    let mut frame = |events: Vec<Event>, focus: &[usize], tree: &mut tree::Tree| {
        screen.draw(events, |ui| {
            picked = tree::tree(ui, &root, focus, 0x11, tree, Duration::ZERO, false).picked
        })
    };
    let shot = frame(Vec::new(), &[0], &mut tree);
    assert!(shot.has("A") && !shot.has("W"), "{shot:?}");
    let shot = frame(Vec::new(), &[1, 2], &mut tree);
    assert!(shot.has("W") && shot.has("640"), "{shot:?}");
    let shot = frame(shot.click("H"), &[1, 2], &mut tree);
    assert_eq!(picked, Some(vec![1, 3]), "{shot:?}");
}

#[test]
fn a_click_on_a_row_opens_it_and_a_click_on_the_open_selected_row_closes_it() {
    let screen = Screen::new(vec2(500.0, 400.0));
    let (root, mut tree) = (structure(0x60), tree::Tree::default());
    let mut focus = vec![0];
    let mut frame = |events: Vec<Event>| {
        let mut picked = None;
        screen.draw(events, |ui| {
            picked = tree::tree(ui, &root, &focus, 0, &mut tree, Duration::ZERO, false).picked;
        });
        focus = picked.unwrap_or(std::mem::take(&mut focus));
        screen.draw(Vec::new(), |ui| {
            tree::tree(ui, &root, &focus, 0, &mut tree, Duration::ZERO, false);
        })
    };
    let shot = frame(Vec::new());
    assert!(!shot.has("W"), "{shot:?}");
    let shot = frame(shot.click("B"));
    assert!(shot.has("W"), "the click opens the row: {shot:?}");
    let shot = frame(shot.click("A"));
    assert!(shot.has("W"), "a click on another row leaves it open: {shot:?}");
    let shot = frame(shot.click("B"));
    assert!(shot.has("W"), "a click selects an open row: {shot:?}");
    let shot = frame(shot.click("B"));
    assert!(!shot.has("W"), "a click on the selected row closes it: {shot:?}");
}

#[test]
fn the_arrows_step_through_the_rows_of_the_tree_and_open_and_close_them() {
    let screen = Screen::new(vec2(500.0, 400.0));
    let (root, mut tree) = (structure(0x60), tree::Tree::default());
    let mut focus = vec![0];
    let mut after = |key: Key| {
        screen.draw(vec![press(key)], |ui| {
            let answer = tree::tree(ui, &root, &focus, 0, &mut tree, Duration::ZERO, true);
            focus = answer.picked.unwrap_or(std::mem::take(&mut focus));
        });
        focus.clone()
    };
    assert_eq!(after(Key::ArrowDown), [1]);
    assert_eq!(after(Key::ArrowDown), [2], "a closed row is passed over");
    assert_eq!(after(Key::ArrowDown), [2], "the last row stays");
    assert_eq!(after(Key::ArrowUp), [1]);
    assert_eq!(after(Key::ArrowRight), [1], "the row opens");
    assert_eq!(after(Key::ArrowRight), [1, 0]);
    assert_eq!(after(Key::ArrowUp), [1]);
    after(Key::ArrowDown);
    for _ in 0..4 {
        after(Key::ArrowDown);
    }
    assert_eq!(after(Key::ArrowDown), [2], "the last row inside leads to the one after its parent");
    assert_eq!(after(Key::ArrowUp), [1, 4]);
    assert_eq!(after(Key::Enter), [1, 4], "a leaf does not open");
    assert_eq!(after(Key::ArrowLeft), [1], "a leaf goes to its parent");
    assert_eq!(after(Key::ArrowLeft), [1], "the row closes");
    assert_eq!(after(Key::ArrowDown), [2]);
    after(Key::ArrowUp);
    after(Key::Enter);
    assert_eq!(after(Key::ArrowDown), [1, 0], "Enter opened the row");
    after(Key::ArrowLeft);
    assert_eq!(after(Key::ArrowLeft), [1]);
    assert_eq!(after(Key::ArrowLeft), Vec::<usize>::new());
}

#[test]
fn the_tree_draws_only_the_rows_in_view_and_scrolls_to_the_cursors_field() {
    let screen = Screen::new(vec2(500.0, 400.0));
    let rows = (0..10_000).map(|n| Field::new(format!("row {n}"), "", n..n + 1)).collect();
    let root = Field::new("Root", "", 0..10_000).with(rows);
    let mut tree = tree::Tree::default();
    let mut frame = |focus: &[usize]| {
        let mut shot = None;
        for _ in 0..60 {
            shot = Some(screen.draw(Vec::new(), |ui| {
                _ = tree::tree(ui, &root, focus, 0, &mut tree, Duration::ZERO, false)
            }));
        }
        shot.unwrap()
    };
    let shot = frame(&[0]);
    assert!(shot.has("row 5") && !shot.has("row 50"), "{shot:?}");
    assert!(shot.texts().len() < 100, "{}", shot.texts().len());
    let shot = frame(&[9000]);
    assert!(shot.has("row 9000") && shot.has("row 9003") && !shot.has("row 5"), "{shot:?}");
}

#[test]
fn the_tree_asks_for_an_open_field_that_is_unread() {
    let path = std::env::temp_dir().join(format!("ui-unread-{}.tar", std::process::id()));
    std::fs::write(&path, dissect::testing::tar(&["b.txt"])).unwrap();
    let root = dissect::archive(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let screen = Screen::new(vec2(500.0, 400.0));
    let mut tree = tree::Tree::default();
    let mut unread = |focus: &[usize]| {
        let mut answer = tree::Answer::default();
        screen.draw(Vec::new(), |ui| {
            answer = tree::tree(ui, &root, focus, 0, &mut tree, Duration::ZERO, false);
        });
        answer.unread
    };
    assert_eq!(unread(&[0, 0]), None, "the row of the header is closed");
    assert_eq!(unread(&[0, 0, 1]), Some(vec![0, 0]));
}

#[test]
fn zebra_bands_the_rows_of_the_tree_whose_fields_take_the_lighter_grey_in_the_bytes() {
    let screen = Screen::new(vec2(500.0, 400.0));
    crate::install_decorations(
        &screen.ctx,
        crate::Decorations { structure: crate::Structure::Zebra, ..Default::default() },
    );
    let (root, mut tree) = (structure(0x60), tree::Tree::default());
    let shot = screen.draw(Vec::new(), |ui| {
        _ = tree::tree(ui, &root, &[1, 2], 0x11, &mut tree, Duration::ZERO, false)
    });
    let band = crate::Theme::dark().stripe();
    let banded = |name: &str| {
        let y = shot.at(name).y;
        shot.rects().any(|r| r.fill == band && r.rect.y_range().contains(y))
    };
    // L, W and C take the darker grey in the bytes, and T and H the lighter.
    assert_eq!(["L", "T", "W", "H", "C"].map(banded), [false, true, false, true, false]);
    assert!(!banded("A") && !banded("B"), "only the fields of the parent are banded");
}

#[test]
fn a_plain_view_leaves_the_fields_unmarked() {
    let mut drawn = marked(crate::Structure::Boxes, 0x60, 0x11);
    drawn.hex.plain = true;
    let (shot, _) = drawn.frame(Vec::new(), None);
    let subtle = crate::Theme::dark().subtle;
    assert!(!shot.segments().any(|(_, stroke)| stroke.color == subtle), "no boxes");
}

#[test]
fn a_view_shorter_than_the_strips_handle_draws() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    for height in [5.0, 1.0] {
        drawn.screen.size.y = height;
        drawn.frame(Vec::new(), None);
    }
}

#[test]
fn the_values_of_a_selection_show_in_the_margin_only_for_more_than_one_byte() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    drawn.hex.select(0..1);
    assert!(!drawn.frame(Vec::new(), None).0.has("Little-endian"));
    drawn.hex.select(0..2);
    let (shot, _) = drawn.frame(Vec::new(), None);
    assert!(shot.has("u16") && shot.has("2 selected"), "{shot:?}");
    assert_eq!(shot.find("Little-endian").pos.y, shot.find("Offset").pos.y);
}

#[test]
fn the_values_of_a_selection_hide_where_the_margin_is_too_narrow() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    drawn.screen = Screen::new(vec2(800.0, 600.0));
    drawn.hex.select(0..2);
    assert!(!drawn.frame(Vec::new(), None).0.has("Little-endian"));
}

#[test]
fn the_values_of_a_selection_stand_under_an_open_find_bar() {
    let mut drawn = HexScreen::new(Whole(gnu()));
    drawn.hex.select(0..2);
    drawn.hex.find.focus();
    drawn.frame(Vec::new(), None);
    let (shot, _) = drawn.frame(Vec::new(), None);
    let card = drawn.screen.ctx.memory(|m| m.area_rect(drawn.hex.id.unwrap().with("find bar")));
    assert!(shot.find("Little-endian").pos.y > card.unwrap().bottom(), "{shot:?}");
}

#[test]
fn a_char_without_a_visible_glyph_shows_only_its_code_point() {
    let screen = Screen::new(vec2(200.0, 100.0));
    let mut words = Vec::new();
    screen.draw(Vec::new(), |ui| {
        let font = FontId::monospace(CODE);
        words = ['a', '\n', '\u{E000}', '\u{1060}']
            .map(|c| inspection::char_text(ui, &font, c))
            .to_vec();
    });
    assert_eq!(words, ["\"a\" U+0061", "U+000A", "U+E000", "U+1060"]);
}

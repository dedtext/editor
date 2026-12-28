use egui::{Event, Id, Key, Rect, Vec2, vec2};

use crate::fixtures::{WINDOW, dwell, plain_words};
use crate::testing::{Screen, Screenshot, press};
use crate::*;

#[test]
fn a_palette_grows_to_its_choices_as_the_query_finds_more() {
    let screen = Screen::new(WINDOW);
    let (mut open, mut query) = (true, "none".to_string());
    let choose = |query: &str| -> (Vec<input::Choice>, Option<input::Tally>) {
        let count = if query == "none" { 0 } else { 6 };
        let choice = |at| input::Choice {
            name: format!("file{at}.py"),
            folder: "a/b".into(),
            ..Default::default()
        };
        ((0..count).map(choice).collect(), None)
    };
    // The height of the palette's box as `query` is typed, a frame after.
    let mut height = |query: &mut String| {
        let mut id = Id::NULL;
        for frame in 0..2 {
            let shot = screen.draw(Vec::new(), |ui| {
                id = ui.scope_id().with("palette");
                _ = input::palette(ui, &mut open, query, ("Go to file", &[]), choose);
            });
            let empty = shot.has("No matches.");
            if frame > 0 {
                assert_eq!(empty, query == "none", "{query}: {:?}", plain_words(&shot));
            }
        }
        egui::AreaState::load(&screen.ctx, id).and_then(|a| a.size).expect("drawn").y
    };
    let empty = height(&mut query);
    let full = height(&mut "file".to_string());
    let row = theme::Theme::dark().row;
    assert!(full > empty && full >= (row - 6.0) * 6.0, "{empty} to {full}, rows of {row}");
}

/// Draws a palette of `choices` and `tally` on its second frame.
fn drawn_palette(choices: Vec<input::Choice>, tally: Option<input::Tally>) -> Screenshot {
    let screen = Screen::new(WINDOW);
    let (mut open, mut query) = (true, "edit".to_string());
    let choose = |_: &str| (choices.clone(), tally);
    let mut frame = || {
        screen.draw(Vec::new(), |ui| {
            _ = input::palette(ui, &mut open, &mut query, ("Go to file", &[]), choose);
        })
    };
    frame();
    frame()
}

#[test]
fn a_palettes_choices_whose_names_are_code_line_up_their_details_in_one_column() {
    let choice = |name: &str, detail: &str| input::Choice {
        name: name.into(),
        detail: detail.into(),
        code: true,
        ..Default::default()
    };
    let choices = vec![choice("42", "a line"), choice("end-0x10", "back from the end")];
    let shot = drawn_palette(choices, None);
    let (short, long) = (shot.find("a line").pos.x, shot.find("back from the end").pos.x);
    assert_eq!(short, long, "{shot:?}");
    assert!(shot.find("42").pos.x < short, "{shot:?}");
}

#[test]
fn a_palette_in_a_mode_shows_its_placeholder_and_backspace_in_its_empty_box_leaves_it() {
    let screen = Screen::new(WINDOW);
    let (mut open, mut query) = (true, ":".to_string());
    let modes = [(input::Mode::Command, "Run a command"), (input::Mode::GoTo, "Go to line")];
    let choose = |_: &str| (Vec::new(), None);
    let mut frame = |events: Vec<egui::Event>, query: &mut String| {
        screen.draw(events, |ui| {
            _ = input::palette(ui, &mut open, query, ("Go to file", &modes), choose);
        })
    };
    frame(Vec::new(), &mut query);
    let shot = frame(Vec::new(), &mut query);
    assert!(shot.has("Go to line") && shot.has(icon::HASH), "{:?}", plain_words(&shot));
    frame(vec![press(egui::Key::Backspace)], &mut query);
    assert_eq!(query, "");
    frame(vec![egui::Event::Text(">".into())], &mut query);
    assert_eq!(query, ">");
}

#[test]
fn a_palettes_choice_that_cannot_run_is_subtle_with_its_keys_and_not_faded_further() {
    let choice =
        input::Choice {
            name: "Save".into(), keys: "⌘S".into(), muted: true, ..Default::default()
        };
    let shot = drawn_palette(vec![choice], None);
    let t = theme::Theme::dark();
    assert_eq!(shot.find("Save").color, t.subtle, "{shot:?}");
    assert_eq!(shot.find("⌘S").color, t.subtle, "{shot:?}");
    // egui fades a disabled `Ui` by its glyphs' vertex colors, which the galley's job does not show.
    let glyphs = &shot.text_shape("Save").galley.rows[0].visuals.mesh.vertices;
    assert!(glyphs.iter().all(|v| v.color == t.subtle), "{:?}", glyphs.first());
}

#[test]
fn a_palettes_choice_reads_as_its_path_with_its_folder_subtle_and_rows_tighter_than_a_control() {
    let choice = |at| input::Choice {
        name: format!("file{at}.py"),
        folder: "a/b".into(),
        ..Default::default()
    };
    let shot = drawn_palette((0..2).map(choice).collect(), None);
    let (first, second) = (shot.find("a/b/file0.py"), shot.find("a/b/file1.py"));
    let t = theme::Theme::dark();
    let step = second.pos.y - first.pos.y;
    assert!(step > t.row * 0.5 && step < t.row, "{step}: {shot:?}");
    assert_eq!(first.color, t.subtle, "{shot:?}");
}

#[test]
fn a_palettes_choice_colors_its_matched_chars_in_the_accent_on_a_finds_ground() {
    let choice = input::Choice {
        name: "Cargo.toml".into(),
        folder: "crates/editor".into(),
        matched: (7..11).collect(),
        ..Default::default()
    };
    let shot = drawn_palette(vec![choice], None);
    let t = theme::Theme::dark();
    let jobs = shot.shapes.iter().filter_map(|clipped| match &clipped.shape {
        egui::Shape::Text(text) if text.galley.text() == "crates/editor/Cargo.toml" => {
            Some(&text.galley.job)
        }
        _ => None,
    });
    let sections = jobs.flat_map(|job| testing::sections(job));
    let sections: Vec<(String, egui::Color32, egui::Color32)> =
        sections.map(|(text, f)| (text.to_string(), f.color, f.background)).collect();
    let lit: String = (sections.iter())
        .filter(|(_, color, ground)| *color == t.accent && *ground == t.found())
        .map(|(text, ..)| text.as_str())
        .collect();
    assert_eq!(lit, "edit", "{sections:?}");
}

#[test]
fn a_palette_counts_its_tally_as_matched_over_searched() {
    let choice = input::Choice { name: "a.rs".into(), ..Default::default() };
    let tally = input::Tally { matched: 40, searched: 118, pending: false };
    let shot = drawn_palette(vec![choice], Some(tally));
    let count = shot.find("40/118");
    assert_eq!(count.color, theme::Theme::dark().muted, "{shot:?}");
}

#[test]
fn a_palette_still_matching_draws_neither_its_count_nor_no_matches() {
    let tally = input::Tally { matched: 0, searched: 118, pending: true };
    let shot = drawn_palette(Vec::new(), Some(tally));
    assert!(!shot.has("0/118") && !shot.has("No matches."), "{shot:?}");
}

/// A palette of many files on a page, drawn frame after frame.
struct Files {
    screen: Screen,
    open: bool,
    query: String,
    /// The index of the file with a hairline under it.
    divided: Option<usize>,
    /// The indexes of the files that start a section.
    labeled: Vec<usize>,
}

impl Files {
    fn new(size: Vec2) -> Files {
        let screen = Screen::new(size);
        Files { screen, open: true, query: String::new(), divided: None, labeled: Vec::new() }
    }

    fn frame(&mut self, events: Vec<Event>) -> Screenshot {
        let choose = |query: &str| {
            let file = |at| input::Choice {
                name: format!("file{at:03}.py"),
                divided: self.divided == Some(at),
                label: if self.labeled.contains(&at) { "Part".into() } else { String::new() },
                ..Default::default()
            };
            let all = (0..128).map(file).filter(|c| c.name.contains(query.trim()));
            (all.collect::<Vec<_>>(), None)
        };
        let (open, query) = (&mut self.open, &mut self.query);
        self.screen.draw(events, |ui| {
            _ = input::palette(ui, open, query, ("Go to file", &[]), choose);
        })
    }

    /// The files painted whole inside the list, top to bottom.
    fn visible(shot: &Screenshot) -> Vec<String> {
        (shot.texts.iter())
            .filter(|p| p.text.ends_with(".py") && p.clip.contains_rect(p.rect))
            .map(|p| p.text.clone())
            .collect()
    }
}

#[test]
fn a_palette_lists_whole_rows_down_to_its_reach_on_a_tall_page_and_its_fewest_on_a_short_one() {
    let mut tall = Files::new(vec2(1280.0, 840.0));
    tall.frame(Vec::new());
    let shot = tall.frame(Vec::new());
    let visible = Files::visible(&shot);
    assert!(visible.len() > 20, "{visible:?}");
    let bottom = shot.find(visible.last().expect("rows")).rect.bottom();
    assert!(bottom < 840.0 * 0.7, "{bottom}");
    let mut short = Files::new(vec2(1280.0, 420.0));
    short.frame(Vec::new());
    assert_eq!(Files::visible(&short.frame(Vec::new())).len(), 12);
}

#[test]
fn a_palette_scrolls_back_to_its_top_once_the_query_changes() {
    let mut files = Files::new(vec2(1280.0, 840.0));
    for _ in 0..40 {
        files.frame(vec![press(Key::ArrowDown)]);
    }
    assert!(!Files::visible(&files.frame(Vec::new())).contains(&"file000.py".into()));
    files.frame(vec![Event::Text("file".into())]);
    let visible = Files::visible(&files.frame(Vec::new()));
    assert_eq!(visible.first().map(String::as_str), Some("file000.py"), "{visible:?}");
}

#[test]
fn a_palette_scrolls_its_highlight_into_view_when_keys_jump_past_every_row_in_view() {
    let mut files = Files::new(vec2(1280.0, 840.0));
    files.frame(Vec::new());
    files.frame(vec![press(Key::ArrowDown); 60]);
    let visible = Files::visible(&files.frame(Vec::new()));
    assert_eq!(visible.last().map(String::as_str), Some("file060.py"), "{visible:?}");
}

#[test]
fn a_palettes_divided_choice_scrolls_away_with_the_choices_under_it_in_whole_rows() {
    let mut files = Files { divided: Some(2), ..Files::new(vec2(1280.0, 840.0)) };
    files.frame(Vec::new());
    let shot = files.frame(Vec::new());
    let top = Files::visible(&shot);
    assert_eq!(top.first().map(String::as_str), Some("file000.py"), "{top:?}");
    // The hairline is as far from the rows on each side as the first row is from the box.
    let y = |name: &str| shot.find(name).rect.top();
    let (row, divided) = (y("file001.py") - y("file000.py"), y("file003.py") - y("file002.py"));
    let first = shot.find("file000.py").rect;
    let box_bottom = (shot
        .rects()
        .map(|r| r.rect)
        .filter(|r| r.bottom() < first.top() && r.width() > first.width() * 4.0))
    .map(|r| r.bottom())
    .fold(f32::MIN, f32::max);
    let margin = first.center().y - row * 0.5 - box_bottom;
    assert!((divided - row - 2.0 * margin).abs() <= 1.5, "{row} {divided} {margin}");
    files.frame(vec![press(Key::ArrowDown); 60]);
    let visible = Files::visible(&files.frame(Vec::new()));
    assert_eq!(visible.last().map(String::as_str), Some("file060.py"), "{visible:?}");
    assert!(!visible.contains(&"file000.py".into()), "{visible:?}");
    assert_eq!(visible.len(), top.len(), "{top:?} {visible:?}");
}

#[test]
fn a_palettes_labels_part_their_sections_and_its_ends_still_show_whole_rows() {
    let labeled = vec![0, 3, 125];
    let mut files = Files { labeled, ..Files::new(vec2(1280.0, 840.0)) };
    files.frame(Vec::new());
    let shot = files.frame(Vec::new());
    let y = |name: &str| shot.find(name).rect.top();
    let row = y("file001.py") - y("file000.py");
    assert_eq!(y("file003.py") - y("file002.py") - row, 26.0);
    assert!(shot.find("PART").rect.bottom() <= y("file000.py"), "{shot:?}");
    files.frame(vec![press(Key::ArrowDown); 200]);
    let visible = Files::visible(&files.frame(Vec::new()));
    assert_eq!(visible.last().map(String::as_str), Some("file127.py"), "{visible:?}");
    files.frame(vec![press(Key::ArrowUp); 200]);
    let shot = files.frame(Vec::new());
    let first = shot.find("PART");
    assert!(first.clip.contains_rect(first.rect), "the label over the first file shows again");
}

#[test]
fn a_palette_bands_its_rows_under_the_pointer_and_highlight_as_the_tree_does() {
    let mut files = Files::new(vec2(1280.0, 840.0));
    files.frame(Vec::new());
    let shot = files.frame(Vec::new());
    let (first, third) = (shot.find("file000.py").rect, shot.find("file002.py").rect);
    let shot = files.frame(vec![Event::PointerMoved(third.center())]);
    let ground = |row: Rect| {
        let mut grounds = shot.rects().filter(|r| r.rect.height() < 30.0);
        grounds.find(|r| r.rect.contains(row.center())).map(|r| r.fill)
    };
    let t = theme::Theme::dark();
    assert_eq!(ground(third), Some(t.raised_hover()), "{:?}", shot.shapes.len());
    assert_eq!(ground(first), Some(t.accent.gamma_multiply(0.18)));
}

#[test]
fn a_name_in_place_too_long_for_its_box_wraps_and_shows_no_popover() {
    let screen = testing::Screen::new(egui::vec2(240.0, 200.0));
    let (long, short) = ("Yield curve construction from deposits and swaps", "Setup");
    let mut heights = Vec::new();
    for title in [long, short] {
        let mut value = title.to_string();
        let mut height = 0.0;
        let mut draw = |events| {
            screen.draw(events, |ui| {
                height = crate::input::name(ui, &mut value, "Title").rect.height()
            })
        };
        let at = draw(Vec::new()).texts.iter().find(|p| p.text == title).map(|p| p.rect.center());
        draw(vec![Event::PointerMoved(at.expect("the title"))]);
        let hovered = dwell(&mut draw);
        assert_eq!(hovered.count(title), 1, "{title} {:?}", hovered.texts());
        heights.push(height);
    }
    assert!(heights[0] > heights[1] * 1.5, "{heights:?}");
}

#[test]
fn enter_leaves_a_name_in_place_and_a_pasted_line_break_becomes_a_space() {
    let screen = testing::Screen::new(egui::vec2(400.0, 200.0));
    let mut value = "Setup".to_string();
    let mut draw = |events: Vec<Event>| {
        screen.draw(events, |ui| _ = crate::input::name(ui, &mut value, "Title"))
    };
    let at = draw(Vec::new()).at("Setup");
    draw(testing::click(at));
    draw(vec![press(egui::Key::End)]);
    draw(vec![Event::Paste("\nand data".into())]);
    draw(vec![press(egui::Key::Enter)]);
    draw(Vec::new());
    assert_eq!(value, "Setup and data");
}

#[test]
fn a_name_in_place_is_outlined_only_while_it_is_typed_in() {
    let screen = testing::Screen::new(egui::vec2(400.0, 200.0));
    let mut value = "Setup".to_string();
    let mut frame = |events: Vec<egui::Event>| {
        screen.draw(events, |ui| _ = crate::input::name(ui, &mut value, "Title"))
    };
    let outlined = |shot: &testing::Screenshot| shot.rects().any(|r| r.stroke.width > 0.0);
    let at = frame(Vec::new()).at("Setup");
    let hovered = frame(vec![egui::Event::PointerMoved(at)]);
    assert!(!outlined(&hovered), "a name under the pointer is outlined");
    frame(testing::click(at));
    assert!(outlined(&frame(Vec::new())), "a name typed in is not outlined");
}

#[test]
fn a_palette_highlights_the_row_that_a_moving_pointer_or_the_keys_last_rested_on() {
    let screen = Screen::new(WINDOW);
    let (mut open, mut query) = (true, String::new());
    let choose = |_: &str| {
        let choice = |name: &str| input::Choice { name: name.into(), ..Default::default() };
        (vec![choice("one"), choice("two"), choice("three")], None)
    };
    let response = std::cell::Cell::new(input::PaletteResponse::default());
    let mut frame = |events: Vec<Event>| {
        let shot = screen.draw(events, |ui| {
            response.set(input::palette(ui, &mut open, &mut query, ("Pick", &[]), choose));
        });
        (shot, response.get().highlighted)
    };
    frame(Vec::new());
    let (shot, highlighted) = frame(Vec::new());
    assert_eq!(highlighted, Some(0));
    frame(vec![Event::PointerMoved(shot.at("two"))]);
    assert_eq!(frame(vec![Event::PointerMoved(shot.at("three"))]).1, Some(2));
    let (_, highlighted) = frame(vec![press(Key::ArrowUp)]);
    assert_eq!(highlighted, Some(1), "a still pointer leaves the keys the highlight");
    assert_eq!(frame(vec![press(Key::Escape)]).1, None);
}

#[test]
fn a_palette_under_another_shows_its_parent_and_goes_back_to_it() {
    let screen = Screen::new(WINDOW);
    let (mut open, mut query) = (true, String::new());
    let choose =
        |_: &str| (vec![input::Choice { name: "Raised".into(), ..Default::default() }], None);
    let mut frame = |events: Vec<Event>, query: &mut String| {
        let mut response = input::PaletteResponse::default();
        let shot = screen.draw(events, |ui| {
            response = input::palette_under(ui, (&mut open, query), "Typehints", "Pick", choose);
        });
        (shot, response)
    };
    frame(Vec::new(), &mut query);
    let (shot, _) = frame(Vec::new(), &mut query);
    assert!(shot.texts().contains(&"Typehints ›"), "{shot:?}");
    let t = crate::Theme::dark();
    assert_eq!(shot.find("Typehints ›").color, t.muted);
    assert_eq!(shot.find("Pick").color, t.subtle);
    let (_, response) = frame(vec![press(Key::Escape)], &mut query);
    assert!(response.back);
    let (_, response) = frame(vec![press(Key::Backspace)], &mut query);
    assert!(response.back);
    query.push('r');
    let (_, response) = frame(vec![press(Key::Backspace)], &mut query);
    assert!(!response.back, "a backspace that erases a char goes back");
    assert!(open);
}

#[test]
fn a_palette_starts_under_the_windows_buttons_only_where_it_would_reach_them() {
    let top = |width: f32, fullscreen: bool| {
        let screen = Screen::new(vec2(width, 600.0));
        let (mut open, mut query, mut id) = (true, String::new(), Id::NULL);
        let mut input = crate::testing::input_at(screen.size, Vec::new());
        let viewport = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        viewport.fullscreen = Some(fullscreen);
        crate::testing::draw(&screen.ctx, input, |ui| {
            id = ui.scope_id().with("palette");
            let none = |_: &str| (Vec::new(), None);
            _ = input::palette(ui, &mut open, &mut query, ("Go to file", &[]), none);
        });
        egui::AreaState::load(&screen.ctx, id).expect("drawn").left_top_pos().y
    };
    assert_eq!(top(600.0, false) > band::LIGHTS, cfg!(target_os = "macos"));
    assert!(top(600.0, true) < band::LIGHTS);
    assert!(top(1280.0, false) < band::LIGHTS);
}

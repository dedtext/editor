use std::cell::Cell;

use egui::{Event, Pos2, Rect, Ui, Vec2, pos2, vec2};

use crate::fixtures::{Add, WINDOW, drawn_theme, dwell, labeled_tabs, lift, rest_and_hover};
use crate::testing::{Screen, Screenshot, wheel};
use crate::*;

#[test]
fn every_kind_of_button_answers_the_pointer() {
    let t = Theme::dark();
    let cases: Vec<(&str, Add)> = vec![
        ("ordinary", |ui| ui.button("Save as...")),
        ("primary", |ui| button::primary(ui, "Run")),
        ("status", |ui| button::status(ui, "Dark")),
    ];
    for (kind, add) in cases {
        let (rest, hover) = rest_and_hover(add);
        assert!(
            lift(t, hover) > lift(t, rest),
            "the {kind} button does not lift under the pointer: rest {rest:?}, hover {hover:?}"
        );
    }
}

#[test]
fn the_tally_cuts_a_long_warning_at_its_row_in_a_bounded_list_and_scrolls_to_the_end() {
    let message = "a parameter has no annotation, which only a method implementing a stub takes from the stub; add an annotation";
    let findings: Vec<_> = (0..80)
        .map(|at| button::Finding {
            path: Some("library/builtin/shape.py"),
            place: Some((at, 0)),
            message,
        })
        .collect();
    for size in [WINDOW, vec2(360.0, 280.0)] {
        let screen = Screen::new(size);
        let draw = |events| {
            screen.draw(events, |ui| {
                button::tally(ui, "warnings", &findings, button::TallyKind::Warnings);
            })
        };
        let rest = draw(Vec::new());
        draw(rest.click("80"));
        let open = draw(Vec::new());
        let (galley, clip) = (&open.text_shape(message).galley, open.find(message).clip);
        assert!(!galley.elided && galley.rows.len() == 1, "the warning was elided in {size:?}");
        let frame =
            open.rects().find(|r| r.rect.height() > size.y * 0.4).expect("the popup frame").rect;
        assert!(clip.right() <= frame.right(), "the warning ran past {frame:?} to {clip:?}");
        // Under the pointer, the warning runs on in place past the list, and no popover repeats it.
        let row = open.find(message).rect;
        draw(vec![Event::PointerMoved(pos2(frame.center().x, row.center().y))]);
        let hovered = dwell(&draw);
        let runs = hovered.texts.iter().filter(|t| t.text == message);
        let widest = runs.map(|t| t.clip.right()).fold(f32::MIN, f32::max);
        assert!(widest > frame.right(), "the warning was cut under the pointer");
        assert_eq!(hovered.count(message), open.count(message), "a popover repeated the warning");
        draw(vec![Event::PointerMoved(pos2(1.0, 1.0))]);
        assert!(
            Rect::from_min_size(Pos2::ZERO, size).contains_rect(frame),
            "{frame:?} in {size:?}"
        );
        let at = pos2(frame.center().x, frame.bottom() - Theme::dark().row);
        draw(vec![Event::PointerMoved(at)]);
        draw(vec![wheel(-100_000.0)]);
        let last = draw(Vec::new()).find("Ln 80, Col 1").rect.center();
        assert!(frame.contains(last), "the last warning at {last:?}, outside {frame:?}");
    }
}

#[test]
fn the_tally_lists_findings_under_their_files_which_fold_and_filter_keeping_each_index() {
    let screen = Screen::new(WINDOW);
    let finding =
        |path, line, message| button::Finding { path: Some(path), place: Some((line, 4)), message };
    let findings = [
        finding("src/a.py", 0, "missing name"),
        finding("src/b.py", 1, "missing annotation"),
        finding("src/a.py", 2, "missing field"),
    ];
    let picked = Cell::new(None);
    let draw = |events| {
        screen.draw(events, |ui| {
            if let Some(at) = button::tally(ui, "warnings", &findings, button::TallyKind::Warnings)
            {
                picked.set(Some(at));
            }
        })
    };
    let rest = draw(Vec::new());
    assert!(rest.has(icon::WARNING));
    draw(rest.click("3"));
    let open = draw(Vec::new());
    assert!(open.has("Filter 3 warnings") && open.has("2") && open.has("Ln 3, Col 5"), "{open:?}");
    assert!(open.has("src") && !open.has("Warnings (3)"), "{open:?}");
    assert!(open.find("missing field").pos.y < open.find("b.py").pos.y, "{open:?}");
    draw(open.click("a.py"));
    let folded = draw(Vec::new());
    assert!(!folded.has("missing name") && folded.has("missing annotation"), "{folded:?}");
    draw(folded.click("Filter 3 warnings"));
    draw(vec![Event::Text("B.PY annotation".into())]);
    let filtered = draw(Vec::new());
    assert!(!filtered.has("a.py"), "{filtered:?}");
    draw(filtered.click("missing annotation"));
    let shut = draw(Vec::new());
    assert!(!shut.has("Filter 3 warnings"), "a pick closes the list");
    assert_eq!(picked.get(), Some(1));
}

#[test]
fn a_conflicts_file_row_counts_them_and_is_picked_whole() {
    let screen = Screen::new(WINDOW);
    let conflict = button::Finding { path: Some("src/merged.py"), ..button::Finding::default() };
    let findings = [conflict, conflict];
    let picked = Cell::new(None);
    let draw = |events| {
        screen.draw(events, |ui| {
            if let Some(at) =
                button::tally(ui, "conflicts", &findings, button::TallyKind::Conflicts)
            {
                picked.set(Some(at));
            }
        })
    };
    let rest = draw(Vec::new());
    draw(rest.click("2"));
    let open = draw(Vec::new());
    assert!(open.has("Filter 2 conflicts") && open.has("merged.py"), "{open:?}");
    draw(open.click("merged.py"));
    assert_eq!(picked.get(), Some(0));
}

#[test]
fn the_tally_shows_its_last_row_whole_with_the_margin_above_its_filter_under_it() {
    let screen = Screen::new(WINDOW);
    let finding = |path, line| button::Finding {
        path: Some(path),
        place: Some((line, 0)),
        message: "untyped",
    };
    let findings = [finding("src/shape.py", 38), finding("lib/grid.py", 83)];
    let draw = |events| {
        screen.draw(events, |ui| {
            button::tally(ui, "errors", &findings, button::TallyKind::Errors);
        })
    };
    let rest = draw(Vec::new());
    draw(rest.click("2"));
    let open = draw(Vec::new());
    let (filter, last) = (open.find("Filter 2 errors").rect, open.find("Ln 84, Col 1").rect);
    // The frame's shadow is as large, a little lower, so the frame is the highest rect around both.
    let frames = open.rects().map(|r| r.rect).filter(|r| r.contains_rect(filter.union(last)));
    let frame = frames.min_by(|a, b| a.top().total_cmp(&b.top())).expect("the popup frame");
    let (above, under) = (filter.top() - frame.top(), frame.bottom() - last.bottom());
    assert!((above - under).abs() < 1.0, "{above} above the filter and {under} under the last row");
}

#[test]
fn a_tally_row_of_a_message_of_two_lines_is_as_tall_as_both() {
    let screen = Screen::new(WINDOW);
    let message = "mismatched types\nexpected `String`, found `u32`";
    let finding = |line, message| button::Finding {
        path: Some("src/main.rs"),
        place: Some((line, 0)),
        message,
    };
    let findings = [finding(24, message), finding(30, "borrow of moved value")];
    let draw = |events| {
        screen.draw(events, |ui| {
            button::tally(ui, "errors", &findings, button::TallyKind::Errors);
        })
    };
    let rest = draw(Vec::new());
    draw(rest.click("2"));
    let open = draw(Vec::new());
    let (two, next) = (open.find(message).rect, open.find("borrow of moved value").rect);
    assert!(two.bottom() <= next.top(), "{two:?} runs into the next row at {next:?}");
    let (first, place) = (open.find(message).rect, open.find("Ln 25, Col 1").rect);
    assert!(
        place.center().y < first.center().y,
        "{place:?} stands beside the first line of {first:?}"
    );
}

#[test]
fn a_tally_on_a_bottom_panel_opens_with_its_frame_on_the_panels_top_hairline() {
    let screen = Screen::new(WINDOW);
    let findings = [button::Finding { path: Some("a.py"), place: Some((0, 0)), message: "x" }];
    let top = Cell::new(0.0);
    let draw = |events| {
        screen.draw(events, |ui| {
            egui::Panel::bottom("status").exact_size(24.0).show(ui, |ui| {
                let mut stack = ui.stack().iter();
                let panel = stack.find(|f| f.kind() == Some(egui::UiKind::BottomPanel));
                top.set(panel.expect("the panel").max_rect.top());
                button::tally(ui, "errors", &findings, button::TallyKind::Errors);
            });
        })
    };
    let rest = draw(Vec::new());
    draw(rest.click("1"));
    // The popup is placed by its size, which egui knows from the frame before.
    draw(Vec::new());
    let open = draw(Vec::new());
    let filter = open.find("Filter 1 error").rect;
    let frame = (open.rects().map(|r| r.rect))
        .filter(|r| r.contains_rect(filter))
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("the popup frame");
    // The panel's hairline is a point wide.
    assert_eq!(frame.bottom(), top.get() + 1.0, "{frame:?} over the panel at {}", top.get());
}

#[test]
fn a_menu_keys_popover_on_the_tab_band_opens_with_its_frame_on_the_bands_foot() {
    let screen = Screen::new(WINDOW);
    let (foot, under) = (Cell::new(0.0), Cell::new(None));
    let state = button::KeyState { menu: true, ..Default::default() };
    let key =
        button::GroupKey { glyph: icon::RECTANGLE, note: "Shape", key: "", enabled: true, state };
    let draw = |events| {
        screen.draw(events, |ui| {
            let keys = |ui: &mut Ui| {
                let mut stack = ui.stack().iter();
                let band = stack.find(|f| f.kind() == Some(egui::UiKind::TopPanel));
                foot.set(band.expect("the band").max_rect.bottom());
                button::key_group(ui, "markup", std::slice::from_ref(&key));
            };
            band::tabs_with_leading(
                ui,
                &mut 0,
                &labeled_tabs(&["a.png"]),
                band::Over::Code,
                |_| {},
                keys,
            );
            under.set(under.get().or(button::opened_menu(ui.ctx())));
            if let Some(under) = under.get() {
                sketch::popover(ui, ui.scope_id().with("picker"), under, &mut true, |ui| {
                    ui.label("swatches");
                    false
                });
            }
        })
    };
    let rest = draw(Vec::new());
    draw(rest.click(icon::RECTANGLE));
    // The popup is placed by its size, which egui knows from the frame before.
    draw(Vec::new());
    let open = draw(Vec::new());
    let label = open.find("swatches").rect;
    let frame = (open.rects().map(|r| r.rect))
        .filter(|r| r.contains_rect(label))
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("the popover frame");
    // The band's hairline is a point wide.
    assert_eq!(frame.top(), foot.get() - 1.0, "{frame:?} under the band at {}", foot.get());
}

#[test]
fn a_menu_key_clicked_in_one_window_does_not_place_the_menu_of_another() {
    let ctx = testing::context();
    let place = |viewport, clicked: bool| {
        let mut place = None;
        testing::draw(&ctx, testing::input_in(viewport, WINDOW, Vec::new()), |ui| {
            if clicked {
                button::opens_menu(ui, ui.max_rect());
            }
            place = button::opened_menu(ui.ctx());
        });
        place
    };
    assert!(place(egui::ViewportId::ROOT, true).is_some());
    // Both windows are on their first pass.
    assert_eq!(place(egui::ViewportId::from_hash_of("second"), false), None);
}

#[test]
fn a_tool_switch_under_the_band_draws_as_the_view_switch_on_the_band_does() {
    let screen = Screen::new(WINDOW);
    let t = drawn_theme(&screen.ctx);
    let segments = [(icon::CODE, "Code"), (icon::TABLE, "Table")];
    let keys: Vec<_> = (segments.iter().enumerate())
        .map(|(k, &(glyph, note))| button::GroupKey {
            glyph,
            note,
            key: "",
            enabled: true,
            state: button::KeyState { on: k == 0, segment: true, ..Default::default() },
        })
        .collect();
    let shot = screen.draw(Vec::new(), |ui| {
        band::tabs_with_leading(
            ui,
            &mut 0,
            &labeled_tabs(&["a.py"]),
            band::Over::Code,
            |_| {},
            |ui| _ = button::segmented_with_names(ui, "v", &mut 0, &segments, false),
        );
        band::band_row(ui, "a.py", 0.0, band::Over::Code, |ui| {
            _ = button::tool_switch(ui, "t", &keys);
        });
    });
    let looks: Vec<_> = (shot.rects())
        .filter(|r| r.rect.height() == t.row)
        .map(|r| (r.rect.size(), r.fill, r.stroke, r.corner_radius))
        .collect();
    let (band, row) = looks.split_at(looks.len() / 2);
    assert_eq!(band, row);
}

#[test]
fn a_segmented_controls_chosen_segment_is_a_key_as_tall_as_the_track_with_a_hairline_of_its_own() {
    let screen = Screen::new(WINDOW);
    let t = drawn_theme(&screen.ctx);
    let shot = screen.draw(Vec::new(), |ui| {
        _ = button::segmented_with_names(
            ui,
            "v",
            &mut 1,
            &[(icon::CODE, "Code"), (icon::TABLE, "Table")],
            false,
        );
    });
    let thumb = shot.rects().find(|r| r.fill == t.thumb).expect("the thumb");
    let track = shot.rects().find(|r| r.rect.height() == t.row).expect("the track");
    assert_eq!((thumb.stroke.width, thumb.rect.height()), (1.0, track.rect.height()));
    assert_eq!(thumb.rect.right(), track.rect.right(), "{thumb:?} {track:?}");
}

#[test]
fn a_row_of_a_list_keeps_the_arrow_where_a_button_shows_the_key_cursor() {
    let screen = Screen::new(WINDOW);
    let mut draw = |ui: &mut Ui| {
        button::row(ui, false, "row");
        button::primary(ui, "Press");
    };
    let shot = screen.draw(Vec::new(), &mut draw);
    let mut cursor = |at: egui::Pos2| {
        let moved = vec![egui::Event::PointerMoved(at)];
        screen.draw(moved.clone(), &mut draw);
        screen.output(moved, &mut draw).cursor_icon
    };
    assert_eq!(cursor(shot.find("row").rect.center()), egui::CursorIcon::Default);
    assert_eq!(cursor(shot.find("Press").rect.center()), crate::theme::key_cursor());
}

#[test]
fn a_square_key_is_a_row_high_and_as_wide_with_its_glyph_at_its_center() {
    let (screen, t) = (Screen::new(WINDOW), Theme::dark());
    let mut key = None;
    let shot =
        screen.draw(Vec::new(), |ui| key = Some(button::square_key(ui, icon::PLUS, "Add", "")));
    let rect = key.unwrap().rect;
    assert_eq!(rect.size(), Vec2::splat(t.row));
    let shape = shot.text_shape(icon::PLUS);
    assert_eq!(shape.galley.job.sections[0].format.font_id.size, 14.0);
    let ink = shape.galley.rows[0].glyphs[0].logical_rect().translate(shape.pos.to_vec2());
    assert!((ink.center().x - rect.center().x).abs() < 1.5, "{ink:?} in {rect:?}");
}

#[test]
fn a_key_group_is_a_row_of_square_keys_and_gives_the_one_clicked_unless_it_is_disabled() {
    let (screen, t) = (Screen::new(WINDOW), Theme::dark());
    let state = button::KeyState::default();
    let key = |glyph, note, enabled| button::GroupKey { glyph, note, key: "", enabled, state };
    let keys = [
        key(icon::PLAY, "Play", true),
        key(icon::STOP, "Stop", false),
        key(icon::PLUS, "Add", true),
    ];
    let mut clicked = None;
    let shot = screen.draw(Vec::new(), |ui| _ = button::key_group(ui, "g", &keys));
    let group = shot.rects().find(|r| r.rect.height() == t.row).expect("the group's frame").rect;
    assert_eq!(group.width(), 3.0 * t.row);
    for (glyph, expected) in [(icon::PLUS, Some(2)), (icon::STOP, None)] {
        for events in testing::click_frames(shot.at(glyph)) {
            screen.draw(events, |ui| clicked = button::key_group(ui, "g", &keys).or(clicked));
        }
        assert_eq!(clicked.take(), expected, "{glyph:?}");
    }
}

#[test]
fn a_run_key_turned_to_stop_keeps_its_width_and_place() {
    let screen = Screen::new(WINDOW);
    let rect = |running: bool| {
        let mut rect = Rect::NOTHING;
        screen.draw(Vec::new(), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                rect = button::run_or_stop(ui, icon::FAST_FORWARD, "Run All", running).rect;
            });
        });
        rect
    };
    assert_eq!(rect(true), rect(false));
}

#[test]
fn status_words_take_a_face_only_under_the_pointer() {
    let screen = Screen::new(WINDOW);
    let add = |ui: &mut Ui| {
        ui.horizontal(|ui| button::status(ui, "Python"));
    };
    let shot = screen.draw(Vec::new(), add);
    let t = drawn_theme(&screen.ctx);
    let at = shot.find("Python").rect.center();
    let faces = |shot: &Screenshot| {
        shot.rects().filter(|r| r.fill == t.raised_hover() && r.rect.contains(at)).count()
    };
    assert_eq!(faces(&shot), 0);
    screen.draw(vec![Event::PointerMoved(at)], add);
    assert_eq!(faces(&screen.draw(Vec::new(), add)), 1);
}

#[test]
fn a_segmented_control_sets_each_name_after_its_glyph_only_where_it_shows_names() {
    let screen = Screen::new(WINDOW);
    let segments = [(icon::CODE, "Code"), (icon::TABLE, "Table")];
    let mut widths = Vec::new();
    for with_names in [true, false] {
        let shot = screen.draw(Vec::new(), |ui| {
            let track = button::segmented_with_names(ui, "v", &mut 0, &segments, with_names);
            widths.push(track.rect.width());
        });
        assert_eq!(shot.count(icon::TABLE), 1);
        assert_eq!(shot.has("Table"), with_names);
        if with_names {
            assert!(shot.at(icon::TABLE).x < shot.find("Table").rect.left());
        }
    }
    assert!(widths[0] > widths[1], "{widths:?}");
}

/// The state of the sidebar's key while its caret does not move.
const RESTING: button::SidebarMenu =
    button::SidebarMenu { tree: button::Sidebar::Diff, hidden: false, key: "⌘B", switched: None };

/// Measures the caret of the sidebar's key `at` seconds after the switch.
fn sidebar_caret(at: Option<f32>) -> (f32, egui::Color32, f32) {
    let screen = Screen::new(WINDOW);
    let menu = button::SidebarMenu { switched: at, ..RESTING };
    let shot = screen.draw(Vec::new(), |ui| _ = button::sidebar_menu(ui, &menu));
    let caret = shot.paths().find(|path| path.points.len() == 3).expect("the caret");
    let width = caret.points[2].x - caret.points[0].x;
    let gap = shot.circles().next().expect("the gap in the glyph").radius;
    let egui::epaint::ColorMode::Solid(color) = caret.stroke.color else {
        panic!("the caret has one color")
    };
    (width, color, gap)
}

#[test]
fn the_caret_of_the_sidebars_key_pops_in_and_flashes_once_while_the_gap_around_it_stays_still() {
    let t = drawn_theme(&Screen::new(WINDOW).ctx);
    let (rest, ink, gap) = sidebar_caret(None);
    assert_eq!(ink, t.text);
    assert_eq!(sidebar_caret(Some(0.0)).0, 0.0);
    assert!(sidebar_caret(Some(0.19)).0 > rest * 1.1, "the caret grows past its size");
    let (width, lit, still) = sidebar_caret(Some(0.35));
    assert_eq!((width, lit, still), (rest, t.mark, gap));
    assert_eq!(sidebar_caret(Some(0.9)), (rest, t.text, gap));
}

#[test]
fn the_menu_of_the_sidebars_key_picks_a_tree_or_hides_the_sidebar() {
    let picks = |row: &str| {
        let screen = Screen::new(WINDOW);
        let mut picked = None;
        let mut draw = |events| {
            screen.draw(events, |ui| {
                picked = picked.or(button::sidebar_menu(ui, &RESTING).1);
            })
        };
        let shot = draw(Vec::new());
        testing::click_frames(shot.at(icon::SIDEBAR)).into_iter().for_each(|e| _ = draw(e));
        let shot = draw(Vec::new());
        assert!(shot.at(icon::CHECK).y > shot.at("Files").y && shot.has("⌘B"), "{shot:?}");
        testing::click_frames(shot.at(row)).into_iter().for_each(|e| _ = draw(e));
        picked
    };
    assert_eq!(picks("Files"), Some(button::SidebarPick::Show(button::Sidebar::Files)));
    assert_eq!(picks("Hide Sidebar"), Some(button::SidebarPick::Toggle));
}

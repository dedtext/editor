use std::cell::Cell;

use egui::epaint::Shape;
use egui::{Color32, Event, Modifiers, PointerButton, Pos2, Rect, Ui, Vec2, vec2};

use super::label_cap;
use crate::fixtures::{WINDOW, circles, drawn_theme, dwell, labeled_tabs, plain_band};
use crate::testing::{Screen, Screenshot, wheel_by};
use crate::*;

#[test]
fn a_lone_tab_may_take_half_the_strip() {
    assert_eq!(label_cap(&[(500.0, 65.0)], 1000.0, 176.0), 435.0);
}

#[test]
fn tabs_that_fit_keep_the_whole_ceiling() {
    assert_eq!(label_cap(&[(300.0, 65.0), (60.0, 65.0), (60.0, 65.0)], 1000.0, 176.0), 435.0);
}

#[test]
fn the_longest_labels_shrink_first_when_tabs_overflow() {
    let labels = [(400.0, 65.0), (380.0, 65.0), (60.0, 65.0)];
    // The short label stays whole, and the two long ones share what is left.
    assert_eq!(label_cap(&labels, 800.0, 176.0), 272.0);
}

#[test]
fn the_cap_never_falls_below_the_floor() {
    let labels = [(300.0, 65.0); 8];
    assert_eq!(label_cap(&labels, 800.0, 176.0), 176.0);
}

#[test]
fn a_narrow_strip_keeps_the_floor() {
    assert_eq!(label_cap(&[(500.0, 65.0)], 300.0, 176.0), 176.0);
}

#[test]
fn no_tabs_keep_the_ceiling() {
    assert_eq!(label_cap(&[], 1000.0, 176.0), 500.0);
}

#[test]
fn the_active_file_tab_is_open_to_the_editor_and_a_middle_click_closes_a_tab() {
    let screen = Screen::new(WINDOW);
    let tabs = labeled_tabs(&["a.py", "b.py"]);
    let mut selected = 0;
    let mut draw = |events: Vec<Event>| {
        let mut closed = Vec::new();
        let shot = screen.draw(events, |ui| {
            closed = plain_band(ui, &mut selected, &tabs, band::Over::Code).closed;
        });
        (shot, closed)
    };
    let (shot, _) = draw(Vec::new());
    let t = drawn_theme(&screen.ctx);
    let fills: Vec<Rect> =
        shot.rects().filter(|r| r.fill == t.syntax.ground).map(|r| r.rect).collect();
    let rule = shot.segments().find(|(points, _)| points[0].y == points[1].y);
    let rule = rule.expect("the band's rule").0[0].y;
    let [active_tab] = fills[..] else { panic!("one tab on the code's ground: {fills:?}") };
    assert!(
        active_tab.bottom() >= rule + 0.5,
        "the shown tab ends at {}, over the rule at {rule}",
        active_tab.bottom()
    );
    let second = shot.find("b.py").rect.center();
    let (pos, button, modifiers) = (second, PointerButton::Middle, Modifiers::NONE);
    let middle = |pressed| Event::PointerButton { pos, button, pressed, modifiers };
    draw(vec![Event::PointerMoved(second)]);
    let (_, closed) = draw(vec![middle(true), middle(false)]);
    assert_eq!((selected, closed), (0, vec![1]));
}

#[test]
fn a_click_on_a_tab_shows_it_and_a_click_on_its_close_glyph_only_closes_it() {
    let screen = Screen::new(WINDOW);
    let tabs = labeled_tabs(&["eq.bs.call", "eq.asian.mc", "ir.bond.fixed"]);
    let mut selected = 0;
    let draw = |events: Vec<Event>, selected: &mut usize| {
        let mut closed = Vec::new();
        let shot = screen.draw(events, |ui| {
            closed = plain_band(ui, selected, &tabs, band::Over::Page).closed;
        });
        (shot, closed)
    };
    let (shot, _) = draw(Vec::new(), &mut selected);
    let glyphs = |shot: &Screenshot| -> Vec<Pos2> {
        shot.texts.iter().filter(|p| p.text == icon::X).map(|p| p.rect.center()).collect()
    };
    assert_eq!(glyphs(&shot).len(), 1, "the shown tab's close glyph alone: {shot:?}");
    let (third, second) =
        (shot.find("ir.bond.fixed").rect.center(), shot.find("eq.asian.mc").rect.center());

    let (_, closed) = draw(testing::click(third), &mut selected);
    assert_eq!((selected, closed), (2, Vec::new()));
    // Under the pointer, the second tab shows its own glyph beside the shown one's.
    let (hovered, _) = draw(vec![Event::PointerMoved(second)], &mut selected);
    let close =
        glyphs(&hovered).into_iter().find(|g| (g.y - second.y).abs() < 2.0 && g.x > second.x);
    let close = close.expect("a glyph on the tab under the pointer");
    let (_, closed) = draw(testing::click(close), &mut selected);
    assert_eq!((selected, closed), (2, vec![1]), "closed the second and kept the third on screen");
}

#[test]
fn a_tabs_right_click_closes_it_or_every_other_one() {
    let screen = Screen::new(WINDOW);
    let names = ["a.py", "b.py", "c.py"];
    let draw = |events: Vec<Event>, selected: &mut usize, count: usize| {
        let mut closed = Vec::new();
        let tabs = labeled_tabs(&names[..count]);
        let shot = screen.draw(events, |ui| {
            closed = plain_band(ui, selected, &tabs, band::Over::Page).closed;
        });
        (shot, closed)
    };
    let menu = |name: &str, selected: &mut usize, count: usize| {
        let (shot, _) = draw(Vec::new(), selected, count);
        draw(testing::right_click(shot.find(name).rect.center()), selected, count);
        draw(Vec::new(), selected, count).0
    };
    let at = |shot: &Screenshot, text: &str| shot.find(text).rect.center();
    let mut selected = 0;
    let shot = menu("b.py", &mut selected, 3);
    for item in ["Close Tab", "Close Other Tabs", "Close Tabs to the Right"] {
        at(&shot, item);
    }
    let (_, closed) = draw(testing::click(at(&shot, "Close Tab")), &mut selected, 3);
    assert_eq!((selected, closed), (0, vec![1]), "the tab right-clicked, the shown one kept");

    let shot = menu("c.py", &mut selected, 3);
    let (_, closed) = draw(testing::click(at(&shot, "Close Other Tabs")), &mut selected, 3);
    assert_eq!((selected, closed), (2, vec![0, 1]), "every other tab, the one right-clicked shown");

    let mut selected = 2;
    let shot = menu("a.py", &mut selected, 3);
    let (_, closed) = draw(testing::click(at(&shot, "Close Tabs to the Right")), &mut selected, 3);
    assert_eq!(
        (selected, closed),
        (0, vec![1, 2]),
        "the tabs after it, the one right-clicked shown"
    );

    let mut selected = 0;
    let shot = menu("c.py", &mut selected, 3);
    let (_, closed) = draw(testing::click(at(&shot, "Close Tabs to the Right")), &mut selected, 3);
    assert_eq!((selected, closed), (0, Vec::<usize>::new()), "held on the last tab");

    let mut selected = 0;
    let shot = menu("a.py", &mut selected, 1);
    let (_, closed) = draw(testing::click(at(&shot, "Close Other Tabs")), &mut selected, 1);
    assert_eq!(closed, Vec::<usize>::new(), "held with no other tab");
}

#[test]
fn a_dirty_tab_draws_a_dot_in_its_close_glyphs_place_until_the_pointer_is_on_it() {
    let screen = Screen::new(WINDOW);
    let mut tabs = labeled_tabs(&["a.py", "b.py"]);
    tabs[1].dirty = true;
    let mut selected = 0;
    let mut draw = |events: Vec<Event>| {
        let shot = screen
            .draw(events, |ui| _ = plain_band(ui, &mut selected, &tabs, band::Over::Page).closed);
        (circles(&shot).len(), shot)
    };
    let (dots, shot) = draw(Vec::new());
    assert_eq!(dots, 1, "the dirty tab's dot alone");
    let (dots, shot) = draw(vec![Event::PointerMoved(shot.find("b.py").rect.center())]);
    assert_eq!(dots, 0, "its glyph under the pointer");
    assert_eq!(shot.count(icon::X), 2, "{shot:?}");
}

#[test]
fn a_deleted_files_tab_is_struck_through_as_its_row_in_the_tree_is() {
    let screen = Screen::new(WINDOW);
    let mut tabs = labeled_tabs(&["gone.py", "kept.py"]);
    tabs[0].removed = true;
    let shot =
        screen.draw(Vec::new(), |ui| _ = plain_band(ui, &mut 0, &tabs, band::Over::Page).closed);
    let gone = shot.text_shape("gone.py").galley.job.sections[0].format.strikethrough;
    assert_eq!(gone.width, 1.0);
    assert_eq!(gone.color, drawn_theme(&screen.ctx).muted);
    assert_eq!(shot.text_shape("kept.py").galley.job.sections[0].format.strikethrough.width, 0.0);
}

#[test]
fn only_the_active_tab_stands_off_the_band_until_the_pointer_is_over_another() {
    let screen = Screen::new(WINDOW);
    let tabs = labeled_tabs(&["eq.bs.call", "eq.asian.mc", "ir.bond.fixed"]);
    let t = Theme::dark();
    let faces = |events: Vec<Event>| -> Vec<(Rect, Color32)> {
        let shot = screen.draw(events, |ui| {
            plain_band(ui, &mut 1, &tabs, band::Over::Page);
        });
        let raised = shot.rects().filter(|r| r.rect.height() > t.row);
        let faced = raised.filter(|r| ![t.sunken, Color32::TRANSPARENT].contains(&r.fill));
        faced.map(|r| (r.rect, r.fill)).collect()
    };
    let rest = faces(Vec::new());
    assert_eq!(rest.len(), 1, "only the shown tab is off the band: {rest:?}");
    assert_eq!(rest[0].1, t.bg, "on the page it heads: {rest:?}");
    let over = egui::pos2(rest[0].0.left() - t.row, rest[0].0.center().y);
    assert_eq!(faces(vec![Event::PointerMoved(over)]).len(), 2, "no face under the pointer");
}

// A drag that Escape cancels drops nothing, though the pointer is let go over a tab that would take it, and its ghost goes.
#[test]
fn a_dragged_tab_follows_the_pointer_and_moves_unless_escape_cancels_it() {
    let screen = Screen::new(WINDOW);
    let tabs = labeled_tabs(&["a.py", "b.py", "c.py"]);
    let t = Theme::dark();
    let draw = |events: Vec<Event>| {
        let mut moved = None;
        let shot = screen.draw(events, |ui| {
            let over = band::Over::Code;
            moved = plain_band(ui, &mut 0, &tabs, over).moved;
        });
        (shot, moved)
    };
    let (shot, _) = draw(Vec::new());
    let (from, to) = (shot.find("a.py").rect.center(), shot.find("c.py").rect.center());
    for cancelled in [true, false] {
        let (shot, _) = crate::testing::drag_frames(from, to)
            .into_iter()
            .map(&draw)
            .reduce(|_, frame| frame)
            .unwrap();
        let mut rules = shot.segments().filter(|(_, stroke)| stroke.color == t.accent);
        assert!(rules.any(|(points, _)| points[0].x > to.x), "the accent rule right of c.py");
        assert_eq!(shot.count("a.py"), 1, "the tab alone, with no card beside it");
        let label = shot.find("a.py").rect.center();
        assert!((label.x - to.x).abs() < (to.x - from.x) / 4.0, "the tab under the pointer");
        if cancelled {
            draw(vec![testing::press(egui::Key::Escape)]);
        }
        let (shot, moved) = draw(vec![crate::testing::button(to, false)]);
        assert_eq!(moved, (!cancelled).then_some((0, 2)));
        let label = shot.find("a.py").rect.center();
        assert!(
            (label.x - from.x).abs() < (to.x - from.x) / 4.0,
            "the tab in its place once let go"
        );
    }
}

#[test]
fn a_pill_on_the_tab_band_stands_off_it_on_the_pages_ground() {
    let (screen, t) = (Screen::new(WINDOW), Theme::dark());
    let shot = screen.draw(Vec::new(), |ui| {
        let pill = |ui: &mut Ui| {
            _ = button::segmented_with_names(
                ui,
                "v",
                &mut 0,
                &[(icon::CODE, "Code"), (icon::TABLE, "Table")],
                false,
            )
        };
        band::tabs_with_leading(
            ui,
            &mut 0,
            &labeled_tabs(&["a.py"]),
            band::Over::Code,
            |_| {},
            pill,
        );
    });
    let track = shot.rects().find(|r| r.rect.height() == t.row).expect("the pill's track");
    assert_eq!((track.fill, t.sunken == t.bg), (t.bg, false));
}

#[test]
fn the_last_control_of_a_band_follows_the_window_corner_and_the_others_keep_their_own() {
    let screen = Screen::new(Vec2::new(600.0, 400.0));
    set_window_radius(&screen.ctx, 16.0);
    let tabs = labeled_tabs(&["a.py"]);
    let shot = screen.draw(Vec::new(), |ui| {
        let actions = |ui: &mut Ui| {
            let _ = ui.button("Last");
            let _ = ui.button("Other");
        };
        band::tabs_with_leading(ui, &mut 0, &tabs, band::Over::Code, |_| {}, actions);
    });
    let other = shot.find("Other").rect;
    assert!(shot.rects().any(|r| r.rect.contains_rect(other)), "Other lost its own face");
    let face: Vec<Pos2> = (shot.paths())
        .filter(|path| path.closed && path.fill != egui::Color32::TRANSPARENT)
        .flat_map(|path| path.points.clone())
        .collect();
    let right = face.iter().map(|p| p.x).fold(f32::MIN, f32::max);
    let top = face.iter().map(|p| p.y).fold(f32::MAX, f32::min);
    assert!(!face.is_empty(), "the last control kept a rect's face");
    assert!((600.0 - right - top).abs() < 1e-3, "its margins are {} and {top}", 600.0 - right);
}

#[test]
fn a_bands_controls_stand_as_far_from_the_tabs_as_from_each_other_and_the_bands_end() {
    let (screen, t) = (Screen::new(vec2(480.0, 200.0)), Theme::dark());
    let names: Vec<String> = (0..12).map(|k| format!("file_{k}.rs")).collect();
    let tabs = labeled_tabs(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let mut controls = [Rect::NOTHING; 2];
    let mut draw = || {
        screen.draw(Vec::new(), |ui| {
            let actions =
                |ui: &mut Ui| controls = ["Last", "Other"].map(|name| ui.button(name).rect);
            band::tabs_with_leading(ui, &mut 11, &tabs, band::Over::Code, |_| {}, actions);
        })
    };
    (0..8).for_each(|_| _ = draw());
    let shot = draw();
    let stripe = shot.shapes.iter().find_map(|s| match &s.shape {
        Shape::Rect(r) if r.rect.height() == 2.0 => Some(r.rect.intersect(s.clip_rect)),
        _ => None,
    });
    let tabs_end = stripe.expect("the shown tab's stripe").right();
    let [last, other] = controls;
    let gaps = [480.0 - last.right(), last.left() - other.right(), other.left() - tabs_end];
    assert!(gaps.iter().all(|gap| (gap - t.gap).abs() < 0.51), "the gaps are {gaps:?}");
}

#[test]
fn a_band_row_ends_in_a_hairline_over_code_and_has_none_over_a_page() {
    let screen = Screen::new(WINDOW);
    let t = drawn_theme(&screen.ctx);
    for over in [band::Over::Code, band::Over::Page] {
        let shot = screen.draw(Vec::new(), |ui| {
            band::band_row(ui, "work / t.py", 20.0, over, |ui| _ = ui.button("Run"));
        });
        let rule = shot
            .segments()
            .any(|(points, stroke)| points[0].y == points[1].y && stroke.color == t.line);
        assert_eq!(rule, over == band::Over::Code);
        assert!(shot.find("work / t.py").rect.right() < shot.find("Run").rect.left());
    }
}

#[test]
fn a_band_rows_path_is_cut_where_its_actions_start() {
    let screen = Screen::new(vec2(200.0, 100.0));
    let shot = screen.draw(Vec::new(), |ui| {
        let path = "work / a / long / way / down / to / the / file.py";
        band::band_row(ui, path, 20.0, band::Over::Code, |ui| _ = ui.button("Run Tests"));
    });
    let path = shot.text_starting("work / a");
    let run = shot.find("Run Tests").rect;
    let mut paths = shot.texts.iter().filter(|t| t.text == path.galley.text());
    assert!(paths.any(|t| t.clip.right() < run.left()));
}

#[test]
fn width_of_gives_the_width_of_a_row_of_controls_and_draws_nothing_that_shows() {
    let screen = Screen::new(WINDOW);
    let mut width = 0.0;
    let shot = screen.draw(Vec::new(), |ui| {
        width = band::measure(ui, "measured", |ui| {
            _ = ui.button("One");
            _ = ui.button("Two");
        });
    });
    assert!(width > 0.0 && !shot.has("One") && !shot.has("Two"), "{width}");
}

#[test]
fn what_follows_a_tab_band_and_its_row_starts_at_their_foot() {
    let screen = Screen::new(WINDOW);
    let t = Theme::dark();
    let mut tops = Vec::new();
    screen.draw(Vec::new(), |ui| {
        ui.spacing_mut().item_spacing.y = t.gap;
        plain_band(ui, &mut 0, &labeled_tabs(&["a.py"]), band::Over::Code);
        tops.push(ui.cursor().top());
        band::band_row(ui, "work / a.py", 20.0, band::Over::Code, |_| {});
        tops.push(ui.cursor().top());
    });
    assert_eq!(tops, [t.page_header(), t.page_header() * 2.0]);
}

#[test]
fn a_long_rest_on_a_tab_shows_its_path_on_one_line_and_a_rest_on_its_close_glyph_does_not() {
    let screen = Screen::new(WINDOW);
    let path = "~/Developer/org/tools/editor/crates/editor/src/window/main.rs";
    let tabs = [band::Tab { label: "main.rs", path, ..band::Tab::default() }];
    let mut selected = 0;
    let mut draw = |events: Vec<Event>| {
        screen.draw(events, |ui| {
            plain_band(ui, &mut selected, &tabs, band::Over::Code);
        })
    };
    let shot = draw(Vec::new());
    assert_eq!(shot.count(path), 0, "the path showed before a rest: {shot:?}");
    let label = shot.find("main.rs").rect.center();
    draw(vec![Event::PointerMoved(label)]);
    let rested = dwell(&mut draw);
    assert_eq!(rested.count(path), 1, "the path did not show after a rest: {rested:?}");
    let (line, label) = (rested.find(path).rect.height(), rested.find("main.rs").rect.height());
    assert!(line < label * 1.5, "the path wrapped to {line} points high: {rested:?}");
    let close = (rested.texts.iter()).find(|p| p.text == icon::X).expect("the close glyph");
    draw(vec![Event::PointerMoved(close.rect.center())]);
    let on_close = dwell(&mut draw);
    assert_eq!(on_close.count(path), 0, "the path showed on the close glyph: {on_close:?}");
    assert_eq!(on_close.count("Close Tab"), 1, "the close glyph lost its note: {on_close:?}");
}

#[test]
fn a_cut_tab_label_stops_before_its_close_key_and_notes_its_whole_label_under_the_pointer() {
    let title = "Terminal scrolling catches up with long output in a narrow window";
    let screen = Screen::new(vec2(480.0, 200.0));
    let tabs = [band::Tab { label: title, glyph: Some("◐"), ..band::Tab::default() }];
    let draw = |events| {
        screen.draw(events, |ui| {
            _ = plain_band(ui, &mut 0, &tabs, band::Over::Page);
        })
    };
    let rest = draw(Vec::new());
    assert_eq!(rest.count(title), 1, "{rest:?}");
    draw(vec![Event::PointerMoved(rest.find(title).rect.left_center() + vec2(8.0, 0.0))]);
    let hovered = dwell(&draw);
    let close = hovered.find(icon::X).rect;
    let labels: Vec<_> = hovered.texts.iter().filter(|t| t.text == title).collect();
    assert_eq!(labels.len(), 2, "the label and its note");
    let tab_label = labels.iter().min_by(|a, b| a.clip.top().total_cmp(&b.clip.top()));
    let tab_label = tab_label.expect("the tab's label");
    assert!(tab_label.clip.right() < close.left(), "the label ran over the close key");
}

#[test]
fn a_scrolled_tab_strip_comes_back_to_its_start_once_its_tabs_close() {
    let screen = Screen::new(vec2(480.0, 200.0));
    let names: Vec<String> = (0..12).map(|k| format!("file_{k}.rs")).collect();
    let tabs: Vec<_> =
        names.iter().map(|n| band::Tab { label: n, ..band::Tab::default() }).collect();
    let open = Cell::new(tabs.len());
    let draw = |events| {
        screen.draw(events, |ui| {
            let shown = &tabs[..open.get()];
            _ = plain_band(ui, &mut 0, shown, band::Over::Page);
        })
    };
    let rest = draw(Vec::new());
    draw(vec![Event::PointerMoved(rest.find("file_0.rs").rect.center())]);
    for _ in 0..20 {
        draw(vec![wheel_by(vec2(-400.0, 0.0))]);
    }
    assert!(draw(Vec::new()).find("file_0.rs").rect.left() < 0.0, "the strip did not scroll");
    open.set(1);
    draw(Vec::new());
    let first = draw(Vec::new()).find("file_0.rs").rect;
    assert_eq!(first.left(), rest.find("file_0.rs").rect.left(), "the lone tab stayed scrolled");
}

#[test]
fn the_shown_tab_scrolls_back_into_sight_when_actions_appear_and_narrow_the_strip() {
    let screen = Screen::new(vec2(480.0, 200.0));
    let names: Vec<String> = (0..12).map(|k| format!("file_{k}.rs")).collect();
    let tabs: Vec<_> =
        names.iter().map(|n| band::Tab { label: n, ..band::Tab::default() }).collect();
    let actions_width = Cell::new(0.0);
    let draw = || {
        screen.draw(Vec::new(), |ui| {
            let actions = |ui: &mut Ui| _ = ui.allocate_space(vec2(actions_width.get(), 10.0));
            _ = band::tabs_with_leading(ui, &mut 11, &tabs, band::Over::Page, |_| {}, actions);
        })
    };
    for _ in 0..4 {
        draw();
    }
    assert!(draw().find("file_11.rs").rect.right() <= 480.0, "the last tab is not in sight");
    actions_width.set(200.0);
    for _ in 0..4 {
        draw();
    }
    let label = draw().find("file_11.rs").rect;
    assert!(label.right() <= 280.0, "the actions cover the shown tab at {label:?}");
}

#[test]
fn the_shown_tab_of_a_full_band_without_controls_reaches_its_end_as_its_title_grows() {
    let screen = Screen::new(vec2(480.0, 200.0));
    let t = Theme::dark();
    let names: Vec<String> = (0..12).map(|k| format!("file_{k}.rs")).collect();
    let draw = |title: &str| {
        let mut labels: Vec<&str> = names.iter().map(String::as_str).collect();
        labels.push(title);
        let tabs = labeled_tabs(&labels);
        let frame = || {
            screen.draw(Vec::new(), |ui| {
                let over = band::Over::Code;
                _ = plain_band(ui, &mut 12, &tabs, over);
            })
        };
        (0..8).for_each(|_| _ = frame());
        frame()
    };
    for title in ["sh", "Terminal"] {
        let shot = draw(title);
        let stripe = shot.shapes.iter().find_map(|s| match &s.shape {
            Shape::Rect(r) if r.rect.height() == 2.0 => Some((r.rect, s.clip_rect)),
            _ => None,
        });
        let (stripe, clip) = stripe.expect("the shown tab's stripe");
        assert!((stripe.right() - 480.0).abs() < 1.0, "{title} ends at {stripe:?}");
        assert!(clip.right() >= stripe.right() - 0.5, "{title} is cut at {clip:?}");
        let close = shot.find(icon::X).rect;
        assert!(close.right() <= 480.0 - t.gap * 0.5, "{title}'s close glyph is at {close:?}");
    }
}

#[test]
fn an_overflowing_strip_counts_its_hidden_tabs_at_each_end_and_their_menu_shows_one() {
    let screen = Screen::new(WINDOW);
    let names: Vec<String> = (0..40).map(|i| format!("module_{i:02}.py")).collect();
    let tabs = labeled_tabs(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let mut selected = tabs.len() - 1;
    let mut draw = |events: Vec<Event>| {
        let shot = screen.draw(events, |ui| {
            _ = plain_band(ui, &mut selected, &tabs, band::Over::Page);
        });
        (shot, selected)
    };
    // The keys take their room a frame after the strip overflows, and the shown tab scrolls in after that.
    for _ in 0..4 {
        draw(Vec::new());
    }
    let (shot, _) = draw(Vec::new());
    let carets = |shot: &Screenshot, glyph: &str| -> Vec<Pos2> {
        shot.texts.iter().filter(|p| p.text == glyph).map(|p| p.rect.center()).collect()
    };
    assert!(carets(&shot, icon::CARET_RIGHT).is_empty(), "the last tab shows, so no key after it");
    let [before] = carets(&shot, icon::CARET_LEFT)[..] else { panic!("one key before: {shot:?}") };
    let count: usize = (shot.texts.iter())
        .filter(|p| (p.rect.center().y - before.y).abs() < 2.0 && p.rect.left() > before.x)
        .find_map(|p| p.text.parse().ok())
        .expect("the count beside the caret");
    assert!(count > 0 && count < names.len(), "{count} hidden");

    draw(testing::click(before));
    let (menu, _) = draw(Vec::new());
    let rows = menu.texts.iter().filter(|p| p.text == "module_00.py");
    let first = rows.map(|p| p.rect.center()).max_by(|a, b| a.y.total_cmp(&b.y)).expect("a row");
    assert!(first.y > before.y + 10.0, "the first tab's row in a menu under the key");
    draw(testing::click(first));
    for _ in 0..4 {
        draw(Vec::new());
    }
    let (shot, picked) = draw(Vec::new());
    assert_eq!(picked, 0, "the tab picked from the menu shows");
    assert_eq!(carets(&shot, icon::CARET_RIGHT).len(), 1, "a key after the strip: {shot:?}");
    assert!(carets(&shot, icon::CARET_LEFT).is_empty(), "the first tab shows, so no key before it");
}

#[test]
fn a_hidden_terminals_menu_row_shows_its_glyph_its_row_title_and_its_folder() {
    let screen = Screen::new(WINDOW);
    let names: Vec<String> = (0..40).map(|i| format!("module_{i:02}.py")).collect();
    let mut tabs = labeled_tabs(&names.iter().map(String::as_str).collect::<Vec<_>>());
    tabs[0] = band::Tab {
        label: "editor",
        glyph: Some(icon::CHECK_CIRCLE),
        mark: Some(band::TerminalMark::Passed),
        terminal: true,
        row_title: "make install",
        folder: "tools",
        ..band::Tab::default()
    };
    let mut selected = tabs.len() - 1;
    let mut draw = |events: Vec<Event>| {
        screen.draw(events, |ui| {
            _ = plain_band(ui, &mut selected, &tabs, band::Over::Page);
        })
    };
    for _ in 0..4 {
        draw(Vec::new());
    }
    let rest = draw(Vec::new());
    draw(rest.click(icon::CARET_LEFT));
    draw(Vec::new());
    let menu = draw(Vec::new());
    let (title, folder) = (menu.find("make install").rect, menu.find("tools").rect);
    let level = |p: &&crate::testing::Text| (p.rect.center().y - title.center().y).abs() < 4.0;
    let mut glyphs = menu.texts.iter().filter(|p| p.text == icon::CHECK_CIRCLE).filter(level);
    assert!(glyphs.any(|p| p.rect.right() <= title.left()), "{menu:?}");
    assert!(folder.left() > title.right() && (folder.center().y - title.center().y).abs() < 1.0);
}

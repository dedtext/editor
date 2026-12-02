use std::cell::Cell;

use egui::epaint::Shape;
use egui::{Color32, Event, Id, Pos2, Rect, Response, Sense, Ui, pos2, vec2};

use crate::fixtures::{WINDOW, dwell};
use crate::testing::{Screen, Screenshot, wheel};
use crate::*;

#[test]
fn notes_wait_for_a_rest_and_restart_when_the_target_changes_or_disappears() {
    let screen = Screen::new(WINDOW);
    let draw = |time, target, present: bool| {
        screen.draw_at(time, vec![Event::PointerMoved(pos2(400.0, 20.0))], |ui| {
            let rect = Rect::from_min_size(pos2(8.0, 8.0), vec2(420.0, 22.0));
            let response = ui.allocate_rect(rect, Sense::hover());
            if !present {
                return;
            }
            let under = response.rect.translate(vec2(0.0, target));
            note(Response { rect: under, ..response }, "Reference details");
        })
    };
    let visible = |shot: Screenshot| shot.has("Reference details");
    let rest = popover::NOTE_REST;
    draw(-0.010, 0.0, true);
    draw(0.0, 0.0, true);
    assert!(!visible(draw(rest - 0.001, 0.0, true)), "the note appeared before its rest");
    draw(rest, 0.0, true);
    assert!(visible(draw(rest + 0.001, 0.0, true)), "the note did not appear after its rest");
    let moved = rest + 0.050;
    assert!(!visible(draw(moved, 40.0, true)), "a new target reused the previous hover");
    assert!(!visible(draw(moved + rest - 0.001, 40.0, true)), "the new target appeared early");
    draw(moved + rest + 0.001, 40.0, true);
    assert!(visible(draw(moved + rest + 0.002, 40.0, true)), "the new target did not appear");
    let gone = moved + rest + 0.050;
    draw(gone, 40.0, false);
    let back = gone + 0.100;
    assert!(!visible(draw(back, 40.0, true)), "a returning target reused a cancelled hover");
    assert!(!visible(draw(back + rest - 0.001, 40.0, true)), "a returning target appeared early");
    draw(back + rest + 0.001, 40.0, true);
    assert!(visible(draw(back + rest + 0.002, 40.0, true)), "the returning target did not appear");
}

#[test]
fn moving_between_rows_replaces_the_note_in_both_directions() {
    let screen = Screen::new(WINDOW);
    let labels = ["First instrument", "Second instrument", "Third instrument"];
    let controls = Cell::new([Rect::NOTHING; 3]);
    let draw = |events| {
        screen.draw(events, |ui| {
            let mut rects = [Rect::NOTHING; 3];
            for (at, label) in labels.iter().enumerate() {
                let rect =
                    Rect::from_min_size(pos2(8.0, 40.0 + at as f32 * 22.0), vec2(420.0, 22.0));
                let response = ui.allocate_rect(rect, Sense::click());
                rects[at] = response.rect;
                note(response, label);
            }
            controls.set(rects);
        })
    };
    draw(Vec::new());
    for at in [0, 1, 2, 1, 0] {
        let point = pos2(400.0, controls.get()[at].center().y);
        draw(vec![Event::PointerMoved(point)]);
        let shot = dwell(draw);
        let notes: Vec<_> = shot.texts().into_iter().filter(|text| labels.contains(text)).collect();
        assert_eq!(notes, [labels[at]], "the note must follow the row under the pointer");
    }
}

/// Asserts that the popover of `show` stays open as the pointer enters it.
///
/// The control lies once near the top of the window and once near its bottom, and senses the pointer by `sense`.
/// `show` draws `text` in the `kind` of popover whose id is the control's with `suffix`, which closes once the
/// pointer leaves it.
fn assert_stays_open(
    (kind, text, suffix): (&str, &str, &str),
    sense: Sense,
    show: impl Fn(&mut Ui, Response, Id),
) {
    for y in [40.0, WINDOW.y - 30.0] {
        let screen = Screen::new(WINDOW);
        let id = Cell::new(Id::NULL);
        let control = Rect::from_min_size(pos2(8.0, y), vec2(420.0, 22.0));
        let draw = |events| {
            screen.draw(events, |ui| {
                let response = ui.allocate_rect(control, sense);
                id.set(response.id.with(suffix));
                show(ui, response, id.get());
            })
        };
        draw(Vec::new());
        draw(vec![Event::PointerMoved(control.center())]);
        dwell(draw);
        let panel = egui::AreaState::load(&screen.ctx, id.get())
            .unwrap_or_else(|| panic!("the {kind}"))
            .rect();
        let gap_y = if panel.top() >= control.bottom() {
            (control.bottom() + panel.top()) * 0.5
        } else {
            (panel.bottom() + control.top()) * 0.5
        };
        let crossing = draw(vec![Event::PointerMoved(pos2(panel.center().x, gap_y))]);
        assert!(crossing.has(text), "the {kind} closed in the gap");
        let entered = draw(vec![Event::PointerMoved(panel.center())]);
        assert!(entered.has(text), "the {kind} closed on entering");
        let away = draw(vec![Event::PointerMoved(pos2(900.0, 400.0))]);
        assert!(!away.has(text), "the {kind} stayed after leaving");
    }
}

#[test]
fn a_note_stays_open_across_the_gap_above_or_below_its_control() {
    let words = ("note", "Instrument details", "popover");
    assert_stays_open(words, Sense::click(), |_, response, _| {
        _ = note(response, "Instrument details")
    });
}

// A tooltip lets the pointer through, and still stays under it as a note does.
#[test]
fn a_diagnostic_stays_open_across_the_gap_and_on_entering_it() {
    let words = ("diagnostic", "Strik is not defined", "wrong");
    assert_stays_open(words, Sense::hover(), |ui, response, id| {
        crate::popover::show(ui.ctx(), id, &response, response.rect, |ui| {
            crate::popover::alert(ui, theme(ui).danger, "Strik is not defined", None);
        });
    });
}

// A tooltip takes the pointer so that its words may be dragged over and copied as any other text.
#[test]
fn a_tooltip_s_words_are_selected_and_copied_in_place() {
    let screen = Screen::new(WINDOW);
    let control = Rect::from_min_size(pos2(200.0, 200.0), vec2(200.0, 22.0));
    let id = Cell::new(Id::NULL);
    let add = |ui: &mut Ui| {
        let response = ui.allocate_rect(control, Sense::hover());
        id.set(response.id.with("wrong"));
        crate::popover::show(ui.ctx(), id.get(), &response, control, |ui| {
            crate::popover::alert(ui, theme(ui).danger, "Strik is not defined", None);
        });
    };
    let draw = |events| screen.draw(events, add);
    draw(Vec::new());
    draw(vec![Event::PointerMoved(control.center())]);
    let shot = dwell(draw);
    let title = shot.find("Strik is not defined").rect;
    let (from, to) =
        (pos2(title.left() + 2.0, title.center().y), pos2(title.right() - 2.0, title.center().y));
    for events in [
        vec![Event::PointerMoved(from)],
        vec![testing::button(from, true)],
        vec![Event::PointerMoved(to)],
        vec![testing::button(to, false)],
    ] {
        draw(events);
    }
    let output = screen.output(vec![Event::Copy], add);
    let copied = (output.commands.iter()).find_map(|command| match command {
        egui::OutputCommand::CopyText(text) => Some(text.as_str()),
        _ => None,
    });
    assert_eq!(copied, Some("Strik is not defined"));
}

#[test]
fn a_long_note_fits_the_window_and_can_be_scrolled_under_the_pointer() {
    for size in [WINDOW, vec2(360.0, 280.0)] {
        let screen = Screen::new(size);
        let text = "library/shape.py:10:24: a parameter needs an annotation\n".repeat(80);
        let (id, control) = (Cell::new(Id::NULL), Cell::new(Rect::NOTHING));
        let draw = |events| {
            screen.draw(events, |ui| {
                let rect = Rect::from_min_size(pos2(8.0, size.y - 30.0), vec2(120.0, 22.0));
                let response = ui.allocate_rect(rect, Sense::hover());
                id.set(response.id.with("popover"));
                control.set(response.rect);
                note(response, &text);
            })
        };
        draw(Vec::new());
        let at = control.get().center();
        draw(vec![Event::PointerMoved(at)]);
        let before = dwell(draw);
        let popup = egui::AreaState::load(&screen.ctx, id.get()).expect("the note").rect();
        let window = Rect::from_min_size(Pos2::ZERO, size);
        assert!(window.contains_rect(popup), "{popup:?} in {size:?}");
        assert!(popup.height() <= size.y * 0.5 + Theme::dark().gap * 4.0, "{popup:?}");
        let noted = |shot: &Screenshot| {
            shot.shapes.iter().find_map(|clipped| match &clipped.shape {
                Shape::Text(t) if t.galley.text() == text && t.galley.rows.len() > 1 => {
                    Some((t.pos.y, clipped.clip_rect))
                }
                _ => None,
            })
        };
        let (before_y, clip) = noted(&before).expect("the note before entering");
        let entered = draw(vec![Event::PointerMoved(clip.intersect(popup).center())]);
        assert!(noted(&entered).is_some(), "the note closed on entering {clip:?}, popup {popup:?}");
        draw(vec![wheel(-1000.0)]);
        let after = draw(Vec::new());
        let after_y = noted(&after).expect("the note after scrolling").0;
        assert!(after_y < before_y, "scrolling moved no text");
    }
}

#[test]
fn a_note_with_nothing_to_say_shows_no_popover() {
    let screen = Screen::new(WINDOW);
    let id = Cell::new(Id::NULL);
    let rect = Rect::from_min_size(pos2(8.0, 8.0), vec2(120.0, 22.0));
    for _ in 0..3 {
        screen.draw(vec![Event::PointerMoved(rect.center())], |ui| {
            let response = ui.allocate_rect(rect, Sense::hover());
            id.set(response.id.with("popover"));
            note(response, " ");
        });
    }
    assert!(egui::AreaState::load(&screen.ctx, id.get()).is_none(), "a popover was shown");
}

// A token renamed in `themes/` or only in `Theme::build` would otherwise draw in egui's placeholder green.
#[test]
fn every_color_of_both_themes_is_read_from_theme_json() {
    for theme in [Theme::dark(), Theme::light()] {
        let placeholder = format!("{:?}", Color32::PLACEHOLDER);
        assert!(!format!("{theme:?}").contains(&placeholder), "{theme:?}");
    }
}

#[test]
fn the_notes_and_cards_of_the_page_stay_down_while_a_palette_covers_it() {
    let screen = Screen::new(WINDOW);
    let control = Rect::from_min_size(pos2(8.0, WINDOW.y - 30.0), vec2(420.0, 22.0));
    let why = crate::code::Explanation::from("Strik is not defined");
    let draw = |events, open: bool| {
        screen.draw(events, |ui| {
            let response = ui.allocate_rect(control, Sense::hover());
            let card = crate::card::Card {
                findings: vec![(theme(ui).danger, &why)],
                ..Default::default()
            };
            crate::popover::card(
                ui.ctx(),
                response.id.with("card"),
                &response,
                (control, &[]),
                &card,
                false,
            );
            note(response, "Instrument details");
            let (mut open, mut query) = (open, String::new());
            input::palette(ui, &mut open, &mut query, ("Search", &[]), |_| (Vec::new(), None));
        })
    };
    let shown =
        |shot: &Screenshot| shot.has("Strik is not defined") || shot.has("Instrument details");
    draw(Vec::new(), true);
    draw(vec![Event::PointerMoved(control.center())], true);
    let mut covered = Vec::new();
    dwell(|events| covered.push(draw(events, true)));
    assert!(!covered.iter().any(shown), "a popover showed over the palette");
    draw(Vec::new(), false);
    let mut bare = Vec::new();
    dwell(|events| bare.push(draw(events, false)));
    assert!(bare.last().is_some_and(shown), "nothing showed once the palette closed");
}

#[test]
fn a_controls_note_stays_down_while_a_menu_is_open_and_the_menus_own_notes_still_show() {
    let screen = Screen::new(WINDOW);
    let control = Rect::from_min_size(pos2(8.0, 8.0), vec2(120.0, 22.0));
    let menu = Rect::from_min_size(pos2(300.0, 8.0), vec2(22.0, 22.0));
    let swatch = Cell::new(Rect::NOTHING);
    let draw = |events, open: bool| {
        screen.draw(events, |ui| {
            note(ui.allocate_rect(control, Sense::hover()), "Zoom Out");
            let mut open = open;
            let id = ui.scope_id().with("menu");
            sketch::popover(ui, id, menu, &mut open, |ui| {
                let response = ui.allocate_response(vec2(22.0, 22.0), Sense::hover());
                swatch.set(response.rect);
                note(response, "Yellow");
                false
            });
        })
    };
    draw(Vec::new(), true);
    draw(vec![Event::PointerMoved(control.center())], true);
    let mut covered = Vec::new();
    dwell(|events| covered.push(draw(events, true)));
    assert!(!covered.iter().any(|shot| shot.has("Zoom Out")), "a note showed over the menu");
    draw(vec![Event::PointerMoved(swatch.get().center())], true);
    let mut inside = Vec::new();
    dwell(|events| inside.push(draw(events, true)));
    assert!(inside.last().is_some_and(|shot| shot.has("Yellow")), "the menu's note did not show");
    draw(vec![Event::PointerMoved(control.center())], false);
    let mut bare = Vec::new();
    dwell(|events| bare.push(draw(events, false)));
    assert!(bare.last().is_some_and(|shot| shot.has("Zoom Out")), "the note stayed down after");
}

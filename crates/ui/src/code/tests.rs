use std::collections::HashSet;

use egui::epaint::{ColorMode, Shape};
use egui::{
    Color32, Event, Id, Key, Modifiers, PointerButton, Pos2, Rect, ThemePreference, Ui, pos2, vec2,
};

use super::*;
use crate::fixtures::{
    WINDOW, draw_pane, draw_sized, drawn_theme, dwell, palette_under, pane, plain_words,
};
use crate::table::narrow;
use crate::testing::{Screen, Screenshot, key as chord, press, wheel, wheel_by};
use crate::{testing, *};

/// The fences that name the languages that the tests fence.
const FENCES: Fences = Fences(|word| match word {
    "py" | "python" => Some(Lang::Python),
    "rust" => Some(Lang::Rust),
    "mermaid" => Some(Lang::Mermaid),
    _ => None,
});

/// Puts the test fences in the context of `ui`.
fn fenced(ui: &Ui) {
    install_fences(ui.ctx(), FENCES);
}

#[test]
fn an_empty_file_numbers_and_bands_its_first_line_at_the_top_of_the_editor() {
    let shot = Editing::on(pane(), "", (0, 0)).frame(Vec::new());
    let t = Theme::dark();
    let band = shot.rects().find(|r| r.fill == t.current_line()).expect("the caret line's band");
    let number = shot.find("1");
    assert!(band.rect.height() > 0.0, "the band of the first line is {:?}", band.rect);
    assert!(number.rect.min.y >= 0.0, "the number is above the editor at {number:?}");
}

#[test]
fn an_empty_match_on_an_empty_line_draws() {
    let mut editing = Editing::on(pane(), "a\n\nb\n", (0, 0));
    editing.editor.found = Some(std::iter::once(2..2).collect());
    assert!(editing.frame(Vec::new()).has("b"));
}

#[test]
fn a_text_that_becomes_shorter_than_the_char_of_its_last_right_click_draws() {
    let mut editing = Editing::new("first second third", (0, 0));
    let line = editing.frame(Vec::new()).find("first second third").rect;
    let at = pos2(line.right() - 4.0, line.center().y);
    editing.frame(vec![Event::PointerMoved(at)]);
    editing.frame(testing::right_click(at));
    editing.text = "a".into();
    assert!(editing.frame(Vec::new()).has("a"));
}

#[test]
fn a_gutter_action_has_the_key_cursor_and_no_tooltip() {
    let mut editing = Editing::on(pane(), "def main():\n    pass\n", (0, 0));
    editing.editor.keys = vec![LineKey::new(0, "Build…")];
    let at = editing.frame(Vec::new()).find(crate::icon::PLAY).rect.center();
    for _ in 0..2 {
        let output = editing.output(vec![Event::PointerMoved(at)]);
        assert_eq!(output.cursor_icon, crate::theme::key_cursor());
    }
    assert!(!editing.frame(vec![Event::PointerMoved(at)]).has("Build…"));
}

#[test]
fn a_gutter_key_shows_what_its_action_came_to_and_its_glyph_under_the_pointer() {
    use crate::icon::{CHECK_CIRCLE, PLAY, WARNING_CIRCLE, X_CIRCLE};
    let mut editing = Editing::on(pane(), "def a():\n    pass\n", (0, 0));
    let mut glyphs = |key: LineKey, events| {
        editing.editor.keys = vec![key];
        let icons = [PLAY, CHECK_CIRCLE, X_CIRCLE, WARNING_CIRCLE];
        let shot = editing.frame(events);
        let drawn = shot.texts.into_iter().filter(|p| icons.contains(&p.text.as_str()));
        drawn.map(|p| (p.text, p.color, p.rect.center())).collect::<Vec<_>>()
    };
    let keyed = |state, faded| LineKey { faded, state, ..LineKey::new(0, "Run Test") };
    let t = Theme::dark();
    for (key, glyph, color) in [
        (keyed(RunState::Ready, false), PLAY, t.muted),
        (keyed(RunState::Passed, false), CHECK_CIRCLE, t.success),
        (keyed(RunState::Failed, false), X_CIRCLE, t.danger),
        (keyed(RunState::Failed, true), X_CIRCLE, t.subtle),
        (keyed(RunState::Stopped, false), PLAY, t.muted),
        (keyed(RunState::Changed, false), WARNING_CIRCLE, t.warn),
        (keyed(RunState::Changed, true), WARNING_CIRCLE, t.subtle),
    ] {
        let drawn: Vec<_> = glyphs(key, Vec::new()).into_iter().map(|(g, c, _)| (g, c)).collect();
        assert_eq!(drawn, [(glyph.to_string(), color)]);
    }
    let at = glyphs(keyed(RunState::Failed, false), Vec::new())[0].2;
    for _ in 0..2 {
        glyphs(keyed(RunState::Failed, false), vec![Event::PointerMoved(at)]);
    }
    let hovered = glyphs(keyed(RunState::Failed, false), vec![Event::PointerMoved(at)]);
    let hovered: Vec<_> = hovered.iter().map(|(g, c, _)| (g.as_str(), *c)).collect();
    assert_eq!(hovered, [(PLAY, t.accent)]);
    let mut editing = Editing::on(pane(), "def a():\n    pass\n", (0, 0));
    editing.editor.keys = vec![keyed(RunState::Running, false)];
    let shot = editing.frame(Vec::new());
    let accent = egui::epaint::ColorMode::Solid(t.accent);
    assert!(
        shot.paths().any(|path| path.stroke.color == accent),
        "a running key spins an accent ring"
    );
}

/// Returns an editor of `x = strik` whose `strik` is an error for `why`.
///
/// It also returns the frame after the popover shows and the rect of the line of text.
fn hovering(why: Explanation) -> (Editing, Screenshot, Rect) {
    let mut editing = Editing::on(pane(), "x = strik\n", (0, 0));
    editing.editor.regions = vec![(4..9, Meaning::Error(why))].into();
    let first = editing.frame(Vec::new());
    let line = first.texts.iter().find(|p| p.text.contains("strik")).expect("the text").rect;
    let at = pos2(line.left() + line.width() * 0.75, line.center().y);
    editing.frame(vec![Event::PointerMoved(at)]);
    let shot = dwell(|events| editing.frame(events));
    (editing, shot, line)
}

#[test]
fn a_diagnostic_sits_flush_under_its_text_and_a_click_on_a_related_place_opens_it() {
    let place = |label: &str, line| Some((label.to_string(), "src/a.py".to_string(), (line, 2)));
    let defined = "`strik` is defined here".into();
    let related = vec![
        Related { message: defined, replacements: Vec::new(), at: place("src/a.py:4", 3) },
        Related { message: "on this line".into(), replacements: Vec::new(), at: None },
    ];
    let why = Explanation {
        headline: "`strik` is not defined".into(),
        related,
        ..Explanation::default()
    };
    let (mut editing, shot, line) = hovering(why);
    let headline = shot.find("`strik` is not defined").rect;
    assert!(shot.has("on this line") && shot.has("`strik` is defined here · "), "{shot:?}");
    // The card lies flush under the line, its headline a section's padding down.
    assert!(headline.top() - line.bottom() < 12.0, "{headline:?} under {line:?}");
    let link = shot.find("src/a.py:4").rect.center();
    let opened = testing::click_frames(link).map(|events| {
        editing.frame(events);
        editing.coded().open.clone()
    });
    assert_eq!(opened.into_iter().flatten().next(), Some(("src/a.py".to_string(), (3, 2))));
}

#[test]
fn a_diagnostics_first_line_is_its_headline_and_the_lines_after_explain_it_in_plain_text() {
    let headline =
        "mismatched types\nexpected `&usize`, found `usize`\n  because of an earlier use";
    let (_, shot, _) = hovering(Explanation::from(headline));
    let t = Theme::dark();
    let family = |text| shot.text_shape(text).galley.job.sections[0].format.font_id.family.clone();
    let first = (family("mismatched types"), shot.find("mismatched types").color);
    assert_eq!(first, (egui::FontFamily::Proportional, t.danger));
    let explained = shot.find("expected `&usize`, found `usize`");
    assert_eq!(
        (family("expected `&usize`, found `usize`"), explained.color),
        (egui::FontFamily::Proportional, t.muted)
    );
    let earlier = shot.find("because of an earlier use");
    assert!(earlier.rect.left() > explained.rect.left(), "an indented line is set in");
}

#[test]
fn a_web_address_in_a_diagnostic_reads_as_its_site_and_opens_in_the_browser() {
    let address = "https://doc.rust-lang.org/reference/items.html";
    let headline = format!("expected item, found keyword `let`\nfor a full list, see <{address}>.");
    let (mut editing, shot, _) = hovering(Explanation::from(headline));
    let site = shot.has("doc.rust-lang.org") && shot.has(".");
    assert!(shot.has("for a full list, see ") && site, "{shot:?}");
    assert!(!shot.texts.iter().any(|p| p.text.contains("https://")), "{shot:?}");
    let [moved, pressed, released] =
        testing::click_frames(shot.find("doc.rust-lang.org").rect.center());
    editing.frame(moved);
    editing.frame(pressed);
    let opened = editing.output(released).commands.into_iter().any(
        |command| matches!(command, egui::OutputCommand::OpenUrl(open) if open.url == address),
    );
    assert!(opened, "the address was not opened");
}

#[test]
fn a_suggestion_shows_its_code_under_it_and_a_long_place_wraps_inside_the_popover() {
    // The path is longer than the popover is wide, as a toolchain's path in a home folder can be.
    let path = "/home/someone/.rustup/toolchains/1.100.0-aarch64-apple-darwin/lib/rustlib/src/rust/library/core/src/cmp.rs";
    let related = |message: &str, replacements: Vec<String>, at| Related {
        message: message.into(),
        replacements,
        at,
    };
    let related = vec![
        related("consider borrowing here", vec!["&".into()], None),
        related(
            "you might have meant to call the other method",
            vec!["<_ as Iterator>::cmp::<_>(".into(), String::new()],
            None,
        ),
        related(
            "method defined here",
            vec![],
            Some((format!("{path}:1063"), path.into(), (1062, 4))),
        ),
    ];
    let (_, shot, _) = hovering(Explanation {
        headline: "mismatched types".into(),
        related,
        ..Explanation::default()
    });
    let codes = shot.has("→ `&`") && shot.has("→ `<_ as Iterator>::cmp::<_>(` … remove");
    assert!(codes, "{shot:?}");
    let borrowing = shot.find("consider borrowing here").rect;
    let set_in = shot.find("→ `&`").rect.left() > borrowing.left();
    assert!(set_in, "the code is set in under its suggestion");
    let label = shot.find(&format!("{path}:1063")).rect;
    let headline = shot.find("mismatched types").rect;
    let frames = shot.rects().map(|r| r.rect).filter(|r| r.contains_rect(headline));
    let frame = frames.min_by(|a, b| a.area().total_cmp(&b.area())).expect("the popover's frame");
    assert!(frame.contains_rect(label), "the place at {label:?} ran out of {frame:?}");
    // A popover is 28 rows wide inside its margins.
    let t = Theme::dark();
    assert!(frame.width() <= t.row * 28.0 + t.gap * 2.0 + 1.0, "the place widened it to {frame:?}");
}

#[test]
fn a_reference_line_is_muted_and_its_link_is_not_underlined_at_rest() {
    let why = Explanation::from(
        "expected item, found keyword `let`\nfor a full list, see <https://doc.rust-lang.org/items.html>",
    );
    let (_, shot, _) = hovering(why);
    let t = Theme::dark();
    assert_eq!(shot.find("for a full list, see ").color, t.muted);
    let link = shot.find("doc.rust-lang.org").rect;
    let underlined = shot.segments().any(|(points, stroke)| {
        stroke.color == t.muted
            && (points[0].y - link.bottom()).abs() < 1.0
            && points[0].x <= link.left() + 1.0
    });
    assert!(!underlined, "the link is underlined at rest");
}

#[test]
fn the_backticks_of_a_headline_are_subtle() {
    let (_, shot, _) =
        hovering("expected item, found keyword `let`\nfor a full list, see the docs".into());
    let t = Theme::dark();
    let headline = shot.text_shape("expected item, found keyword `let`");
    let tones: Vec<_> =
        testing::sections(&headline.galley.job).map(|(run, f)| (run, f.color)).collect();
    assert_eq!(tones[1..], [("`", t.subtle), ("let", t.danger), ("`", t.subtle)], "{tones:?}");
}

#[test]
fn a_suggestion_that_names_its_code_shows_no_code_under_it_and_lines_up_with_the_headline() {
    let suggestion = |message: &str, code: &str| Related {
        message: message.into(),
        replacements: vec![code.into()],
        at: None,
    };
    let related = vec![
        suggestion("consider using `static` or `const` instead of `let`", "static"),
        suggestion("consider borrowing here", "&"),
    ];
    let (_, shot, _) = hovering(Explanation {
        headline: "expected item".into(),
        related,
        ..Explanation::default()
    });
    assert!(!shot.has("→ `static`") && shot.has("→ `&`"), "{shot:?}");
    let (headline, note) =
        (shot.find("expected item").rect, shot.find("consider borrowing here").rect);
    assert_eq!(note.left(), headline.left(), "a related place is set in from the headline");
}

// A diagnostic lets the pointer through, and still stays under it while the pointer moves from its text onto it.
#[test]
fn a_diagnostic_stays_open_across_the_gap_and_on_entering_its_popover() {
    let mut editing = Editing::on(pane(), "x = strik\n", (0, 0));
    editing.editor.regions = vec![(4..9, Meaning::Error("Strik is not defined".into()))].into();
    let shot = editing.frame(Vec::new());
    let drawn = shot.text_starting("x = strik");
    let at = |char| drawn.galley.pos_from_cursor(egui::text::CCursor::new(char));
    let word = at(4).union(at(9)).translate(drawn.pos.to_vec2());
    let shows = |editing: &mut Editing, at| {
        editing.frame(vec![Event::PointerMoved(at)]).has("Strik is not defined")
    };
    for _ in 0..2 {
        shows(&mut editing, word.center());
    }
    assert!(shows(&mut editing, word.center()), "the diagnostic did not show");
    let popup = egui::AreaState::load(&editing.screen.ctx, editing.id.with("card"))
        .expect("the diagnostic's card")
        .rect();
    let gap_y = if popup.top() >= word.bottom() {
        (word.bottom() + popup.top()) * 0.5
    } else {
        (popup.bottom() + word.top()) * 0.5
    };
    let crossing = shows(&mut editing, pos2(word.center().x, gap_y));
    assert!(crossing, "the diagnostic closed in the gap");
    assert!(shows(&mut editing, popup.center()), "the diagnostic closed on entering");
    assert!(!shows(&mut editing, pos2(900.0, 400.0)), "the diagnostic stayed after leaving");
}

/// Completions of the word at `start` with `labels`.
fn completions(start: usize, labels: &[&str]) -> Completions {
    let item = |label: &&str| Completion {
        label: label.to_string(),
        filter: label.to_string(),
        insert: label.to_string(),
        kind: Some(CompletionKind::Field),
        ..Completion::default()
    };
    Completions {
        start,
        items: Arc::new(labels.iter().map(item).collect()),
        ..Completions::default()
    }
}

/// Returns an editor of `x = np.ex` that completes `np.ex` on `screen`.
fn completing(screen: Screen, completions: Completions) -> Editing {
    let mut editing = Editing::on(screen, "x = np.ex\n", (9, 9));
    (editing.editor.completions, editing.focus) = (Some(completions), true);
    editing
}

#[test]
fn the_chosen_completion_is_banded_as_a_palettes_chosen_row_is() {
    let mut editing = completing(pane(), completions(7, &["exp", "expm1"]));
    // A second apart, so that the list has faded in by the last.
    let shot = (0..3).map(|second| editing.at(f64::from(second), vec![])).last().expect("drawn");
    let chosen = shot.find("exp").rect.center();
    let band = shot.rects().filter(|r| r.rect.contains(chosen)).map(|r| r.fill).last();
    assert_eq!(band, Some(editing.screen.ctx.global_style().visuals.selection.bg_fill));
}

#[test]
fn enter_types_the_completion_chosen_over_what_is_typed_of_its_word() {
    let mut editing = completing(pane(), completions(7, &["exp", "expm1", "log"]));
    for events in [vec![], vec![press(Key::ArrowDown)], vec![press(Key::Enter)]] {
        editing.frame(events);
    }
    assert_eq!((editing.text.as_str(), editing.selection), ("x = np.expm1\n", (12, 12)));
}

#[test]
fn shift_down_selects_past_an_open_list_and_closes_it() {
    let mut editing = Editing::on(pane(), "x = np.ex\ny = 1\n", (9, 9));
    (editing.editor.completions, editing.focus) = (Some(completions(7, &["exp", "expm1"])), true);
    editing.frame(vec![]);
    let shot = editing.frame(vec![chord(Key::ArrowDown, Modifiers::SHIFT)]);
    assert_eq!(editing.selection, (9, 15));
    assert!(!shot.has("expm1"), "the list stayed open over a selection");
}

#[test]
fn shift_enter_and_shift_tab_do_not_pick_the_chosen_completion() {
    for pressed in [Key::Enter, Key::Tab] {
        let mut editing = completing(pane(), completions(7, &["exp", "expm1"]));
        editing.frame(vec![]);
        editing.frame(vec![chord(pressed, Modifiers::SHIFT)]);
        assert!(!editing.text.contains("exp\n"), "{pressed:?} picked in {:?}", editing.text);
    }
}

#[test]
fn a_conflicts_lines_are_told_apart_by_side_and_a_marker_line_is_muted_and_never_squiggled() {
    let text = "a\n<<<<<<< ours\nb\n=======\nc\n>>>>>>> Workspace\nd";
    let (ours, theirs) = (Some(Side::Ours), Some(Side::Theirs));
    let [first, middle, last] = [Side::OursMarker, Side::Middle, Side::TheirsMarker].map(Some);
    assert_eq!(sides(text), [None, first, ours, middle, theirs, last, None]);
    // The check's error on the first marker, as a parser reports it.
    let editor = CodeEditor {
        lang: Some(Lang::Python),
        regions: vec![(2..9, Meaning::Error("invalid syntax".into()))].into(),
        ..Default::default()
    };
    let mut drawn = None;
    pane().draw(Vec::new(), |ui| {
        let job = colored(ui, ui.scope_id(), text, (&editor, &[]), (&[], None, None), &sides(text));
        drawn = Some((job, theme::theme(ui).muted));
    });
    let (job, muted) = drawn.expect("laid out");
    assert_eq!(testing::format_at(&job, 2).color, muted, "the marker's section");
    let marks = diagnostic_marks(&theme::Theme::dark(), text, &editor.regions, &sides(text));
    assert!(marks.iter().all(Option::is_none), "a marker line is never squiggled: {marks:?}");
}

#[test]
fn a_passed_status_has_its_keys_green_glyph_and_muted_words_and_a_faded_one_recedes() {
    let mut editing = Editing::on(pane(), "# %%\nx = 1\n", (0, 0));
    let t = Theme::dark();
    for (faded, tone) in [(false, t.success), (true, t.subtle)] {
        let status = Some((RunState::Passed, "[5] 12ms".to_string()));
        editing.editor.bands = vec![Band { lines: 0..2, current: false, status, faded }];
        let shot = editing.blocked(Vec::new(), &mut |ui, _| ui.add_space(10.0));
        assert_eq!(shot.find(" 12ms").color, t.muted);
        assert_eq!(shot.find(crate::icon::CHECK_CIRCLE).color, tone, "faded {faded}");
    }
}

#[test]
fn a_bands_block_moves_the_lines_below_by_its_height_and_a_click_lands_on_the_line_clicked() {
    let mut editing = Editing::on(pane(), "# %%\nx = 1\ny = 2\n\n# %%\nz = 3\n", (0, 0));
    let status = Some((RunState::Passed, "1 ms".to_string()));
    editing.editor.bands = vec![Band { lines: 0..3, current: true, status, faded: false }];
    let mut block = |ui: &mut Ui, _: usize| ui.add_space(100.0);
    let shot = (0..3).map(|_| editing.blocked(Vec::new(), &mut block)).last().expect("drawn");
    let line = |n: &str| shot.find(n).rect;
    assert!(line("4").top() - line("3").bottom() > 100.0, "the block moves the next line down");
    let bars = shot.rects().filter(|r| r.fill == Theme::dark().accent);
    let bar = bars.fold(Rect::NOTHING, |bar, r| bar.union(r.rect));
    assert!(bar.top() <= line("1").top() && bar.bottom() > line("4").top() - 2.0, "{bar:?}");
    let badge = shot.find("1 ms").rect;
    assert!((badge.center().y - line("3").center().y).abs() < 1.0 && badge.right() > 600.0);
    let at = |n: &str| pos2(line(n).right() + 40.0, line(n).center().y);
    for (n, chars) in [("2", 5..11), ("6", 23..29)] {
        editing.blocked(testing::click(at(n)), &mut block);
        let caret = editing.selection;
        assert!(chars.contains(&caret.1), "line {n} clicked put the caret at {caret:?}");
    }
}

#[test]
fn only_the_first_row_of_a_block_wraps_short_of_the_room_at_its_right() {
    let words: Vec<String> = (10..50).map(|n| format!("word{n}")).collect();
    let mut editing = Editing::on(pane(), &words.join(" "), (0, 0));
    editing.editor =
        CodeEditor { within: Some((0, 1)), first_room: 300.0, ..CodeEditor::default() };
    let shot = editing.frame(Vec::new());
    let first = shot.texts.iter().find(|p| p.text.starts_with("word10")).expect("the first row");
    assert!(first.rect.right() < 640.0 - 300.0, "{first:?}");
    let rest = shot.texts.iter().find(|p| p.text.contains("word49")).expect("the rows after");
    assert!(rest.rect.right() > 640.0 - 300.0 && !first.text.contains("word49"), "{rest:?}");
}

#[test]
fn a_block_that_reaches_below_the_view_is_clipped_to_it_as_its_lines_are() {
    let screen = pane();
    let (mut text, mut selection) = ("a\nb\n".to_string(), (0, 0));
    let editor = CodeEditor {
        bands: vec![Band { lines: 0..1, current: false, status: None, faded: false }],
        ..CodeEditor::default()
    };
    let view = Rect::from_min_size(Pos2::ZERO, vec2(640.0, 200.0));
    let mut frame = || {
        let block = &mut |ui: &mut Ui, _| {
            ui.add_space(view.bottom() - ui.cursor().top() - 5.0);
            ui.label("below");
            ui.add_space(100.0);
        };
        // A panel below the view shrinks the room that the view has, but leaves the clip of the page as it was.
        screen.draw(Vec::new(), |ui| {
            ui.scope_builder(egui::UiBuilder::new().max_rect(view), |ui| {
                _ = testing::typing(&mut text, |t| {
                    editor.show_with_blocks(ui, t, &mut selection, &(), block)
                })
            });
        })
    };
    let shot = (0..3).map(|_| frame()).last().expect("drawn");
    assert!(shot.find("below").clip.bottom() <= view.bottom(), "{:?}", shot.find("below").clip);
    let sunken = |s: &&egui::epaint::ClippedShape| matches!(&s.shape, egui::Shape::Rect(r) if r.fill == Theme::dark().sunken);
    let fills: Vec<_> = shot.shapes.iter().filter(sunken).collect();
    assert!(!fills.is_empty() && fills.iter().all(|s| s.clip_rect.bottom() <= view.bottom()));
}

#[test]
fn a_right_click_on_a_gutter_key_opens_the_menu_of_its_line() {
    let mut editing = Editing::on(pane(), "run:\n\tcargo run\n", (0, 0));
    let key = LineKey { alternate: Some("Clear Output".into()), ..LineKey::new(0, "Run run") };
    editing.editor.keys = vec![key];
    let key = editing.frame(Vec::new()).find(crate::icon::PLAY).rect.center();
    editing.frame(testing::right_click(key));
    let shot = editing.frame(Vec::new());
    assert!(!shot.has("Go to Definition"), "a key's menu offers no name");
    editing.frame(shot.click("Clear Output"));
    assert_eq!(editing.coded().alternate, Some(0));
}

#[test]
fn a_right_click_on_a_blocks_output_opens_its_menu_and_leaves_the_output_selected() {
    let screen = pane();
    let (mut text, mut selection) = ("run:\n\tcargo run\n\nx\n".to_string(), (0, 0));
    let actions =
        [crate::menu::Action::new(0, "Stop"), crate::menu::Action::new(1, "Clear Output")];
    let band = Band { lines: 0..2, current: false, status: None, faded: false };
    let editor = CodeEditor { bands: vec![band], ..CodeEditor::default() };
    let (out, printed) = (Id::unique("out"), "Compiling ded-ui");
    let mut picked = None;
    let mut frame = |events| {
        let block =
            &mut |ui: &mut Ui, _| _ = crate::output(ui, out, printed, (&[], &[]), false, 0.0);
        screen.draw(events, |ui| {
            let coded = testing::typing(&mut text, |t| {
                editor.show_with_blocks(ui, t, &mut selection, &(), block)
            });
            for &(band, area) in &coded.blocks {
                let id = Id::unique(("menu", band));
                let pick = crate::menu::context_in(ui, area, id, &[&actions]);
                picked = picked.or(pick.map(|pick| (band, pick)));
            }
        })
    };
    let shot = (0..3).map(|_| frame(Vec::new())).last().expect("drawn");
    let rect = shot.find(printed).rect;
    let at = |chars: usize| {
        let x = rect.left() + rect.width() * chars as f32 / printed.len() as f32;
        pos2(x, rect.center().y)
    };
    let (from, to) = (at(0) + vec2(1.0, 0.0), at(9));
    frame(vec![Event::PointerMoved(from), testing::button(from, true)]);
    frame(vec![Event::PointerMoved(to)]);
    frame(vec![testing::button(to, false)]);
    let selected = || crate::output_selection(&screen.ctx, out, printed);
    assert_eq!(selected().as_deref(), Some("Compiling"));
    frame(testing::right_click(at(4)));
    let shot = frame(Vec::new());
    assert!(shot.has("Stop"), "the menu is open");
    frame(shot.click("Clear Output"));
    assert_eq!(picked, Some((0, 1)));
    assert_eq!(selected().as_deref(), Some("Compiling"), "the menu's click leaves the selection");
}

#[test]
fn tabbing_through_the_find_bar_or_flipping_a_toggle_moves_none_of_its_parts() {
    let mut editing = Editing::on(pane(), "x = 1\n", (0, 0));
    let mut frame = |events: Vec<Event>| {
        editing.frame(events);
        editing.frame(Vec::new());
        editing.frame(Vec::new())
    };
    let x = frame(Vec::new()).find("x = 1").rect.center();
    frame(testing::click(x));
    let replace = chord(Key::F, Modifiers::COMMAND | Modifiers::ALT);
    let parts =
        |shot: &Screenshot| ["Aa", "ab", ".*", "Replace all"].map(|part| shot.find(part).rect.min);
    let rest = parts(&frame(vec![replace]));
    for k in 1..12 {
        assert_eq!(parts(&frame(vec![press(Key::Tab)])), rest, "after {k} tabs");
    }
    let case = frame(Vec::new()).find("Aa").rect.center();
    frame(testing::click(case));
    let away = frame(vec![Event::PointerMoved(Pos2::ZERO)]);
    assert_eq!(parts(&away), rest, "with matching case on");
}

#[test]
fn dragging_the_find_bars_left_edge_widens_it_until_a_gap_is_left_at_the_left_of_the_editor() {
    let mut editing = Editing::on(pane(), "x = 1\n", (0, 0));
    let x = editing.frame(Vec::new()).find("x = 1").rect.center();
    editing.frame(testing::click(x));
    editing.frame(vec![chord(Key::F, Modifiers::COMMAND)]);
    editing.frame(Vec::new());
    let grip = |editing: &Editing| {
        let widgets = editing.screen.widgets().into_iter();
        let mut grips = widgets.filter(|w| w.sense.senses_drag() && !w.sense.senses_click());
        grips.find(|w| w.rect.width() < 8.0).expect("the bar has a grip at its left edge").rect
    };
    let (rest, case) = (grip(&editing), editing.frame(Vec::new()).find("Aa").rect.min);
    let to = |x: f32| Event::PointerMoved(pos2(x, rest.center().y));
    editing.frame(vec![to(rest.center().x), testing::button(rest.center(), true)]);
    for x in [rest.center().x - 50.0, rest.center().x - 100.0] {
        editing.frame(vec![to(x)]);
    }
    editing.frame(vec![testing::button(pos2(rest.center().x - 100.0, rest.center().y), false)]);
    let shot = editing.frame(Vec::new());
    let moved = rest.center().x - grip(&editing).center().x;
    assert!((moved - 100.0).abs() <= 1.0, "the edge follows the pointer, moved {moved}");
    assert_eq!(shot.find("Aa").rect.min, case, "the bar keeps its right side in place");
    let from = grip(&editing).center();
    editing.frame(vec![Event::PointerMoved(from), testing::button(from, true)]);
    editing.frame(vec![to(from.x - 400.0)]);
    editing.frame(vec![to(-200.0)]);
    editing.frame(vec![testing::button(pos2(-200.0, from.y), false)]);
    editing.frame(Vec::new());
    let gap = Theme::dark().gap;
    let left = grip(&editing).left() + 2.0 - editing.screen.ctx.content_rect().left();
    assert!((left - gap).abs() <= 1.0, "the bar stops a gap from the left, at {left}");
}

// The ground of each filled rect and the hairlines of `shot`, which part a block of code and a ruled heading.
fn grounds_and_rules(shot: &Screenshot) -> (Vec<Color32>, usize) {
    let grounds = shot.rects().map(|rect| rect.fill).filter(|fill| *fill != Color32::TRANSPARENT);
    (grounds.collect(), shot.segments().count())
}

/// Draws `text` as a markdown file the size of a pane, and returns what it painted.
fn read(text: &str) -> Screenshot {
    draw_pane(|ui| _ = Document::page(text).show(ui))
}

#[test]
fn a_markdown_file_is_read_by_commonmark_alone_so_a_paragraph_ending_in_two_colons_keeps_them() {
    assert!(read("Run it::\n\n    make").has("Run it::"));
}

#[test]
fn a_markdown_file_sets_its_code_on_a_panel_washed_from_the_page() {
    let shot = read("Prose.\n\n```\nmake\n```");
    let t = Theme::dark();
    assert_eq!(grounds_and_rules(&shot).0, vec![t.panel()]);
    let [prose, code] = &shot.texts[..] else { panic!("two texts") };
    let padding = (0.85f32 * 14.0).round();
    assert_eq!(code.pos.x, prose.pos.x + padding, "the code is set in by its padding");
}

#[test]
fn a_markdown_file_sets_an_indented_block_in_by_four_columns_on_no_ground() {
    let shot = read("Prose.\n\n    dr = theta dt");
    assert_eq!(grounds_and_rules(&shot).0, vec![]);
    let [prose, code] = &shot.texts[..] else { panic!("two texts") };
    assert!(code.pos.x > prose.pos.x + 20.0, "the code is set in, at {}", code.pos.x);
}

#[test]
fn an_indented_block_that_holds_a_whole_fence_is_that_fenced_block() {
    let shot = read("Prose.\n\n\t```py\n\tdef f():\n\t    return 1\n\t```");
    assert_eq!(grounds_and_rules(&shot).0, vec![Theme::dark().panel()]);
    let [_, code] = &shot.texts[..] else { panic!("two texts") };
    assert_eq!(code.text, "def f():\n    return 1");
}

#[test]
fn an_indented_block_with_more_than_one_fence_in_it_stays_indented() {
    let shot = read("Prose.\n\n    ```\n    a\n    ```\n    ```\n    b\n    ```");
    assert_eq!(grounds_and_rules(&shot).0, vec![]);
}

// An indented block has no language in CommonMark, so a formula such as `corr(a, b)` is not colored as a call.
#[test]
fn a_document_sets_its_code_in_and_colors_as_python_only_the_code_fenced_as_python() {
    let text = "Prose.\n\n    corr(a, b)\n\n```python\ncorr(a, b)\n```";
    let shot = draw_sized(vec2(400.0, 400.0), |ui| {
        fenced(ui);
        document(ui, text);
    });
    let [prose, indented, fenced] = &shot.texts[..] else { panic!("three texts") };
    assert_eq!(indented.color, prose.color);
    assert_ne!(fenced.color, prose.color);
    assert!(indented.pos.x > prose.pos.x + 20.0, "the block is not set in from the prose");
}

/// The left edge, top and bottom of each block quote's bar.
fn quote_bars(shot: &Screenshot) -> Vec<(f32, f32, f32)> {
    let bars = shot.rects().filter(|rect| rect.rect.width() == QUOTE_BAR);
    bars.map(|bar| (bar.rect.left(), bar.rect.top(), bar.rect.bottom())).collect()
}

#[test]
fn a_block_quote_is_muted_and_set_in_past_one_bar_beside_all_of_its_paragraphs() {
    let shot = read("Before.\n\n> One.\n>\n> Two.\n\nAfter.");
    let [before, one, two, after] = &shot.texts[..] else { panic!("four texts") };
    let [(left, top, bottom)] = quote_bars(&shot)[..] else { panic!("one bar") };
    assert_eq!((left, one.pos.x, two.pos.x), (before.pos.x, left + 14.0, left + 14.0));
    assert!(before.pos.y < top && top <= one.pos.y, "{top}");
    assert!(two.pos.y < bottom && bottom < after.pos.y, "{bottom}");
    assert_eq!((one.color, after.color), (Theme::dark().muted, before.color));
}

#[test]
fn block_quotes_apart_have_a_bar_each_and_a_nested_one_has_a_bar_past_the_outer() {
    assert_eq!(quote_bars(&read("> One.\n\nBetween.\n\n> Two.")).len(), 2);
    let mut bars = quote_bars(&read("> Outer.\n>\n> > Inner.\n>\n> Outer again."));
    bars.sort_by(|a, b| a.0.total_cmp(&b.0));
    let [outer, inner] = bars[..] else { panic!("two bars") };
    assert_eq!(inner.0, outer.0 + 14.0);
    assert!(outer.1 < inner.1 && inner.2 < outer.2, "{outer:?} {inner:?}");
}

#[test]
fn a_block_quote_in_an_item_leaves_the_bullet_outside_its_bar_and_one_around_a_list_does_not() {
    let shot = read("- > Quoted.");
    assert!(shot.find("•").pos.x < quote_bars(&shot)[0].0);
    assert!(quote_bars(&shot)[0].0 < shot.find("Quoted.").pos.x);
    let shot = read("> - Item.");
    assert!(quote_bars(&shot)[0].0 < shot.find("•").pos.x);
}

#[test]
fn a_fenced_block_in_a_quote_has_its_panel_past_the_bar() {
    let shot = read("> ```\n> make\n> ```");
    let panel = shot.rects().find(|rect| rect.fill == Theme::dark().panel()).expect("a panel");
    assert_eq!(panel.rect.left(), quote_bars(&shot)[0].0 + 14.0);
}

/// Lists the colors of the bars of block quotes.
fn bar_colors(shot: &Screenshot) -> Vec<Color32> {
    shot.rects().filter(|rect| rect.rect.width() == QUOTE_BAR).map(|bar| bar.fill).collect()
}

#[test]
fn an_alert_has_a_title_and_a_bar_in_the_color_of_its_kind_over_words_that_are_not_muted() {
    let t = Theme::dark();
    let kinds = [
        ("NOTE", "Note", t.accent),
        ("tip", "Tip", t.success),
        ("IMPORTANT", "Important", t.accent),
        ("WARNING", "Warning", t.warn),
        ("CAUTION", "Caution", t.danger),
    ];
    for (tag, title, color) in kinds {
        let shot = read(&format!("> [!{tag}]\n> Words."));
        let [heading, words] = &shot.texts[..] else { panic!("two texts for {tag}") };
        assert!(heading.text.ends_with(title), "{heading:?}");
        assert_eq!((heading.color, words.color), (color, t.text), "{tag}");
        assert_eq!((heading.pos.x, bar_colors(&shot)), (words.pos.x, vec![color]), "{tag}");
    }
}

#[test]
fn a_tag_of_an_unknown_kind_or_with_words_after_it_stays_in_a_plain_quote() {
    for text in ["> [!SPOILER]\n> Words.", "> [!NOTE] Words."] {
        let shot = read(text);
        assert!(shot.texts[0].text.starts_with("[!"), "{shot:?}");
        assert_eq!(bar_colors(&shot), [Theme::dark().line]);
    }
}

#[test]
fn a_plain_quote_in_an_alert_is_muted_and_the_words_after_it_are_not() {
    let shot = read("> [!NOTE]\n> Before.\n>\n> > Quoted.\n>\n> After.");
    let t = Theme::dark();
    let colors = ["Before.", "Quoted.", "After."].map(|words| shot.find(words).color);
    assert_eq!(colors, [t.text, t.muted, t.text]);
}

#[test]
fn a_cards_document_sets_an_alerts_title_at_the_size_of_its_words() {
    let shot = draw_pane(|ui| document(ui, "> [!WARNING]\n> Words."));
    let sizes = shot.texts.iter().map(|text| {
        let sections = &shot.text_shape(&text.text).galley.job.sections;
        sections.iter().map(|section| section.format.font_id.size).collect::<Vec<_>>()
    });
    assert_eq!(sizes.collect::<Vec<_>>(), [vec![HINT, HINT], vec![HINT]]);
}

#[test]
fn a_blockquote_of_raw_html_is_drawn_as_a_quote() {
    let shot = read("<blockquote>Quoted.</blockquote>\n\nAfter.");
    assert_eq!(quote_bars(&shot).len(), 1);
    assert_eq!(shot.find("Quoted.").pos.x, shot.find("After.").pos.x + 14.0);
}

#[test]
fn a_markdown_file_rules_its_first_two_heading_levels_and_a_notebook_cell_only_its_first() {
    let text = "# Title\n\n## Section\n\n### Part\n\nBody.";
    let rules = |add: &dyn Fn(&mut Ui)| grounds_and_rules(&draw_pane(|ui| add(ui))).1;
    assert_eq!(rules(&|ui| _ = Document::page(text).show(ui)), 2);
    assert_eq!(rules(&|ui| _ = Document::cell(text).show(ui)), 1);
    assert_eq!(rules(&|ui| docstring(ui, "Title", "## Section\n\nBody.")), 0);
    assert_eq!(rules(&|ui| document(ui, text)), 0);
}

#[test]
fn a_paragraph_of_a_markdown_file_is_led_at_one_and_a_half_times_its_size() {
    let shot = read(&"word ".repeat(400));
    let rows: Vec<f32> = shot.text_starting("").galley.rows.iter().map(|row| row.pos.y).collect();
    assert!(rows.len() > 2, "{rows:?}");
    assert_eq!(rows[2] - rows[1], 21.0);
}

#[test]
fn a_cards_document_sets_its_headings_over_its_words_in_the_size_of_the_apps_popovers() {
    let text = "Title\r\n=====\r\n\r\nUsage\r\n-----\r\n\r\nBody.";
    let shot = draw_pane(|ui| document(ui, text));
    let size = |text: &testing::Text| {
        shot.text_shape(&text.text).galley.job.sections[0].format.font_id.size
    };
    let sizes: Vec<(String, f32)> = shot.texts.iter().map(|p| (p.text.clone(), size(p))).collect();
    let expected = [("Title", SUBTITLE), ("Usage", BODY), ("Body.", HINT)];
    assert_eq!(sizes, expected.map(|(text, size)| (text.to_owned(), size)));
}

#[test]
fn a_document_out_of_view_keeps_its_height_and_draws_only_the_parts_in_view() {
    let text: Vec<String> = (0..200).map(|n| format!("Paragraph {n}.")).collect();
    let mut document = Document::new(&text.join("\n\n"));
    let screen = Screen::new(vec2(400.0, 300.0));
    let mut heights = Vec::new();
    let mut frame = || {
        screen.draw(Vec::new(), |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| _ = document.show(ui));
            heights.push(ui.min_rect().height());
        })
    };
    let (first, again) = (frame(), frame());
    for shot in [&first, &again] {
        assert!(shot.has("Paragraph 0.") && !shot.has("Paragraph 199."), "{shot:?}");
    }
    assert_eq!(first.find("Paragraph 3.").pos, again.find("Paragraph 3.").pos);
    assert_eq!(heights[0], heights[1]);
}

/// A fixed text drawn frame after frame on one screen.
struct Fixed {
    screen: Screen,
    text: Rope,
    selection: (usize, usize),
    editor: CodeEditor,
    id: Id,
}

impl Fixed {
    fn new(text: Rope) -> Fixed {
        let screen = Screen::new(vec2(900.0, 480.0));
        let (selection, id) = ((0, 0), Id::NULL);
        let editor = CodeEditor { fixed: true, ..CodeEditor::default() };
        let mut view = Fixed { screen, text, selection, editor, id };
        view.frame(Vec::new());
        view.screen.ctx.memory_mut(|m| m.request_focus(view.id));
        view.frame(Vec::new());
        view
    }

    fn frame(&mut self, events: Vec<Event>) -> Screenshot {
        let Fixed { screen, text, selection, editor, id } = self;
        screen.draw(events, |ui| {
            let coded = editor.show(ui, text, selection, &());
            *id = coded.response.id;
            for (bytes, with) in coded.edits {
                let chars = text.byte_to_char(bytes.start)..text.byte_to_char(bytes.end);
                put((text, &mut Vec::new()), chars, &with);
            }
        })
    }

    /// The frame after one that reveals char `at`.
    fn reveal(&mut self, at: usize) -> Screenshot {
        self.editor.reveal = Some(at);
        self.frame(Vec::new());
        self.editor.reveal = None;
        self.frame(Vec::new())
    }

    /// Reads the numbers of the lines painted, in paint order.
    fn lines(shot: &Screenshot) -> Vec<usize> {
        let words =
            shot.texts.iter().filter_map(|p| p.text.strip_prefix("line ")?.split(' ').next());
        words.filter_map(|n| n.parse().ok()).collect()
    }
}

/// Repeats `line` with its number `lines` times and then adds `rest`.
fn numbered(lines: usize, rest: &str) -> Rope {
    let mut text = ropey::RopeBuilder::new();
    (0..lines).for_each(|n| text.append(&format!("line {n}{rest}\n")));
    text.finish()
}

#[test]
fn a_fixed_text_lays_out_only_the_lines_on_screen_down_to_its_last() {
    let mut view = Fixed::new(numbered(1_000_000, ""));
    let shot = view.frame(Vec::new());
    let lines = Fixed::lines(&shot);
    assert!(lines.len() > 10 && lines.len() < 40, "{lines:?}");
    assert_eq!(lines, (0..lines.len()).collect::<Vec<_>>());
    assert!(shot.has("1") && !shot.has(&(lines.len() + 2).to_string()), "{shot:?}");
    // Cmd+Down goes to the end, and Shift+click after scrolling extends a selection from a line off screen.
    let down = chord(Key::ArrowDown, Modifiers::COMMAND | Modifiers::SHIFT);
    view.frame(vec![down]);
    let shot = view.frame(Vec::new());
    let end = view.text.len_chars();
    assert_eq!(view.selection, (0, end));
    assert!(shot.has("1000001") && Fixed::lines(&shot).contains(&999_999), "{shot:?}");
    assert!(Fixed::lines(&shot).len() < 40, "{shot:?}");
    let (shift, at) = (Modifiers::SHIFT, shot.at("line 999990"));
    let mut click = testing::click(at);
    click.insert(0, Event::ModifiersChanged(shift));
    view.frame(click);
    assert_eq!(view.selection.0, 0, "the anchor stays off screen");
    assert_eq!(view.text.char_to_line(view.selection.1), 999_990);
}

#[test]
fn a_fixed_text_keeps_its_first_row_in_view_as_the_window_is_resized() {
    let mut view = Fixed::new(numbered(10_000, &" word".repeat(16)));
    let first = Fixed::lines(&view.reveal(view.text.line_to_char(5000)))[0];
    assert!((4980..5000).contains(&first), "{first}");
    for size in [vec2(300.0, 480.0), vec2(300.0, 200.0), vec2(1200.0, 900.0)] {
        view.screen.size = size;
        let shot = view.frame(Vec::new());
        assert_eq!(Fixed::lines(&shot)[0], first, "at {size:?}");
        assert!(shot.find(&(first + 1).to_string()).rect.top() < 10.0, "at {size:?}: {shot:?}");
    }
}

#[test]
fn a_fixed_texts_numbers_and_squiggles_are_on_the_rows_of_their_lines() {
    let mut view = Fixed::new(numbered(1_000_000, ""));
    let at = view.text.line_to_char(500_000) + 2;
    view.editor.regions = vec![(at..at + 2, Meaning::Error("wrong".into()))].into();
    let shot = view.reveal(at);
    let (number, line) = (shot.find("500001"), shot.find("line 500000"));
    assert!(testing::is_danger(number.color), "{number:?}");
    assert!(!testing::is_danger(shot.find("500002").color));
    assert!((number.rect.center().y - line.rect.center().y).abs() < 2.0, "{number:?} {line:?}");
    let waves = squiggles(&shot, testing::is_danger);
    let waves: Vec<f32> = waves.iter().map(|(_, path)| path.points[0].y).collect();
    assert_eq!(waves.len(), 1, "{waves:?}");
    assert!(line.rect.y_range().contains(waves[0]), "{waves:?} under {line:?}");
}

#[test]
fn a_key_far_down_a_long_text_is_a_splice_of_its_bytes_drawn_by_the_frame_that_takes_it() {
    let mut text = numbered(1_000_000, " é");
    let end = text.line_to_char(500_001) - 1;
    let (screen, mut selection) = (Screen::new(vec2(900.0, 480.0)), (end, end));
    let frame = |events, text: &Rope, selection: &mut (usize, usize)| {
        let mut edits = Vec::new();
        let shot = screen.draw(events, |ui| {
            ui.memory_mut(|m| m.request_focus(ui.scope_id().with("code")));
            edits = CodeEditor::default().show(ui, text, selection, &()).edits;
        });
        (shot, edits)
    };
    frame(Vec::new(), &text, &mut selection);
    let byte = text.char_to_byte(end);
    let (_, edits) = frame(vec![press(Key::Backspace)], &text, &mut selection);
    assert_eq!((edits, selection), (vec![(byte - 2..byte, String::new())], (end - 1, end - 1)));
    text.remove(end - 1..end);
    let (shot, edits) = frame(vec![Event::Text("x".into())], &text, &mut selection);
    assert_eq!(edits, [(byte - 2..byte - 2, "x".to_string())]);
    assert!(shot.has("line 500000 x"), "{shot:?}");
}

/// Returns each squiggle that `shot` draws in a color that `tone` accepts.
fn squiggles(
    shot: &Screenshot,
    tone: impl Fn(Color32) -> bool,
) -> Vec<(Color32, &egui::epaint::PathShape)> {
    let toned = |path: &egui::epaint::PathShape| match path.stroke.color {
        ColorMode::Solid(color) if tone(color) => Some(color),
        _ => None,
    };
    shot.paths().filter_map(|path| Some((toned(path)?, path))).collect()
}

/// Collects the paragraphs of a long line and the heights of its error squiggles.
fn paragraphs(shot: &Screenshot) -> (Vec<(Arc<egui::Galley>, Pos2)>, Vec<f32>) {
    let drawn = shot.shapes.iter().filter_map(|clipped| match &clipped.shape {
        Shape::Text(t) if t.galley.text().contains('é') => Some((t.galley.clone(), t.pos)),
        _ => None,
    });
    let waves = squiggles(shot, testing::is_danger).into_iter().map(|(_, p)| p.points[0].y);
    (drawn.collect(), waves.collect())
}

// A cut every 4 KB from the line's start falls inside an `é`, so the first paragraph ends a byte early, at char 2048.
#[test]
fn a_long_line_draws_only_its_paragraphs_on_screen_and_moves_across_them_by_char() {
    let mut view = Fixed::new(Rope::from(format!("a{}", "é".repeat(500_000))));
    let drawn = paragraphs(&view.frame(Vec::new())).0;
    let joined: String = drawn.iter().map(|(galley, _)| galley.text()).collect();
    assert!((2..4).contains(&drawn.len()) && view.text.to_string().starts_with(&joined));
    assert_eq!((drawn[0].0.text().len(), drawn[1].0.text().chars().count()), (4095, 2048));
    view.selection = (2047, 2047);
    let right = [Modifiers::NONE, Modifiers::SHIFT].map(|m| chord(Key::ArrowRight, m));
    view.frame(right.into());
    assert_eq!(view.selection, (2048, 2049));
    let (galley, pos) = &paragraphs(&view.frame(Vec::new())).0[1];
    let at = *pos + galley.pos_from_cursor(egui::text::CCursor::new(10)).left_center().to_vec2();
    view.frame(testing::click(at + vec2(1.0, 0.0)));
    assert_eq!(view.selection, (2058, 2058));
}

#[test]
fn a_squiggle_across_paragraphs_is_drawn_on_both_and_typing_moves_text_into_the_next() {
    let mut view = Fixed::new(Rope::from(format!("a{}", "é".repeat(500_000))));
    view.editor = CodeEditor {
        regions: vec![(2040..2056, Meaning::Error("x".into()))].into(),
        ..CodeEditor::default()
    };
    let (drawn, waves) = paragraphs(&view.frame(Vec::new()));
    for (galley, pos) in &drawn[..2] {
        let rect = galley.rect.translate(pos.to_vec2());
        assert!(waves.iter().any(|y| rect.y_range().contains(*y)), "{waves:?} on {rect:?}");
    }
    view.selection = (2047, 2047);
    view.frame(vec![Event::Text("xy".into())]);
    // The `é` that ended the first paragraph now straddles its cut, so it starts the second.
    let drawn = paragraphs(&view.frame(Vec::new())).0;
    let joined: String = drawn.iter().map(|(galley, _)| galley.text()).collect();
    assert!(drawn[0].0.text().ends_with("xy") && view.text.to_string().starts_with(&joined));
}

#[test]
fn an_empty_query_shows_no_matches_on_its_first_frame() {
    let mut find = super::find::Find::default();
    let results = FindResults::default();
    let found = find.searched(&"x = 1\n".into(), 0, &results);
    assert!(found.is_some_and(|f| f.chars.is_empty()), "the count read Searching");
}

#[test]
fn a_key_in_the_middle_of_a_long_line_moves_only_the_cuts_of_its_paragraph() {
    let words = ["var a=", "b.c(", "d);", "return e", "}", "{", "1,", "\"f\"", "g&&h", "i?j:k;"];
    let mut seed = 1u64;
    let mut line = String::new();
    while line.len() < 1 << 18 {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        line.push_str(words[(seed >> 33) as usize % words.len()]);
    }
    let paragraphs = |text: &Rope| {
        let (mut all, mut at) = (Vec::new(), 0);
        while at < text.len_bytes() {
            let paragraph = view::paragraph_bytes(text, 0, text.len_bytes(), at);
            all.push(text.byte_slice(paragraph.clone()).to_string());
            at = paragraph.end;
        }
        all
    };
    let mut text = Rope::from(line.as_str());
    let before = paragraphs(&text);
    text.insert(text.len_chars() / 2, "x");
    let after = paragraphs(&text);
    let typed = before.iter().scan(0, |end, p| Some(std::mem::replace(end, *end + p.len())));
    let k = typed.take_while(|start| *start <= line.len() / 2).count() - 1;
    let same = before.iter().rev().zip(after.iter().rev()).take_while(|(b, a)| b == a).count();
    assert!(before.len() > 100 && before[..k] == after[..k], "{k} of {}", before.len());
    let count = before.len();
    assert!(k + 2 + same >= count, "{same} the same after paragraph {k} of {count}");
}

#[test]
fn a_line_of_code_is_one_paragraph_wherever_its_text_would_cut_it() {
    let lines = [
        "            for (text, path, saved, stamp) in texts {",
        "                    self.toasts.push(Ok(format!(\"`{path}` changed on disk\")));",
        "                ctx.request_repaint_after(std::time::Duration::from_secs_f64(RESCAN));",
    ];
    for line in lines {
        let text = Rope::from(line);
        for at in 0..line.len() {
            let paragraph = view::paragraph_bytes(&text, 0, line.len(), at);
            assert_eq!(paragraph, 0..line.len(), "{line}");
        }
    }
}

#[test]
fn the_wheel_over_a_blocks_output_scrolls_the_output_and_over_the_text_scrolls_the_page() {
    let text: String = (0..100).map(|n| format!("line {n}\n")).collect();
    let mut editing = Editing::on(Screen::new(vec2(640.0, 600.0)), &text, (0, 0));
    editing.editor.bands = vec![Band { lines: 0..1, current: false, status: None, faded: false }];
    let printed: String = (0..200).map(|n| format!("out {n}\n")).collect();
    let mut block = |ui: &mut Ui, _: usize| {
        _ = crate::output(ui, Id::unique("out"), &printed, (&[], &[]), false, 0.0)
    };
    let mut frame = |events: Vec<Event>| editing.blocked(events, &mut block);
    let turn = |at: Pos2, dy: f32| vec![Event::PointerMoved(at), wheel(dy)];
    let shot = (0..3).map(|_| frame(Vec::new())).last().expect("drawn");
    let output = |shot: &Screenshot| {
        shot.texts.iter().find(|p| p.text.starts_with("out 0")).map(|p| p.pos.y)
    };
    let (line, before) = (shot.find("line 0").pos.y, output(&shot).expect("the output"));
    let block = shot.find("line 0").rect.center() + vec2(0.0, 100.0);
    frame(turn(block, 200.0));
    let shot = (0..10).map(|_| frame(Vec::new())).last().expect("drawn");
    assert_eq!(shot.find("line 0").pos.y, line, "the page stays");
    assert!(output(&shot).expect("the output") > before, "the output scrolls toward its start");
    frame(turn(shot.find("line 3").rect.center(), -200.0));
    let shot = (0..10).map(|_| frame(Vec::new())).last().expect("drawn");
    assert!(!shot.has("line 0") || shot.find("line 0").pos.y < line, "the page scrolls");
}

fn finding(headline: &str) -> Explanation {
    Explanation { chip: true, ..Explanation::from(headline) }
}

/// Paints an editor of `text` whose findings are `regions` and returns the last frame.
fn editor_shot(
    text: &str,
    regions: Vec<(Range<usize>, Meaning)>,
    width: f32,
    events: Vec<Vec<Event>>,
) -> Screenshot {
    let mut editing = Editing::on(Screen::new(vec2(width, 200.0)), text, (0, 0));
    editing.editor.regions = regions.into();
    let frames = std::iter::once(Vec::new()).chain(events);
    frames.map(|events| editing.frame(events)).last().expect("a frame")
}

// A run's failure is said in its block or the Tests pane, so only a server's finding gets a chip.
#[test]
fn a_chip_shows_the_most_severe_finding_of_its_line_then_counts_the_others() {
    let regions = vec![
        (4..5, Meaning::Warning(finding("`b` is unused"))),
        (9..10, Meaning::Error(finding("`c` is not defined"))),
        (2..3, Meaning::Error(finding("`a` is not defined"))),
        (13..14, Meaning::Error(finding("`x` is not defined"))),
        (11..12, Meaning::Error(finding("`x` is not defined"))),
        (15..16, Meaning::Error(Explanation::from("the test failed"))),
    ];
    let found = view::chips(&Theme::dark(), &regions, |at| at / 10);
    let words = [0, 1].map(|n| view::chip_words(&found[&n]));
    assert_eq!(words, ["`a` is not defined +2", "`x` is not defined ×2"]);
}

#[test]
fn a_chip_says_only_the_first_line_of_a_message_and_compares_first_lines_to_count() {
    let mismatched =
        |found: &str| finding(&format!("mismatched types\nexpected `i32`, found `{found}`"));
    let regions = vec![
        (0..1, Meaning::Error(mismatched("&str"))),
        (2..3, Meaning::Error(mismatched("bool"))),
    ];
    let found = view::chips(&Theme::dark(), &regions, |_| 0);
    assert_eq!(view::chip_words(&found[&0]), "mismatched types ×2");
}

// A chip never shows a cut headline, so where the whole chip does not fit there is none.
#[test]
fn a_chip_is_drawn_whole_inside_its_line_where_it_fits_and_not_at_all_where_it_does_not() {
    let (words, t) = ("`x` is not defined", Theme::dark());
    let regions = || vec![(0..1, Meaning::Error(finding(words)))];
    let wide = editor_shot("x", regions(), 640.0, Vec::new());
    let fill = t.danger.gamma_multiply(0.15);
    let rect = |fill| wide.rects().find(|r| r.fill == fill).map(|r| r.rect).expect("a rect");
    let (pill, band) = (rect(fill), rect(t.current_line()));
    assert!(band.shrink(1.0).contains_rect(pill), "{pill:?} is not inside {band:?}");
    // Wide enough for a dozen chars of its headline, which a cut chip would show.
    let narrow = editor_shot("x", regions(), 160.0, Vec::new());
    let pill = narrow.rects().any(|r| r.fill == fill);
    assert!(wide.has(words) && !narrow.has(words) && !pill, "{narrow:?}");
}

#[test]
fn a_chips_popover_lists_each_finding_of_its_line_and_the_squiggles_does_not_open_over_it() {
    let regions = vec![
        (0..1, Meaning::Error(finding("`x` is not defined"))),
        (2..3, Meaning::Warning(finding("`y` is unused\nremove it"))),
    ];
    let chip = editor_shot("x y", regions.clone(), 640.0, Vec::new()).at("`x` is not defined +1");
    let moved = vec![Event::PointerMoved(chip)];
    let shot = editor_shot("x y", regions, 640.0, vec![moved.clone(), moved]);
    assert_eq!(shot.count("`x` is not defined"), 1, "{shot:?}");
    assert!(shot.has("`y` is unused") && shot.has("remove it"), "{shot:?}");
    assert!(shot.position("`x` is not defined") < shot.position("`y` is unused"), "{shot:?}");
}

/// Locates each dot that `shot` draws in `color` and gives its center, in paint order.
fn dots(shot: &Screenshot, color: Color32) -> Vec<Pos2> {
    shot.circles().filter(|circle| circle.fill == color).map(|circle| circle.center).collect()
}

#[test]
fn information_is_dotted_in_the_accent_and_a_hint_has_three_subtle_dots_under_its_start() {
    let t = Theme::dark();
    let regions = vec![
        (0..4, Meaning::Info(finding("unused require"))),
        (8..18, Meaning::Hint(finding("`b` could be shorter"))),
    ];
    let shot = editor_shot("aaaa\n\n\n\nbbbbbbbbbb", regions, 640.0, Vec::new());
    let (info, hint) = (dots(&shot, t.accent), dots(&shot, t.subtle));
    let (first, last) = (shot.find("aaaa").rect, shot.find("bbbbbbbbbb").rect);
    assert!(info.len() >= 4 && info.iter().all(|d| first.x_range().contains(d.x)), "{info:?}");
    assert!(info.iter().all(|d| (first.bottom() - 2.0..=first.bottom()).contains(&d.y)));
    let xs: Vec<f32> = hint.iter().map(|d| d.x - last.left()).collect();
    assert_eq!(xs, [2.0, 6.0, 10.0], "{hint:?} under {last:?}");
    assert!(squiggles(&shot, |_| true).is_empty(), "{shot:?}");
    assert_eq!(shot.find("1").color, t.accent);
    assert_eq!(shot.find("5").color, t.muted);
    assert!(shot.has("unused require") && !shot.has("`b` could be shorter"), "{shot:?}");
}

#[test]
fn an_information_chip_is_in_the_accent_and_a_hint_has_no_chip() {
    let t = Theme::dark();
    let regions = vec![
        (12..13, Meaning::Hint(finding("`d` is unused"))),
        (2..3, Meaning::Info(finding("unused require"))),
        (4..5, Meaning::Warning(finding("`b` is unused"))),
    ];
    let found = view::chips(&t, &regions, |at| at / 10);
    let lines: Vec<_> = found.keys().collect();
    assert_eq!(lines, [&0]);
    let colors: Vec<_> = found[&0].iter().map(|(color, _)| *color).collect();
    assert_eq!(colors, [t.warn, t.accent]);
}

#[test]
fn unused_code_is_subtle_and_deprecated_code_is_struck_through_in_its_own_color() {
    let t = Theme::dark();
    let unused = Explanation { unused: true, ..finding("`a` is unused") };
    let deprecated = Explanation { deprecated: true, ..finding("`b` is deprecated") };
    let regions = vec![(0..1, Meaning::Hint(unused)), (4..5, Meaning::Hint(deprecated))];
    let shot = editor_shot("a = b", regions, 640.0, Vec::new());
    let job = &shot.text_shape("a = b").galley.job;
    let at = |byte: usize| testing::format_at(job, byte);
    assert_eq!((at(0).color, at(0).strikethrough), (t.subtle, Stroke::NONE));
    assert_eq!(at(4).strikethrough, Stroke::new(1.0, at(4).color));
    assert_ne!(at(4).color, t.subtle);
    assert_eq!(at(2).strikethrough, Stroke::NONE);
}

#[test]
fn a_stale_finding_fades_its_chip_wave_and_number_and_leaves_the_code_as_it_is() {
    let t = Theme::dark();
    let fresh = editor_shot(
        "x\n",
        vec![(0..1, Meaning::Error(finding("`x` is wrong")))],
        640.0,
        Vec::new(),
    );
    let why = Explanation { stale: true, ..finding("`x` is wrong") };
    let shot = editor_shot("x\n", vec![(0..1, Meaning::Error(why))], 640.0, Vec::new());
    let faded = t.danger.gamma_multiply(0.55);
    assert_eq!(shot.find("`x` is wrong").color, faded);
    assert_eq!(shot.find("`x` is wrong").color.a(), (255.0f32 * 0.55).round() as u8);
    assert!(shot.rects().any(|r| r.fill == faded.gamma_multiply(0.15)), "{shot:?}");
    assert_eq!(squiggles(&shot, |c| c == faded).len(), 1, "{shot:?}");
    assert!(squiggles(&shot, |c| c == t.danger).is_empty());
    assert_eq!(shot.find("1").color, faded);
    assert_eq!(shot.find("x").color, fresh.find("x").color);
}

#[test]
fn a_nested_list_is_set_in_a_step_for_each_level_with_a_bullet_of_its_own() {
    let text = "- one\n  - two\n    - three\n- four";
    let shot = read(text);
    let x = |text| shot.find(text).pos.x;
    let step = (1.5f32 * 14.0).round();
    assert_eq!([x("two") - x("one"), x("three") - x("two"), x("four")], [step, step, x("one")]);
    assert_eq!(["•", "◦", "▪"].map(|bullet| shot.count(bullet)), [2, 1, 1]);
}

#[test]
fn a_click_on_a_link_gives_its_target_and_opens_a_web_address_but_one_beside_it_does_not() {
    let text = "See [the guide](docs/guide.md) or [the site](https://example.com).";
    let screen = pane();
    let mut document = Document::page(text);
    let first = screen.draw(Vec::new(), |ui| _ = document.show(ui));
    let see = first.text_starting("See");
    let on = |char: usize| {
        see.pos
            + see.galley.pos_from_cursor(egui::text::CCursor::new(char)).center().to_vec2()
            + vec2(2.0, 0.0)
    };
    let mut click = |pos| {
        let mut target = None;
        let mut output = egui::PlatformOutput::default();
        for events in testing::click_frames(pos) {
            output = screen.output(events, |ui| target = target.take().or(document.show(ui)));
        }
        let opened = output.commands.iter().any(|c| matches!(c, egui::OutputCommand::OpenUrl(_)));
        (target, opened)
    };
    assert_eq!(click(on(6)), (Some("docs/guide.md".to_string()), false));
    assert_eq!(click(on(24)), (Some("https://example.com".to_string()), true));
    assert_eq!(click(on(1)), (None, false));
}

#[test]
fn a_link_of_a_document_or_of_its_table_shows_the_hand_and_the_words_beside_it_the_text_cursor() {
    let screen = pane();
    for text in ["See [guide](a.md).", "| a |\n| --- |\n| See [guide](a.md). |"] {
        let mut document = Document::page(text);
        let first = screen.draw(Vec::new(), |ui| _ = document.show(ui));
        let see = first.text_starting("See");
        let mut cursor = |char: usize| {
            let at = see.galley.pos_from_cursor(egui::text::CCursor::new(char)).center();
            let moved = vec![Event::PointerMoved(see.pos + at.to_vec2() + vec2(2.0, 0.0))];
            screen.output(moved.clone(), |ui| _ = document.show(ui));
            screen.output(moved, |ui| _ = document.show(ui)).cursor_icon
        };
        assert_eq!(cursor(5), CursorIcon::PointingHand, "{text}");
        assert_eq!(cursor(1), CursorIcon::Text, "{text}");
    }
}

#[test]
fn code_in_a_line_of_a_markdown_file_is_smaller_on_the_panel_and_on_the_lines_baseline() {
    let shot = read("Call `fn` now.");
    let (galley, at) = (&shot.text_starting("Call").galley, shot.text_starting("Call").pos);
    let code = (galley.job.sections.iter())
        .find(|s| s.format.font_id.family == FontFamily::Monospace)
        .unwrap();
    assert_eq!(code.format.font_id.size, 14.0 * 0.875);
    let glyphs = &galley.rows[0].glyphs;
    let glyph = |c| glyphs.iter().find(|g| g.chr == c).unwrap();
    let baseline = |c| glyph(c).pos.y;
    let (f, c) = (baseline('f'), baseline('C'));
    assert!((f - c).abs() < 1.0, "{f} against {c}");
    // The ground fits the code's glyphs rather than the line, which is half as tall again as the text.
    let f = pos2(glyph('f').pos.x, baseline('f') - 3.0) + at.to_vec2();
    let panel = Theme::dark().panel();
    let ground = shot.rects().find(|rect| rect.fill == panel).expect("a ground behind the code");
    let ground = ground.rect;
    assert!(ground.contains(f) && ground.height() < 21.0, "{ground:?} around {f:?}");
}

#[test]
fn code_in_a_line_of_a_names_docs_is_on_no_ground_of_its_own() {
    let shot = draw_pane(|ui| document(ui, "Call `fn` now."));
    let galley = &shot.text_starting("Call").galley;
    assert!(galley.job.sections.iter().all(|s| s.format.background == Color32::TRANSPARENT));
}

#[test]
fn a_markdown_file_in_a_wide_pane_sets_its_lines_as_wide_as_the_pane() {
    let text = "word ".repeat(400);
    let width = |document: Document| {
        let mut document = document;
        let (_, shapes) = testing::frame(vec2(1600.0, 480.0), |ui| _ = document.show(ui));
        Screenshot::new(shapes).text_starting("word").galley.rect.width()
    };
    assert!(width(Document::page(&text)) > 1500.0);
    assert!(width(Document::cell(&text)) > 1500.0);
}

#[test]
fn a_selection_seeds_the_query_without_one_line_break_at_either_end() {
    assert_eq!(Query::seed("word", false).as_deref(), Some("word"));
    assert_eq!(Query::seed("a line\n", false).as_deref(), Some("a line"));
    assert_eq!(Query::seed("\na line", false).as_deref(), Some("a line"));
    assert_eq!(Query::seed("\r\na line\r\n", false).as_deref(), Some("a line"));
    assert_eq!(Query::seed("a.b\n", true).as_deref(), Some("a\\.b"));
}

#[test]
fn a_selection_that_is_empty_or_spans_lines_does_not_seed_the_query() {
    for selected in ["", "\n", "\n\n", "one\ntwo", "a line\n\n"] {
        assert_eq!(Query::seed(selected, false), None, "{selected:?}");
    }
}

#[test]
fn a_markdown_table_sets_its_head_in_semibold_and_its_columns_by_their_colons() {
    let text =
        "| fruit | price | stock |\n|---|--:|:-:|\n| `apple` | 1.25 | 40 |\n| pear | 12.50 | 3 |";
    let shot = read(text);
    let head = &shot.text_starting("fruit").galley;
    assert_eq!(head.job.sections[0].format.font_id.family, theme::semibold());
    let left = |text| shot.find(text).rect.left();
    let right = |text| shot.find(text).rect.right();
    let center = |text| shot.find(text).rect.center().x;
    assert_eq!([left("fruit"), left("apple")], [left("pear"); 2]);
    let (price, figure) = (right("price"), right("1.25"));
    assert!((price - figure).abs() < 0.5, "{price} against {figure}");
    assert!((right("price") - right("12.50")).abs() < 0.5);
    assert!((center("stock") - center("40")).abs() <= 1.0);
    assert!(left("fruit") < left("price") && left("price") < left("stock"));
    assert!(shot.find("fruit").pos.y < shot.find("apple").pos.y);
    assert!(shot.find("apple").pos.y < shot.find("pear").pos.y);
    // A hairline under the head and under each row but the last.
    assert_eq!(grounds_and_rules(&shot).1, 2);
    assert!(fades(&shot).is_empty(), "a table that fits does not fade");
}

#[test]
fn a_markdown_table_wider_than_its_pane_wraps_its_widest_column() {
    let long = "word ".repeat(60);
    let text = format!("| name | prose |\n|---|---|\n| short | {long} |");
    let shot = read(&text);
    let (prose, at) = (&shot.text_starting("word").galley, shot.text_starting("word").pos);
    assert!(prose.rows.len() > 1);
    assert!(at.x + prose.rect.width() <= 640.0, "{at:?} {:?}", prose.rect);
    assert!(shot.find("short").rect.left() < at.x);
}

#[test]
fn columns_that_fit_keep_their_widths_and_the_widest_are_narrowed_to_one_width() {
    let fitted = |widths: &[f32], room, min_width| {
        let mut widths = widths.to_vec();
        narrow(&mut widths, |_| true, room, min_width);
        widths
    };
    assert_eq!(fitted(&[10.0, 20.0], 100.0, 5.0), vec![10.0, 20.0]);
    assert_eq!(fitted(&[10.0, 200.0, 300.0], 110.0, 5.0), vec![10.0, 50.0, 50.0]);
    assert_eq!(fitted(&[10.0, 200.0, 300.0], 30.0, 20.0), vec![10.0, 20.0, 20.0]);
}

#[test]
fn a_markdown_table_too_wide_to_wrap_scrolls_sideways_on_its_own_and_the_prose_does_not() {
    let head = (1..=12).map(|n| format!("column {n}")).collect::<Vec<_>>().join(" | ");
    let cells = (1..=12).map(|n| format!("value {n}")).collect::<Vec<_>>().join(" | ");
    let text = format!("Before.\n\n| {head} |\n{}|\n| {cells} |\n\nAfter.", "|---".repeat(12));
    let screen = Screen::new(vec2(320.0, 480.0));
    let mut document = Document::page(&text);
    // A ground under the document, as a pane has, which its table's edges fade into.
    let mut frame = |events| {
        screen.draw(events, |ui| {
            egui::Frame::new().fill(Color32::WHITE).show(ui, |ui| _ = document.show(ui));
        })
    };
    let shot = (0..3).map(|_| frame(Vec::new())).last().expect("drawn");
    assert!(shot.has("value 1") && !shot.has("value 12"));
    assert_eq!(fades(&shot), vec![320.0], "only the right edge fades");
    let (before, after) = (shot.find("Before.").pos, shot.find("After.").pos);
    assert!(after.y > shot.find("value 1").rect.bottom());
    frame(vec![
        Event::PointerMoved(shot.find("value 1").rect.center()),
        wheel_by(vec2(-2000.0, 0.0)),
    ]);
    let shot = (0..10).map(|_| frame(Vec::new())).last().expect("drawn");
    let last = shot.find("value 12");
    assert!(last.rect.right() <= 320.0, "{last:?}");
    assert!(!shot.has("value 1"));
    assert_eq!([shot.find("Before.").pos, shot.find("After.").pos], [before, after]);
    assert_eq!(fades(&shot).len(), 1);
    assert!(fades(&shot)[0] < 160.0, "only the left edge fades");
}

// The right edge of each gradient that `shot` draws, which is opaque at its outer edge.
fn fades(shot: &Screenshot) -> Vec<f32> {
    let opaque = shot.meshes().filter(|mesh| mesh.vertices.iter().any(|v| v.color.a() == 255));
    opaque.map(|mesh| mesh.calc_bounds().right()).collect()
}

#[test]
fn spine_is_cut_around_a_hole_that_it_crosses_and_kept_past_one_beside_it() {
    let hole = Rect::from_min_max(pos2(0.0, 40.0), pos2(20.0, 60.0));
    assert_eq!(cut((0.0, 100.0), 10.5, &[hole], 4.0), [(0.0, 36.0), (64.0, 100.0)]);
    assert_eq!(cut((0.0, 100.0), 30.5, &[hole], 4.0), [(0.0, 100.0)]);
    assert_eq!(cut((38.0, 62.0), 10.5, &[hole], 4.0), []);
}

fn lexed(lang: Lang, text: &str) -> Vec<(Range<usize>, Token)> {
    let mut lexed = lex::Lexed::default();
    lexed.update(lang, FENCES, text);
    lexed.tokens().collect()
}

fn css_literals(text: &str) -> Vec<(String, color::Css, color::Form)> {
    let tokens = lexed(Lang::Css, text);
    (color::literals(text, Styles::Sheet, &tokens, &color::Vars::default()).into_iter())
        .map(|literal| (text[literal.bytes].to_string(), literal.color, literal.form))
        .collect()
}

#[test]
fn scss_and_less_colors_have_swatches_but_not_those_in_a_line_comment() {
    for (lang, text) in [
        (Lang::Scss, "$accent: #3b82f6; // not #fff\na { color: red; }\n"),
        (Lang::Less, "@accent: #3b82f6; // not #fff\na { color: red; }\n"),
    ] {
        let tokens = lexed(lang, text);
        let found: Vec<_> =
            (color::literals(text, Styles::Sheet, &tokens, &color::Vars::default()).into_iter())
                .map(|literal| text[literal.bytes].to_string())
                .collect();
        assert_eq!(found, ["#3b82f6", "red"], "{lang:?}");
    }
}

#[test]
fn css_reads_hex_and_functional_colors_in_values_but_not_an_id_selector_or_a_comment() {
    let text = "#fad { color: #FFF; border: 1px solid #12345680; }\n\
                a { background: rgb(0 0 0 / 0.098); fill: rgba(255, 0, 0, .5); }\n\
                b { color: hsl(120deg 100% 25%); /* rgb(1 2 3) */ }";
    let found = css_literals(text);
    let written: Vec<&str> = found.iter().map(|(text, ..)| text.as_str()).collect();
    assert_eq!(
        written,
        ["#FFF", "#12345680", "rgb(0 0 0 / 0.098)", "rgba(255, 0, 0, .5)", "hsl(120deg 100% 25%)"]
    );
    let colors: Vec<_> =
        found.iter().map(|(_, css, _)| (css.rgb, (css.alpha * 1000.0).round())).collect();
    assert_eq!(
        colors,
        [
            ([255, 255, 255], 1000.0),
            ([0x12, 0x34, 0x56], 502.0),
            ([0, 0, 0], 98.0),
            ([255, 0, 0], 500.0),
            ([0, 128, 0], 1000.0),
        ]
    );
}

#[test]
fn a_color_written_back_unchanged_reads_as_it_was_written() {
    let text = "a { a: #FFF; b: #abcd; c: #a1b2c3; d: #a1b2c3d4; e: rgb(0 0 0 / 0.098); \
                f: rgba(255, 0, 0, .5); g: rgb(10, 20, 30); h: rgb(100% 0% 50% / 25%); \
                i: hsl(120 100% 25%); j: hsla(0, 100%, 50%, 0.25); }";
    for (written, css, form) in css_literals(text) {
        assert_eq!(color::written(form, css), written);
    }
}

#[test]
fn a_picked_color_keeps_the_form_of_the_color_that_it_replaces() {
    let translucent = color::Css { rgb: [0x11, 0x22, 0x33], alpha: 0.5 };
    let opaque = color::Css { rgb: [0x12, 0x34, 0x56], alpha: 1.0 };
    let cases = [
        ("a { a: #FFF; }", translucent, "#11223380"),
        ("a { a: #FFF; }", opaque, "#123456"),
        ("a { a: #fff; }", color::Css { rgb: [0x11, 0x22, 0x33], alpha: 1.0 }, "#123"),
        ("a { a: rgb(0 0 0 / 0.098); }", opaque, "rgb(18 52 86 / 1)"),
        ("a { a: rgb(0 0 0); }", translucent, "rgb(17 34 51 / 0.5)"),
        ("a { a: rgb(0, 0, 0); }", translucent, "rgba(17, 34, 51, 0.5)"),
        ("a { a: rgba(0, 0, 0, .1); }", translucent, "rgba(17, 34, 51, .5)"),
        (
            "a { a: hsl(0 0% 0%); }",
            color::Css { rgb: [255, 0, 0], alpha: 0.25 },
            "hsl(0 100% 50% / 0.25)",
        ),
    ];
    for (text, css, expected) in cases {
        let (_, _, form) = css_literals(text).remove(0);
        assert_eq!(color::written(form, css), expected, "in {text}");
    }
}

#[test]
fn a_hex_color_outside_a_string_in_another_language_has_no_swatch() {
    let text = "# fixes #123 and #fff\ncolor = \"#fff\"\n";
    let tokens = lexed(Lang::Python, text);
    let found = color::literals(text, Styles::None, &tokens, &color::Vars::default());
    assert_eq!(found.iter().map(|l| &text[l.bytes.clone()]).collect::<Vec<_>>(), ["#fff"]);
    assert_eq!(found[0].bytes.start, text.rfind("#fff").expect("the string's color"));
}

#[test]
fn a_click_on_a_swatch_opens_the_picker_and_leaves_the_caret_where_it_was() {
    let text = "a {\n  color: #FFF;\n  fill: rgb(0 0 0 / 0.098);\n}\n";
    let mut editing = Editing::on(pane(), text, (0, 0));
    (editing.editor.lang, editing.editor.styles) = (Some(Lang::Css), Styles::Sheet);
    let shot = editing.frame(Vec::new());
    let fills: Vec<_> = shot.rects().map(|r| (r.fill, r.rect)).collect();
    let white =
        fills.iter().find(|(fill, _)| *fill == Color32::WHITE).expect("the swatch of #FFF").1;
    let faint = Color32::from_rgba_unmultiplied(0, 0, 0, 25);
    assert!(fills.iter().any(|(fill, _)| *fill == faint), "the swatch of the translucent black");
    let line = shot.find("  color: #FFF;").rect;
    assert!(line.x_range().contains(white.center().x), "{white:?} is in {line:?}");
    assert!(line.y_range().contains(white.center().y), "{white:?} is in {line:?}");
    for events in testing::click_frames(white.center()) {
        editing.frame(events);
    }
    editing.frame(Vec::new());
    assert!(egui::Popup::is_any_open(&editing.screen.ctx), "the picker is open");
    assert_eq!(editing.selection, (0, 0));
    // A click in the picker's square, below and right of the swatch that it opens under.
    for events in testing::click_frames(white.left_bottom() + vec2(60.0, 60.0)) {
        editing.frame(events);
    }
    editing.frame(Vec::new());
    let line = editing.text.lines().nth(1).expect("the second line").to_string();
    let picked = line.trim_start_matches("  color: #").trim_end_matches(';');
    let hex = picked.chars().all(|c| c.is_ascii_digit() || c.is_ascii_uppercase());
    assert!(picked.len() == 6 && hex, "a color in capital hex replaced #FFF: {line}");
    assert_ne!(picked, "FFFFFF");
}

fn sheet_literals(text: &str) -> Vec<(String, [u8; 3], f32)> {
    let (tokens, vars) = (lexed(Lang::Css, text), color::definitions(text));
    (color::literals(text, Styles::Sheet, &tokens, &vars).into_iter())
        .map(|l| (text[l.bytes].to_string(), l.color.rgb, (l.color.alpha * 100.0).round() / 100.0))
        .collect()
}

#[test]
fn a_named_color_in_a_value_has_a_swatch_but_not_a_class_a_selector_a_string_or_a_comment() {
    let text = "a { color: red; background: Black; }\n.red { }\nred { }\n/* blue */\n\
                b { font-family: \"Red Hat\"; border-color: transparent; }";
    let found = sheet_literals(text);
    assert_eq!(
        found,
        [
            ("red".to_string(), [255, 0, 0], 1.0),
            ("Black".to_string(), [0, 0, 0], 1.0),
            ("transparent".to_string(), [0, 0, 0], 0.0),
        ]
    );
}

#[test]
fn a_color_mix_has_a_swatch_of_its_result_before_the_swatches_of_its_colors() {
    let text = "a { color: color-mix(in srgb, #ff0000, blue); }";
    let found = sheet_literals(text);
    let written: Vec<&str> = found.iter().map(|(text, ..)| text.as_str()).collect();
    assert_eq!(written, ["color-mix(in srgb, #ff0000, blue)", "#ff0000", "blue"]);
    assert_eq!(found[0].1, [128, 0, 128]);
}

#[test]
fn a_mix_of_white_and_black_is_even_to_the_eye_in_oklab_and_halfway_in_srgb() {
    let grays: Vec<_> = ["srgb", "oklab", "oklch"]
        .map(|space| {
            sheet_literals(&format!("a {{ b: color-mix(in {space}, white, black); }}"))[0].1
        })
        .into();
    assert_eq!(grays, [[128; 3], [99; 3], [99; 3]]);
}

#[test]
fn a_mix_goes_the_longer_way_round_the_hue_only_where_it_says_so() {
    let mix = |way: &str| {
        sheet_literals(&format!("a {{ b: color-mix(in oklch{way}, red, blue); }}"))[0].1
    };
    assert_ne!(mix(""), mix(" longer hue"));
    assert_eq!(mix(""), mix(" shorter hue"));
}

#[test]
fn shares_that_sum_below_a_hundred_percent_make_the_mix_translucent() {
    let found = sheet_literals("a { b: color-mix(in srgb, red 20%, blue 20%); }");
    assert_eq!((found[0].1, found[0].2), ([128, 0, 128], 0.4));
}

#[test]
fn a_var_in_a_mix_reads_a_property_defined_once_but_not_one_defined_twice() {
    let once = ":root { --ink: #000; }\na { b: color-mix(in srgb, var(--ink), white); }";
    assert_eq!(sheet_literals(once)[1].0, "color-mix(in srgb, var(--ink), white)");
    let twice = ":root { --ink: #000; }\n.dark { --ink: #fff; }\n\
                 a { b: color-mix(in srgb, var(--ink), white); }";
    let found = sheet_literals(twice);
    assert!(found.iter().all(|(text, ..)| !text.starts_with("color-mix")), "{found:?}");
    let fallback = "a { b: color-mix(in srgb, var(--none, black), white); }";
    assert_eq!(sheet_literals(fallback)[0].1, [128; 3]);
}

#[test]
fn a_mixer_rewrites_the_shares_as_they_were_written_and_drops_a_hue_way_in_a_space_without_one() {
    use color::mix::{Space, remixed};
    let cases = [
        (
            "color-mix(in oklch, #3a7bd5, black 20%)",
            0.35,
            Space::Oklch,
            "color-mix(in oklch, #3a7bd5, black 35%)",
        ),
        ("color-mix(in srgb, red, blue)", 0.3, Space::Srgb, "color-mix(in srgb, red, blue 30%)"),
        ("color-mix(in srgb, red, blue)", 0.5, Space::Oklab, "color-mix(in oklab, red, blue)"),
        (
            "color-mix(in srgb, red 60%, blue)",
            0.3,
            Space::Srgb,
            "color-mix(in srgb, red 70%, blue)",
        ),
        (
            "color-mix(in srgb, 30% red, blue 30%)",
            0.25,
            Space::Srgb,
            "color-mix(in srgb, 45% red, blue 15%)",
        ),
        (
            "color-mix(in oklch longer hue, red, blue)",
            0.5,
            Space::Srgb,
            "color-mix(in srgb, red, blue)",
        ),
    ];
    for (text, share, space, expected) in cases {
        assert_eq!(remixed(text, share, space).as_deref(), Some(expected), "from {text}");
    }
}

#[test]
fn the_pointer_resting_on_a_swatch_opens_its_picker_and_leaving_it_closes_it() {
    let mut editing = Editing::on(pane(), "a {\n  color: #FFF;\n}\n", (0, 0));
    (editing.editor.lang, editing.editor.styles) = (Some(Lang::Css), Styles::Sheet);
    let shot = editing.at(0.0, Vec::new());
    let white = shot.rects().find(|r| r.fill == Color32::WHITE).expect("the swatch of #FFF").rect;
    for time in [0.1, 0.2, 0.4, 0.5] {
        editing.at(time, vec![Event::PointerMoved(white.center())]);
    }
    assert!(egui::Popup::is_any_open(&editing.screen.ctx), "the picker opens after a rest");
    for time in [0.6, 0.7] {
        editing.at(time, vec![Event::PointerMoved(white.center() + vec2(-200.0, 0.0))]);
    }
    let open = egui::Popup::is_any_open(&editing.screen.ctx);
    assert!(!open, "the picker closes when the pointer leaves");
}

#[test]
fn a_completion_list_keeps_the_servers_order_among_its_matches() {
    let labels = ["slice", "Search", "seek", "xsf", "seek_forward", "sync"];
    let items = completions(0, &labels).items;
    let found: Vec<&str> = complete::ranked(&items, "se").iter().map(|&k| labels[k]).collect();
    assert_eq!(found, ["slice", "Search", "seek", "seek_forward"]);
    let found: Vec<&str> = complete::ranked(&items, "sf").iter().map(|&k| labels[k]).collect();
    assert_eq!(found, ["xsf", "seek_forward"]);
}

/// Types `events` into `text` with its caret at `caret`, colored as Python, and gives what the editor reported.
fn typed_into(
    text: &mut String,
    caret: usize,
    editor: &CodeEditor,
    events: Vec<Event>,
) -> (Option<(usize, CompletionCause)>, Option<usize>) {
    let (screen, mut selection) = (pane(), (caret, caret));
    let runs = Lexing::new(Some(Lang::Python), FENCES);
    let mut reported = (None, None);
    for events in [vec![], events] {
        screen.draw(events, |ui| {
            ui.memory_mut(|m| m.request_focus(ui.scope_id().with("code")));
            testing::typing(text, |text| {
                let coded = editor.show(ui, text, &mut selection, &runs);
                reported =
                    (coded.completion_cause.or(reported.0), coded.picked_completion.or(reported.1));
                coded
            });
        });
    }
    reported
}

#[test]
fn a_names_char_asks_for_completions_in_code_but_not_in_a_comment() {
    let editor = CodeEditor { lang: Some(Lang::Python), ..CodeEditor::default() };
    let typed = |c: &str| vec![Event::Text(c.to_string())];
    let mut code = "x = np".to_string();
    assert_eq!(
        typed_into(&mut code, 6, &editor, typed("s")).0,
        Some((7, CompletionCause::Typed('s')))
    );
    let mut comment = "x = 1  # np".to_string();
    assert_eq!(typed_into(&mut comment, 11, &editor, typed("s")).0, None);
    assert_eq!(
        typed_into(&mut comment, 12, &editor, typed(".")).0,
        Some((13, CompletionCause::Typed('.')))
    );
}

#[test]
fn a_key_that_moves_the_caret_reports_the_move_unless_it_selects() {
    let mut text = "np.sort".to_string();
    let left = vec![press(Key::ArrowLeft)];
    assert_eq!(
        typed_into(&mut text, 7, &CodeEditor::default(), left).0,
        Some((6, CompletionCause::Moved))
    );
    let shifted = vec![chord(Key::ArrowLeft, Modifiers::SHIFT)];
    assert_eq!(typed_into(&mut text, 7, &CodeEditor::default(), shifted).0, None);
}

#[test]
fn ctrl_space_asks_for_completions_and_types_no_space() {
    let mut text = "np.".to_string();
    let events = vec![chord(Key::Space, Modifiers::CTRL), Event::Text(" ".to_string())];
    let (cause, _) = typed_into(&mut text, 3, &CodeEditor::default(), events);
    assert_eq!((text.as_str(), cause), ("np.", Some((3, CompletionCause::Invoked))));
}

#[test]
fn a_pick_replaces_from_as_far_before_the_word_as_its_item_says_and_reports_its_index() {
    let item = Completion {
        label: "not".to_string(),
        filter: "not".to_string(),
        insert: "!flag".to_string(),
        before: 5,
        ..Completion::default()
    };
    let editor = CodeEditor {
        completions: Some(Completions {
            start: 5,
            items: Arc::new(vec![item]),
            ..Completions::default()
        }),
        ..Default::default()
    };
    let mut text = "flag.no".to_string();
    let picked = typed_into(&mut text, 7, &editor, vec![press(Key::Enter)]).1;
    assert_eq!((text.as_str(), picked), ("!flag", Some(0)));
}

#[test]
fn the_docs_of_the_chosen_completion_are_beside_the_list_only_if_it_has_any() {
    let mut editing = completing(Screen::new(vec2(900.0, 480.0)), completions(7, &[]));
    let mut draw = |doc: &str| {
        let mut list = completions(7, &["exp", "expm1"]);
        let item = &mut Arc::make_mut(&mut list.items)[0];
        (item.doc, item.detail) = (doc.to_string(), "(x: float) -> float".to_string());
        editing.editor.completions = Some(list);
        (editing.text, editing.selection) = ("x = np.ex\n".to_string(), (9, 9));
        let mut chosen = None;
        // A second apart, so that the list has faded in by the last.
        let frames = (0..3).map(|second| {
            let shot = editing.at(f64::from(second), vec![]);
            chosen = editing.coded().completing.or(chosen);
            shot
        });
        (frames.last().expect("drawn").texts().join("\n"), chosen)
    };
    let (visible, chosen) = draw("Return the exponential of `x`.");
    let docs = visible.contains("Return the exponential of");
    assert!(docs, "the docs were not visible in {visible}");
    assert_eq!(chosen, Some(0));
    let (visible, _) = draw("");
    assert!(!visible.contains("exponential"), "a pane was visible without docs in {visible}");
}

#[test]
fn a_completion_row_shows_its_kinds_glyph_its_matched_letters_its_label_detail_and_its_detail() {
    let mut list = completions(7, &["expm1", "exp"]);
    let items = Arc::make_mut(&mut list.items);
    (items[0].kind, items[0].label_detail) = (Some(CompletionKind::Function), "(x)".into());
    (items[0].detail, items[1].kind, items[1].deprecated) = ("float".into(), None, true);
    let mut editing = completing(pane(), list);
    let shot = (0..3).map(|second| editing.at(f64::from(second), vec![])).last().expect("drawn");
    let t = Theme::dark();
    assert_eq!(shot.find(crate::icon::FUNCTION).color, t.syntax.of(Token::Function));
    assert_eq!(shot.find(crate::icon::DOT_OUTLINE).color, t.subtle);
    let row = &shot.text_shape("expm1(x)float").galley.job;
    let faces: Vec<(&str, Color32)> =
        testing::sections(row).map(|(text, f)| (text, f.color)).collect();
    let expected = [("ex", t.accent), ("pm1", t.text), ("(x)", t.muted), ("float", t.subtle)];
    assert_eq!(faces, expected);
    assert_eq!(row.sections[0].format.font_id.family, theme::mono_semibold());
    let struck = &shot.text_shape("exp").galley.job.sections;
    assert!(struck.iter().all(|s| s.format.strikethrough.width > 0.0), "{struck:?}");
}

#[test]
fn the_chosen_completions_rest_follows_the_caret_as_a_ghost_in_subtle() {
    let mut editing = completing(pane(), completions(7, &["exp", "expm1"]));
    editing.frame(vec![]);
    let shot = editing.frame(vec![press(Key::ArrowDown)]);
    assert_eq!(shot.find("pm1").color, Theme::dark().subtle);
    assert_eq!(editing.text, "x = np.ex\n");
}

#[test]
fn a_list_whose_only_item_is_the_whole_word_at_the_caret_does_not_open_before_the_word() {
    let mut editing = Editing::on(pane(), "import builtins\n", (0, 0));
    (editing.editor.completions, editing.focus) = (Some(completions(0, &["import"])), true);
    let shot = (0..3).map(|second| editing.at(f64::from(second), vec![])).last().expect("drawn");
    let texts = shot.texts();
    assert!(!texts.iter().any(|w| w.starts_with("importimport")), "{texts:?}");
    assert_eq!(texts.iter().filter(|w| w.contains("import")).count(), 1, "{texts:?}");
}

#[test]
fn a_list_inside_a_word_draws_no_ghost_that_would_split_it() {
    let mut editing = Editing::on(pane(), "x = np.ex\n", (8, 8));
    (editing.editor.completions, editing.focus) = (Some(completions(7, &["exp", "expm1"])), true);
    editing.frame(vec![]);
    let shot = editing.frame(vec![]);
    assert!(!shot.has("xp"), "a ghost was drawn inside ex");
}

/// An editor whose list at `np.ex` has items with `docs`.
fn dwelling(docs: &[&str], resolving: bool) -> Editing {
    let mut list = completions(7, &["exp", "expm1", "expand_dims"]);
    for (item, doc) in Arc::make_mut(&mut list.items).iter_mut().zip(docs) {
        (item.doc, item.resolving) = (doc.to_string(), resolving && doc.is_empty());
    }
    completing(Screen::new(vec2(900.0, 480.0)), list)
}

#[test]
fn a_completions_docs_wait_for_the_choice_to_rest_and_then_follow_it() {
    let mut editing = dwelling(&["Exponent.", "Minus one.", ""], false);
    // A new card is drawn unseen in its first frame, which sizes it.
    let mut shows = |time: f64, events| {
        editing.at(time, events);
        let shot = editing.at(time + 0.01, vec![]);
        ["Exponent.", "Minus one."].map(|doc| shot.has(doc))
    };
    assert_eq!(shows(10.0, vec![]), [false, false]);
    assert_eq!(shows(10.2, vec![press(Key::ArrowDown)]), [false, false]);
    assert_eq!(shows(10.4, vec![]), [false, false], "the move to expm1 started a new dwell");
    assert_eq!(shows(10.6, vec![]), [false, true]);
    assert_eq!(shows(10.7, vec![press(Key::ArrowUp)]), [true, false], "the docs stick");
    assert_eq!(
        shows(10.8, vec![press(Key::ArrowUp)]),
        [false, false],
        "a row without docs hides them"
    );
    assert_eq!(shows(10.9, vec![press(Key::ArrowDown)]), [true, false]);
}

#[test]
fn a_completion_whose_docs_are_resolving_shows_a_waiting_card_after_the_dwell() {
    let mut editing = dwelling(&[""], true);
    assert!(!editing.at(10.0, vec![]).has("Resolving…"));
    editing.at(10.5, vec![]);
    assert!(editing.at(10.51, vec![]).has("Resolving…"));
}

#[test]
fn a_completions_docs_keep_a_gap_from_the_windows_edge() {
    let doc = "Calculate the exponential of all elements in the input array, element by element, and return it.";
    let mut list = completions(7, &["exp"]);
    Arc::make_mut(&mut list.items)[0].doc = doc.to_string();
    let mut editing = completing(Screen::new(vec2(560.0, 480.0)), list);
    editing.at(10.0, vec![]);
    editing.at(10.5, vec![]);
    let shot = editing.at(10.51, vec![]);
    let t = Theme::dark();
    let words = shot.texts.iter().find(|p| p.text.starts_with("Calculate")).expect("the docs").rect;
    // The card is each rect around its words, short of the window's ground.
    let card = shot.rects().map(|r| r.rect).filter(|r| r.contains_rect(words) && r.width() < 560.0);
    let right = card.map(|r| r.right()).fold(f32::MIN, f32::max);
    assert!(right > words.right(), "no card around the docs at {words:?}");
    assert!(
        right <= 560.0 - t.gap + 0.5,
        "the card reaches {right}, within a gap of the window's edge"
    );
}

#[test]
fn escape_closes_the_list_and_leaves_the_text_focused() {
    let mut editing = completing(pane(), completions(7, &["exp", "expm1"]));
    let mut visible = Vec::new();
    let escape = press(Key::Escape);
    for events in [vec![], vec![], vec![escape], vec![Event::Text("p".into())], vec![]] {
        editing.focus = visible.len() < 2;
        visible.push(editing.frame(events).has("expm1"));
    }
    assert_eq!(editing.text, "x = np.exp\n");
    assert_eq!(visible[1..], [true, false, false, false]);
}

/// Collects each image of texture `n` that `shot` draws as its rectangle, in paint order.
fn images(shot: &Screenshot, n: u64) -> Vec<Rect> {
    let drawn = shot.meshes().filter(|mesh| mesh.texture_id == egui::TextureId::User(n));
    drawn.map(|mesh| mesh.calc_bounds()).collect()
}

/// Makes a loader that gives a texture to each image's source or fence's text that `sizes` names, and none to the rest.
fn sized<'a>(
    sizes: &'a [(&'a str, egui::Vec2)],
) -> impl FnMut(&egui::Context, Request<'_>) -> ImageState + 'a {
    move |_, request| {
        let source = match request {
            Request::Image(source) | Request::Media(source, _) => source,
            Request::Fence(fence) => fence.text,
        };
        match sizes.iter().position(|(name, _)| *name == source) {
            Some(n) => ImageState::Ready(egui::TextureId::User(n as u64), sizes[n].1),
            None => ImageState::Unshown,
        }
    }
}

#[test]
fn the_images_of_a_paragraph_lie_in_a_row_and_one_too_wide_is_scaled_to_fit() {
    let text = "Before\n![a](a.png) ![b](b.png) ![c](c.png)\nafter";
    let sizes = [
        ("a.png", vec2(100.0, 50.0)),
        ("b.png", vec2(120.0, 60.0)),
        ("c.png", vec2(2000.0, 1000.0)),
    ];
    let mut document = Document::page(text);
    let shot = draw_pane(|ui| _ = document.show_with(ui, 0.0, &mut sized(&sizes)));
    let [a, b, c] = [0, 1, 2].map(|n| images(&shot, n)[0]);
    assert_eq!((a.size(), b.size()), (sizes[0].1, sizes[1].1));
    assert_eq!(a.top(), b.top());
    assert!(b.left() > a.right(), "{a:?} {b:?}");
    assert!(c.top() > a.bottom(), "the widest starts a row of its own: {c:?}");
    assert!((c.width() - 640.0).abs() < 1.0 && (c.height() - 320.0).abs() < 1.0, "{c:?}");
    assert!(shot.find("Before").rect.bottom() <= a.top(), "{shot:?}");
    assert!(shot.find("after").rect.top() >= c.bottom(), "{shot:?}");
}

#[test]
fn a_fence_draws_the_callers_image_once_the_caller_has_it_and_its_code_until_then_or_without_it() {
    let text = "Before\n\n```mermaid\nflowchart LR\n    a --> b\n```\n\nafter";
    let code = "flowchart LR\n    a --> b";
    let sizes = [(code, vec2(200.0, 80.0))];
    let mut document = Document::page(text);
    let shot = draw_pane(|ui| {
        fenced(ui);
        _ = document.show_with(ui, 0.0, &mut sized(&sizes));
    });
    let diagram = images(&shot, 0)[0];
    assert_eq!(diagram.size(), sizes[0].1);
    assert!(!shot.has(code), "{shot:?}");
    assert!(shot.find("after").rect.top() >= diagram.bottom(), "{shot:?}");
    for state in [ImageState::Waiting, ImageState::Unshown] {
        let mut document = Document::page(text);
        let shot = draw_pane(|ui| {
            fenced(ui);
            _ = document.show_with(ui, 0.0, &mut |_, _| state.clone());
        });
        assert!(shot.has(code) && images(&shot, 0).is_empty(), "{shot:?}");
    }
}

#[test]
fn every_fence_with_a_language_is_requested_with_its_hash_and_an_image_named_mermaid_is_an_image() {
    let text = "```mermaid\nflowchart LR\n```\n\n```rust\nfn main() {}\n```\n\n```\nplain\n```\n\n\
        ![](mermaid:flowchart%20LR)";
    let mut requests = Vec::new();
    let mut document = Document::page(text);
    let dark = Theme::dark().diagram();
    draw_pane(|ui| {
        fenced(ui);
        _ = document.show_with(ui, 0.0, &mut |_, request| {
            requests.push(match request {
                Request::Image(source) => format!("image {source}"),
                Request::Media(source, media) => format!("{media:?} {source}"),
                Request::Fence(fence) => {
                    assert_eq!(fence.hash, egui::util::hash((fence.lang, fence.text)));
                    assert_eq!(fence.colors, dark);
                    format!("{:?} {}", fence.lang, fence.text)
                }
            });
            ImageState::Unshown
        })
    });
    let expected = ["Mermaid flowchart LR", "Rust fn main() {}", "image mermaid:flowchart%20LR"];
    assert_eq!(requests, expected);
}

#[test]
fn an_image_that_does_not_show_is_its_alt_text_or_else_its_source() {
    let text = "![a chart of sales](chart.png)\n\n![](diagram.png)";
    let shot = read(text);
    assert!(shot.has("a chart of sales") && shot.has("diagram.png"), "{shot:?}");
}

#[test]
fn a_click_on_an_image_gives_the_link_around_it_or_else_its_own_source() {
    let text = "[![logo](logo.png)](https://example.com) ![chart](chart.png)";
    let sizes = [("logo.png", vec2(40.0, 40.0)), ("chart.png", vec2(80.0, 40.0))];
    let screen = pane();
    let mut document = Document::page(text);
    screen.draw(Vec::new(), |ui| _ = document.show_with(ui, 0.0, &mut sized(&sizes)));
    let shot = draw_pane(|ui| _ = Document::page(text).show_with(ui, 0.0, &mut sized(&sizes)));
    let (logo, chart) = (images(&shot, 0)[0], images(&shot, 1)[0]);
    let mut click = |pos| {
        let mut target = None;
        screen.click(pos, |ui| {
            target = target.take().or(document.show_with(ui, 0.0, &mut sized(&sizes)));
        });
        target
    };
    assert_eq!(click(chart.center()), Some("chart.png".to_string()));
    assert_eq!(click(logo.center()), Some("https://example.com".to_string()));
}

#[test]
fn a_video_is_a_card_of_its_name_and_what_the_caller_knows_and_a_click_on_it_gives_its_source() {
    let text = "Intro\n\n<video controls>\n<source src=\"clips/run.mp4\">\nNo video here.\n</video>\n\n\
        In a line <video src=\"b.mp4\">Not here either.</video> it goes on.\n\nOutro";
    let answer = |_: &egui::Context, request: Request<'_>| match request {
        Request::Media("clips/run.mp4", crate::Media::Video) => {
            ImageState::Media(Some("MPEG-4 video, 0:12".into()))
        }
        _ => ImageState::Unshown,
    };
    let screen = pane();
    let mut document = Document::page(text);
    screen.draw(Vec::new(), |ui| _ = document.show_with(ui, 0.0, &mut answer.clone()));
    let shot = draw_pane(|ui| _ = Document::page(text).show_with(ui, 0.0, &mut answer.clone()));
    assert!(shot.has("run.mp4") && shot.has("MPEG-4 video, 0:12"), "{shot:?}");
    assert!(!shot.has("No video here.") && !shot.has("Not here either."), "{shot:?}");
    assert!(shot.find("Outro").rect.top() > shot.find("run.mp4").rect.bottom());
    let mut target = None;
    screen.click(shot.find("run.mp4").rect.center(), |ui| {
        target = target.take().or(document.show_with(ui, 0.0, &mut answer.clone()));
    });
    assert_eq!(target.as_deref(), Some("clips/run.mp4"));
}

#[test]
fn an_img_of_raw_html_is_requested_by_its_source_and_set_at_the_width_that_it_gives() {
    let text =
        "<img src=\"logo.png\" width=\"100\">\n\nText <img src=\"b.png\" height=\"20\"> after";
    let sizes = [("logo.png", vec2(400.0, 200.0)), ("b.png", vec2(40.0, 40.0))];
    let mut requests = Vec::new();
    let mut document = Document::page(text);
    let shot = draw_pane(|ui| {
        _ = document.show_with(ui, 0.0, &mut |ctx, request| {
            if let Request::Image(source) = request {
                requests.push(source.to_string());
            }
            sized(&sizes)(ctx, request)
        })
    });
    assert_eq!(requests, ["logo.png", "b.png"]);
    let (logo, b) = (images(&shot, 0)[0], images(&shot, 1)[0]);
    assert_eq!((logo.size(), b.size()), (vec2(100.0, 50.0), vec2(20.0, 20.0)));
    assert!(shot.has("Text") && shot.has("after"), "{shot:?}");
    assert!(!shot.texts().iter().any(|text| text.contains('<')), "{shot:?}");
}

#[test]
fn a_hard_break_between_images_starts_a_new_line_of_the_row_and_a_space_does_not() {
    let sizes = [("a.png", vec2(40.0, 20.0)), ("b.png", vec2(40.0, 20.0))];
    for (text, broken) in [
        ("<img src=\"a.png\"><br><img src=\"b.png\">", true),
        ("![a](a.png)\\\n![b](b.png)", true),
        ("![a](a.png) ![b](b.png)", false),
    ] {
        let mut document = Document::page(text);
        let shot = draw_pane(|ui| _ = document.show_with(ui, 0.0, &mut sized(&sizes)));
        let (a, b) = (images(&shot, 0)[0], images(&shot, 1)[0]);
        assert_eq!(b.top() > a.bottom(), broken, "{text}: {a:?} {b:?}");
        assert_eq!(a.left(), if broken { b.left() } else { a.left() }, "{text}");
    }
}

#[test]
fn a_centered_paragraph_of_raw_html_centers_its_images_and_words() {
    let text = "<p align=\"center\">\n  <img src=\"a.png\">\n</p>\n\n<h1 align=\"center\">Title</h1>\n\nLeft";
    let sizes = [("a.png", vec2(100.0, 50.0))];
    let mut document = Document::page(text);
    let shot = draw_pane(|ui| _ = document.show_with(ui, 0.0, &mut sized(&sizes)));
    let middle = shot.find("Left").rect.left() + 320.0;
    let a = images(&shot, 0)[0];
    assert!((a.center().x - middle).abs() < 2.0, "{a:?} about {middle}");
    let title = shot.find("Title").rect;
    assert!((title.center().x - middle).abs() < 2.0, "{title:?} about {middle}");
    assert!(title.height() > shot.find("Left").rect.height(), "{title:?}");
}

#[test]
fn a_details_shows_its_summary_and_a_click_on_it_shows_what_it_folds() {
    let text = "<details>\n<summary>More</summary>\n\nHidden words\n\n</details>\n\nAfter";
    let screen = pane();
    let mut document = Document::page(text);
    let shot = screen.draw(Vec::new(), |ui| _ = document.show_with(ui, 0.0, &mut sized(&[])));
    assert!(shot.has("More") && shot.has("After") && !shot.has("Hidden words"), "{:?}", shot);
    let after = shot.find("After").rect.top();
    screen.click(shot.at("More"), |ui| _ = document.show_with(ui, 0.0, &mut sized(&[])));
    let shot = screen.draw(Vec::new(), |ui| _ = document.show_with(ui, 0.0, &mut sized(&[])));
    assert!(shot.has("Hidden words"), "{:?}", shot);
    assert!(shot.find("After").rect.top() > after, "{:?}", shot);
}

#[test]
fn an_open_details_without_a_summary_shows_its_words_under_details() {
    let shot = read("<details open>\n\nShown\n\n</details>");
    assert!(shot.find("Details").rect.bottom() <= shot.find("Shown").rect.top(), "{shot:?}");
}

#[test]
fn lists_breaks_and_rules_of_raw_html_are_set_as_markdown_sets_them() {
    let text = "<ul><li>one</li><li>two</li></ul>\n\n<ol start=\"3\"><li>three</li></ol>\n\n\
        Line<br>\nnext\n\n<hr>\n\n<dl><dt>Term</dt><dd>Meaning</dd></dl>\n\n<!-- hidden -->";
    let shot = read(text);
    for word in ["•", "one", "two", "3.", "three", "Term", "Meaning"] {
        assert!(shot.has(word), "{word} in {:?}", shot.texts());
    }
    assert!(shot.find("two").rect.top() > shot.find("one").rect.top(), "{shot:?}");
    assert!(shot.find("Meaning").rect.left() > shot.find("Term").rect.left(), "{shot:?}");
    assert!(shot.has("Line\nnext") && !shot.starts("<!--"), "{shot:?}");
}

#[test]
fn bold_italic_and_underlined_raw_html_set_their_words_in_those_faces() {
    let text = "<b>bold</b> <i>slant</i> <u>under</u> plain";
    let shot = read(text);
    let job = &shot.text_shape("bold slant under plain").galley.job;
    let formats: Vec<_> = testing::sections(job).collect();
    let format = |word| {
        formats
            .iter()
            .find(|(text, _)| text.trim() == word)
            .unwrap_or_else(|| panic!("{formats:?}"))
            .1
    };
    assert_eq!(format("bold").font_id.family, theme::semibold());
    assert!(format("slant").italics && !format("plain").italics);
    assert!(format("under").underline.width > 0.0 && format("plain").underline.width == 0.0);
}

/// The text, selection and look of an editor that is drawn frame after frame on one screen.
struct Editing {
    screen: Screen,
    text: String,
    selection: (usize, usize),
    editor: CodeEditor,
    /// The id of the editor.
    id: Id,
    /// Whether each frame asks for the editor's focus before drawing it.
    focus: bool,
    /// The number of splices that the frames have reported.
    edits: usize,
    /// The char of the last right click whose menu's Rename Symbol… was picked.
    rename: Option<usize>,
    /// What the last frame reported.
    coded: Option<CodeResponse>,
    /// The scope that the editor draws in.
    tab: Option<Id>,
    /// The results of the find of the editor in each scope.
    results: std::collections::HashMap<Option<Id>, FindResults>,
    /// Whether the requests of a find wait without a result.
    find_waits: bool,
}

impl Editing {
    /// Returns an editor of `text` on `screen` in the default look, not yet drawn.
    fn on(screen: Screen, text: &str, selection: (usize, usize)) -> Editing {
        let (text, editor) = (text.into(), CodeEditor::default());
        let (id, focus, edits, rename, coded) = (Id::NULL, false, 0, None, None);
        let (tab, results, find_waits) = (None, Default::default(), false);
        Editing {
            screen,
            text,
            selection,
            editor,
            id,
            focus,
            edits,
            rename,
            coded,
            tab,
            results,
            find_waits,
        }
    }

    /// Returns an editor of `text` on the reference window, drawn once and then focused.
    fn new(text: &str, selection: (usize, usize)) -> Editing {
        let mut editing = Editing::on(Screen::new(WINDOW), text, selection);
        editing.frame(Vec::new());
        editing.screen.ctx.memory_mut(|m| m.request_focus(editing.id));
        editing.frame(Vec::new());
        editing
    }

    fn frame(&mut self, events: Vec<Event>) -> Screenshot {
        self.blocked(events, &mut |_, _| {})
    }

    /// Draws a frame of `events` with `block` under each band, and returns what it painted.
    fn blocked(&mut self, events: Vec<Event>, block: &mut dyn FnMut(&mut Ui, usize)) -> Screenshot {
        let input = testing::input_at(self.screen.size, events);
        self.draw(input, block).0
    }

    /// Draws a frame of `events` at `time` seconds, and returns what it painted.
    fn at(&mut self, time: f64, events: Vec<Event>) -> Screenshot {
        let input =
            egui::RawInput { time: Some(time), ..testing::input_at(self.screen.size, events) };
        self.draw(input, &mut |_, _| {}).0
    }

    /// Draws a frame of `events`, and returns the output that it sends to the platform.
    fn output(&mut self, events: Vec<Event>) -> egui::PlatformOutput {
        self.draw(testing::input_at(self.screen.size, events), &mut |_, _| {}).1
    }

    fn draw(
        &mut self,
        input: egui::RawInput,
        block: &mut dyn FnMut(&mut Ui, usize),
    ) -> (Screenshot, egui::PlatformOutput) {
        let Editing {
            screen,
            text,
            selection,
            editor,
            id,
            focus,
            edits,
            rename,
            coded,
            tab,
            results,
            find_waits,
        } = self;
        let results = results.entry(*tab).or_default();
        screen.run(input, |ui| {
            let mut scoped = tab.map(|tab| ui.new_child(egui::UiBuilder::new().id_salt(tab)));
            let ui = scoped.as_mut().unwrap_or(ui);
            if *focus {
                ui.memory_mut(|m| m.request_focus(ui.scope_id().with("code")));
            }
            let runs = Lexing::new(editor.lang, Fences::default());
            editor.find_results = results.clone();
            let drawn =
                testing::typing(text, |t| editor.show_with_blocks(ui, t, selection, &runs, block));
            if !*find_waits {
                testing::run_find(&drawn.find_requests, results);
            }
            *edits += drawn.edits.len() + usize::from(drawn.replaced.is_some());
            (*id, *rename) = (drawn.response.id, drawn.rename.or(*rename));
            *coded = Some(drawn);
        })
    }

    /// Returns what the last frame reported.
    fn coded(&self) -> &CodeResponse {
        self.coded.as_ref().expect("a frame was drawn")
    }

    /// The frame after `events`, drawn once a search or a replace they started has ended and its matches are answered.
    fn pressed(&mut self, events: Vec<Event>) -> Screenshot {
        self.frame(events);
        while (self.frame(Vec::new()))
            .texts
            .iter()
            .any(|p| p.text == "Searching…" || p.text == "Replacing…")
        {}
        self.frame(Vec::new())
    }

    fn click(&mut self, face: &str) -> Screenshot {
        let at = self.frame(Vec::new()).find(face).rect.center();
        self.pressed(testing::click(at))
    }

    /// The painted text, including changes egui makes to selected glyphs.
    fn galley(&mut self) -> Arc<egui::Galley> {
        self.frame(Vec::new()).text_shape(&self.text).galley.clone()
    }

    /// The byte ranges shaded as matches.
    fn shaded(&mut self) -> Vec<(usize, usize)> {
        (self.galley().job.sections.iter())
            .filter(|s| s.format.background != Color32::TRANSPARENT)
            .map(|s| (usize::from(s.byte_range.start), usize::from(s.byte_range.end)))
            .collect()
    }
}

#[test]
fn a_click_or_a_press_released_later_moves_the_editors_caret_and_a_drag_selects_from_its_press() {
    let text = "abcdefghijkl";
    let at =
        Editing::new(text, (0, 0)).frame(Vec::new()).find(text).rect.center() + vec2(30.0, 8.0);
    let pressed = vec![Event::PointerMoved(at), testing::button(at, true)];
    let released = |by: f32| vec![testing::button(at + vec2(by, 0.0), false)];
    let moved = (1..=4).map(|step| vec![Event::PointerMoved(at + vec2(10.0 * step as f32, 0.0))]);
    let drag = [vec![pressed.clone()], moved.collect(), vec![released(40.0)]].concat();
    for (gesture, frames, selects) in [
        ("click", vec![testing::click(at)], false),
        ("later", vec![pressed.clone(), Vec::new(), released(0.0)], false),
        ("drag", drag, true),
    ] {
        let mut editing = Editing::new(text, (0, 0));
        for events in frames {
            editing.frame(events);
        }
        editing.frame(Vec::new());
        let (anchor, head) = editing.selection;
        let selection = editing.selection;
        assert!(
            anchor > 0 && (head > anchor) == selects && head >= anchor,
            "{gesture}: {selection:?}"
        );
    }
}

#[test]
fn a_fixed_text_shows_its_caret_where_it_is_clicked_as_an_editable_one_does() {
    let carets = |fixed: bool| {
        let mut editing = Editing::new("abcdefghijkl", (0, 0));
        editing.editor.fixed = fixed;
        let shot = editing.click("abcdefghijkl");
        let ctx = &editing.screen.ctx;
        let stroke = ctx.style_of(ctx.theme()).visuals.text_cursor.stroke;
        let carets = shot.segments().filter(|(_, drawn)| **drawn == stroke);
        carets.map(|(points, _)| points[0].x).collect::<Vec<_>>()
    };
    let editable = carets(false);
    assert_eq!(editable.len(), 1, "{editable:?}");
    assert_eq!(carets(true), editable);
}

#[test]
fn selected_code_keeps_its_syntax_colors_under_its_neutral_background() {
    for palette in [ThemePreference::Dark, ThemePreference::Light] {
        for fixed in [false, true] {
            let text = "def café(x: float):\n    return \"été\" + str(x * 2)\n";
            let mut editing = Editing::new(text, (0, 0));
            editing.screen.ctx.set_theme(palette);
            editing.editor = CodeEditor { lang: Some(Lang::Python), fixed, ..Default::default() };
            let colors = |galley: &egui::Galley| {
                let rows = galley.rows.iter().map(|row| &row.visuals);
                let glyphs =
                    rows.flat_map(|row| &row.mesh.vertices[row.glyph_vertex_range.clone()]);
                glyphs.map(|vertex| vertex.color).collect::<Vec<_>>()
            };
            // A text lays out each line apart and shades its selection behind the text.
            let drawn = |editing: &mut Editing| {
                let shot = editing.frame(Vec::new());
                let neutral = palette_under(palette).selected_code();
                let shaded = shot.rects().any(|rect| rect.fill == neutral);
                (shot.text_shape("def café(x: float):").galley.clone(), shaded)
            };
            let unselected = colors(&drawn(&mut editing).0);
            let distinct = unselected.iter().collect::<HashSet<_>>().len();
            assert!(distinct > 1, "syntax has distinct colors");
            let neutral = palette_under(palette).selected_code();
            let end = text.chars().count();
            for selection in [(0, end), (end, 0), (4, 8)] {
                editing.selection = selection;
                let (selected, shaded) = drawn(&mut editing);
                let case = format!("{palette:?}, fixed={fixed}, {selection:?}");
                assert_eq!(colors(&selected), unselected, "{case}");
                let vertices = selected.rows.iter().flat_map(|row| &row.visuals.mesh.vertices);
                let washed = vertices.into_iter().any(|vertex| vertex.color == neutral);
                assert!(shaded || washed, "the selection has a neutral background");
            }
        }
    }
}

#[test]
fn search_matches_draw_in_the_accent_and_the_match_the_selection_is_on_in_gold() {
    for palette in [ThemePreference::Dark, ThemePreference::Light] {
        let text = "def foo():\n    return \"foo\"\nfoo()";
        let mut editing = Editing::new(text, (4, 7));
        editing.screen.ctx.set_theme(palette);
        editing.editor.lang = Some(Lang::Python);
        editing.pressed(vec![chord(Key::F, Modifiers::COMMAND)]);
        let t = palette_under(palette);
        let (accent, gold) = (t.accent, t.found_current_text);
        let current = 4..7;
        let matches: Vec<_> = text.match_indices("foo").map(|(at, _)| at..at + 3).collect();
        for focused in [false, true] {
            if focused {
                editing.screen.ctx.memory_mut(|memory| memory.request_focus(editing.id));
            }
            // Each line is its own text, its matches counted from its first char.
            let shot = editing.frame(Vec::new());
            let mut first = 0;
            for line in text.split('\n') {
                let galley = shot.text_shape(line).galley.clone();
                for range in
                    matches.iter().filter(|m| (first..first + line.len()).contains(&m.start))
                {
                    let section = galley
                        .job
                        .sections
                        .iter()
                        .find(|s| usize::from(s.byte_range.start) == range.start - first)
                        .expect("a match's section");
                    let (color, background) = match *range == current {
                        true => (gold, t.found_current),
                        false => (accent, t.found()),
                    };
                    assert_eq!(
                        (section.format.color, section.format.background),
                        (color, background),
                        "{palette:?}, editor focused={focused}, match {range:?}"
                    );
                }
                let mut at = first;
                for row in &galley.rows {
                    for glyph in &row.glyphs {
                        if matches.iter().any(|range| range.contains(&at)) {
                            let color = if current.contains(&at) { gold } else { accent };
                            assert_eq!(
                                row.visuals.mesh.vertices[glyph.first_vertex as usize].color, color,
                                "{palette:?}, editor focused={focused}, char {at}"
                            );
                        }
                        at += 1;
                    }
                }
                first += line.len() + 1;
            }
        }
    }
}

#[test]
fn find_opens_filled_with_the_selection_counting_and_shading_its_matches() {
    let mut editing = Editing::new("sigma = sigma * sigmas", (0, 5));
    let frame = editing.pressed(vec![chord(Key::F, Modifiers::COMMAND)]);
    assert!(frame.has("sigma"), "the query: {frame:?}");
    assert!(frame.has("1 of 3"), "the count: {frame:?}");
    assert_eq!(editing.shaded(), [(0, 5), (8, 13), (16, 21)]);
}

#[test]
fn find_steps_the_selection_through_its_matches_and_wraps_at_either_end() {
    let mut editing = Editing::new("sigma = sigma * sigmas", (0, 5));
    editing.pressed(vec![chord(Key::F, Modifiers::COMMAND)]);
    let shift = Modifiers::SHIFT;
    let steps = [
        (press(Key::Enter), (8, 13), "2 of 3"),
        (chord(Key::G, Modifiers::COMMAND), (16, 21), "3 of 3"),
        (press(Key::Enter), (0, 5), "1 of 3"),
        (chord(Key::Enter, shift), (16, 21), "3 of 3"),
        (chord(Key::G, Modifiers::COMMAND | shift), (8, 13), "2 of 3"),
    ];
    for (key, selection, count) in steps {
        let frame = editing.pressed(vec![key.clone()]);
        assert_eq!(editing.selection, selection, "after {key:?}");
        assert!(frame.has(count), "after {key:?}: {frame:?}");
    }
}

#[test]
fn case_whole_word_and_regular_expression_each_narrow_what_find_matches() {
    let mut editing = Editing::new("Sigma sigma sigmas", (6, 11));
    let frame = editing.pressed(vec![chord(Key::F, Modifiers::COMMAND)]);
    assert!(frame.has("2 of 3"), "{frame:?}");
    let frame = editing.click("Aa");
    assert!(frame.has("1 of 2"), "matching case: {frame:?}");
    let frame = editing.click("ab");
    assert!(frame.has("1 of 1"), "whole words: {frame:?}");

    let mut editing = Editing::new("sig1a sigma", (0, 0));
    editing.pressed(vec![chord(Key::F, Modifiers::COMMAND)]);
    let frame = editing.pressed(vec![Event::Text(r"sig\wa".into())]);
    assert!(frame.has("No matches"), "as typed: {frame:?}");
    let frame = editing.click(".*");
    assert!(frame.has("1 of 2"), "as a regular expression: {frame:?}");
    assert_eq!(editing.selection, (0, 5));
}

#[test]
fn up_and_down_in_the_find_box_walk_the_queries_that_ran_and_return_to_what_was_typed() {
    let mut editing = Editing::new("one two three", (0, 0));
    editing.pressed(vec![chord(Key::F, Modifiers::COMMAND)]);
    let all = chord(Key::A, Modifiers::COMMAND);
    editing.pressed(vec![Event::Text("one".into()), press(Key::Enter)]);
    editing.pressed(vec![all.clone(), Event::Text("two".into()), press(Key::Enter)]);
    editing.pressed(vec![all.clone(), Event::Text("thr".into())]);
    assert_eq!(editing.shaded(), [(8, 11)], "as typed, which never ran");
    let walk = [
        (Key::ArrowUp, [(4, 7)]),
        (Key::ArrowUp, [(0, 3)]),
        (Key::ArrowUp, [(0, 3)]),
        (Key::ArrowDown, [(4, 7)]),
        (Key::ArrowDown, [(8, 11)]),
    ];
    for (n, (key, shaded)) in walk.into_iter().enumerate() {
        editing.pressed(vec![press(key)]);
        assert_eq!(editing.shaded(), shaded, "after step {n}, {key:?}");
    }
    // A typed key ends the walk, so Down has no newer entry to go to.
    editing.pressed(vec![press(Key::ArrowUp)]);
    editing.pressed(vec![Event::Text("o".into())]);
    editing.pressed(vec![press(Key::ArrowDown)]);
    assert_eq!(editing.shaded(), [], "the query is still twoo, which matches nothing");
}

#[test]
fn a_new_find_takes_the_toggles_of_the_last_and_an_open_one_keeps_its_own() {
    let mut editing = Editing::new("Sigma sigma", (6, 11));
    editing.pressed(vec![chord(Key::F, Modifiers::COMMAND)]);
    let frame = editing.click("Aa");
    assert!(frame.has("1 of 1"), "matching case: {frame:?}");
    // Another tab's editor shares the window and opens its own find.
    editing.tab = Some(Id::unique("another tab"));
    editing.frame(Vec::new());
    editing.screen.ctx.memory_mut(|m| m.request_focus(editing.id));
    let frame = editing.pressed(vec![chord(Key::F, Modifiers::COMMAND)]);
    assert!(frame.has("1 of 1"), "the new find matches case too: {frame:?}");
    let frame = editing.click("Aa");
    assert!(frame.has("2 of 2"), "ignoring case: {frame:?}");
    editing.tab = None;
    let frame = editing.frame(Vec::new());
    assert!(frame.has("1 of 1"), "the first find still matches case: {frame:?}");
}

#[test]
fn find_and_replace_all_take_a_match_across_the_line_break_that_ends_a_window_whole() {
    // The tests read 64 bytes a window, so the first window ends at the break after the third line.
    let line = |c: &str| format!("{}\n", c.repeat(31));
    let text =
        format!("{}{}{}first\nsecond\n{}", line("a"), line("b"), &line("c")[..26], line("d"));
    let mut editing = Editing::new(&text, (0, 0));
    let replace = chord(Key::F, Modifiers::COMMAND | Modifiers::ALT);
    editing.pressed(vec![replace.clone()]);
    editing.click(".*");
    // The match runs on past the line after the window's end, which the window reads only by its overlap.
    let frame = editing.pressed(vec![Event::Text(r"t\nsecond\nd".into())]);
    assert!(frame.has("1 of 1"), "{frame:?}");
    editing.pressed(vec![replace]);
    editing.pressed(vec![Event::Text("T S".into())]);
    editing.click("Replace all");
    assert_eq!(editing.text, text.replace("t\nsecond\nd", "T S"));
}

#[test]
fn a_query_that_is_no_regular_expression_says_so_and_finds_nothing() {
    let mut editing = Editing::new("f(x)", (0, 0));
    editing.pressed(vec![chord(Key::F, Modifiers::COMMAND)]);
    editing.click(".*");
    editing.pressed(vec![Event::Text("(".into())]);
    let shot = editing.frame(Vec::new());
    let t = drawn_theme(&editing.screen.ctx);
    let shape = shot.text_shape("Not a regular expression");
    assert_eq!(shape.galley.job.sections[0].format.color, t.danger);
    assert_eq!(editing.shaded(), []);
}

#[test]
fn replace_changes_the_selected_match_and_selects_the_next_and_replace_all_every_one() {
    let mut editing = Editing::new("sigma = sigma * sigmas", (0, 5));
    let replace = chord(Key::F, Modifiers::COMMAND | Modifiers::ALT);
    let frame = editing.pressed(vec![replace.clone()]);
    assert!(frame.has("Replace all"), "the replace row: {frame:?}");
    // Again, from the query, into the replacement.
    editing.pressed(vec![replace]);
    editing.pressed(vec![Event::Text("tau".into())]);
    editing.pressed(vec![press(Key::Enter)]);
    assert_eq!(editing.text, "tau = sigma * sigmas");
    assert_eq!(editing.selection, (6, 11));
    editing.click("Replace all");
    assert_eq!(editing.text, "tau = tau * taus");
}

/// Opens the replace row over `editing` for `query` and types `with` into it.
fn replacing(editing: &mut Editing, query: &str, with: &str) -> Screenshot {
    let replace = chord(Key::F, Modifiers::COMMAND | Modifiers::ALT);
    editing.pressed(vec![replace.clone()]);
    editing.pressed(vec![chord(Key::A, Modifiers::COMMAND)]);
    editing.pressed(vec![Event::Text(query.into())]);
    editing.pressed(vec![replace]);
    editing.pressed(vec![Event::Text(with.into())])
}

/// Locates every `with` that `shot` previews as a replacement.
fn previews(shot: &Screenshot, with: &str) -> Vec<Rect> {
    let added = Theme::dark().added_text();
    let found = shot.texts.iter().filter(|text| text.text == with && text.color == added);
    found.map(|text| text.rect).collect()
}

#[test]
fn each_match_previews_its_replacement_after_it_until_the_find_closes() {
    let text = "sigma = sigma";
    let mut editing = Editing::new(text, (0, 0));
    let shot = replacing(&mut editing, "sigma", "tau");
    let boxes = previews(&shot, "tau");
    assert_eq!(boxes.len(), 2, "{shot:?}");
    let line = shot.text_shape(text);
    let glyph = |at: usize| line.galley.rows[0].glyphs[at].logical_rect();
    let touches = |a: f32, b: f32| (a - b).abs() < 1.0;
    assert!(touches(boxes[0].left(), line.pos.x + glyph(4).right()), "{boxes:?}");
    assert!(touches(boxes[0].right(), line.pos.x + glyph(5).left()), "{boxes:?}");
    assert!(touches(boxes[1].left(), line.pos.x + glyph(12).right()), "{boxes:?}");
    assert_eq!(editing.text, text);
    let shot = editing.pressed(vec![press(Key::Escape)]);
    assert!(previews(&shot, "tau").is_empty(), "{shot:?}");
}

#[test]
fn a_previewed_replacement_fills_in_the_groups_of_a_regular_expression() {
    let mut editing = Editing::new("x = 1\npen_id = 1", (0, 0));
    replacing(&mut editing, r"^(\w+)_id", "$1.id");
    let shot = editing.click(".*");
    assert_eq!(previews(&shot, "pen.id").len(), 1, "{shot:?}");
}

#[test]
fn a_match_of_a_line_break_previews_its_replacement_at_the_end_of_its_line() {
    let mut editing = Editing::new("ab\ncd", (0, 0));
    replacing(&mut editing, r"b\n", "-");
    let shot = editing.click(".*");
    let boxes = previews(&shot, "-");
    assert_eq!(boxes.len(), 1, "{shot:?}");
    assert!((boxes[0].center().y - shot.find("ab").rect.center().y).abs() < 1.0, "{boxes:?}");
}

#[test]
fn a_previewed_replacement_in_a_full_row_wraps_the_words_after_it() {
    let text = "pen ".repeat(40);
    let mut editing = Editing::on(Screen::new(vec2(400.0, 400.0)), &text, (0, 0));
    editing.frame(Vec::new());
    editing.screen.ctx.memory_mut(|m| m.request_focus(editing.id));
    let before = editing.frame(Vec::new()).text_shape(&text).galley.rows.len();
    let shot = replacing(&mut editing, "pen", "pencil");
    let line = shot.text_shape(&text);
    let boxes = previews(&shot, "pencil");
    assert!(line.galley.rows.len() > before);
    assert_eq!(boxes.len(), 40);
    let right = 400.0;
    assert!(boxes.iter().all(|b| b.right() <= right), "{boxes:?}");
    assert!(boxes.windows(2).all(|pair| !pair[0].shrink(1.0).intersects(pair[1])), "{boxes:?}");
}

#[test]
fn an_edit_during_a_search_starts_it_again_and_the_result_of_the_old_text_is_ignored() {
    let mut editing = Editing::new(&"sigma\n".repeat(1000), (0, 0));
    editing.pressed(vec![chord(Key::F, Modifiers::COMMAND)]);
    editing.find_waits = true;
    editing.frame(vec![Event::Text("sigma".into())]);
    assert!(editing.frame(Vec::new()).has("Searching…"), "a frame before the search ends");
    let old = editing.coded().find_requests.clone();
    testing::run_find(&old, editing.results.entry(None).or_default());
    editing.text.insert_str(0, "sigma ");
    assert!(editing.frame(Vec::new()).has("Searching…"), "the result is of the old text");
    editing.find_waits = false;
    let shot = editing.pressed(Vec::new());
    assert!(shot.has("1 of 1001"), "the count of the text as edited: {shot:?}");
    let sections = shot.text_shape("sigma sigma").galley.job.sections.len();
    assert_eq!((sections, editing.selection), (3, (0, 5)));
    assert!(editing.pressed(vec![press(Key::Enter)]).has("2 of 1001"));
    assert!(editing.pressed(vec![chord(Key::Enter, Modifiers::SHIFT)]).has("1 of 1001"));
}

#[test]
fn find_counts_the_chars_of_matches_in_the_windows_after_the_first_from_where_each_window_starts() {
    // Each line is 9 bytes but 5 chars, so a window that counted bytes or restarted at zero would select elsewhere.
    let mut editing = Editing::new(&"東京 x\n".repeat(40), (0, 0));
    editing.pressed(vec![chord(Key::F, Modifiers::COMMAND)]);
    let frame = editing.pressed(vec![Event::Text("x".into())]);
    assert!(frame.has("1 of 40"), "{frame:?}");
    for _ in 0..30 {
        editing.pressed(vec![press(Key::Enter)]);
    }
    assert_eq!(editing.selection, (5 * 30 + 3, 5 * 30 + 4));
}

#[test]
fn find_past_the_matches_it_keeps_searches_again_to_step_and_wrap_through_every_match() {
    let mut editing = Editing::new(&"a ".repeat(150), (0, 1));
    let frame = editing.pressed(vec![chord(Key::F, Modifiers::COMMAND)]);
    assert!(frame.has("1 of 150"), "{frame:?}");
    // The search kept the first 100 matches, the last of which starts at char 198.
    editing.selection = (198, 199);
    let frame = editing.pressed(vec![press(Key::Enter)]);
    assert_eq!(editing.selection, (200, 201));
    assert!(frame.has("101 of 150"), "{frame:?}");
    editing.selection = (298, 299);
    let frame = editing.pressed(vec![press(Key::Enter)]);
    assert_eq!(editing.selection, (0, 1));
    assert!(frame.has("1 of 150"), "{frame:?}");
    let frame = editing.pressed(vec![chord(Key::Enter, Modifiers::SHIFT)]);
    assert_eq!(editing.selection, (298, 299));
    assert!(frame.has("150 of 150"), "{frame:?}");
}

#[test]
fn replace_all_past_the_matches_that_find_keeps_replaces_every_match_in_one_change() {
    let mut editing = Editing::new(&"a ".repeat(150), (0, 1));
    editing.pressed(vec![chord(Key::F, Modifiers::COMMAND | Modifiers::ALT)]);
    editing.pressed(vec![chord(Key::F, Modifiers::COMMAND | Modifiers::ALT)]);
    editing.pressed(vec![Event::Text("b".into())]);
    editing.edits = 0;
    editing.click("Replace all");
    assert_eq!((editing.text == "b ".repeat(150), editing.edits), (true, 1));
}

#[test]
fn replace_all_is_one_change() {
    let mut editing = Editing::new("a b a b a", (0, 1));
    editing.pressed(vec![chord(Key::F, Modifiers::COMMAND | Modifiers::ALT)]);
    editing.edits = 0;
    editing.click("Replace all");
    assert_eq!((editing.text.as_str(), editing.edits), (" b  b ", 1));
}

#[test]
fn off_a_mac_ctrl_h_opens_replace_and_f3_steps() {
    let mut editing = Editing::new("ab ab", (0, 2));
    editing.screen.ctx.set_os(egui::os::OperatingSystem::Windows);
    let frame = editing.pressed(vec![chord(Key::H, Modifiers::COMMAND)]);
    assert!(frame.has("Replace all"), "{frame:?}");
    editing.pressed(vec![press(Key::F3)]);
    assert_eq!(editing.selection, (3, 5));
}

#[test]
fn tab_and_shift_tab_indent_and_dedent_every_selected_line_keeping_the_focus() {
    let text = "a = 1\nif a:\n    b = 2\nc = 3";
    // From the first line's start to the end of the third's.
    let mut editing = Editing::new(text, (0, 21));
    editing.pressed(vec![press(Key::Tab)]);
    assert_eq!(editing.text, "    a = 1\n    if a:\n        b = 2\nc = 3");
    assert_eq!(editing.selection, (0, 33), "the selection still holds the lines whole");
    assert!(editing.screen.ctx.memory(|m| m.has_focus(editing.id)), "the focus left the text");
    editing.pressed(vec![chord(Key::Tab, Modifiers::SHIFT)]);
    assert_eq!((editing.text.as_str(), editing.selection), (text, (0, 21)));
    editing.pressed(vec![chord(Key::Tab, Modifiers::SHIFT)]);
    assert_eq!(editing.text, "a = 1\nif a:\nb = 2\nc = 3", "a line with no indent stays");
    assert!(editing.screen.ctx.memory(|m| m.has_focus(editing.id)), "the focus left the text");
}

#[test]
fn enter_tab_and_backspace_type_and_delete_to_the_indents_of_their_language() {
    let python = Rules::commented("# ", Some(':'));
    let (none, markdown) = (Rules::default(), Rules::default());
    let yaml = Rules { width: 2, ..python };
    let cases = [
        // Enter keeps the line's indent, and adds one after a colon in Python.
        (Key::Enter, none, "    x = 1", (9, 9), "    x = 1\n    ", 14),
        (Key::Enter, python, "    if x:", (9, 9), "    if x:\n        ", 18),
        (Key::Enter, python, "def f():  ", (10, 10), "def f():  \n    ", 15),
        (Key::Enter, python, "    # done:", (11, 11), "    # done:\n    ", 16),
        (Key::Enter, markdown, "  - item:", (9, 9), "  - item:\n  ", 12),
        (Key::Enter, none, "    abc", (5, 6), "    a\n    c", 10),
        // Tab with nothing selected types spaces to the next indent.
        (Key::Tab, none, "ab\nx", (2, 2), "ab  \nx", 4),
        (Key::Tab, none, "ab  \nx", (4, 4), "ab      \nx", 8),
        // Backspace in an indent deletes back to the previous indent in Python.
        (Key::Backspace, python, "    ", (4, 4), "", 0),
        (Key::Backspace, python, "     ", (5, 5), "    ", 4),
        (Key::Backspace, python, "x\n        y", (10, 10), "x\n    y", 6),
        (Key::Backspace, python, "  ", (2, 2), "", 0),
        (Key::Backspace, Rules::commented("# ", None), "    ", (4, 4), "", 0),
        (Key::Backspace, python, "x = 1    ", (9, 9), "x = 1   ", 8),
        (Key::Backspace, python, "\t    ", (5, 5), "\t   ", 4),
        (Key::Backspace, python, "        ", (4, 8), "    ", 4),
        (Key::Backspace, markdown, "    ", (4, 4), "   ", 3),
        (Key::Backspace, none, "    ", (4, 4), "   ", 3),
        // YAML indents by two columns, and one more after a key with its value on the lines below.
        (Key::Enter, yaml, "- run:", (6, 6), "- run:\n  ", 9),
        (Key::Tab, yaml, "a", (1, 1), "a ", 2),
        (Key::Backspace, yaml, "    ", (4, 4), "  ", 2),
    ];
    for (key, rules, text, selection, edited, caret) in cases {
        let mut editing = Editing::new(text, selection);
        editing.editor.rules = rules;
        editing.pressed(vec![press(key)]);
        let after = (editing.text.as_str(), editing.selection);
        assert_eq!(after, (edited, (caret, caret)), "{key:?} in {text:?}");
    }
}

#[test]
fn cmd_slash_comments_the_selected_lines_at_their_shared_indent_and_uncomments_them() {
    let text = "def f():\n    x = 1\n\n        y = 2\n";
    // The body's lines whole, from x's line's start to the start of the line after y's.
    let mut editing = Editing::new(text, (9, 34));
    editing.editor.rules = Rules::commented("# ", Some(':'));
    let comment = chord(Key::Slash, Modifiers::COMMAND);
    editing.pressed(vec![comment.clone()]);
    assert_eq!(editing.text, "def f():\n    # x = 1\n\n    #     y = 2\n");
    editing.pressed(vec![comment.clone()]);
    assert_eq!(editing.text, text);

    let mut editing = Editing::new("# a\nb", (0, 5));
    editing.editor.rules = Rules::commented("# ", None);
    editing.pressed(vec![comment.clone()]);
    assert_eq!(editing.text, "# # a\n# b", "commented, since one was not");

    let mut editing = Editing::new("a\nb", (0, 3));
    editing.editor.rules = Rules::default();
    editing.pressed(vec![comment]);
    assert_eq!(editing.text, "a\nb");
}

#[test]
fn while_the_server_waits_an_editor_mutes_what_it_would_ask_and_rings_the_first() {
    let mut editing = naming("alpha beta", vec![NameSpan::going(0..5)]);
    (editing.editor.renames, editing.editor.waiting) = (true, true);
    let on_name = editing.char_at(2);
    editing.frame(testing::right_click(on_name));
    let shot = editing.frame(Vec::new());
    assert!(shot.has("Go to Definition") && shot.has("Rename Symbol…"), "{shot:?}");
    let go_to = testing::click(shot.find("Go to Definition").rect.center());
    assert_eq!(editing.go_to(go_to), None);
    editing.frame(testing::click(shot.find("Rename Symbol…").rect.center()));
    assert_eq!(editing.rename, None, "a muted rename takes no click");
    editing.frame(vec![press(Key::Escape)]);
    assert_eq!(editing.click_at(2, Modifiers::COMMAND), None);
    editing.selection = (2, 2);
    assert_eq!(editing.go_to(vec![press(Key::F12)]), None);
    editing.editor.waiting = false;
    assert_eq!(editing.go_to(vec![press(Key::F12)]), Some(0));
    assert_eq!(editing.click_at(2, Modifiers::COMMAND), Some(0));
}

#[test]
fn an_editors_right_click_keeps_the_selection_and_offers_what_can_be_done_there() {
    let mut editing = Editing::new("alpha beta\ngamma", (6, 10));
    editing.editor.names = vec![NameSpan::going(0..5)].into();
    editing.editor.keys = vec![LineKey::new(1, "Open in Preview")];
    let shot = editing.frame(Vec::new());
    let line = shot.texts.iter().find(|p| p.text.starts_with("alpha")).expect("the text").rect;
    let (width, height) = (line.width() / "alpha beta".len() as f32, line.height());
    let at = |col: usize, row: usize| {
        pos2(line.left() + width * (col as f32 + 0.5), line.top() + height * (row as f32 + 0.5))
    };
    // A frame between, as a person's hand gives one, so a menu closed the frame before is not taken to be open.
    let menu = |editing: &mut Editing, pos: Pos2| {
        editing.frame(Vec::new());
        editing.frame(testing::right_click(pos));
        editing.frame(Vec::new())
    };

    let shot = menu(&mut editing, at(8, 0));
    assert_eq!(editing.selection, (6, 10), "the selection kept");
    for (item, offered) in
        [("Cut", true), ("Copy", true), ("Paste", true), ("Go to Definition", false)]
    {
        assert_eq!(shot.has(item), offered, "{item}: {shot:?}");
    }
    assert!(!shot.has("Open in Preview"), "a key's action off its line");
    let copied = editing.copied(testing::click(shot.find("Cut").rect.center()));
    assert_eq!((copied, editing.text.as_str()), (vec!["beta".to_string()], "alpha \ngamma"));

    let shot = menu(&mut editing, at(2, 0));
    assert!(shot.has("Go to Definition") && !shot.has("Rename Symbol…"), "{shot:?}");
    editing.frame(vec![press(Key::Escape)]);
    editing.editor.renames = true;
    let shot = menu(&mut editing, at(8, 0));
    assert!(!shot.has("Rename Symbol…"), "a rename off a name: {shot:?}");
    editing.frame(vec![press(Key::Escape)]);
    let shot = menu(&mut editing, at(2, 0));
    editing.frame(testing::click(shot.find("Rename Symbol…").rect.center()));
    assert!(editing.rename.is_some_and(|at| (0..=5).contains(&at)), "{:?}", editing.rename);
    let shot = menu(&mut editing, at(2, 1));
    assert!(shot.has("Open in Preview") && !shot.has("Go to Definition"), "{shot:?}");
    editing.frame(vec![press(Key::Escape)]);
    Arc::make_mut(&mut editing.editor.names)[0].defines = true;
    let shot = menu(&mut editing, at(2, 0));
    let (goes, renames) = (shot.has("Go to Definition"), shot.has("Rename Symbol…"));
    assert!(!goes && renames, "at its definition: {shot:?}");
    editing.frame(vec![press(Key::Escape)]);
    let names = Arc::make_mut(&mut editing.editor.names);
    names[0] = NameSpan { defines: false, foreign: true, ..names[0].clone() };
    let shot = menu(&mut editing, at(2, 0));
    let (goes, renames) = (shot.has("Go to Definition"), shot.has("Rename Symbol…"));
    assert!(goes && !renames, "from a library: {shot:?}");
    editing.frame(vec![press(Key::Escape)]);
    editing.editor.keys =
        vec![LineKey { alternate: Some("Clear Output".into()), ..LineKey::new(0, "Run Test") }];
    let shot = menu(&mut editing, at(2, 0));
    let rows =
        ["Run Test", "Clear Output", "Go to Definition", "Cut"].map(|item| shot.find(item).rect);
    let gaps: Vec<f32> = rows.windows(2).map(|pair| pair[1].top() - pair[0].bottom()).collect();
    assert!(gaps[1] > gaps[0] + 4.0, "a separator after the line's actions: {gaps:?}");
    assert!(gaps[2] > gaps[0] + 4.0, "a separator before the clipboard's actions: {gaps:?}");
}

#[test]
fn a_cut_leaves_the_caret_at_the_selections_start_and_a_paste_is_typed_at_the_caret() {
    for (text, selection, event, edited, caret) in [
        ("alpha beta", (6, 10), Event::Cut, "alpha ", 6),
        ("ab", (1, 1), Event::Paste("xy".into()), "axyb", 3),
    ] {
        let mut editing = Editing::new(text, selection);
        editing.pressed(vec![event]);
        assert_eq!((editing.text.as_str(), editing.selection), (edited, (caret, caret)), "{text}");
    }
}

#[test]
fn a_copy_puts_the_selection_on_the_clipboard_and_leaves_the_text() {
    let mut editing = Editing::new("alpha beta", (0, 5));
    assert_eq!(editing.copied(vec![Event::Copy]), ["alpha"]);
    assert_eq!(editing.text, "alpha beta");
}

fn edited(text: &str, caret: usize, editor: &CodeEditor) -> Screenshot {
    let editing = Editing::on(Screen::new(WINDOW), text, (caret, caret));
    Editing { editor: editor.clone(), ..editing }.frame(Vec::new())
}

fn colored_runs(text: &str, editor: &CodeEditor) -> Vec<(String, Color32, bool)> {
    let shot = edited(text, 0, editor);
    let sections = testing::sections(&shot.text_shape(text).galley.job);
    sections.map(|(run, format)| (run.to_string(), format.color, format.italics)).collect()
}

#[test]
fn a_name_the_check_resolves_keeps_its_marks_color_over_the_lexers_guess() {
    let text = "v = Vector(n) + exp(n)";
    let face = |editor: &CodeEditor, name: &str| {
        (colored_runs(text, editor).into_iter())
            .find(|(run, ..)| run == name)
            .map(|(_, color, slanted)| (color, slanted))
    };
    let mut editor = CodeEditor { lang: Some(Lang::Python), ..Default::default() };
    let t = Theme::dark();
    assert_eq!(
        face(&editor, "Vector"),
        Some((t.syntax.of(Token::Function), false)),
        "a call, as written"
    );
    editor.regions = vec![(4..10, code::Meaning::Kind), (16..19, code::Meaning::Function)].into();
    assert_eq!(
        face(&editor, "Vector"),
        Some((t.syntax.of(Token::Type), true)),
        "a kind, as the check says"
    );
    assert_eq!(
        face(&editor, "exp"),
        Some((t.syntax.of(Token::Function), false)),
        "a call either way"
    );
}

#[test]
fn a_rust_attribute_is_drawn_apart_from_the_function_that_it_marks() {
    let text = "#[inline] fn f() {}";
    let editor = CodeEditor { lang: Some(Lang::Rust), ..Default::default() };
    let t = Theme::dark();
    let runs = colored_runs(text, &editor);
    let color = |name: &str| runs.iter().find(|(run, ..)| run == name).map(|(_, color, _)| *color);
    assert_eq!(color("#[inline]"), Some(t.syntax.of(Token::Decorator)));
    assert_ne!(t.syntax.of(Token::Decorator), t.syntax.of(Token::Function));
    assert_ne!(t.syntax.of(Token::Decorator), t.syntax.of(Token::Keyword));
}

// The editor keeps the layout of a text across frames, which a change of its regions bare must not keep.
#[test]
fn a_name_resolved_after_its_text_was_drawn_takes_its_color_on_the_next_frame() {
    let (text, t) = ("v = Vector(n)", Theme::dark());
    let mut editing = Editing::on(Screen::new(WINDOW), text, (0, 0));
    let mut color = |editor: CodeEditor| {
        editing.editor = editor;
        let shot = editing.frame(vec![]);
        let job = &shot.text_shape(text).galley.job;
        job.sections.iter().find(|s| usize::from(s.byte_range.start) == 4).map(|s| s.format.color)
    };
    let editor = CodeEditor { lang: Some(Lang::Python), ..Default::default() };
    assert_eq!(color(editor.clone()), Some(t.syntax.of(Token::Function)), "a call, as written");
    let editor = CodeEditor { regions: vec![(4..10, code::Meaning::Kind)].into(), ..editor };
    assert_eq!(color(editor), Some(t.syntax.of(Token::Type)), "a kind, as the check says");
}

/// Returns the lines `x0` to `x399`.
fn x_lines() -> String {
    (0..400).map(|k| format!("x{k}\n")).collect()
}

/// Returns the frame after the one that scrolls an editor of [`x_lines`] in `editor` to its end.
fn scrolled_to_the_end(editor: CodeEditor) -> Screenshot {
    let mut editing = Editing { editor, ..Editing::on(Screen::new(WINDOW), &x_lines(), (0, 0)) };
    editing.frame(vec![Event::PointerMoved((WINDOW * 0.5).to_pos2()), wheel(-100_000.0)]);
    editing.frame(vec![])
}

#[test]
fn a_header_stays_pinned_over_the_text_once_scrolled_past_and_other_text_scrolls_away() {
    let header = scrolled_to_the_end(CodeEditor { header: true, ..Default::default() });
    assert!(plain_words(&header).contains(&"x0"), "{:?}", plain_words(&header));
    let plain = scrolled_to_the_end(CodeEditor::default());
    assert!(!plain_words(&plain).contains(&"x0"), "{:?}", plain_words(&plain));
}

#[test]
fn a_text_scrolled_to_its_end_numbers_only_the_lines_in_sight_and_each_as_its_own() {
    let shot = scrolled_to_the_end(CodeEditor::default());
    let words = plain_words(&shot);
    assert!(words.contains(&"400") && !words.contains(&"2"), "{words:?}");
}

/// Records the y of `text` in each frame of the wheel's smoothing.
///
/// A view only jiggles at the end once the rest of a turn no longer pushes it past the end.
fn turn_ys(
    screen: &Screen,
    events: Vec<Event>,
    text: &str,
    draw: impl Fn(&mut Ui),
) -> Vec<Option<f32>> {
    let y = |shot: Screenshot| shot.has(text).then(|| shot.text_shape(text).pos.y);
    let mut ys = vec![y(screen.draw(events, &draw))];
    while screen.ctx.input(|i| i.is_scrolling()) {
        ys.push(y(screen.draw(vec![], &draw)));
    }
    ys
}

/// Scrolls `text` to its end and asserts that its line `last` stays still under turns of the wheel.
fn assert_still_at_the_end(text: &str, editor: &CodeEditor, last: &str) {
    let screen = Screen::new(WINDOW);
    let draw = |ui: &mut Ui| _ = editor.show(ui, &text.into(), &mut (0, 0), &());
    let pointer = Event::PointerMoved((WINDOW * 0.5).to_pos2());
    let jump = turn_ys(&screen, vec![pointer, wheel(-100_000.0)], last, draw);
    let rest = jump[jump.len() - 1];
    assert!(rest.is_some(), "{last:?} is out of sight at the end");
    for step in [1.0, 3.0, 7.0, 20.0] {
        let ys = turn_ys(&screen, vec![wheel(-step)], last, draw);
        assert!(ys.iter().all(|y| *y == rest), "{ys:?} from {rest:?} under {step}");
    }
}

#[test]
fn a_text_scrolled_to_its_end_holds_still_under_more_wheel() {
    assert_still_at_the_end(&x_lines(), &CodeEditor::default(), "x399");
}

#[test]
fn a_text_of_wrapped_lines_scrolled_to_its_end_holds_still_under_more_wheel() {
    let line =
        |k: usize| (0..k % 40 + 20).map(|w| format!("word{w}")).collect::<Vec<_>>().join(" ");
    let prose: String = (0..200).map(|k| format!("{}\n\n", line(k))).collect();
    let editor = CodeEditor { lang: Some(Lang::Markdown), ..Default::default() };
    // Each count of short lines at the end leaves a different row of a wrapped line at the top of the view.
    for short in 0..4 {
        assert_still_at_the_end(&(prose.clone() + &"-\n".repeat(short) + "end"), &editor, "end");
    }
}

#[test]
fn a_text_of_lines_cut_into_pieces_scrolled_to_its_end_holds_still_under_more_wheel() {
    let words = |k: usize| (0..k * 37 % 700 + 5).map(|w| format!("word{w}")).collect::<Vec<_>>();
    let text: String = (0..120).map(|k| format!("## {k}\n\n{}\n\n", words(k).join(" "))).collect();
    let editor = CodeEditor { lang: Some(Lang::Markdown), ..Default::default() };
    assert_still_at_the_end(&(text + "end"), &editor, "end");
}

// A row out of sight draws nothing but still takes its chars, or what a later row draws lands above its text.
#[test]
fn a_diagnostic_below_the_rows_in_sight_is_squiggled_under_its_own_text() {
    let start = x_lines().rfind("x399").expect("the last line");
    let error = code::Meaning::Error("no x399".into());
    let shot = scrolled_to_the_end(CodeEditor {
        regions: vec![(start..start + 4, error)].into(),
        ..Default::default()
    });
    let t = Theme::dark();
    let waves = squiggles(&shot, |color| color == t.danger);
    let wave = waves.first().expect("a squiggle on the last line").1;
    // Each line is its own text, so the start of the range is the start of its line.
    let shape = shot.text_shape("x399");
    let x = |at| shape.pos.x + shape.galley.pos_from_cursor(egui::text::CCursor::new(at)).left();
    assert!((wave.points[0].x - x(0)).abs() < 1.0, "{:?} at {start}", wave.points[0]);
}

#[test]
fn the_caret_lines_band_and_the_indent_guides_stand_behind_the_text() {
    let text = "def f():\n    if x:\n        y\n\n    z";
    let shot = edited(text, 12, &CodeEditor::default());
    let t = Theme::dark();
    let drawn = (shot.shapes.iter())
        .position(|c| matches!(&c.shape, Shape::Text(s) if s.galley.text() == "def f():"));
    let behind = &shot.shapes[..drawn.expect("the text painted")];
    let behind = Screenshot::new(behind.to_vec());
    let bands: Vec<Rect> =
        behind.rects().filter(|r| r.fill == t.current_line()).map(|r| r.rect).collect();
    assert_eq!(bands.len(), 1, "{bands:?}");
    let guides = behind.segments().filter(|(_, stroke)| stroke.color == t.line);
    let guides: Vec<f32> = guides.map(|(points, _)| points[0].x).collect();
    // One for `if`'s line, two for `y`'s, one for the blank line inside the block and one for `z`'s.
    assert_eq!(guides.len(), 5, "{guides:?}");
    assert!(guides[1] == guides[0] && guides[2] > guides[1], "{guides:?}");
}

#[test]
fn indent_guides_stand_at_each_indent_of_the_width_of_the_rules() {
    let guides = |rules: Rules| {
        let editor = CodeEditor { rules, ..CodeEditor::default() };
        let shot = edited("a:\n  b:\n    c", 0, &editor);
        let t = Theme::dark();
        let guides = shot.segments().filter(|(_, stroke)| stroke.color == t.line);
        let mut xs: Vec<f32> = guides.map(|(points, _)| points[0].x).collect();
        xs.dedup();
        xs
    };
    let two = Rules { width: 2, ..Rules::default() };
    let (narrow, wide) = (guides(two), guides(Rules::default()));
    assert_eq!(narrow.len(), 2, "one guide on `b`'s line and two on `c`'s: {narrow:?}");
    assert_eq!(wide.len(), 1, "one indent of four columns on `c`'s line: {wide:?}");
    assert!(narrow[0] == wide[0] && narrow[1] > narrow[0], "{narrow:?} {wide:?}");
}

#[test]
fn command_a_selects_all_but_not_with_shift_or_option() {
    let mut editing = Editing::new("a\nb\n", (0, 0));
    editing.frame(Vec::new());
    for extra in [Modifiers::SHIFT, Modifiers::ALT] {
        editing.frame(vec![chord(Key::A, Modifiers::COMMAND | extra)]);
        assert_eq!(editing.selection, (0, 0), "{extra:?}");
    }
    editing.frame(vec![chord(Key::A, Modifiers::COMMAND)]);
    assert_eq!(editing.selection, (0, 4));
}

#[test]
fn select_all_selects_the_whole_text_where_it_stands() {
    let text: String = (0..200).map(|n| format!("line {n}\n")).collect();
    let mut editing = Editing::new(&text, (0, 0));
    let first = |shot: Screenshot| shot.find("1").rect.center().y;
    let before = first(editing.frame(Vec::new()));
    editing.frame(vec![chord(Key::A, Modifiers::COMMAND)]);
    // Long enough for a scroll egui animates to have ended.
    for _ in 0..60 {
        editing.frame(Vec::new());
    }
    let after = first(editing.frame(Vec::new()));
    assert_eq!(editing.selection, (0, text.chars().count()));
    assert_eq!(before, after, "scrolled");
}

fn naming(text: &str, names: Vec<code::NameSpan>) -> Editing {
    let mut editing = Editing::new(text, (0, 0));
    editing.editor =
        CodeEditor { lang: Some(Lang::Python), names: names.into(), ..Default::default() };
    editing
}

impl Editing {
    fn char_at(&mut self, at: usize) -> Pos2 {
        let shot = self.frame(Vec::new());
        let shape = shot.text_shape(&self.text);
        let cursor = egui::text::CCursor::new(at);
        shape.pos + shape.galley.pos_from_cursor(cursor).center().to_vec2()
    }

    /// Clicks the char `at` of the text with `modifiers` down and returns the name it went to.
    fn click_at(&mut self, at: usize, modifiers: Modifiers) -> Option<usize> {
        let pos = self.char_at(at);
        let primary = PointerButton::Primary;
        let press = |pressed| Event::PointerButton { pos, button: primary, pressed, modifiers };
        let moved = [Event::ModifiersChanged(modifiers), Event::PointerMoved(pos)];
        self.go_to([moved, [press(true), press(false)]].concat())
    }

    /// Draws a frame of `events` and returns the texts that it put on the clipboard.
    fn copied(&mut self, events: Vec<Event>) -> Vec<String> {
        let copied = self.output(events).commands.into_iter().filter_map(|command| match command {
            egui::OutputCommand::CopyText(copied) => Some(copied),
            _ => None,
        });
        copied.collect()
    }

    fn go_to(&mut self, events: Vec<Event>) -> Option<usize> {
        self.frame(events);
        self.coded().go_to
    }
}

#[test]
fn an_editor_reports_a_cmd_click_on_a_name_that_goes_where_it_is_defined() {
    let text = "x = scale(v) + step";
    let names = vec![NameSpan::going(4..9), NameSpan { goes: false, ..NameSpan::going(15..19) }];
    let mut editing = naming(text, names);
    assert_eq!(editing.click_at(6, Modifiers::COMMAND), Some(0));
    assert_eq!(editing.click_at(6, Modifiers::NONE), None);
    assert_eq!(editing.click_at(16, Modifiers::COMMAND), None);
    assert_eq!(editing.click_at(1, Modifiers::COMMAND), None);
}

#[test]
fn f12_reports_the_name_the_caret_stands_on() {
    let mut editing = naming("x = scale(v)", vec![NameSpan::going(4..9)]);
    for (caret, go_to) in [(6, Some(0)), (9, Some(0)), (1, None)] {
        editing.selection = (caret, caret);
        assert_eq!(editing.go_to(vec![press(Key::F12)]), go_to, "at {caret}");
    }
}

#[test]
fn a_name_that_goes_is_underlined_while_cmd_is_held_over_it() {
    let mut editing = naming("x = scale(v)", vec![NameSpan::going(4..9)]);
    let pos = editing.char_at(6);
    let underlined = |editing: &mut Editing, events| {
        let shot = editing.pressed(events);
        (shot.text_shape(&editing.text).galley.job.sections.iter())
            .filter(|s| s.format.underline != egui::Stroke::NONE)
            .map(|s| (usize::from(s.byte_range.start), usize::from(s.byte_range.end)))
            .collect::<Vec<_>>()
    };
    let events = vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::PointerMoved(pos)];
    assert_eq!(underlined(&mut editing, events), [(4, 9)]);
    assert_eq!(underlined(&mut editing, vec![Event::ModifiersChanged(Modifiers::NONE)]), []);
}

#[test]
fn a_link_opens_while_the_server_waits_and_its_menu_does_not_rename_it() {
    let mut editing = naming("see [a](b)", vec![NameSpan::link(4..10)]);
    (editing.editor.renames, editing.editor.waiting) = (true, true);
    let on_link = editing.char_at(6);
    editing.frame(testing::right_click(on_link));
    let shot = editing.frame(Vec::new());
    assert!(!shot.has("Go to Definition") && !shot.has("Rename Symbol…"), "{shot:?}");
    let open = testing::click(shot.find("Open Link").rect.center());
    assert_eq!(editing.go_to(open), Some(0));
    assert_eq!(editing.click_at(6, Modifiers::COMMAND), Some(0));
}

#[test]
fn a_bare_web_address_in_a_document_is_a_link_without_the_stop_after_it() {
    let shot = read("At https://a.b/c_d?x=1&y=2.");
    let accent = Theme::dark().accent;
    let linked: String = testing::sections(&shot.text_starting("At").galley.job)
        .filter(|(_, format)| format.color == accent)
        .map(|(text, _)| text)
        .collect();
    assert_eq!(linked, "https://a.b/c_d?x=1&y=2");
}

#[test]
fn editor_warnings_use_the_warning_color_and_errors_take_precedence() {
    let text = "Vector\nvalue";
    for reversed in [false, true] {
        let mut editing = Editing::new(text, (0, 0));
        let mut regions = vec![
            (0..6, code::Meaning::Warning("unused import `Vector`".into())),
            (7..12, code::Meaning::Error("undefined name".into())),
            (7..12, code::Meaning::Warning("advice".into())),
        ];
        if reversed {
            regions.reverse();
        }
        regions.push((0..6, code::Meaning::Kind));
        editing.editor.regions = regions.into();
        let shot = editing.frame(Vec::new());
        let t = Theme::dark();
        let mut waves = squiggles(&shot, |color| color == t.warn || color == t.danger);
        waves.sort_by(|a, b| a.1.points[0].y.total_cmp(&b.1.points[0].y));
        assert_eq!(waves.len(), 2, "a squiggle for each line: {waves:#?}");
        assert_eq!(waves[0].0, t.warn, "the warning's line");
        assert_eq!(waves[1].0, t.danger, "the error over the warning");
    }
}

#[test]
fn a_diagnostic_at_the_end_of_a_line_squiggles_one_character_after_it() {
    for text in ["x =\n", "x ="] {
        let mut editing = Editing::new(text, (0, 0));
        editing.editor.regions =
            vec![(3..3, code::Meaning::Error("expected an expression".into()))].into();
        let shot = editing.frame(Vec::new());
        let t = Theme::dark();
        let waves = squiggles(&shot, |color| color == t.danger);
        assert_eq!(waves.len(), 1, "a squiggle at the end of {text:?}");
        let points = &waves[0].1.points;
        let width = points.last().expect("a point").x - points.first().expect("a point").x;
        assert!(width >= 5.0, "one visible character wide in {text:?}, not {width}");
    }
}

/// Returns an editor of `x = total` whose `total` has `regions` and is described by `documented`, if any.
fn carded(regions: Vec<(Range<usize>, Meaning)>, documented: Option<HoverDoc>) -> Editing {
    let doc = documented.map(Arc::new);
    let mut editing = naming("x = total", vec![NameSpan { doc, ..NameSpan::going(4..9) }]);
    editing.editor.regions = regions.into();
    editing
}

/// Points at the `t` of `total` and gives the frame after the card has drawn twice.
fn hovered_frame(editing: &mut Editing) -> Screenshot {
    let pos = editing.char_at(6);
    editing.frame(vec![Event::PointerMoved(pos)]);
    editing.frame(Vec::new());
    editing.frame(Vec::new())
}

/// The smallest rect painted in `color` around the text `text`.
fn ground_behind(shot: &Screenshot, text: &str, color: Color32) -> Option<Rect> {
    let words = shot.find(text).rect;
    let grounds = shot.rects().filter(|r| r.fill == color && r.rect.contains_rect(words));
    grounds.map(|r| r.rect).min_by(|a, b| a.area().total_cmp(&b.area()))
}

#[test]
fn hovering_a_documented_name_shows_its_head_on_a_sunken_band_over_its_docs_at_once() {
    let documented = HoverDoc {
        header: "def total(items: list[Item]) -> int".into(),
        lang: Some(Lang::Python),
        doc: "The value of every unit.".into(),
        ..Default::default()
    };
    let mut editing = carded(Vec::new(), Some(documented));
    editing.editor.hovered = Some(4..9);
    let shot = hovered_frame(&mut editing);
    let t = Theme::dark();
    let head = shot.texts.iter().find(|p| p.text.contains("def total(")).expect("the head").rect;
    let band = shot.rects().find(|r| r.fill == t.sunken && r.rect.contains_rect(head));
    assert!(band.is_some(), "the head lies on no sunken band in {shot:?}");
    let doc = shot.find("The value of every unit.").rect;
    assert!(doc.top() >= head.bottom(), "the docs are under the head");
    let word = shot.find("x = total").rect;
    let fills: Vec<_> = shot.rects().map(|r| (r.fill, r.rect)).collect();
    let tinted = fills.iter().any(|(fill, rect)| {
        *fill == t.tint(t.accent)
            && rect.y_range().contains(word.center().y)
            && rect.left() > word.left()
    });
    assert!(tinted, "the name that the hover describes is not tinted in {fills:?}");
}

#[test]
fn a_hover_draws_a_fence_in_its_docs_as_code() {
    let documented = HoverDoc {
        header: "int".into(),
        doc: "```mermaid\nflowchart LR\n    a --> b\n```".into(),
        ..Default::default()
    };
    let mut editing = carded(Vec::new(), Some(documented));
    editing.editor.hovered = Some(4..9);
    let shot = hovered_frame(&mut editing);
    let code = shot.has("flowchart LR\n    a --> b");
    assert!(code && images(&shot, 0).is_empty(), "{shot:?}");
}

#[test]
fn a_card_lists_its_findings_worst_first_and_then_the_hover() {
    let regions = vec![
        (4..9, Meaning::Warning("`total` is unused".into())),
        (4..9, Meaning::Error("Object of type `int` is not assignable to `str`".into())),
    ];
    let documented =
        HoverDoc { header: "int".into(), lang: Some(Lang::Python), ..Default::default() };
    let mut editing = carded(regions, Some(documented));
    let shot = hovered_frame(&mut editing);
    let t = Theme::dark();
    let error = shot.find("Object of type `int` is not assignable to `str`").rect;
    let warning = shot.find("`total` is unused").rect;
    let head = shot.find("int").rect;
    assert!(error.bottom() <= warning.top() && warning.bottom() <= head.top(), "{shot:?}");
    let bar = |color: Color32, words: Rect| {
        shot.rects().any(|r| {
            r.fill == color
                && (r.rect.width() - 3.0).abs() < 0.1
                && r.rect.y_range().contains(words.center().y)
        })
    };
    assert!(bar(t.danger, error) && bar(t.warn, warning), "a finding has no bar of its color");
    let between = (warning.top() + error.bottom()) * 0.5;
    let hairline = shot.segments().any(|(points, stroke)| {
        stroke.color == t.line
            && (points[0].y - between).abs() < DOWN_GAP
            && points[0].x < error.left()
    });
    assert!(hairline, "no hairline parts the findings");
}

const DOWN_GAP: f32 = 9.0;

#[test]
fn a_headline_is_in_its_severitys_color_only_where_words_follow_it() {
    let bare = Explanation::from("`label` is unused");
    let explained = Explanation {
        detail: vec!["Incompatible value of type `int`".into()],
        ..Explanation::from("Not assignable")
    };
    let regions = vec![(4..9, Meaning::Error(explained)), (4..9, Meaning::Warning(bare))];
    let mut editing = carded(regions, None);
    let shot = hovered_frame(&mut editing);
    let t = Theme::dark();
    assert_eq!(shot.find("Not assignable").color, t.danger);
    let detail =
        shot.text_shape("Incompatible value of type `int`").galley.job.sections[0].format.color;
    assert_eq!(detail, t.muted);
    assert_eq!(shot.text_shape("`label` is unused").galley.job.sections[1].format.color, t.text);
}

#[test]
fn a_rule_code_sits_at_the_foot_of_its_finding_and_links_to_its_documentation() {
    let code = Some(code::DiagnosticCode {
        text: "invalid-assignment".into(),
        href: Some("https://docs.example.com/rules#invalid-assignment".into()),
    });
    let why = Explanation { code, ..Explanation::from("Not assignable") };
    let mut editing = carded(vec![(4..9, Meaning::Error(why))], None);
    let shot = hovered_frame(&mut editing);
    let t = Theme::dark();
    // The glyph after the rule's name says that it opens a browser.
    let linked = format!("invalid-assignment{}", crate::icon::ARROW_SQUARE_OUT);
    let rule = shot.find(&linked);
    assert!(rule.rect.top() > shot.find("Not assignable").rect.bottom());
    let [moved, pressed, released] =
        testing::click_frames(rule.rect.left_center() + vec2(4.0, 0.0));
    editing.frame(moved);
    let hovered = editing.frame(Vec::new());
    assert_eq!(hovered.find(&linked).color, t.accent);
    editing.frame(pressed);
    let opened = editing.output(released).commands.into_iter().any(|command| {
        matches!(command, egui::OutputCommand::OpenUrl(open) if open.url.ends_with("#invalid-assignment"))
    });
    assert!(opened, "the rule's page was not opened");
}

#[test]
fn a_card_shows_a_spinner_until_its_hover_arrives_and_does_not_move() {
    let mut editing = carded(vec![(4..9, Meaning::Error("Not assignable".into()))], None);
    editing.editor.hovering = Some(4..9);
    let waiting = hovered_frame(&mut editing);
    let t = Theme::dark();
    let headline = waiting.find("Not assignable").rect;
    let spinner = waiting
        .paths()
        .any(|p| p.stroke.color == ColorMode::Solid(t.muted) && p.points[0].y > headline.bottom());
    assert!(spinner, "no spinner waits under the findings in {waiting:?}");
    let frame =
        |shot: &Screenshot| ground_behind(shot, "Not assignable", t.surface).expect("the card");
    let before = frame(&waiting);
    let documented =
        HoverDoc { header: "int".into(), lang: Some(Lang::Python), ..Default::default() };
    editing.editor.hovering = None;
    editing.editor.names =
        vec![NameSpan { doc: Some(documented.into()), ..NameSpan::going(4..9) }].into();
    editing.frame(Vec::new());
    let arrived = editing.frame(Vec::new());
    let after = frame(&arrived);
    assert_eq!(before.min, after.min, "the card moved");
    assert!(after.height() >= before.height() - 0.5 && arrived.has("int"), "{arrived:?}");
}

#[test]
fn nothing_shows_while_a_hover_is_asked_for_a_word_that_has_no_finding_until_the_spinner() {
    let mut editing = carded(Vec::new(), None);
    let quiet = hovered_frame(&mut editing);
    assert!(quiet.rects().all(|r| r.fill != Theme::dark().sunken), "{quiet:?}");
    editing.editor.hovering = Some(4..9);
    let waiting = hovered_frame(&mut editing);
    assert!(
        waiting.paths().any(|p| p.stroke.color == ColorMode::Solid(Theme::dark().muted)),
        "{waiting:?}"
    );
    assert_eq!(waiting.texts(), quiet.texts(), "the spinner says something");
}

#[test]
fn a_long_card_stops_at_360_points_and_pins_its_worst_headline_once_scrolled() {
    let doc = (1..=60).map(|k| format!("Line {k} of the docs.")).collect::<Vec<_>>().join("\n\n");
    let documented =
        HoverDoc { header: "int".into(), lang: Some(Lang::Python), doc, ..Default::default() };
    let regions = vec![
        (4..9, Meaning::Error("Unsupported `+` operation".into())),
        (4..9, Meaning::Warning("`total` is unused".into())),
    ];
    let mut editing = carded(regions, Some(documented));
    let shot = hovered_frame(&mut editing);
    let t = Theme::dark();
    let card = ground_behind(&shot, "Unsupported `+` operation", t.surface).expect("the card");
    assert!(card.height() <= 361.0, "the card is {} tall", card.height());
    let pinned =
        |shot: &Screenshot| shot.texts.iter().any(|p| p.text == "Unsupported `+` operation +1");
    assert!(!pinned(&shot), "the head is pinned before the card scrolls");
    editing.frame(vec![Event::PointerMoved(card.center()), wheel(-200.0)]);
    let scrolled = dwell(|events| editing.frame(events));
    assert!(pinned(&scrolled), "no pinned headline in {scrolled:?}");
    let at = scrolled.find("Unsupported `+` operation +1").rect;
    assert!((at.top() - card.top()).abs() < 12.0, "the headline is not pinned at the top");
}

#[test]
fn a_previewed_replacement_is_green_on_green_where_its_match_is_red_on_red() {
    let line = workspace_search::Line {
        number: 0,
        text: "foo = 1",
        spans: vec![(0..3, Some("bar".into()))],
        excluded: false,
        current: None,
    };
    let look_at = excerpt_looks(&line, "foobar");
    let t = Theme::dark();
    assert_eq!(look_at(0), (t.removed_text(), t.removed()));
    assert_eq!(look_at(3), (t.added_text(), t.added()));
}

#[test]
fn the_current_match_keeps_the_current_match_colors_under_a_previewed_replacement() {
    let line = workspace_search::Line {
        number: 0,
        text: "foo = foo",
        spans: vec![(0..3, Some("bar".into())), (6..9, Some("bar".into()))],
        excluded: false,
        current: Some(1),
    };
    let look_at = excerpt_looks(&line, "foobar");
    let t = Theme::dark();
    assert_eq!(look_at(0), (t.removed_text(), t.removed()));
    assert_eq!(look_at(9), (t.found_current_text, t.found_current));
    assert_eq!(look_at(12), (t.added_text(), t.added()));
}

#[test]
fn only_the_match_that_a_step_went_to_is_drawn_as_the_current_one() {
    let line = workspace_search::Line {
        number: 0,
        text: "foo = foo",
        spans: vec![(0..3, None), (6..9, None)],
        excluded: false,
        current: Some(1),
    };
    let look_at = excerpt_looks(&line, "foo = foo");
    let t = Theme::dark();
    assert_ne!(look_at(0).1, t.found_current);
    assert_eq!(look_at(6).1, t.found_current);
}

/// Draws the excerpt of `line` and returns the color and ground of each byte.
fn excerpt_looks(
    line: &workspace_search::Line,
    start: &str,
) -> impl Fn(usize) -> (Color32, Color32) {
    let shot = draw_pane(|ui| {
        workspace_search::excerpt(ui, Id::unique("excerpt"), std::slice::from_ref(line), None, 1);
    });
    let job = shot.text_starting(start).galley.job.clone();
    move |byte| {
        let format = testing::format_at(&job, byte);
        (format.color, format.background)
    }
}

#[test]
fn a_folded_heading_shows_a_caret_and_the_count_of_its_hidden_matches() {
    let draw = |hidden| {
        let shot =
            draw_pane(|ui| _ = workspace_search::heading(ui, "src/a.rs", None, false, hidden));
        shot.texts.into_iter().map(|p| p.text).collect::<Vec<_>>()
    };
    let folded = draw(Some(2));
    assert!(folded.iter().any(|t| t == icon::CARET_RIGHT), "{folded:?}");
    assert!(folded.iter().any(|t| t.ends_with("2 matches")), "{folded:?}");
    let open = draw(None);
    assert!(!open.iter().any(|t| t == icon::CARET_RIGHT || t.contains("match")), "{open:?}");
}

/// Draws an editor of `text` once and focuses it.
fn phantom(
    text: &str,
    caret: usize,
    inlays: Vec<Inlay>,
    ghost: Option<Ghost>,
    width: f32,
) -> Editing {
    let mut editing = Editing::on(Screen::new(vec2(width, 200.0)), text, (caret, caret));
    (editing.editor.inlays, editing.editor.ghost) = (Arc::new(inlays), ghost);
    editing.frame(Vec::new());
    editing.screen.ctx.memory_mut(|m| m.request_focus(editing.id));
    editing
}

/// Picks the fill of a hint's pill in the default decorations.
fn pill_fill(t: &Theme) -> Color32 {
    t.hint(crate::Typehints::default()).fill
}

fn hint(at: usize, label: &str) -> Inlay {
    Inlay { at, label: label.into(), kind: InlayKind::Type, droppable: true, peek: false }
}

/// Returns where char `at` of the painted `text` starts horizontally.
fn char_x(shot: &Screenshot, text: &str, at: usize) -> f32 {
    let shape = shot.text_shape(text);
    shape.pos.x + shape.galley.pos_from_cursor(egui::text::CCursor::new(at)).min.x
}

#[test]
fn a_hint_is_a_pill_between_its_chars_that_reaches_over_half_the_space_after_it() {
    let text = "let moved = items;";
    let mut editing = phantom(text, 0, vec![hint(9, ": Vec<Item>")], None, 640.0);
    let shot = editing.frame(Vec::new());
    let t = Theme::dark();
    let pill = shot.rects().find(|r| r.fill == pill_fill(&t)).expect("a pill").rect;
    let (before, space, equals) =
        (char_x(&shot, text, 8), char_x(&shot, text, 9), char_x(&shot, text, 10));
    assert!(before < pill.left(), "{pill:?} {before}");
    let half = (space + equals) / 2.0;
    assert!(
        pill.right() > space + 0.5 && pill.right() <= half + 0.5,
        "the pill reaches over half the space at most: {pill:?} {space} {equals}"
    );
    let words = t.hint(crate::Typehints::default()).words;
    let sections = &shot.text_shape(": Vec<Item>").galley.job.sections;
    assert!(sections.iter().any(|s| s.format.color == words), "{sections:?}");
    assert_eq!(shot.text_shape(text).galley.text(), text);
}

#[test]
fn a_sunken_typehint_is_a_subtle_pill_on_sunken() {
    let mut editing = phantom("let moved = items;", 0, vec![hint(9, ": Vec<Item>")], None, 640.0);
    crate::install_decorations(
        &editing.screen.ctx,
        crate::Decorations { typehints: crate::Typehints::Sunken, ..Default::default() },
    );
    let shot = editing.frame(Vec::new());
    let t = Theme::dark();
    assert!(shot.rects().any(|r| r.fill == t.sunken), "{shot:?}");
    assert!(testing::is_subtle(shot.find(": Vec<Item>").color));
}

#[test]
fn a_hint_after_an_opening_bracket_sits_against_it_without_a_margin() {
    let text = "f(p, q);";
    let mut editing = phantom(text, 0, vec![hint(2, "eq=")], None, 640.0);
    let shot = editing.frame(Vec::new());
    let t = Theme::dark();
    let pill = shot.rects().find(|r| r.fill == pill_fill(&t)).expect("a pill").rect;
    let advance = (char_x(&shot, text, 7) - char_x(&shot, text, 3)) / 4.0;
    let bracket = char_x(&shot, text, 1) + advance;
    assert!((pill.left() - bracket).abs() < 1.0, "{pill:?} {bracket}");
}

#[test]
fn a_hint_after_a_comma_and_a_space_reaches_over_half_the_space_and_its_caret_stays_before_it() {
    let text = "f(a, b)";
    let mut editing = phantom(text, 5, vec![hint(5, "y:")], None, 640.0);
    let shot = editing.frame(Vec::new());
    let pill = shot.rects().find(|r| r.fill == pill_fill(&Theme::dark())).unwrap();
    let advance = char_x(&shot, text, 2) - char_x(&shot, text, 1);
    let space = char_x(&shot, text, 4);
    let left = pill.rect.left();
    assert!(left < space + advance - 0.5, "the pill reaches over the space {left} {space}");
    assert!(left >= space + advance / 2.0 - 0.5, "the pill reaches over half the space at most");
    let caret = editing.output(Vec::new()).ime.expect("the caret").cursor_rect;
    assert!(caret.center().x <= pill.rect.left(), "{caret:?} {:?}", pill.rect);
}

#[test]
fn a_click_on_a_hint_puts_the_caret_at_a_real_char_and_the_caret_is_drawn_before_the_hint() {
    let text = "let moved = items;";
    let mut editing = phantom(text, 0, vec![hint(9, ": Vec<Item>")], None, 640.0);
    let shot = editing.frame(Vec::new());
    editing.pressed(testing::click(shot.find(": Vec<Item>").rect.center()));
    assert_eq!((editing.selection, editing.text.as_str()), ((9, 9), text));
    let caret = editing.output(Vec::new()).ime.expect("the caret").cursor_rect;
    let pill = shot.rects().find(|r| r.fill == pill_fill(&Theme::dark())).unwrap();
    assert!(caret.center().x < pill.rect.left(), "{caret:?} {:?}", pill.rect);
}

#[test]
fn a_selection_that_ends_at_a_hints_char_is_shaded_up_to_the_hint() {
    let text = "let moved = items;";
    let mut editing = phantom(text, 0, vec![hint(9, ": Vec<Item>")], None, 640.0);
    editing.selection = (4, 9);
    let shot = editing.frame(Vec::new());
    let t = Theme::dark();
    let pill = shot.rects().find(|r| r.fill == pill_fill(&t)).unwrap().rect;
    let shade = shot.rects().find(|r| r.fill == t.selected_code()).expect("a shade").rect;
    assert!(shade.right() <= pill.left(), "{shade:?} {pill:?}");
}

#[test]
fn a_hint_within_a_selection_is_a_dashed_outline_on_its_shade_also_at_either_end_of_a_line() {
    let t = Theme::dark();
    let (outline, _) = t.selected_hint(t.selected_code());
    let text = "let moved = items;\nnext();";
    for (at, selection) in [(9, (4, 12)), (18, (4, 22)), (19, (4, 22))] {
        let mut editing = phantom(text, 0, vec![hint(at, ": Vec<Item>")], None, 640.0);
        editing.selection = selection;
        let shot = editing.frame(Vec::new());
        assert!(!shot.rects().any(|r| r.fill == pill_fill(&t)), "a hole at {at}");
        let dashes = shot.segments().filter(|(_, stroke)| stroke.color == outline);
        let pill = Rect::from_points(&dashes.flat_map(|(points, _)| *points).collect::<Vec<_>>());
        assert!(pill.contains_rect(shot.find(": Vec<Item>").rect.shrink(1.0)), "{pill:?} at {at}");
        let mut shades = shot.rects().filter(|r| r.fill == t.selected_code());
        assert!(shades.any(|r| r.rect.contains_rect(pill)), "{pill:?} at {at}");
    }
}

#[test]
fn a_hint_dropped_below_a_selected_line_keeps_its_own_colors() {
    let long = ": HashMap<String, Vec<(usize, PathBuf)>>";
    let text = "let grouped = items.into_iter().collect();";
    let mut editing = phantom(text, 0, vec![hint(11, long)], None, 400.0);
    editing.selection = (0, text.chars().count());
    let shot = editing.frame(Vec::new());
    let t = Theme::dark();
    assert!(shot.has("└") && shot.rects().any(|r| r.fill == pill_fill(&t)), "{shot:?}");
}

#[test]
fn a_ghost_follows_the_caret_and_the_active_argument_has_a_wave_under_it() {
    let text = "f(\"pen\", 12)";
    let active = Some(9..11);
    let ghost = Ghost { at: 11, text: ", count: int = 0".into(), active };
    let mut editing = phantom(text, 11, Vec::new(), Some(ghost), 640.0);
    let shot = editing.frame(Vec::new());
    let ghost = shot.find(", count: int = 0");
    assert!(testing::is_subtle(ghost.color));
    let (two, close) = (char_x(&shot, text, 11), char_x(&shot, text, 11) - ghost.rect.width());
    assert!((ghost.rect.left() - close).abs() < 1.0 && ghost.rect.right() <= two + 0.5);
    let caret = editing.output(Vec::new()).ime.expect("the caret").cursor_rect;
    assert!(caret.center().x <= ghost.rect.left() + 0.5, "{caret:?} {:?}", ghost.rect);
    let accent = Theme::dark().accent;
    let wave = shot.paths().find(|p| p.stroke.color == ColorMode::Solid(accent)).expect("a wave");
    let xs = wave.points.iter().map(|p| p.x);
    let (left, right) = (xs.clone().fold(f32::MAX, f32::min), xs.fold(f32::MIN, f32::max));
    assert!(left >= char_x(&shot, text, 9) - 0.5 && right <= ghost.rect.left() + 0.5);
}

#[test]
fn a_ghost_at_the_end_of_a_line_is_drawn_after_its_text() {
    let text = "f(\"pen\", 12";
    let ghost = Ghost { at: 11, text: ", count: int = 0)".into(), active: None };
    let shot = phantom(text, 11, Vec::new(), Some(ghost), 640.0).frame(Vec::new());
    let end = shot.find(text).rect.right();
    let ghost = shot.find(", count: int = 0)").rect;
    assert!((ghost.left() - end).abs() < 1.0, "{ghost:?} {end}");
}

#[test]
fn a_ghost_that_would_wrap_its_line_is_not_drawn_and_the_line_keeps_one_row() {
    let text = "def draw(width: int) -> Matrix(:";
    let long = "item: type = ..., /, *, min: tuple[int | None, int | None] | None = None)";
    let ghost = Ghost { at: 31, text: long.into(), active: None };
    let shot = phantom(text, 31, Vec::new(), Some(ghost.clone()), 400.0).frame(Vec::new());
    assert!(!shot.has(long));
    assert_eq!(shot.text_shape(text).galley.rows.len(), 1);
    let wide = phantom(text, 31, Vec::new(), Some(ghost), 2000.0).frame(Vec::new());
    assert!(wide.has(long));
}

#[test]
fn a_hint_too_long_for_its_line_drops_below_the_line_after_a_mark_at_its_place() {
    let text = "let totals = items.iter();";
    let long = ": Map<Iter<'_, Item>, fn(&Item) -> u32>";
    let inlays = vec![hint(10, long)];
    let shot = phantom(text, 0, inlays.clone(), None, 400.0).frame(Vec::new());
    let line = shot.find(text).rect;
    let (pill, mark) = (shot.find(long).rect, shot.find("└").rect);
    assert!(pill.top() >= line.bottom() - 0.5 && mark.right() <= pill.left(), "{pill:?} {line:?}");
    assert!((mark.left() - char_x(&shot, text, 10)).abs() < 1.0, "{mark:?}");
    let wide = phantom(text, 0, inlays, None, 1000.0).frame(Vec::new());
    assert!(!wide.has("└") && wide.find(long).rect.center().y == wide.find(text).rect.center().y);
}

#[test]
fn a_full_row_gives_up_peek_hints_first_then_its_rightmost_and_one_that_may_not_drop() {
    let pair = "let (alternate, rename) = (None, None);";
    let (first, second) = (": Option<usize>", ": Option<(usize, usize)>");
    let peek = |at, label| Inlay { peek: true, ..hint(at, label) };
    let totals = "let totals = items.iter();";
    let long = ": Map<Iter<'_, Item>, fn(&Item) -> u32>";
    let folded = "let total = entries.iter().map(|e| e.words as f64).fold(0.0, f64::max);";
    let fixed = Inlay { droppable: false, ..hint(33, ": &Entry") };
    for (text, width, inlays, inline, absent) in [
        (pair, 560.0, vec![hint(14, first), hint(22, second)], Some(first), second),
        (pair, 560.0, vec![peek(14, first), hint(22, second)], Some(second), first),
        (totals, 400.0, vec![peek(10, long)], None, long),
        (folded, 300.0, vec![fixed], None, ": &Entry"),
    ] {
        let shot = phantom(text, 0, inlays, None, width).frame(Vec::new());
        let dropped = shot.has("└") || shot.has("┘");
        assert!(!shot.has(absent) && !dropped, "{absent} in {text}: {shot:?}");
        if let Some(inline) = inline {
            let middle = |words| shot.find(words).rect.center().y;
            assert_eq!(middle(inline), middle(text), "{inline} in {text}");
        }
    }
}

/// Draws an editor of `text` whose long lines scroll and focuses it.
fn scrolling(text: &str, caret: usize, inlays: Vec<Inlay>, width: f32) -> Editing {
    let mut editing = Editing::on(Screen::new(vec2(width, 200.0)), text, (caret, caret));
    (editing.editor.long_lines, editing.editor.inlays) = (LongLines::Scroll, Arc::new(inlays));
    editing.frame(Vec::new());
    editing.screen.ctx.memory_mut(|m| m.request_focus(editing.id));
    editing
}

#[test]
fn a_long_line_that_scrolls_stays_on_one_row_and_keeps_every_hint_in_it() {
    let text = "let totals = items.iter().map(|item| item.count).sum();";
    let (first, long) = (": u32", ": Map<Iter<'_, Item>, fn(&Item) -> u32>");
    let inlays = vec![Inlay { peek: true, ..hint(10, first) }, hint(25, long)];
    let shot = scrolling(text, 0, inlays, 400.0).frame(Vec::new());
    assert_eq!(shot.text_shape(text).galley.rows.len(), 1);
    let line = shot.text_shape(text).pos.y;
    assert!(shot.find(first).rect.top() < line + 20.0 && shot.has(long) && !shot.has("└"));
}

#[test]
fn moving_the_caret_past_the_right_edge_scrolls_the_text_and_leaves_the_numbers_in_place() {
    let text = format!("let x = {}1;", "word + ".repeat(30));
    let mut editing = scrolling(&text, 0, Vec::new(), 400.0);
    let before = editing.frame(Vec::new());
    let (number, start) = (before.find("1").pos, before.text_shape(&text).pos.x);
    let shot = editing.frame(vec![chord(Key::End, Modifiers::NONE)]);
    assert!(shot.text_shape(&text).pos.x < start - 100.0, "{:?}", shot.text_shape(&text).pos);
    assert_eq!(shot.find("1").pos, number);
    let caret = editing.output(Vec::new()).ime.expect("the caret").cursor_rect;
    assert!(caret.right() < 400.0, "{caret:?}");
    let shot = editing.frame(vec![chord(Key::Home, Modifiers::NONE)]);
    assert_eq!(shot.text_shape(&text).pos.x, start);
}

#[test]
fn the_wheel_scrolls_a_long_line_sideways_only_where_long_lines_scroll() {
    let text = format!("let x = {};", "word + ".repeat(30));
    let wheel = |editing: &mut Editing| {
        let pos = editing.char_at(4);
        editing.frame(vec![Event::PointerMoved(pos), wheel_by(vec2(-120.0, 0.0))]);
        (0..10).map(|_| editing.frame(Vec::new())).last().expect("drawn")
    };
    let mut scrolled = scrolling(&text, 0, Vec::new(), 400.0);
    let start = scrolled.frame(Vec::new()).text_shape(&text).pos.x;
    assert!(wheel(&mut scrolled).text_shape(&text).pos.x < start - 60.0);
    let mut wrapped = phantom(&text, 0, Vec::new(), None, 400.0);
    let start = wrapped.frame(Vec::new()).text_shape(&text).pos.x;
    assert_eq!(wheel(&mut wrapped).text_shape(&text).pos.x, start);
}

#[test]
fn a_paragraphs_first_hint_drops_below_alone_where_its_row_is_full() {
    let text =
        "let files = externs.iter().filter(|u| u.native.is_none()).map(|u| &u.files).collect();";
    let (first, inner) = (": Vec<&Vec<String>>", ": &Extern");
    let inlays = vec![hint(9, first), hint(36, inner), hint(63, inner)];
    let shot = phantom(text, 0, inlays, None, 400.0).frame(Vec::new());
    let line = shot.find(text).rect;
    assert!(shot.find(first).rect.top() >= line.bottom() - 0.5 && !shot.has(inner));
}

#[test]
fn a_lone_hint_that_would_run_past_the_edge_from_its_place_ends_at_its_place() {
    let text = "let groups = actions.iter().map(|a| a.label).chain(rest);";
    let long = "impl Iterator<Item = (Color32, &str)>";
    let shot = phantom(text, 0, vec![hint(57, long)], None, 640.0).frame(Vec::new());
    let (pill, mark, line) = (shot.find(long).rect, shot.find("┘").rect, shot.find(text).rect);
    assert!(pill.top() >= line.bottom() - 0.5 && pill.right() <= mark.left(), "{pill:?} {mark:?}");
    assert!(!shot.has("└"), "{pill:?}");
}

#[test]
fn a_match_after_a_hint_is_shaded_on_its_own_chars() {
    let text = "let moved = items;";
    let mut editing = phantom(text, 0, vec![hint(9, ": Vec<Item>"), hint(12, "x=")], None, 640.0);
    let items = 12..17;
    editing.editor.found = Some(std::iter::once(items).collect());
    assert_eq!(editing.shaded(), [(12, 17)]);
    let shot = editing.frame(Vec::new());
    let galley = &shot.text_shape(text).galley;
    let row = &galley.rows[0];
    let shade = |c: usize| row.glyphs[c].logical_rect().left();
    assert!(shade(12) > shade(11) + shot.find("x=").rect.width(), "the hint is not shaded");
}

#[test]
fn a_hint_is_outside_the_tint_and_the_hover_of_the_name_after_it() {
    let documented = HoverDoc {
        header: "def total() -> int".into(),
        lang: Some(Lang::Python),
        ..Default::default()
    };
    let mut editing = carded(Vec::new(), Some(documented));
    editing.editor.inlays = Arc::new(vec![Inlay {
        at: 4,
        label: "glyph:".into(),
        kind: InlayKind::Parameter,
        droppable: true,
        peek: false,
    }]);
    editing.editor.hovered = Some(4..9);
    let shot = hovered_frame(&mut editing);
    let t = Theme::dark();
    let pill = shot
        .rects()
        .find(|r| r.fill == pill_fill(&t) && r.rect.height() < 20.0)
        .expect("a pill")
        .rect;
    let tint = shot.rects().find(|r| r.fill == t.tint(t.accent)).expect("a tint").rect;
    assert!(tint.left() >= pill.right(), "{tint:?} takes in the hint {pill:?}");
    editing.frame(vec![Event::PointerMoved(pill.center())]);
    editing.frame(Vec::new());
    let shot = editing.frame(Vec::new());
    assert!(!shot.has("def total() -> int"), "the hint hovers the name after it");
}

#[test]
fn a_squiggle_breaks_around_a_hint_inside_its_span_and_its_end_of_line_mark_follows_the_ghost() {
    let text = "f(a, b)";
    let mut editing = phantom(text, 0, vec![hint(5, "y:")], None, 640.0);
    editing.editor.regions = vec![(0..7, Meaning::Error("wrong call".into()))].into();
    let shot = editing.frame(Vec::new());
    let t = Theme::dark();
    let pill = shot.rects().find(|r| r.fill == pill_fill(&t)).expect("a pill").rect;
    let waves = squiggles(&shot, |color| color == t.danger);
    let under = waves
        .iter()
        .flat_map(|(_, wave)| &wave.points)
        .filter(|p| p.x > pill.left() + 0.5 && p.x < pill.right() - 0.5);
    assert_eq!(under.count(), 0, "a wave runs under the hint {pill:?}");
    let text = "restock(pen, ";
    let ghost = Ghost { at: 13, text: "by: int".into(), active: None };
    let mut editing = phantom(text, 13, Vec::new(), Some(ghost), 640.0);
    editing.editor.regions = vec![(13..13, Meaning::Error("missing arguments".into()))].into();
    let shot = editing.frame(Vec::new());
    let ghost = shot.find("by: int").rect;
    let waves = squiggles(&shot, |color| color == t.danger);
    let left =
        waves.iter().flat_map(|(_, wave)| &wave.points).map(|p| p.x).fold(f32::MAX, f32::min);
    assert!(
        left >= ghost.right() - 0.5,
        "the end of the line is marked under the ghost {ghost:?} from {left}"
    );
    assert!(!shot.has("missing arguments"), "a chip sits over the line that is being typed");
}

#[test]
fn each_part_of_a_document_starts_on_its_source_line_even_after_a_list() {
    let text = "# Title\n\n1. One\n2. Two\n\n- Three\n- Four\n\n  * Nested\n\nAfter the lists.\n\n```\ncode\n```\n";
    let (_, _) = testing::frame(vec2(800.0, 600.0), |ui| {
        let lines: Vec<usize> =
            parse(ui, text, &Prose::PAGE).iter().map(|part| part.line).collect();
        assert_eq!(lines, [0, 2, 3, 5, 6, 8, 10, 12], "{lines:?}");
    });
}

/// Paints an editor of `text` with `selection`.
///
/// It returns the centers of the dots and the left and right of each arrow's shaft, in the order drawn.
fn blank_marks(
    text: &str,
    selection: (usize, usize),
    whitespace: bool,
) -> (Vec<Pos2>, Vec<(f32, f32)>) {
    let mut editing = Editing::on(Screen::new(vec2(640.0, 200.0)), text, selection);
    editing.editor.whitespace = whitespace;
    let shot = editing.frame(Vec::new());
    let color = Theme::dark().blank();
    let shafts = shot.segments().filter(|(_, stroke)| stroke.color == color);
    (dots(&shot, color), shafts.map(|(points, _)| (points[0].x, points[1].x)).collect())
}

#[test]
fn whitespace_marks_a_space_with_a_dot_in_its_middle_and_a_tab_with_an_arrow_across_it() {
    let (spaces, tabs) = blank_marks("a b\tc", (0, 0), true);
    let mut editing = Editing::on(Screen::new(vec2(640.0, 200.0)), "a b\tc", (0, 0));
    let text = editing.frame(Vec::new()).text_starting("a b").clone();
    let x = |c: usize| text.pos.x + text.galley.rows[0].x_offset(egui::text::CharIndex(c));
    let y = text.pos.y + text.galley.rows[0].rect().center().y;
    assert_eq!(spaces.len(), 1, "{spaces:?}");
    assert!((spaces[0].x - (x(1) + x(2)) / 2.0).abs() < 0.5, "{spaces:?} over {}", x(1));
    assert!((spaces[0].y - y).abs() < 0.5, "{spaces:?} at {y}");
    assert_eq!(tabs.len(), 1, "{tabs:?}");
    assert!(
        tabs[0].0 > x(3) && tabs[0].1 < x(4) && tabs[0].0 < tabs[0].1,
        "{tabs:?} over {}",
        x(3)
    );
}

#[test]
fn without_whitespace_only_the_spaces_and_tabs_in_the_selection_are_marked() {
    assert_eq!(blank_marks("a b\tc d", (0, 0), false), (Vec::new(), Vec::new()));
    let (spaces, tabs) = blank_marks("a b\tc d", (0, 3), false);
    assert_eq!((spaces.len(), tabs.len()), (1, 0), "{spaces:?} {tabs:?}");
    let (spaces, tabs) = blank_marks("a b\tc d", (7, 2), false);
    assert_eq!((spaces.len(), tabs.len()), (1, 1), "{spaces:?} {tabs:?}");
}

/// Returns an editor of six lines whose second line was added, fourth line changed from `d = 0` and sixth deleted.
fn changed() -> Editing {
    let mut editing = Editing::on(pane(), "a = 1\nb = 2\nc = 3\nd = 4\ne = 5\n", (0, 0));
    editing.editor.changes = Arc::new(vec![
        Change { lines: 1..2, ..Change::default() },
        Change { lines: 3..4, old: vec!["d = 0".into()], staged: false },
        Change { lines: 5..5, old: vec!["f = 6".into()], staged: false },
    ]);
    editing
}

/// Points at the mark of a change left of the line that reads `line` in `shot`.
fn mark_at(shot: &Screenshot, line: &str) -> Pos2 {
    let t = Theme::dark();
    let row = shot.find(line).rect;
    pos2(row.left() - t.gap * 0.5, row.center().y)
}

/// Rests the pointer on the mark of `line` until its old lines show, and returns the frame after.
fn rested_on(editing: &mut Editing, line: &str) -> Screenshot {
    let at = mark_at(&editing.at(0.0, Vec::new()), line);
    for time in [0.1, 0.2, 0.4, 0.5, 0.7, 0.9] {
        editing.at(time, vec![Event::PointerMoved(at)]);
    }
    editing.at(1.0, Vec::new())
}

#[test]
fn a_short_rest_on_a_mark_leaves_the_old_lines_shut() {
    let mut editing = changed();
    let at = mark_at(&editing.at(0.0, Vec::new()), "d = 4");
    for time in [0.1, 0.2, 0.4, 0.5] {
        editing.at(time, vec![Event::PointerMoved(at)]);
    }
    assert!(!editing.at(0.6, Vec::new()).has("d = 0"));
}

#[test]
fn a_change_is_marked_right_of_its_numbers_in_the_color_of_its_kind() {
    let mut editing = changed();
    let shot = editing.frame(Vec::new());
    let t = Theme::dark();
    let marks: Vec<_> = (shot.rects())
        .filter(|r| [t.success, t.accent].map(|c| t.change_mark(c)).contains(&r.fill))
        .map(|r| (r.fill, r.rect))
        .collect();
    let marked = |line: &str| {
        let row = shot.find(line).rect;
        let mark = marks.iter().find(|(_, mark)| mark.y_range().contains(row.center().y));
        mark.map(|(fill, mark)| (*fill, mark.width(), mark.right() <= row.left()))
    };
    assert_eq!(marked("b = 2"), Some((t.change_mark(t.success), 3.0, true)));
    assert_eq!(marked("d = 4"), Some((t.change_mark(t.accent), 3.0, true)));
    assert_eq!(marked("a = 1"), None);
    assert_eq!(marked("c = 3"), None);
    let number = shot.find("4").rect;
    let mark = marked("d = 4").map(|_| mark_at(&shot, "d = 4"));
    assert!(mark.is_some_and(|m| m.x > number.right()), "the mark is right of the number");
}

#[test]
fn a_staged_change_is_outlined_in_the_color_of_an_unstaged_one() {
    let mut editing = Editing::on(pane(), "a = 1\nb = 2\nc = 3\nd = 4\n", (0, 0));
    editing.editor.changes = Arc::new(vec![
        Change { lines: 1..3, old: Vec::new(), staged: true },
        Change { lines: 4..4, old: vec!["e = 5".into()], staged: true },
    ]);
    let shot = editing.frame(Vec::new());
    let t = Theme::dark();
    let marks: Vec<_> =
        shot.rects().filter(|r| r.fill == t.change_mark(t.success)).map(|r| r.rect).collect();
    let whole = marks.iter().fold(Rect::NOTHING, |whole, mark| whole.union(*mark));
    assert_eq!(whole.width(), 3.0);
    let (top, bottom) = (shot.find("b = 2").rect.top(), shot.find("c = 3").rect.bottom());
    assert!((whole.top() - top).abs() < 0.5 && (whole.bottom() - bottom).abs() < 0.5, "{whole:?}");
    let middle = whole.center();
    assert!(!marks.iter().any(|mark| mark.contains(middle)), "the mark is hollow: {marks:?}");
    let ends = marks.iter().filter(|mark| mark.height() == 1.0).count();
    assert_eq!(ends, 2, "the line around the mark is closed once at each end: {marks:?}");
    let filled = shot.paths().any(|p| p.fill == t.change_mark(t.danger));
    assert!(!filled, "the wedge of a staged deletion is hollow");
}

#[test]
fn a_deletion_draws_a_wedge_at_the_bottom_of_the_line_before_it() {
    let mut editing = changed();
    let shot = editing.frame(Vec::new());
    let t = Theme::dark();
    let wedge = shot.paths().find(|p| p.fill == t.change_mark(t.danger)).expect("the wedge");
    let tip = wedge.points.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
    let middle = wedge.points.iter().map(|p| p.y).sum::<f32>() / wedge.points.len() as f32;
    let row = shot.find("e = 5").rect;
    assert!(tip <= row.left() + 0.5, "the wedge at {tip} reaches into the code at {}", row.left());
    assert!((middle - row.bottom()).abs() < 2.0, "the wedge at {middle} is off {row:?}");
}

#[test]
fn resting_on_a_mark_shows_the_old_lines_over_the_new_ones_and_leaving_hides_them() {
    let mut editing = changed();
    let before = editing.frame(Vec::new());
    assert!(!before.has("d = 0"));
    let shot = rested_on(&mut editing, "d = 4");
    let t = Theme::dark();
    let (old, new) = (shot.find("d = 0").rect, shot.find("d = 4").rect);
    assert!((old.bottom() - new.top()).abs() < 1.0, "the old line {old:?} is over {new:?}");
    assert_eq!(old.left(), new.left());
    for (line, wash) in [("d = 0", t.old_line()), ("d = 4", t.new_line())] {
        let y = shot.find(line).rect.center().y;
        let washed = shot.rects().any(|r| r.fill == wash && r.rect.y_range().contains(y));
        assert!(washed, "{line} is not washed");
    }
    let away = shot.find("a = 1").rect.center() + vec2(200.0, 0.0);
    editing.at(1.1, vec![Event::PointerMoved(away)]);
    assert!(
        !editing.at(1.2, Vec::new()).has("d = 0"),
        "the old line hides once the pointer leaves"
    );
}

#[test]
fn the_old_lines_of_a_change_move_the_lines_below_down_by_their_height() {
    let mut editing = changed();
    let before = editing.frame(Vec::new());
    let shot = rested_on(&mut editing, "d = 4");
    let row = shot.find("d = 0").rect.height();
    for line in ["d = 4", "e = 5"] {
        let moved = shot.find(line).rect.top() - before.find(line).rect.top();
        assert!((moved - row).abs() < 0.5, "{line} moved {moved} for a row of {row}");
    }
    assert_eq!(shot.find("c = 3").rect, before.find("c = 3").rect);
}

#[test]
fn the_old_lines_of_a_deletion_show_where_it_was_with_no_new_lines() {
    let mut editing = changed();
    let at = editing.frame(Vec::new()).find("e = 5").rect;
    let mark = pos2(at.left() - 3.0, at.bottom());
    for time in [0.1, 0.2, 0.4, 0.5, 0.7, 0.9] {
        editing.at(time, vec![Event::PointerMoved(mark)]);
    }
    let shot = editing.at(1.0, Vec::new());
    let t = Theme::dark();
    let old = shot.find("f = 6").rect;
    assert!(old.top() >= shot.find("e = 5").rect.bottom() - 0.5, "{old:?}");
    assert!(!shot.rects().any(|r| r.fill == t.new_line()), "a deletion has no new lines to wash");
}

#[test]
fn a_click_on_a_mark_pins_the_old_lines_and_its_revert_key_reports_the_change() {
    let mut editing = changed();
    let at = mark_at(&editing.frame(Vec::new()), "d = 4");
    editing.frame(testing::click(at));
    let away = editing.frame(Vec::new()).find("a = 1").rect.center() + vec2(200.0, 0.0);
    let shot = editing.frame(vec![Event::PointerMoved(away)]);
    assert!(shot.has("d = 0"), "a click pins the old lines while the pointer is away");
    let key = shot.find(crate::icon::ARROW_ARC_LEFT).rect;
    assert!(
        key.y_range().contains(shot.find("d = 0").rect.center().y),
        "the key is on the old line"
    );
    let t = Theme::dark();
    let mark = shot.find("d = 0").rect.left() - t.gap;
    assert!(key.right() < mark, "the key at {key:?} is not left of the mark at {mark}");
    editing.frame(testing::click(key.center()));
    assert_eq!(editing.coded().reverted, Some(1));
}

#[test]
fn a_pinned_change_hides_on_escape_or_a_click_in_the_text() {
    let mut editing = changed();
    let at = mark_at(&editing.frame(Vec::new()), "d = 4");
    editing.frame(testing::click(at));
    editing.frame(vec![press(Key::Escape)]);
    assert!(!editing.frame(Vec::new()).has("d = 0"), "Escape hides the old lines");
    editing.frame(testing::click(at));
    let text = editing.frame(Vec::new()).find("a = 1").rect.center();
    editing.frame(testing::click(text));
    assert!(!editing.frame(Vec::new()).has("d = 0"), "a click in the text hides the old lines");
}

#[test]
fn a_block_of_a_file_marks_no_change() {
    let mut editing = changed();
    editing.editor.within = Some((0, 6));
    let shot = editing.frame(Vec::new());
    let t = Theme::dark();
    let marks = [t.success, t.accent].map(|c| t.change_mark(c));
    assert!(!shot.rects().any(|r| marks.contains(&r.fill)));
}

#[test]
fn the_pointer_on_a_mark_widens_it_and_bands_the_lines_of_its_change() {
    let mut editing = changed();
    let at = mark_at(&editing.frame(Vec::new()), "b = 2");
    editing.frame(vec![Event::PointerMoved(at)]);
    let shot = editing.frame(Vec::new());
    let t = Theme::dark();
    let y = shot.find("b = 2").rect.center().y;
    let across =
        |fill: Color32| shot.rects().find(|r| r.fill == fill && r.rect.y_range().contains(y));
    assert_eq!(across(t.change_mark(t.success)).map(|r| r.rect.width()), Some(5.0));
    assert!(across(t.current_line()).is_some(), "the line of the change is banded");
}

#[test]
fn old_lines_that_a_rest_opened_stay_while_the_pointer_moves_onto_them() {
    let mut editing = changed();
    let shot = rested_on(&mut editing, "d = 4");
    let old = shot.find("d = 0").rect.center();
    editing.at(1.1, vec![Event::PointerMoved(old)]);
    assert!(editing.at(1.2, Vec::new()).has("d = 0"));
}

/// The tokens that `lexing` gives line `line` of `text`.
fn line_tokens(lexing: &Lexing, text: &Rope, line: usize) -> Vec<Token> {
    let bytes = text.line_to_byte(line)..text.line_to_byte(line + 1) - 1;
    lexing.runs(text, bytes).into_iter().map(|(_, token)| token).collect()
}

#[test]
fn a_string_opened_far_above_the_lines_asked_for_colors_them_as_a_string() {
    let text = Rope::from(format!("s = \"\"\"\n{}\"\"\"\nx = 1\n", "x = 1\n".repeat(5000)));
    let lexing = Lexing::new(Some(Lang::Python), FENCES);
    assert_eq!(line_tokens(&lexing, &text, 4000), [Token::String]);
    assert_eq!(line_tokens(&lexing, &text, 10), [Token::String]);
    assert_eq!(line_tokens(&lexing, &text, 4000), [Token::String]);
    assert_eq!(line_tokens(&lexing, &text, 5002), [Token::Operator, Token::Number]);
}

#[test]
fn lines_far_down_a_large_text_are_lexed_from_code_until_later_calls_settle_them() {
    let text = Rope::from(format!("s = \"\"\"\n{}", "x = 1\n".repeat(400_000)));
    let lexing = Lexing::new(Some(Lang::Python), FENCES);
    assert_eq!(line_tokens(&lexing, &text, 399_000), [Token::Operator, Token::Number]);
    assert!(!lexing.settled());
    let calls = (1..100).find(|_| {
        line_tokens(&lexing, &text, 399_000);
        lexing.settled()
    });
    assert!(calls.is_some());
    assert_eq!(line_tokens(&lexing, &text, 399_000), [Token::String]);
}

#[test]
fn lines_asked_for_in_any_order_color_as_they_do_in_a_fresh_lexing() {
    let block = "s = \"\"\"\nx = 1\n\"\"\"\nx = 1\n# x\n";
    let text = Rope::from(block.repeat(500));
    let lexing = Lexing::new(Some(Lang::Python), FENCES);
    for line in (0..2499).map(|n| n * 997 % 2499).chain(250..520).chain((250..520).rev()) {
        let fresh = Lexing::new(Some(Lang::Python), FENCES);
        let expected = line_tokens(&fresh, &text, line);
        assert_eq!(line_tokens(&lexing, &text, line), expected, "line {line}");
    }
}

#[test]
fn a_part_of_a_line_has_only_the_runs_that_overlap_it() {
    let text = Rope::from("x = 1 # a\n".repeat(3));
    let lexing = Lexing::new(Some(Lang::Python), FENCES);
    for _ in 0..2 {
        assert_eq!(lexing.runs(&text, 13..15), [(14..15, Token::Number)]);
        assert_eq!(lexing.runs(&text, 5..13).len(), 2);
    }
}

#[test]
fn parts_of_a_long_line_color_as_they_do_in_a_fresh_lexing() {
    let line = |quote: &str| format!("{quote}{}\n", "x = 1; y = 'a' ".repeat(6000));
    let text = Rope::from(line("") + &line("\"\"\"") + "x = 1\n");
    let lexing = Lexing::new(Some(Lang::Python), FENCES);
    let end = text.len_bytes();
    for start in (0..end - 3000).step_by(2500).chain((0..end - 3000).step_by(2500)) {
        let fresh = Lexing::new(Some(Lang::Python), FENCES);
        let bytes = start..start + 3000;
        assert_eq!(lexing.runs(&text, bytes.clone()), fresh.runs(&text, bytes), "byte {start}");
    }
}

#[test]
fn typing_in_a_long_line_leaves_the_colors_after_the_caret_as_they_were() {
    let code = |n: usize| format!("if(a{n}>=1){{b=[1,{n}];c=\"it is {n}\"}}else{{d='x{n}'}};");
    let line: String = (0..4000).map(code).collect();
    let caret = 60_000;
    let after = |typed: usize| {
        let text = line[..caret].to_string() + &"x".repeat(typed) + &line[caret..];
        let text = Rope::from(text);
        let lexing = Lexing::new(Some(Lang::JavaScript), FENCES);
        let starts = (caret + 100..caret + 12_000).step_by(700);
        let shift = |range: Range<usize>| range.start - typed..range.end - typed;
        let runs = starts.map(|start| {
            let runs = lexing.runs(&text, start + typed..start + typed + 700);
            runs.into_iter().map(|(range, token)| (shift(range), token)).collect::<Vec<_>>()
        });
        runs.collect::<Vec<_>>()
    };
    let before = after(0);
    let strings = before.iter().flatten().filter(|(_, token)| *token == Token::String);
    let written = |range: &Range<usize>| &line[range.clone()];
    assert!(strings.clone().all(|(range, _)| written(range).starts_with(['"', '\''])));
    assert!(strings.count() > 100);
    let changed = |typed: usize| before.iter().zip(after(typed)).filter(|(a, b)| **a != *b).count();
    let changes: Vec<_> = (1..40).map(changed).collect();
    assert_eq!(changes, [0; 39], "the parts whose colors changed, by the chars typed");
}

#[test]
fn a_text_edited_within_a_frame_colors_the_lines_after_the_edit_anew() {
    let mut text = Rope::from("x = 1\n".repeat(100));
    let lexing = Lexing::new(Some(Lang::Python), FENCES);
    assert_eq!(line_tokens(&lexing, &text, 50), [Token::Operator, Token::Number]);
    text.insert(0, "s = \"\"\"\n");
    assert_eq!(line_tokens(&lexing, &text, 50), [Token::String]);
}

#[test]
fn a_text_without_a_lexer_is_settled() {
    assert!(Lexing::default().settled() && Lexing::new(None, FENCES).settled());
}

#[test]
fn a_small_text_settles_on_the_first_call() {
    let text = Rope::from("s = 1\n".repeat(8000));
    let lexing = Lexing::new(Some(Lang::Python), FENCES);
    assert_eq!(line_tokens(&lexing, &text, 7999), [Token::Operator, Token::Number]);
    assert!(lexing.settled());
}

#[test]
fn an_edit_far_above_the_lines_asked_for_colors_them_anew() {
    let open = format!("s = \"\"\"\n{}", "x = 1\n".repeat(5000));
    let mut lexing = Lexing::new(Some(Lang::Python), FENCES);
    assert_eq!(line_tokens(&lexing, &Rope::from(open.as_str()), 4000), [Token::String]);
    lexing.edited(0);
    let closed = Rope::from(open.replacen("\"\"\"", "\"\"", 1));
    assert_eq!(line_tokens(&lexing, &closed, 4000), [Token::Operator, Token::Number]);
}

#[test]
fn dragging_the_scrollbars_thumb_scrolls_from_where_it_was_grabbed_and_selects_nothing() {
    let mut editing = Editing::new(&x_lines(), (0, 0));
    let bar = editing.id.with("bar");
    let track = editing.screen.widgets().into_iter().find(|w| w.id == bar).expect("the bar").rect;
    let grab = pos2(track.center().x, track.top() + 4.0);
    let pressed = editing.frame(vec![Event::PointerMoved(grab), testing::button(grab, true)]);
    assert_eq!(pressed.count("x0"), 1, "a press on the thumb moves nothing: {pressed:?}");
    for step in 1..=4 {
        let at = grab + vec2(0.0, track.height() / 2.0 * step as f32 / 4.0);
        editing.frame(vec![Event::PointerMoved(at)]);
    }
    let end = grab + vec2(0.0, track.height() / 2.0);
    editing.frame(vec![testing::button(end, false)]);
    let shot = editing.frame(Vec::new());
    // Half of the bytes of the text end in line 211, as lines up to 9, 99 and 399 take 3, 4 and 5 bytes.
    assert!(shot.count("x0") == 0 && shot.count("x211") == 1, "{shot:?}");
    assert_eq!(editing.selection, (0, 0));
}

/// Reads the text and color of each section of the galley whose line contains `line`.
fn sections(shot: &Screenshot, line: &str) -> Vec<(String, Color32)> {
    let whole = shot.texts.iter().find(|text| text.text.contains(line)).expect("the line");
    let sections = testing::sections(&shot.text_shape(&whole.text).galley.job);
    sections.map(|(text, f)| (text.to_string(), f.color)).collect()
}

#[test]
fn a_region_after_the_caret_colors_its_own_chars_in_the_frame_that_types_before_it() {
    let mut editing = Editing::new("x = foo\n", (0, 0));
    editing.editor.regions = vec![(4..7, Meaning::Function)].into();
    editing.frame(Vec::new());
    let typed = editing.frame(vec![Event::Text("a".into())]);
    editing.editor.regions = vec![(5..8, Meaning::Function)].into();
    let after = editing.frame(Vec::new());
    assert_eq!(sections(&typed, "foo"), sections(&after, "foo"));
}

#[test]
fn a_ghost_at_the_caret_stays_after_a_char_typed_there_in_the_frame_that_types() {
    let mut editing = Editing::new("f(1, \n", (5, 5));
    editing.editor.ghost = Some(Ghost { at: 5, text: "count)".into(), active: None });
    editing.frame(Vec::new());
    let left =
        |shot: &Screenshot| shot.texts.iter().find(|t| t.text == "count)").map(|t| t.rect.left());
    let typed = left(&editing.frame(vec![Event::Text("2".into())]));
    editing.editor.ghost = Some(Ghost { at: 6, text: "count)".into(), active: None });
    assert_eq!(typed, left(&editing.frame(Vec::new())));
}

#[test]
fn the_scrollbars_handle_clears_the_outline_of_a_window_with_round_corners() {
    let rights = [0.0, 10.0].map(|radius| {
        let mut editing = Editing::new(&x_lines(), (0, 0));
        crate::set_window_radius(&editing.screen.ctx, radius);
        let shot = editing.frame(Vec::new());
        let edge = editing.screen.ctx.content_rect().right();
        let handles =
            shot.rects().filter(|r| r.rect.width() == 4.0 && r.rect.right() > edge - 10.0);
        handles.map(|r| r.rect.right()).collect::<Vec<_>>()
    });
    assert_eq!(rights[0].len(), 1, "{rights:?}");
    assert_eq!(rights[1], vec![rights[0][0] - 1.0]);
}

#[test]
fn a_char_typed_in_the_frame_of_the_enter_before_it_goes_on_the_new_line() {
    let mut editing = Editing::new("", (0, 0));
    editing.focus = true;
    editing.frame(Vec::new());
    editing.frame(vec![press(Key::Enter), Event::Text("a".into())]);
    assert_eq!((editing.text.as_str(), editing.selection), ("\na", (2, 2)));
}

#[test]
fn a_line_key_at_a_caret_past_the_end_of_the_text_acts_at_its_end() {
    let mut editing = Editing::new("a", (0, 0));
    (editing.selection, editing.focus) = ((9, 9), true);
    editing.frame(vec![press(Key::Enter)]);
    assert_eq!((editing.text.as_str(), editing.selection), ("a\n", (2, 2)));
}

#[test]
fn a_find_opened_with_a_selection_past_the_end_of_the_text_draws() {
    let text = Rope::from_str("a");
    let screen = pane();
    // The bar is only measured in its first frame.
    let shots = [vec![chord(Key::F, Modifiers::COMMAND)], Vec::new()].map(|events| {
        let draw = |ui: &mut Ui| {
            let ids = [Id::unique("find"), Id::unique("typed")];
            ui.memory_mut(|m| m.request_focus(ids[1]));
            let _ =
                find(ui, ids, &text, &mut (4, 9), ui.max_rect(), false, &FindResults::default());
        };
        screen.run(testing::input_at(screen.size, events), draw).0
    });
    assert!(shots[1].has("Find"), "{:?}", shots[1].texts);
}

#[test]
fn a_long_text_whose_tail_starts_inside_a_char_draws() {
    for last in ["", "a", "aa"] {
        let text = "語\n".repeat(1 << 13) + last;
        assert!(!Editing::new(&text, (0, 0)).frame(Vec::new()).texts.is_empty());
    }
}

#[test]
fn a_cut_by_the_menus_keys_while_the_pointer_is_over_the_text_draws() {
    let mut editing = Editing::new("alpha beta", (0, 10));
    let line = editing.frame(Vec::new()).find("alpha beta").rect;
    let over = pos2(line.right() - 4.0, line.center().y);
    editing.frame(testing::right_click(over));
    editing.frame(Vec::new());
    let left = pos2(line.right() - 12.0, line.center().y);
    editing.frame(vec![Event::PointerMoved(left)]);
    editing.frame(vec![press(Key::ArrowDown)]);
    editing.frame(vec![press(Key::Enter)]);
    assert_eq!(editing.text, "");
}

#[test]
fn the_boxes_of_ranges_are_those_of_their_glyphs_in_the_rows_in_view() {
    let ctx = testing::context();
    let galley = std::cell::RefCell::new(None);
    ctx.run_ui(egui::RawInput::default(), |ui| {
        let text = "ab cd ef gh\nij kl mn op".to_string();
        *galley.borrow_mut() =
            Some(ui.painter().layout(text, egui::FontId::monospace(13.0), Color32::WHITE, 45.0));
    })
    .textures_delta
    .clear();
    let galley = galley.take().unwrap();
    let mut starts = vec![0];
    for row in &galley.rows {
        starts.push(starts.last().unwrap() + row.char_count_including_newline().0);
    }
    let everything = egui::Rangef::EVERYTHING;
    let len = *starts.last().unwrap();
    for (start, end) in (0..len).flat_map(|a| (a..=len).map(move |b| (a, b))) {
        let touched = galley.rows.iter().zip(&starts).filter(|(row, from)| {
            start.max(**from) < end.min(**from + row.char_count_excluding_newline().0)
        });
        let boxes = runs(&galley, everything, std::iter::once(start..end));
        assert_eq!(boxes.len(), touched.count(), "{start}..{end}");
    }
    let above = egui::Rangef::new(-900.0, -800.0);
    assert!(runs(&galley, above, std::iter::once(0..len)).is_empty());
}

use egui::Id;

use crate::fixtures::draw_pane;
use lex::Lang;

use super::{Card, show};
use crate::testing::Screenshot;

/// Draws `card` in a pane that is `width` wide, or as wide as a pane is without one.
fn drawn(width: Option<f32>, card: &Card) -> Screenshot {
    draw_pane(|ui| {
        width.into_iter().for_each(|width| ui.set_max_width(width));
        show(ui, Id::unique("card"), card);
    })
}

#[test]
fn a_head_too_wide_for_its_card_breaks_before_each_arrow() {
    let head = "sum :: forall (t :: Type -> Type) a. (Foldable t, Num a) => t a -> a";
    let card = Card { head: Some((head, Some(Lang::Haskell))), ..Card::default() };
    let shot = drawn(Some(400.0), &card);
    let drawn = shot.texts.iter().find(|p| p.text.starts_with("sum ::")).expect("the head");
    assert!(drawn.text.contains("\n    => t a\n    -> a"), "{:?}", drawn.text);
    assert!(drawn.rect.width() <= 400.0, "the head is {} wide", drawn.rect.width());
}

#[test]
fn a_wide_head_breaks_before_each_arrow_that_is_not_ascii() {
    let head = "λ-sum : ∀ {t : Type → Type} {a : Type} [Foldable t] [Add a] → t a → a";
    let card = Card { head: Some((head, None)), ..Card::default() };
    let shot = drawn(Some(400.0), &card);
    let drawn = shot.texts.iter().find(|p| p.text.starts_with("λ-sum")).expect("the head");
    assert!(drawn.text.contains("\n    → t a\n    → a"), "{:?}", drawn.text);
}

#[test]
fn a_rule_in_the_docs_is_a_hairline_across_the_card_and_a_line_under_words_still_heads_them() {
    let body = "```rust\npub struct S;\n```\n\n---\n\nThe presses.\n\nUsage\n-----\n\nIn a frame.";
    assert_eq!(
        super::broken_apart(body),
        ["```rust\npub struct S;\n```\n\n", "\nThe presses.\n\nUsage\n-----\n\nIn a frame."]
    );
    let card = Card { body: Some(body), ..Card::default() };
    let shot = drawn(Some(400.0), &card);
    assert!(!shot.has("---"), "the rule is drawn as words");
    let words = shot.find("The presses.").rect;
    let code = shot.texts.iter().find(|p| p.text.contains("pub struct S;")).expect("the code").rect;
    assert!((code.left() - words.left()).abs() < 0.5, "the code is set in from the words");
    let t = crate::Theme::dark();
    let card = shot.rects().find(|r| r.fill == t.surface).expect("the card").rect;
    let across = shot.segments().any(|(points, _)| {
        let between = (code.bottom()..=words.top()).contains(&points[0].y);
        // It meets the card's line on either side.
        between && (points[1].x - points[0].x).abs() >= card.width() - 2.0
    });
    let segments: Vec<_> = shot.segments().map(|(p, _)| *p).collect();
    assert!(across, "no hairline across {card:?} between {code:?} and {words:?}: {segments:?}");
}

#[test]
fn a_cards_code_is_set_at_the_size_of_its_words() {
    let body = "Some words.\n\n```rust\nlet x = 1;\n```";
    let card = Card {
        head: Some(("fn total() -> u32", Some(Lang::Rust))),
        body: Some(body),
        ..Card::default()
    };
    let shot = drawn(None, &card);
    let size = |text: &str| {
        let shape = shot.texts.iter().find(|p| p.text.contains(text)).expect(text);
        shot.text_shape(&shape.text)
            .galley
            .job
            .sections
            .iter()
            .map(|s| s.format.font_id.size)
            .fold(0.0, f32::max)
    };
    assert_eq!(
        [size("fn total"), size("let x = 1;"), size("Some words.")],
        [crate::theme::HINT; 3]
    );
}

#[test]
fn a_hints_headline_is_in_the_bodys_color_even_with_words_under_it() {
    let t = crate::Theme::dark();
    let why = crate::code::Explanation {
        headline: "expected due to this".into(),
        detail: vec!["original".into()],
        ..Default::default()
    };
    let hint = crate::code::severity_color(&t, crate::code::Severity::Hint);
    let card = Card { findings: vec![(hint, &why)], ..Card::default() };
    let shot = drawn(None, &card);
    assert_eq!(shot.find("expected due to this").color, t.text);
}

#[test]
fn a_cards_value_follows_its_head_and_its_rows_count_those_left_out() {
    let sample = crate::table::Sample {
        columns: vec!["model".into(), "score".into()],
        rows: vec![("0".into(), vec!["tiny".into(), "0.41".into()])],
        total: 1204,
        ..Default::default()
    };
    let card = Card {
        head: Some(("df: DataFrame", Some(Lang::Python))),
        note: Some("1,204 × 2"),
        sample: Some((&sample, false)),
        ..Card::default()
    };
    let shot = drawn(None, &card);
    let (head, note) = (shot.find("df: DataFrame").rect, shot.find("1,204 × 2").rect);
    assert!(note.left() > head.right() && (note.center().y - head.center().y).abs() < 2.0);
    assert!(shot.has("MODEL") && shot.has("tiny") && shot.has("0.41"), "{:?}", shot.texts);
    assert!(shot.has("1,203 more rows") && shot.find("tiny").rect.top() > head.bottom());
}

#[test]
fn a_cards_rows_are_as_wide_as_their_columns() {
    let sample = crate::table::Sample {
        columns: vec!["model".into(), "score".into()],
        rows: vec![("0".into(), vec!["tiny".into(), "0.41".into()])],
        total: 1,
        ..Default::default()
    };
    let card = Card { sample: Some((&sample, false)), ..Card::default() };
    let shot = drawn(None, &card);
    let score = shot.find("0.41").rect;
    assert!(score.right() < crate::fixtures::PANE.x / 2.0, "{score:?}");
}

#[test]
fn code_under_words_is_set_in_and_wraps_at_its_own_indent() {
    let line = |label: &str, code: &str| crate::code::CodeLine {
        label: label.into(),
        code: code.into(),
        ..Default::default()
    };
    let long = "(file: int | str | bytes, mode: str, buffering: int) -> TextIOWrapper";
    let why = crate::code::Explanation {
        headline: "No overload matches".into(),
        code_lines: vec![line("Overloads:", ""), line("", long), line("  and 2 more", "")],
        ..Default::default()
    };
    let color = crate::Theme::dark().danger;
    let card = Card { findings: vec![(color, &why)], lang: Some(Lang::Python), ..Card::default() };
    let shot = drawn(Some(300.0), &card);
    let [heading, more] = ["Overloads:", "and 2 more"].map(|text| shot.find(text).rect);
    let code = shot.texts.iter().find(|p| p.text == long).expect("the code").rect;
    let gap = crate::Theme::dark().gap;
    assert!((code.left() - heading.left() - gap).abs() < 1.0, "{code:?} under {heading:?}");
    assert!((code.left() - more.left()).abs() < 1.0, "{more:?} under {code:?}");
    assert!(code.height() > heading.height() * 1.5 && code.right() <= 300.0, "{code:?}");
    assert!(heading.bottom() <= code.top() + 0.5 && code.bottom() <= more.top() + 0.5);
}

#[test]
fn the_lead_of_a_line_of_code_colors_it_and_is_not_drawn() {
    let code = "(a: list[int], /, b: int = 0) -> int";
    let why = crate::code::Explanation {
        headline: "No overload matches".into(),
        code_lines: vec![crate::code::CodeLine {
            lead: "def f",
            code: code.into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let color = crate::Theme::dark().danger;
    let card = Card { findings: vec![(color, &why)], lang: Some(Lang::Python), ..Card::default() };
    let shot = drawn(None, &card);
    let job = &shot.text_shape(code).galley.job;
    assert_eq!(job.text, code);
    let color = |at: usize| crate::testing::format_at(job, at).color;
    let types: Vec<_> = code.match_indices("int").map(|(at, _)| color(at)).collect();
    assert!(types.iter().all(|c| *c == types[0] && *c != color(1)), "{types:?}");
}

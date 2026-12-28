use egui::{Event, Modifiers, Vec2, pos2, vec2};

use crate::testing::{Screen, Screenshot, button, click, wheel, wheel_by};
use crate::*;

const CHART: Vec2 = vec2(640.0, 400.0);

/// Draws a frame of `events` on `screen` of a table of `rows` under the flat `heads`.
fn show(
    screen: &Screen,
    heads: &[&str],
    rows: &mut (impl table::Rows + ?Sized),
    events: Vec<Event>,
) -> Screenshot {
    screen.draw(events, |ui| {
        _ = table::show(
            ui,
            &table::Heads::flat(heads),
            rows,
            &mut table::Grid::default(),
            None,
            false,
        )
    })
}

#[test]
fn a_table_measures_its_columns_on_its_leading_rows_and_draws_only_the_rows_in_sight() {
    let mut rows: Vec<_> = (0..100_000)
        .map(|i| {
            vec![
                table::Cell::Label(format!("row-{i}").into()),
                table::Cell::Figure(format!("{i}.00").into()),
            ]
        })
        .collect();
    rows[1000][0] = table::Cell::Label("wide ".repeat(200).into());
    let shot = show(&Screen::new(CHART), &["Name", "Value"], &mut rows[..], Vec::new());
    assert!(under_all(&shot, &["NAME", "VALUE", "row-0"]) && !shot.has("row-99999"), "{shot:?}");
    let right = shot.find("0.00").rect.right();
    assert!(right <= CHART.x, "a row past the measured ones widened a column");
}

#[test]
fn a_figure_wider_than_its_column_is_cut_at_rest_and_runs_back_whole_under_the_pointer() {
    // The rows past those that the columns are measured on hold a figure wider than any measured.
    let mut rows: Vec<_> = (0..400)
        .map(|i| {
            let figure = if i < 300 { "1".to_string() } else { "1234567890.5".to_string() };
            vec![table::Cell::Label("x".into()), table::Cell::Figure(figure.into())]
        })
        .collect();
    let screen = Screen::new(CHART);
    let mut draw = |events| show(&screen, &["A", "B"], &mut rows[..], events);
    draw(vec![Event::PointerMoved(pos2(20.0, 200.0)), wheel(-100_000.0)]);
    let shot = draw(Vec::new());
    let wide = shot.texts.iter().filter(|p| p.text == "1234567890.5").nth(5).unwrap();
    assert!(wide.clip.left() > wide.rect.left(), "the figure was not cut at rest: {:?}", wide.clip);
    let at = pos2(wide.clip.left() + 2.0, wide.rect.center().y);
    draw(vec![Event::PointerMoved(at)]);
    let hovered = draw(Vec::new());
    // It runs back over the column before it, and starts at the table's left rather than past it.
    let whole = (hovered.texts.iter()).filter(|p| p.text == "1234567890.5").any(|p| {
        let row = (p.rect.center().y - at.y).abs() < 1.0;
        row && p.rect.left() >= 0.0 && p.clip.contains_rect(p.rect)
    });
    assert!(whole, "the figure under the pointer was not shown whole");
}

#[test]
fn a_table_packs_its_columns_from_the_left_and_starts_names_after_a_figure_a_gap_further_on() {
    let mut rows = [vec![table::Cell::Figure("0.2027".into()), table::Cell::Label("1M".into())]];
    let shot = show(&Screen::new(CHART), &["10DC", "Tenor"], &mut rows[..], Vec::new());
    let (figure, name) = (shot.find("0.2027").rect, shot.find("1M").rect);
    assert!(name.right() < CHART.x / 4.0, "the table spread its columns: {shot:?}");
    assert!(name.left() - figure.right() > 12.0, "{figure:?} reads as one column with {name:?}");
}

#[test]
fn a_label_and_a_figure_too_wide_for_their_columns_are_cut_at_the_edge_between_them() {
    // The rows past those that the columns are measured on hold a label and a figure wider than any measured.
    let mut rows: Vec<_> = (0..310)
        .map(|_| vec![table::Cell::Label("x".into()), table::Cell::Figure("1".into())])
        .collect();
    rows[305][0] = table::Cell::Label("a long name".into());
    rows[306][1] = table::Cell::Figure("1234567890.5".into());
    let screen = Screen::new(CHART);
    let mut draw = |events| show(&screen, &["A", "B"], &mut rows[..], events);
    draw(vec![Event::PointerMoved(pos2(CHART.x - 1.0, 200.0)), wheel(-100_000.0)]);
    let shot = draw(Vec::new());
    let (label, figure) = (shot.find("a long name"), shot.find("1234567890.5"));
    assert!(label.clip.right() < label.rect.right(), "the label was not cut: {:?}", label.clip);
    assert_eq!(label.clip.right(), figure.clip.left());
}

#[test]
fn a_table_numbers_its_rows_in_a_gutter_that_stays_as_it_scrolls_across() {
    let wide = "9".repeat(200);
    let mut rows: Vec<_> = (0..30)
        .map(|_| vec![table::Cell::Figure(wide.clone().into()), table::Cell::Label("end".into())])
        .collect();
    let screen = Screen::new(CHART);
    let mut draw = |events| show(&screen, &["A", "B"], &mut rows[..], events);
    let shot = draw(Vec::new());
    let (one, two) = (shot.find("1").rect, shot.find("2").rect);
    assert!(one.right() <= shot.find(&wide).rect.left() && one.top() < two.top(), "{shot:?}");
    let across = wheel_by(vec2(-2000.0, 0.0));
    draw(vec![Event::PointerMoved(pos2(300.0, 200.0)), across]);
    // The scroll runs on for some frames, and a cell is drawn only once it is in sight.
    let shot = (0..100).map(|_| draw(Vec::new())).find(|shot| shot.has("end"));
    let shot = shot.expect("the table did not scroll across");
    let (one, figure) = (shot.find("1"), shot.find(&wide));
    assert!(one.rect.left() >= 0.0, "the gutter scrolled away: {shot:?}");
    let clip = figure.clip;
    assert!(clip.left() >= one.rect.right(), "a cell ran under the gutter: {clip:?}");
}

fn under_all(shot: &Screenshot, expected: &[&str]) -> bool {
    expected.iter().all(|w| shot.has(w))
}

/// Rows of one figure each that `names` names in the gutter.
struct LabeledRows(Vec<(&'static str, &'static str)>);

impl table::Rows for LabeledRows {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn row(&self, r: usize) -> impl Iterator<Item = table::Cell<'_>> {
        std::iter::once(table::Cell::Figure(self.0[r].1.into()))
    }

    fn label(&self, r: usize) -> Option<std::borrow::Cow<'_, str>> {
        Some(self.0[r].0.into())
    }
}

#[test]
fn an_inline_table_names_its_rows_in_the_gutter_and_is_as_tall_as_its_rows() {
    let mut rows = LabeledRows(vec![("alpha", "1.5"), ("beta", "2.5")]);
    let screen = Screen::new(CHART);
    let mut height = 0.0;
    let shot = screen.draw(Vec::new(), |ui| {
        let id = egui::Id::unique("frame");
        height = table::inline(ui, id, &table::Heads::flat(&["Value"]), &mut rows).rect.height();
    });
    assert!(shot.has("alpha") && shot.has("beta") && !shot.has("1\n"), "{shot:?}");
    assert!(shot.find("alpha").rect.right() < shot.find("1.5").rect.left());
    assert!(height < CHART.y / 2.0, "{height}");
}

#[test]
fn a_heading_shared_by_neighboring_columns_is_drawn_once_over_them() {
    let mut rows: Vec<Vec<table::Cell>> = vec![vec![
        table::Cell::Figure("1".into()),
        table::Cell::Figure("2".into()),
        table::Cell::Figure("3".into()),
    ]];
    let heads =
        table::Heads::levels(vec![vec!["Rain", "mm"], vec!["Rain", "days"], vec!["Sun", "hours"]]);
    let screen = Screen::new(CHART);
    let (mut height, mut row) = (0.0, 0.0);
    let shot = screen.draw(Vec::new(), |ui| {
        row = crate::theme(ui).row;
        height =
            table::inline(ui, egui::Id::unique("grouped"), &heads, &mut rows[..]).rect.height();
    });
    assert_eq!(shot.count("RAIN"), 1, "{shot:?}");
    assert!(shot.find("RAIN").rect.bottom() <= shot.find("MM").rect.top(), "{shot:?}");
    assert!(shot.find("SUN").rect.left() >= shot.find("DAYS").rect.right(), "{shot:?}");
    assert!((height - row * 3.0).abs() < 1.0, "{height} for two levels and one row of {row}");
}

/// Rows of `columns` labels each that count the reads of a row.
struct KeyedRows {
    key: u64,
    columns: usize,
    reads: std::cell::Cell<usize>,
}

impl table::Rows for KeyedRows {
    fn len(&self) -> usize {
        10_000
    }

    fn row(&self, r: usize) -> impl Iterator<Item = table::Cell<'_>> {
        self.reads.set(self.reads.get() + 1);
        (0..self.columns).map(move |c| table::Cell::Label(format!("{r}-{c} {}", self.key).into()))
    }

    fn key(&self) -> Option<u64> {
        Some(self.key)
    }
}

#[test]
fn a_table_measures_its_leading_rows_again_only_where_their_key_changes() {
    let mut rows = KeyedRows { key: 1, columns: 2, reads: 0.into() };
    let screen = Screen::new(CHART);
    let mut draw = |key| {
        (rows.key, rows.reads) = (key, 0.into());
        show(&screen, &["A", "B"], &mut rows, Vec::new());
        rows.reads.get()
    };
    let (first, again, changed) = (draw(1), draw(1), draw(123_456_789));
    assert!(first > 256 && again < 64, "{first} rows read, then {again}");
    assert!(changed > 256, "{changed} rows read for another key");
}

#[test]
fn a_table_draws_only_the_columns_in_sight() {
    let mut rows = KeyedRows { key: 1, columns: 200, reads: 0.into() };
    let heads: Vec<String> = (0..200).map(|c| format!("H{c}")).collect();
    let heads: Vec<&str> = heads.iter().map(String::as_str).collect();
    let shot = show(&Screen::new(CHART), &heads, &mut rows, Vec::new());
    assert!(shot.has("H0") && shot.has("0-0 1") && !shot.has("H199") && !shot.has("0-199 1"));
}

#[test]
fn names_too_wide_for_the_pane_are_narrowed_to_fit_and_cut_to_one_line_that_a_window_can_show() {
    let long = "two\nlines ".repeat(100_000);
    let mut rows = [vec![
        table::Cell::Label("id".into()),
        table::Cell::Label(long.into()),
        table::Cell::Figure("1.5".into()),
    ]];
    let shot = show(&Screen::new(CHART), &["Key", "Text", "Took"], &mut rows[..], Vec::new());
    let text = shot.texts.iter().find(|p| p.text.starts_with("two lines")).unwrap();
    assert!(text.text.len() <= 1000 && !text.text.contains('\n'), "{} bytes", text.text.len());
    assert!(text.clip.right() < text.rect.right(), "the text was not cut: {:?}", text.clip);
    assert!(shot.find("1.5").rect.right() <= CHART.x, "the columns do not fit: {shot:?}");
}

/// Labels `r{row}c{column}` in `rows` rows of three columns.
fn labels(rows: usize) -> Vec<Vec<table::Cell<'static>>> {
    let cell = |r, c| table::Cell::Label(format!("r{r}c{c}").into());
    (0..rows).map(|r| (0..3).map(|c| cell(r, c)).collect()).collect()
}

/// Draws `rows` in `grid` with the keys for each of `frames` and one more.
fn pressed(
    screen: &Screen,
    (grid, rows): (&mut table::Grid, &mut [Vec<table::Cell>]),
    found: Option<table::Found>,
    frames: Vec<Vec<Event>>,
) -> Screenshot {
    let heads = table::Heads::flat(&["A", "B", "C"]);
    let mut draw =
        |events| screen.draw(events, |ui| _ = table::show(ui, &heads, rows, grid, found, true));
    frames.into_iter().for_each(|events| _ = draw(events));
    draw(Vec::new())
}

#[test]
fn a_press_selects_a_cell_a_row_or_a_column_and_a_drag_or_shift_extends_it() {
    use table::Unit::{Cells, Columns, Rows};
    let (screen, mut grid, mut rows) = (Screen::new(CHART), table::Grid::default(), labels(9));
    let shot = pressed(&screen, (&mut grid, &mut rows), None, vec![vec![]]);
    let mut select = |frames| {
        pressed(&screen, (&mut grid, &mut rows), None, frames);
        grid.selected().map(|s| (s.rows, s.columns, s.unit))
    };
    let (from, to) = (shot.at("r1c1"), shot.at("r3c2"));
    assert_eq!(select(vec![click(from)]), Some((1..2, 1..2, Cells)));
    let drag = vec![
        vec![Event::PointerMoved(to), button(to, true)],
        vec![Event::PointerMoved(from)],
        vec![button(from, false)],
    ];
    assert_eq!(select(drag), Some((1..4, 1..3, Cells)));
    let keys = [(egui::Key::ArrowDown, Modifiers::NONE), (egui::Key::ArrowLeft, Modifiers::SHIFT)];
    let keys = keys.map(|(key, modifiers)| vec![testing::key(key, modifiers)]);
    assert_eq!(select(keys.to_vec()), Some((2..3, 0..2, Cells)));
    let number = shot.texts.iter().find(|t| t.text == "4" && t.rect.right() < from.x).unwrap();
    assert_eq!(select(vec![click(number.rect.center())]), Some((3..4, 0..3, Rows)));
    assert_eq!(select(vec![click(shot.at("B"))]), Some((0..9, 1..2, Columns)));
    assert_eq!(select(vec![vec![testing::press(egui::Key::Escape)]]), None);
}

#[test]
fn the_cursor_of_a_table_stays_in_view_as_the_keys_move_it() {
    let (screen, mut grid, mut rows) = (Screen::new(CHART), table::Grid::default(), labels(500));
    let key = |key, modifiers| vec![testing::key(key, modifiers)];
    let mut shot = |frames| pressed(&screen, (&mut grid, &mut rows), None, frames);
    let end = shot(vec![vec![], key(egui::Key::End, Modifiers::COMMAND), vec![]]);
    assert!(end.has("r499c2") && !end.has("r0c0"), "{end:?}");
    let up = shot(vec![key(egui::Key::ArrowUp, Modifiers::COMMAND), vec![]]);
    let (first, heading) = (up.find("r0c2").rect, up.find("C").rect);
    assert!(first.top() >= heading.bottom(), "the headings cover the cursor");
}

#[test]
fn a_drag_of_a_headings_edge_sets_the_width_of_its_column_alone_and_a_double_click_fits_it() {
    let (screen, mut grid, mut rows) = (Screen::new(CHART), table::Grid::default(), labels(9));
    let lefts = |shot: &Screenshot| ["r0c0", "r0c1", "r0c2"].map(|c| shot.find(c).rect.left());
    let shot = pressed(&screen, (&mut grid, &mut rows), None, vec![vec![]]);
    let before = lefts(&shot);
    // The edge of the first column is a padding before the text of the second.
    let pad = before[0] - shot.texts.iter().find(|t| t.text == "1").unwrap().rect.right();
    let from = pos2(before[1] - pad * 0.5, shot.find("B").rect.center().y);
    let to = from + vec2(60.0, 0.0);
    let drag = vec![
        vec![Event::PointerMoved(from)],
        vec![button(from, true)],
        vec![Event::PointerMoved(to)],
        vec![button(to, false)],
    ];
    let shot = pressed(&screen, (&mut grid, &mut rows), None, drag);
    let wide = lefts(&shot);
    let moved = [0, 1, 2].map(|c| wide[c] - before[c]);
    assert!(moved[0].abs() < 0.1 && (moved[1] - 60.0).abs() < 2.0, "{moved:?}");
    assert!((moved[2] - moved[1]).abs() < 0.1, "another column changed its width: {moved:?}");
    assert!(grid.selected().is_none(), "the drag selected cells");
    let click = || testing::click_frames(to).to_vec();
    let shot = pressed(&screen, (&mut grid, &mut rows), None, [click(), click()].concat());
    let fitted = lefts(&shot);
    assert!((0..3).all(|c| (fitted[c] - before[c]).abs() < 1.0), "{before:?} {fitted:?}");
}

#[test]
fn the_find_of_a_table_steps_among_its_matches_and_wraps() {
    let (screen, mut grid, mut rows) = (Screen::new(CHART), table::Grid::default(), labels(400));
    let cells = [(2, 1), (2, 2), (300, 0)];
    let found = table::Found { cells: &cells, total: 3, searching: false, wrong: false };
    let key = |key, modifiers| vec![testing::key(key, modifiers)];
    let mut shot = |frames| {
        let shot = pressed(&screen, (&mut grid, &mut rows), Some(found), frames);
        (grid.cursor(), shot)
    };
    shot(vec![vec![], key(egui::Key::F, Modifiers::COMMAND), vec![], vec![]]);
    let (at, _) = shot(vec![vec![Event::Text("r".into())], vec![]]);
    assert_eq!(at, Some((2, 1)), "typing goes to the first match");
    let enter = || key(egui::Key::Enter, Modifiers::NONE);
    let (at, seen) = shot(vec![enter(), enter(), vec![]]);
    assert_eq!(at, Some((300, 0)));
    assert!(seen.has("3 of 3") && seen.has("r300c0"), "{seen:?}");
    assert_eq!(shot(vec![enter()]).0, Some((2, 1)));
    assert_eq!(shot(vec![key(egui::Key::Enter, Modifiers::SHIFT)]).0, Some((300, 0)));
    let (_, closed) = shot(vec![key(egui::Key::Escape, Modifiers::NONE)]);
    assert!(!closed.has("3 of 3"), "{closed:?}");
}

#[test]
fn a_tables_find_gives_the_focus_back_to_the_table_as_it_closes() {
    let (screen, mut grid, mut rows) = (Screen::new(CHART), table::Grid::default(), labels(4));
    let key = |key, modifiers| vec![testing::key(key, modifiers)];
    let open = key(egui::Key::F, Modifiers::COMMAND);
    let shot = pressed(&screen, (&mut grid, &mut rows), None, vec![vec![], open, vec![]]);
    assert!(shot.has("Aa"), "{shot:?}");
    let escape = vec![key(egui::Key::Escape, Modifiers::NONE)];
    let shot = pressed(&screen, (&mut grid, &mut rows), None, escape);
    assert!(!shot.has("Aa") && grid.has_focus(&screen.ctx), "{shot:?}");
}

#[test]
fn a_sample_counts_the_rows_that_it_leaves_out_in_groups_of_three_digits() {
    let rows = vec![("0".to_string(), vec!["a".to_string()])];
    let sample = |total| super::Sample {
        columns: vec!["x".into()],
        rows: rows.clone(),
        total,
        ..Default::default()
    };
    assert_eq!(sample(1).more(), None);
    assert_eq!(sample(2).more().as_deref(), Some("1 more row"));
    assert_eq!(sample(1_234_568).more().as_deref(), Some("1,234,567 more rows"));
    assert_eq!(super::grouped(999), "999");
}

#[test]
fn a_typed_value_shares_a_baseline_with_the_label_and_the_choice_of_its_row() {
    let screen = Screen::new(vec2(800.0, 200.0));
    let shot = screen.draw(vec![], |ui| {
        let table = table::Editable {
            heads: &[("", 0.3), ("", 0.3), ("", 0.4)],
            rows: 1,
            ..Default::default()
        };
        table::editable(ui, &table, |ui, row| {
            row.text(ui, 0, "Scrollback", false);
            row.cell(ui, 1, |ui| table::typed(ui, "10000", true));
            row.cell(ui, 2, |ui| button::choice(ui, "meta", (&["Neither"], ""), &mut 0));
        });
    });
    let baseline = |text: &str| {
        let shape = shot.text_shape(text);
        let row = &shape.galley.rows[0];
        shape.pos.y + row.pos.y + row.glyphs[0].pos.y
    };
    let label = baseline("Scrollback");
    for text in ["10000", "Neither"] {
        assert!((baseline(text) - label).abs() <= 0.5, "{text} {} {label}", baseline(text));
    }
}

#[test]
fn a_sample_in_a_band_sets_its_figures_at_the_right_edge_in_the_color_of_numbers() {
    let sample = super::Sample {
        columns: vec!["model".into(), "score".into()],
        rows: vec![("0".into(), vec!["tiny".into(), "0.41".into()])],
        total: 1204,
        ..Default::default()
    };
    let mut number = None;
    let shot = crate::fixtures::draw_pane(|ui| {
        number = Some(crate::theme(ui).syntax.of(lex::Token::Number));
        super::sample(ui, egui::Id::unique("band"), &sample, false, Some("Open as Tab"));
    });
    let (score, name) = (shot.find("0.41"), shot.find("tiny"));
    assert_eq!(Some(score.color), number);
    assert!(score.rect.right() > crate::fixtures::PANE.x - 20.0, "{:?}", score.rect);
    assert!(name.rect.right() < crate::fixtures::PANE.x / 2.0, "{:?}", name.rect);
    let action = shot.find("Open as Tab").rect;
    assert!(action.right() > crate::fixtures::PANE.x - 20.0 && action.top() > score.rect.bottom());
}

#[test]
fn a_sample_colors_the_constants_of_its_language_and_not_other_words() {
    let sample = super::Sample {
        columns: ["payer", "vol", "kind", "low"].map(String::from).to_vec(),
        rows: vec![("0".into(), ["True", "nan", "normal", "-inf"].map(String::from).to_vec())],
        total: 1,
        constants: lex::Lang::Python.constants(),
        ..Default::default()
    };
    let mut colors = None;
    let shot = crate::fixtures::draw_pane(|ui| {
        let t = crate::theme(ui);
        colors = Some((t.syntax.of(lex::Token::Keyword), t.text));
        super::sample(ui, egui::Id::unique("band"), &sample, false, None);
    });
    let (constant, plain) = colors.unwrap();
    for text in ["True", "nan", "-inf"] {
        assert_eq!(shot.find(text).color, constant, "{text}");
    }
    assert_eq!(shot.find("normal").color, plain);
}

#[test]
fn the_items_of_a_list_share_a_line_where_they_fit() {
    let names = ["'a1'", "'sigma1'", "'a2'", "'rho'"];
    let rows = names.iter().enumerate().map(|(k, name)| (k.to_string(), vec![name.to_string()]));
    let sample = super::Sample {
        columns: vec!["str".into()],
        rows: rows.collect(),
        total: 5,
        items: true,
        ..Default::default()
    };
    let shot = crate::fixtures::draw_pane(|ui| {
        super::sample(ui, egui::Id::unique("band"), &sample, false, None);
    });
    let tops = names.map(|name| shot.find(name).rect.center().y);
    assert!(tops.iter().all(|top| (top - tops[0]).abs() < 1.0), "{tops:?}");
    assert!(shot.has("1 more item") && !shot.has("STR"));
}

/// Samples a list of `items` under their offsets.
fn list(items: &[&str], total: usize) -> super::Sample {
    let rows = items.iter().enumerate().map(|(k, item)| (k.to_string(), vec![item.to_string()]));
    super::Sample { rows: rows.collect(), total, items: true, ..Default::default() }
}

#[test]
fn a_wrapped_list_splits_its_items_evenly_and_labels_each_line_by_its_first_offset() {
    let figures = ["1", "22", "333", "4444", "55555", "6", "77", "888", "9999"];
    let sample = list(&figures, figures.len());
    let mut muted = None;
    let shot = crate::fixtures::draw_sized(egui::vec2(220.0, 300.0), |ui| {
        muted = Some(crate::theme(ui).muted);
        super::sample(ui, egui::Id::unique("band"), &sample, false, None);
    });
    assert_eq!(Some(shot.find("[0]").color), muted);
    let middles: Vec<f32> = figures.iter().map(|f| shot.find(f).rect.center().y).collect();
    let mut lines: Vec<Vec<usize>> = Vec::new();
    for (k, middle) in middles.iter().enumerate() {
        match lines.last_mut() {
            Some(line) if (middles[line[0]] - middle).abs() < 1.0 => line.push(k),
            _ => lines.push(vec![k]),
        }
    }
    assert!(lines.len() > 1, "{shot:?}");
    let counts: Vec<usize> = lines.iter().map(Vec::len).collect();
    assert!(
        counts.windows(2).all(|pair| pair[0] >= pair[1] && pair[0] - pair[1] <= 1),
        "{counts:?}"
    );
    for line in &lines {
        assert!(shot.has(&format!("[{}]", line[0])));
        assert!(line[1..].iter().all(|k| !shot.has(&format!("[{k}]"))), "{shot:?}");
    }
    let right = |k: usize| shot.find(figures[k]).rect.right();
    for column in 0..counts[1] {
        assert!((right(column) - right(column + counts[0])).abs() < 0.5, "column {column}");
    }
}

#[test]
fn lists_of_up_to_a_hundred_items_start_their_values_at_one_inset() {
    let short = list(&["'a'", "'b'"], 2);
    let long: Vec<String> = (0..20).map(|k| format!("'z{k}'")).collect();
    let long = list(&long.iter().map(String::as_str).collect::<Vec<_>>(), 300);
    let shot = crate::fixtures::draw_pane(|ui| {
        super::sample(ui, egui::Id::unique("short"), &short, false, None);
        super::sample(ui, egui::Id::unique("long"), &long, false, None);
    });
    assert!((shot.find("'a'").rect.left() - shot.find("'z0'").rect.left()).abs() < 0.5);
}

/// Rows of one figure each under names that grow wider.
struct SlicedRows;

impl table::Rows for SlicedRows {
    fn len(&self) -> usize {
        1000
    }

    fn row(&self, r: usize) -> impl Iterator<Item = table::Cell<'_>> {
        std::iter::once(table::Cell::Figure(format!("{r}.5").into()))
    }

    fn label(&self, r: usize) -> Option<std::borrow::Cow<'_, str>> {
        Some(format!("{}, {}", r / 100, r % 100).into())
    }

    fn widest_label(&self) -> Option<std::borrow::Cow<'_, str>> {
        Some("1000, 1000".into())
    }
}

#[test]
fn a_press_on_the_codemap_scrolls_to_its_slice_and_the_pointer_over_it_shows_its_card() {
    let kind = button::TallyKind::NonFinite;
    let bands: Vec<table::Band> = (0..10)
        .map(|b| table::Band {
            row: b * 100,
            shade: b as f32 / 5.0 - 1.0,
            mark: (b == 7).then_some(kind),
        })
        .collect();
    let card = |band: usize| {
        let finding = (band == 7).then(|| (kind, "3 NaN values".to_string()));
        Some(table::BandCard { finding, head: format!("Zc[{band}]"), ..Default::default() })
    };
    let screen = Screen::new(CHART);
    let mut grid = table::Grid::default();
    grid.mapped = true;
    let mut draw = |events| {
        screen.draw(events, |ui| {
            let page = ui.available_rect_before_wrap();
            _ = table::show(
                ui,
                &table::Heads::flat(&["x"]),
                &mut SlicedRows,
                &mut grid,
                None,
                false,
            );
            table::codemap(ui, page, &bands, &mut grid, card);
        })
    };
    draw(vec![]);
    let at = pos2(CHART.x - 4.0, CHART.y * 0.75);
    draw(vec![Event::PointerMoved(at)]);
    let shot = draw(vec![]);
    assert!(shot.has("Zc[7]") && shot.has("3 NaN values"), "{shot:?}");
    assert!(shot.has("0, 0"), "the pointer alone scrolled the table");
    draw(vec![button(at, true)]);
    draw(vec![button(at, false)]);
    let shot = draw(vec![]);
    let (head, first) = (shot.find("X").rect, shot.find("7, 0").rect);
    assert!((first.top() - head.bottom()).abs() < head.height(), "{head:?} {first:?}");
}

#[test]
fn the_gutter_is_as_wide_as_the_widest_name_past_the_leading_rows() {
    let shot = show(&Screen::new(CHART), &["x"], &mut SlicedRows, Vec::new());
    let (first, figure) = (shot.find("0, 0").rect, shot.find("0.5").rect);
    assert!(first.left() > first.width() * 1.2, "{first:?} leaves no room for a wider name");
    assert!(figure.left() > first.right());
}

#[test]
fn the_pointer_on_the_tick_of_a_slice_thinner_than_the_tick_shows_that_slice() {
    let kind = button::TallyKind::NonFinite;
    let mark = |b: usize| (b == 1000).then_some(kind);
    let bands: Vec<table::Band> =
        (0..2000).map(|b| table::Band { row: b, shade: 0.0, mark: mark(b) }).collect();
    let screen = Screen::new(CHART);
    let draw = |events| {
        screen.draw(events, |ui| {
            let page = ui.available_rect_before_wrap();
            table::codemap(ui, page, &bands, &mut table::Grid::default(), |band| {
                Some(table::BandCard { head: format!("Zc[{band}]"), ..Default::default() })
            });
        })
    };
    draw(vec![]);
    for (below, shown) in [(1.5, "Zc[1000]"), (3.0, "Zc[1015]")] {
        draw(vec![Event::PointerMoved(pos2(CHART.x - 4.0, CHART.y / 2.0 + below))]);
        let shot = draw(vec![]);
        assert!(shot.has(shown), "{shown} in {:?}", shot.texts());
    }
}

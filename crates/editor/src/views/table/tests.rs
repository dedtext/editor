use crate::testing::{
    draw_until, folder, frames, going_to, keyed, notice, opened, opened_in, soon, window,
};
use crate::window::On;

#[test]
fn a_parquet_file_reads_as_a_table() {
    use std::sync::Arc;

    use arrow_array::{Int64Array, RecordBatch, StringArray};
    let (screen, mut app) = window("parquet", &[]);
    let batch = RecordBatch::try_from_iter([
        ("id", Arc::new(Int64Array::from(vec![1, 2])) as _),
        ("name", Arc::new(StringArray::from(vec!["a", "b"])) as _),
    ])
    .unwrap();
    let file = std::fs::File::create(app.root().join("t.parquet")).unwrap();
    let mut writer = parquet::arrow::ArrowWriter::try_new(file, batch.schema(), None).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
    opened(&screen, &mut app, "t.parquet");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("2 rows") && shot.has("NAME (UTF8)"), "{shot:?}");
}

/// Writes a Parquet file at `path` with `ids` in its one column, `id`.
fn write_parquet(path: &std::path::Path, ids: Vec<i64>) {
    use std::sync::Arc;

    use arrow_array::{Int64Array, RecordBatch};
    let batch = RecordBatch::try_from_iter([("id", Arc::new(Int64Array::from(ids)) as _)]).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut writer = parquet::arrow::ArrowWriter::try_new(file, batch.schema(), None).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
}

#[test]
fn a_parquet_file_that_counts_rows_without_row_groups_fails_to_read() {
    use parquet::arrow::arrow_reader::{ArrowReaderMetadata, ArrowReaderOptions};
    let path = folder("parquet-groupless", &[]).join("t.parquet");
    write_parquet(&path, vec![1, 2]);
    let file = std::fs::File::open(&path).unwrap();
    let metadata = ArrowReaderMetadata::load(&file, ArrowReaderOptions::new()).unwrap();
    let layout = super::Layout { path, metadata, groups: Vec::new(), rows: 2 };
    assert!(super::block(&layout, 0).is_err());
}

#[test]
fn a_parquet_table_reads_the_blocks_in_view_across_row_groups_off_the_frame() {
    use arrow_array::{Int64Array, RecordBatch};
    use ui::table::{Cell, Rows};
    let root = folder("parquet-blocks", &[]);
    let path = root.join("t.parquet");
    let ids = Int64Array::from((0..5000).collect::<Vec<i64>>());
    let batch = RecordBatch::try_from_iter([("id", std::sync::Arc::new(ids) as _)]).unwrap();
    let properties = parquet::file::properties::WriterProperties::builder()
        .set_max_row_group_row_count(Some(1500));
    let file = std::fs::File::create(&path).unwrap();
    let mut writer =
        parquet::arrow::ArrowWriter::try_new(file, batch.schema(), Some(properties.build()))
            .unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
    let ctx = egui::Context::default();
    let mut table = crate::views::table::Parquet::open(&path, &ctx).unwrap();
    assert_eq!(table.len(), 5000);
    let ids = |table: &crate::views::table::Parquet, view: std::ops::Range<usize>| -> Vec<String> {
        let cell = |r| table.row(r).next().map(|c| format!("{c:?}"));
        view.filter_map(cell).collect()
    };
    assert_eq!(ids(&table, 0..3), ["Figure(\"0\")", "Figure(\"1\")", "Figure(\"2\")"]);
    assert!(
        ids(&table, 2040..2060).is_empty(),
        "a block past the first is read once it is in view"
    );
    // The block of rows 2048 to 3072 spans the row groups that start at 1500 and 3000.
    for view in [2040..2060, 2990..3010, 4990..5000, 5..13] {
        soon(|| {
            table.prepare(view.clone());
            ids(&table, view.clone()).len() == view.len()
        });
        let figure = |n: usize| format!("{:?}", Cell::Figure(n.to_string().into()));
        assert_eq!(ids(&table, view.clone()), view.map(figure).collect::<Vec<_>>());
    }
}

#[test]
fn a_parquet_file_changed_on_disk_shows_its_new_rows() {
    let (screen, mut app) = window("parquet-reloaded", &[("t.parquet", "")]);
    write_parquet(&app.root().join("t.parquet"), vec![1, 2]);
    opened(&screen, &mut app, "t.parquet");
    draw_until(&screen, &mut app, |shot| shot.has("2 rows"));
    write_parquet(&app.root().join("t.parquet"), vec![1, 2, 3]);
    notice(&app, "t.parquet");
    draw_until(&screen, &mut app, |shot| shot.has("3 rows") && !shot.has("2 rows"));
}

#[test]
fn a_csv_table_counts_its_rows_in_the_status_line_and_numbers_them_in_a_gutter() {
    let (screen, mut app) = opened_in("csv-count", &[("d.csv", "name\nr1\nr2\nr3\n")], "d.csv");
    app.run_command(&screen.ctx, crate::window::Command::ShowTable, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("3 rows"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let (count, last) = (shot.find("3 rows").rect, shot.find("r3").rect);
    assert!(count.top() > last.bottom() && !shot.has("Line 1, Column 1"), "{shot:?}");
    let number = (shot.texts.iter())
        .find(|p| p.text == "3" && (p.rect.center().y - last.center().y).abs() < 1.0);
    assert!(number.is_some_and(|n| n.rect.right() < last.left()), "{shot:?}");
}

#[test]
fn a_csv_table_of_one_row_counts_it_in_the_singular() {
    let (screen, mut app) = opened_in("csv-one", &[("d.csv", "name\nr1\n")], "d.csv");
    app.run_command(&screen.ctx, crate::window::Command::ShowTable, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("1 row"));
    let shot = frames(&screen, &mut app, going_to("1"));
    assert!(shot.has("of 1 row"), "{shot:?}");
}

#[test]
fn a_tsv_table_parts_its_cells_by_tabs() {
    let (screen, mut app) =
        opened_in("tsv-table", &[("d.tsv", "name\tnote\nr1\ta, b\nr2\tc\n")], "d.tsv");
    app.run_command(&screen.ctx, crate::window::Command::ShowTable, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("2 rows"));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("NOTE") && shot.has("a, b"), "{shot:?}");
}

#[test]
fn a_csv_table_pads_numbers_to_the_decimals_of_their_column_and_keeps_its_labels() {
    use std::borrow::Cow::Borrowed;

    use ui::table::{Cell, Rows};
    let csv =
        "n,name,note\n1,a,\"x, y\"\n2.25, b ,\n-3.5,c,\"say \"\"hi\"\"\"\n1e3,\"two\nlines\",z\n";
    let text = ropey::Rope::from(csv);
    let table = crate::views::table::Csv::new(
        text.clone(),
        crate::views::table::scan(&text, 64, Default::default(), None),
        &egui::Context::default(),
    );
    let rows: Vec<Vec<Cell>> = (0..table.len()).map(|r| table.row(r).collect()).collect();
    let figure = |s: &str| Cell::Figure(s.to_string().into());
    let label = |s: &'static str| Cell::Label(Borrowed(s));
    assert_eq!(rows[0], [figure("1.00"), label("a"), label("x, y")]);
    assert_eq!(rows[1], [figure("2.25"), label("b"), Cell::Empty]);
    assert_eq!(rows[2], [figure("-3.50"), label("c"), label("say \"hi\"")]);
    assert_eq!(rows[3], [figure("1e3"), label("two\nlines"), label("z")]);
    assert_eq!(rows.len(), 4);
}

#[test]
fn a_csv_table_reads_each_row_near_the_view_as_lex_reads_the_whole_text() {
    use ui::table::{Cell, Rows};
    // Rows across many parts of the scan, some with quotes across lines and some longer than a part, and blank lines.
    let mut csv = String::from("id,note\n");
    for n in 0..1000 {
        match n % 7 {
            0 => csv.push_str(&format!("{n},\"two\nlines {n}\"\n")),
            3 => csv.push_str(&format!("{n},{}\n\n", "long ".repeat(30))),
            _ => csv.push_str(&format!("{n},plain {n}\r\n")),
        }
    }
    let expected = lex::csv::rows(&csv);
    let text = ropey::Rope::from(csv.as_str());
    // Parts of 64 bytes, so that rows end in many of them and some are longer than one.
    let found = crate::views::table::scan(&text, 64, Default::default(), None);
    let mut table = crate::views::table::Csv::new(text, found, &egui::Context::default());
    assert_eq!(table.len(), 1000);
    for view in [600..640, 3..20, 990..1000, 250..300] {
        soon(|| {
            table.prepare(view.clone());
            view.clone().all(|r| table.row(r).next().is_some())
        });
        for r in view {
            let cells: Vec<String> = (table.row(r))
                .map(|cell| match cell {
                    Cell::Label(text) | Cell::Figure(text) | Cell::Constant(text) => {
                        text.into_owned()
                    }
                    Cell::Empty => String::new(),
                })
                .collect();
            assert_eq!(cells, expected[r + 1].iter().map(|f| f.trim()).collect::<Vec<_>>(), "{r}");
        }
    }
}

#[test]
fn a_window_that_shows_a_csv_file_as_a_table_stays_idle() {
    let rows: String = (0..2000).map(|n| format!("r{n},{n}\n")).collect();
    let text = format!("name,count\n{rows}");
    let (screen, mut app) = opened_in("rest-csv", &[("d.csv", &text)], "d.csv");
    app.run_command(&screen.ctx, crate::window::Command::ShowTable, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("2,000 rows") || shot.has("2000 rows"));
    crate::testing::assert_window_idle(&screen, &mut app);
}

#[test]
fn a_csv_scan_that_goes_on_from_any_start_of_a_text_finds_what_a_scan_of_the_whole_finds() {
    let mut csv = String::from("id,note\n1.5,\"two\nlines\"\r\n\n2,\"say \"\"hi\"\"\"\n");
    (0..600).for_each(|n| csv.push_str(&format!("{n},x\n")));
    let text = ropey::Rope::from(csv.as_str());
    let facts = |found: super::csv::CsvScan| (found.heads, found.index, found.places);
    let whole = facts(super::scan(&text, 64, Default::default(), None));
    for end in (0..80).chain(csv.len() - 20..csv.len()) {
        let start = ropey::Rope::from(&csv[..end]);
        let start = super::scan(&start, 64, Default::default(), None).reopened();
        assert_eq!(facts(super::scan(&text, 64, start, None)), whole, "grown from {end}");
    }
}

#[test]
fn a_csv_table_keeps_its_rows_in_sight_while_its_file_grows() {
    let (screen, mut app) = opened_in("csv-grows", &[("d.csv", "name\nr1\nr")], "d.csv");
    app.run_command(&screen.ctx, crate::window::Command::ShowTable, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has("2 rows"));
    std::fs::write(app.root().join("d.csv"), "name\nr1\nr2\nr3\n").unwrap();
    notice(&app, "d.csv");
    draw_until(&screen, &mut app, |shot| {
        assert!(shot.has("r1") && !shot.has("Opening…"), "{shot:?}");
        shot.has("3 rows") && shot.has("r2") && shot.has("r3")
    });
}

/// Opens the file `name` of `text` as a table in a window of its own.
fn open_table(
    folder: &str,
    name: &str,
    text: &str,
    ready: &str,
) -> (ui::testing::Screen, crate::window::Root) {
    let (screen, mut app) = opened_in(folder, &[(name, text)], name);
    app.run_command(&screen.ctx, crate::window::Command::ShowTable, On::Shown);
    draw_until(&screen, &mut app, |shot| shot.has(ready));
    (screen, app)
}

/// Copies by the keys, and waits for the text that reaches the clipboard.
fn copied(screen: &ui::testing::Screen, app: &mut crate::window::Root) -> String {
    let (mut events, mut text) = (vec![egui::Event::Copy], None);
    soon(|| {
        let output = screen.output(std::mem::take(&mut events), |ui| app.draw(ui));
        text = output.commands.into_iter().find_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text),
            _ => None,
        });
        text.is_some()
    });
    text.unwrap()
}

#[test]
fn a_copy_of_cells_pastes_into_a_spreadsheet_and_one_of_columns_has_their_headings() {
    use ui::testing::{click, key};
    let text = "name,n,note\na,1.5,\"x\ty\"\nb,2.25,\"say \"\"hi\"\"\"\nc,3\n";
    let (screen, mut app) = open_table("table-copy", "d.csv", text, "3 rows");
    let click_a = click_at(&screen, &mut app, "a");
    let shot = frames(&screen, &mut app, vec![click_a]);
    assert!(shot.has("Row 1, Column 1"), "{shot:?}");
    assert_eq!(copied(&screen, &mut app), "a");
    let shift = |k| vec![key(k, egui::Modifiers::SHIFT)];
    let (right, down) = (egui::Key::ArrowRight, egui::Key::ArrowDown);
    let shot =
        frames(&screen, &mut app, vec![shift(right), shift(right), shift(down), shift(down)]);
    assert!(shot.has("3 × 3 selected"), "{shot:?}");
    // A number is copied as the file has it, though the table pads it.
    let cells = "a\t1.5\t\"x\ty\"\nb\t2.25\tsay \"hi\"\nc\t3\t";
    assert_eq!(copied(&screen, &mut app), cells);
    let heading = shot.at("N");
    frames(&screen, &mut app, vec![click(heading)]);
    assert_eq!(copied(&screen, &mut app), "n\n1.5\n2.25\n3");
    keyed(&screen, &mut app, &[egui::Key::A], egui::Modifiers::COMMAND);
    assert_eq!(copied(&screen, &mut app), format!("name\tn\tnote\n{cells}"));
}

/// A click on the text `text` as the window last drew it.
fn click_at(
    screen: &ui::testing::Screen,
    app: &mut crate::window::Root,
    text: &str,
) -> Vec<egui::Event> {
    screen.draw(Vec::new(), |ui| app.draw(ui)).click(text)
}

#[test]
fn a_copy_of_rows_of_json_lines_gives_their_lines_and_the_menu_copies_too() {
    let text = "{\"a\": \"x\"}\n\n{\"a\":\t\"y\", \"b\": null}\n{\"a\": \"z\"}\n";
    let (screen, mut app) = open_table("table-copy-jsonl", "d.jsonl", text, "3 rows");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let y = shot.find("y").rect;
    let in_row = |t: &&ui::testing::Text| t.text == "2" && t.rect.y_range().contains(y.center().y);
    let number = shot.texts.iter().find(in_row).unwrap().rect.center();
    frames(&screen, &mut app, vec![ui::testing::click(number)]);
    assert_eq!(copied(&screen, &mut app), "{\"a\":\t\"y\", \"b\": null}");
    let shot = frames(&screen, &mut app, vec![ui::testing::right_click(shot.at("z"))]);
    let mut events = shot.click("Copy");
    soon(|| {
        let output = screen.output(std::mem::take(&mut events), |ui| app.draw(ui));
        output.commands.contains(&egui::OutputCommand::CopyText("z".into()))
    });
}

#[test]
fn a_find_searches_every_row_of_a_table_and_goes_on_as_the_file_grows() {
    use ui::testing::key;
    let rows = |to: usize| (0..to).map(|n| format!("r{n},{}\n", n % 1000)).collect::<String>();
    let text = format!("name,n\n{}", rows(3000));
    let (screen, mut app) = open_table("table-find", "d.csv", &text, "3,000 rows");
    let typed = vec![egui::Event::Text("r29".into())];
    frames(
        &screen,
        &mut app,
        vec![vec![key(egui::Key::F, egui::Modifiers::COMMAND)], vec![], vec![], typed],
    );
    // These are r29, r290 to r299 and r2900 to r2999.
    draw_until(&screen, &mut app, |shot| shot.has("1 of 111") && shot.has("r29"));
    let back = vec![key(egui::Key::Enter, egui::Modifiers::SHIFT)];
    frames(&screen, &mut app, vec![back]);
    crate::testing::assert_window_idle(&screen, &mut app);
    std::fs::write(app.root().join("d.csv"), format!("{text}r2950,1\n")).unwrap();
    notice(&app, "d.csv");
    draw_until(&screen, &mut app, |shot| shot.texts().iter().any(|w| w.ends_with("of 112")));
    crate::testing::assert_window_idle(&screen, &mut app);
}

#[test]
fn a_table_and_its_code_keep_one_place_as_the_tab_turns_from_one_to_the_other() {
    use crate::views::Spot;
    use crate::window::Command;
    // Some rows have two lines, so the number of a row is not that of its line.
    let rows = (0..3000).map(|n| match n % 5 {
        0 => format!("r{n},\"two\nlines\"\n"),
        _ => format!("r{n},one\n"),
    });
    let text = format!("name,note\n{}", rows.collect::<String>());
    let start_line =
        |row: &str| text.lines().position(|l| l.starts_with(&format!("{row},"))).unwrap();
    let (screen, mut app) = opened_in("table-place", &[("d.csv", &text)], "d.csv");
    let view = app.view("d.csv");
    let top = |app: &crate::window::Root| match app.tabs.tab_by_id(view).unwrap().views.scroll.at {
        Some(Spot::Line(line)) => line,
        at => panic!("{at:?}"),
    };
    let turn = |app: &mut crate::window::Root, command, seen: &str| {
        app.run_command(&screen.ctx, command, On::Shown);
        draw_until(&screen, app, |shot| shot.texts().iter().any(|text| text.starts_with(seen)));
        frames(&screen, app, vec![vec![], vec![]]);
    };
    frames(&screen, &mut app, going_to(&format!("{}", start_line("r2000") + 1)));
    frames(&screen, &mut app, vec![vec![ui::testing::press(egui::Key::Enter)], vec![], vec![]]);
    let before = top(&app);
    turn(&mut app, Command::ShowTable, "r2000");
    assert!((top(&app) - before).abs() < 1.0, "{before} {}", top(&app));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("Row 2,001"), "the row of the caret is selected: {:?}", shot.texts());
    // A row picked in the table is where the caret of the code is after it.
    frames(&screen, &mut app, vec![shot.click("r2003")]);
    turn(&mut app, Command::ShowCode, "r2003");
    assert!((top(&app) - before).abs() < 1.0, "{before} {}", top(&app));
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    let place = format!("Line {}, Column 1", start_line("r2003") + 1);
    assert!(shot.has(&place), "{place}: {:?}", shot.texts());
}

#[test]
fn a_table_that_shows_its_last_row_follows_the_end_as_its_file_grows_and_another_stays() {
    let rows = |to: usize| (0..to).map(|n| format!("r{n}\n")).collect::<String>();
    let write = |app: &crate::window::Root, to| {
        std::fs::write(app.root().join("d.csv"), format!("name\n{}", rows(to))).unwrap();
        notice(app, "d.csv");
    };
    let (screen, mut app) =
        open_table("table-tail", "d.csv", &format!("name\n{}", rows(3)), "3 rows");
    write(&app, 500);
    draw_until(&screen, &mut app, |shot| shot.has("500 rows") && shot.has("r499"));
    let over = screen.draw(Vec::new(), |ui| app.draw(ui)).at("r490");
    let up = vec![egui::Event::PointerMoved(over), ui::testing::wheel(300.0)];
    frames(&screen, &mut app, vec![up]);
    soon(|| !screen.draw(Vec::new(), |ui| app.draw(ui)).has("r499"));
    write(&app, 600);
    draw_until(&screen, &mut app, |shot| shot.has("600 rows"));
    let shot = frames(&screen, &mut app, vec![vec![], vec![]]);
    assert!(!shot.has("r599") && shot.has("r470"), "{shot:?}");
}

#[test]
fn a_number_of_very_many_decimals_does_not_pad_the_others_of_its_column() {
    use ui::table::{Cell, Rows};
    let text = ropey::Rope::from("n\n0.1\n0.25\n0.30000000000000004\n");
    let found = super::scan(&text, 64, Default::default(), None);
    let table = super::Csv::new(text, found, &egui::Context::default());
    let cells: Vec<Cell> = (0..3).flat_map(|r| table.row(r)).collect();
    let expected = ["0.10", "0.25", "0.30000000000000004"];
    assert_eq!(cells, expected.map(|text| Cell::Figure(text.into())));
}

#[test]
fn the_separator_of_a_csv_is_the_one_that_parts_its_rows_like_its_headings() {
    for (text, sep) in [
        ("name;price\na;1,50\nb;2,75\n", b';'),
        ("name,note\na,x; y\nb,z; w\n", b','),
        ("\"a;b\",c\n\"d;e\",f\n", b','),
        ("a\tb\n1,5\t2\n", b'\t'),
        ("a|b|c\n1|2|3\n", b'|'),
        ("name\nr1\n", b','),
        ("", b','),
    ] {
        assert_eq!(
            super::csv::separator(&ropey::Rope::from(text)) as char,
            sep as char,
            "{text:?}"
        );
    }
    let (screen, mut app) = open_table("csv-semicolon", "d.csv", "name;price\na;1,50\n", "1 row");
    let shot = screen.draw(Vec::new(), |ui| app.draw(ui));
    assert!(shot.has("PRICE") && shot.has("1,50"), "{shot:?}");
}

#[test]
fn an_edit_of_the_text_keeps_the_find_and_the_selection_of_its_table() {
    let (screen, mut app) = open_table("table-edit", "d.csv", "name\nr1\nr2\nr3\n", "3 rows");
    let click = click_at(&screen, &mut app, "r2");
    frames(&screen, &mut app, vec![click]);
    app.text("d.csv").splice(0..4, "title");
    draw_until(&screen, &mut app, |shot| shot.has("TITLE") && shot.has("Row 2, Column 1"));
}

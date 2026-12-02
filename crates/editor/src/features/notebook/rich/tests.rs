use std::borrow::Cow;

use serde_json::json;
use ui::table::Rows as _;

use super::*;
use crate::views::output::TableRows;

/// The gutter's name and the cells of the rows of `table`.
fn drawn(table: &OutputTable) -> Vec<(Option<String>, Vec<String>)> {
    let rows = TableRows(table);
    let text = |cell: Cell| match cell {
        Cell::Label(text) => text.into_owned(),
        Cell::Figure(text) | Cell::Constant(text) => format!("#{text}"),
        Cell::Empty => String::new(),
    };
    (0..rows.len())
        .map(|r| (rows.label(r).map(Cow::into_owned), rows.row(r).map(text).collect()))
        .collect()
}

#[test]
fn a_table_schema_names_its_rows_by_its_key_and_writes_a_column_of_decimals_to_the_same_places() {
    let output = json!({"output_type": "execute_result", "data": {TABLE_SCHEMA: {
        "schema": {"fields": [{"name": "id", "type": "integer"}, {"name": "a", "type": "number"},
            {"name": "note", "type": "string"}, {"name": "when", "type": "datetime"}], "primaryKey": ["id"]},
        "data": [
            {"id": 7, "a": 0.5, "note": "x", "when": "2024-01-02T00:00:00.000"},
            {"id": 9, "a": 1.0, "note": null, "when": "2024-01-02T09:30:00.000"},
        ],
    }}, "metadata": {TABLE_SCHEMA: {"rows": 2, "columns": 3}}});
    let table = OutputTable::from_output(&output, 4).unwrap();
    assert_eq!(table.heads, [["a"], ["note"], ["when"]]);
    assert_eq!(
        drawn(&table),
        [
            (Some("7".into()), vec!["#0.5".into(), "x".into(), "#2024-01-02".into()]),
            (Some("9".into()), vec!["#1.0".into(), String::new(), "#2024-01-02 09:30:00".into()]),
        ]
    );
    assert_eq!((table.at, table.whole), (4, None));
}

#[test]
fn a_cut_table_schema_has_a_gap_where_rows_are_left_out_and_the_size_of_the_whole_frame() {
    let record = |n: u64| json!({"v": n});
    let output = json!({"data": {TABLE_SCHEMA: {
        "schema": {"fields": [{"name": "v", "type": "integer"}]},
        "data": [record(0), record(1), record(98), record(99)],
    }}, "metadata": {TABLE_SCHEMA: {"rows": 1000, "columns": 1, "gap": 2}}});
    let table = OutputTable::from_output(&output, 0).unwrap();
    let cells = drawn(&table).into_iter().map(|(label, cells)| (label.unwrap(), cells[0].clone()));
    let row = |label: &str, n: &str| (label.to_string(), format!("#{n}"));
    let gap = ("⋮".to_string(), String::new());
    assert_eq!(
        cells.collect::<Vec<_>>(),
        [row("1", "0"), row("2", "1"), gap, row("999", "98"), row("1000", "99")]
    );
    assert_eq!(table.whole.as_deref(), Some("1,000 rows × 1 column"));
}

#[test]
fn the_html_of_a_pandas_frame_is_its_table_with_its_index_its_gap_and_its_size() {
    let html = "<div>\n<style scoped>\n .dataframe thead th { text-align: right; }\n</style>\n\
        <table border=\"1\" class=\"dataframe\">\n  <thead>\n    <tr style=\"text-align: right;\">\n      <th></th>\n\
        \x20     <th>name</th>\n      <th>value</th>\n    </tr>\n    <tr>\n      <th>key</th>\n      <th></th>\n\
        \x20     <th></th>\n    </tr>\n  </thead>\n  <tbody>\n    <tr>\n      <th>v</th>\n      <td>a&lt;b</td>\n\
        \x20     <td>1.5</td>\n    </tr>\n    <tr>\n      <th>...</th>\n      <td>...</td>\n      <td>...</td>\n\
        \x20   </tr>\n    <tr>\n      <th>z</th>\n      <td>f</td>\n      <td>1234.5</td>\n    </tr>\n  </tbody>\n\
        </table>\n<p>5 rows × 2 columns</p>\n</div>";
    let output = json!({"data": {"text/html": html, "text/plain": "frame"}});
    let table = OutputTable::from_output(&output, 0).unwrap();
    assert_eq!(table.heads, [["name"], ["value"]]);
    assert_eq!(
        drawn(&table),
        [
            (Some("v".into()), vec!["a<b".into(), "#1.5".into()]),
            (Some("⋮".into()), vec![String::new(), String::new()]),
            (Some("z".into()), vec!["f".into(), "#1234.5".into()]),
        ]
    );
    assert_eq!(table.whole.as_deref(), Some("5 rows × 2 columns"));
}

#[test]
fn html_that_is_not_the_table_of_a_frame_is_no_table() {
    let other = "<table class=\"report\"><thead><tr><th>a</th></tr></thead><tbody></tbody></table>";
    for html in ["<b>bold</b>", "<table><tbody><tr><td>1</td></tr></tbody></table>", other] {
        assert!(
            OutputTable::from_output(&json!({"data": {"text/html": html}}), 0).is_none(),
            "{html}"
        );
    }
}

#[test]
fn an_output_of_latex_is_math_without_its_delimiters_and_prose_with_math_in_it_is_not() {
    let math = |latex: &str| (Kind::Tex.filetype().output_math.unwrap())(latex);
    assert_eq!(math("$\\displaystyle x^{2}$").as_deref(), Some("x^{2}"));
    assert_eq!(math("$$\\frac{1}{2}$$").as_deref(), Some("\\frac{1}{2}"));
    assert_eq!(math("\\begin{equation}a + b\\end{equation}").as_deref(), Some("a + b"));
    assert_eq!(math("\\alpha").as_deref(), Some("\\alpha"));
    assert_eq!(math("the value $x$ is small"), None);
    let output = json!({"data": {"text/latex": "$x$", "text/plain": "x"}});
    assert!(
        matches!(Rich::from_output(&Arc::new(output), 0), Some(Rich::Math(m)) if &*m.math == "x")
    );
}

/// The table that the HTML of the frame `name` in `frames/` reads as.
fn frame(name: &str, html: &str) -> OutputTable {
    let output = json!({"data": {"text/html": html, "text/plain": name}});
    OutputTable::from_output(&output, 0).unwrap_or_else(|| panic!("{name} is no table"))
}

#[test]
fn a_frame_of_grouped_columns_and_rows_spreads_its_merged_cells_into_paths_and_names() {
    let table = frame("multi", include_str!("frames/multi.html"));
    assert_eq!(table.heads, [["rain", "mm"], ["rain", "days"], ["sun", "hours"]]);
    let names: Vec<_> = drawn(&table).into_iter().map(|(label, _)| label.unwrap()).collect();
    assert_eq!(names, ["north, Oslo", "north, Bergen", "south, Lima"]);
    assert_eq!(drawn(&table)[1].1, ["#2250.0", "#200", "#1200"]);
}

#[test]
fn a_stylers_table_keeps_its_formatted_values_and_its_hidden_index() {
    let styled = frame("styler", include_str!("frames/styler.html"));
    assert_eq!(styled.heads, [["share"], ["note"]]);
    assert_eq!(
        drawn(&styled),
        [
            (Some("0".into()), vec!["#12.5%".into(), "a".into()]),
            (Some("1".into()), vec!["#50.0%".into(), "b".into()]),
        ]
    );
    let hidden = frame("styler-hidden", include_str!("frames/styler-hidden.html"));
    assert_eq!(drawn(&hidden)[0], (None, vec!["#0.125000".into(), "a".into()]));
    let grouped = frame("styler-multi", include_str!("frames/styler-multi.html"));
    assert_eq!(grouped.heads, [["rain", "mm"], ["rain", "days"], ["sun", "hours"]]);
    assert_eq!(drawn(&grouped)[1].0.as_deref(), Some("north, Bergen"));
}

#[test]
fn a_polars_frame_leaves_out_its_types_and_numbers_its_rows_in_the_whole_frame_past_its_gap() {
    let table = frame("polars", include_str!("frames/polars.html"));
    assert_eq!(table.heads, [["a"], ["b"]]);
    let rows = drawn(&table);
    let names: Vec<_> = rows.iter().map(|(label, _)| label.clone().unwrap()).collect();
    assert_eq!(names, ["1", "2", "⋮", "9", "10"]);
    assert_eq!(rows[0].1, ["#0", "\"x0\""]);
    assert_eq!(rows[2].1, [String::new(), String::new()]);
    assert_eq!(table.whole.as_deref(), Some("10 rows × 2 columns"));
}

#[test]
fn a_schema_of_grouped_columns_heads_them_by_the_levels_in_its_metadata() {
    let output = json!({"data": {TABLE_SCHEMA: {
        "schema": {"fields": [{"name": "rain / mm", "type": "number"}, {"name": "sun / hours", "type": "integer"}]},
        "data": [{"rain / mm": 1.5, "sun / hours": 3}],
    }}, "metadata": {TABLE_SCHEMA: {"rows": 1, "columns": 2,
        "column_levels": [["rain", "mm"], ["sun", "hours"]]}}});
    assert_eq!(
        OutputTable::from_output(&output, 0).unwrap().heads,
        [["rain", "mm"], ["sun", "hours"]]
    );
}

#[test]
fn an_image_whose_base64_has_a_multibyte_character_has_no_size() {
    assert_eq!(head_size(&json!("abcé")), None);
}

#[test]
fn a_merged_cell_spans_at_most_as_many_columns_as_html_allows() {
    let cell = Spread { header: false, text: String::new() };
    let rows = grid(vec![vec![(cell, usize::MAX, 1)]]);
    assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), [COLSPAN_MOST]);
}

#[test]
fn the_audio_that_ipython_embeds_is_a_card_named_from_the_head_of_its_bytes() {
    let address = crate::media::clips::testing::wav_address(2);
    let html = format!(
        "\n                <audio  controls=\"controls\" >\n                    <source src=\"{address}\" \
        type=\"audio/wav\" />\n                    Your browser does not support the audio element.\n\
        </audio>\n              "
    );
    let output = json!({"output_type": "display_data",
        "data": {"text/html": html, "text/plain": "<IPython.lib.display.Audio object>"}});
    let Some(Rich::Media(media)) = Rich::from_output(&Arc::new(output), 4) else {
        panic!("a clip")
    };
    assert_eq!((media.media, media.link.as_deref(), media.at), (ui::Media::Audio, None, 4));
    assert!(media.about.as_deref().is_some_and(|about| about.contains("0:02")), "{media:?}");
    assert_eq!((media.source)(), Some(address));
}

#[test]
fn a_video_that_ipython_links_keeps_its_address_and_a_video_with_a_thumbnail_is_the_thumbnail() {
    let html = "<video src=\"clips/run.mp4\" controls  >\n      Your browser does not support the <code>video</code> element.\n    </video>";
    let output =
        json!({"data": {"text/html": html, "text/plain": "<IPython.core.display.Video object>"}});
    let Some(Rich::Media(media)) = Rich::from_output(&Arc::new(output), 0) else {
        panic!("a clip")
    };
    assert_eq!((media.media, media.link.as_deref()), (ui::Media::Video, Some("clips/run.mp4")));
    assert_eq!(media.about, None);
    let youtube = json!({"data": {"image/jpeg": "/9j/4AAQ", "text/html": "<iframe src=\"https://www.youtube.com/embed/x\"></iframe>"}});
    assert!(matches!(Rich::from_output(&Arc::new(youtube), 0), Some(Rich::Image(_))));
}

#[test]
fn an_output_of_webp_or_bmp_is_an_image() {
    for kind in ["image/webp", "image/bmp"] {
        let output = json!({"data": {kind: "UklGRg==", "text/plain": "<PIL.Image>"}});
        assert!(matches!(Rich::from_output(&Arc::new(output), 0), Some(Rich::Image(_))), "{kind}");
    }
}

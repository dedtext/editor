//! The table of JSON Lines.
//!
//! One scan off the frame finds the rows and the columns. The cells are then read a page of rows at a time, also off the
//! frame, because a single line may be many megabytes long.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use egui::Ui;
use ropey::{Rope, RopeSlice};
use serde::Deserialize;
use serde::de::{Deserializer as _, IgnoredAny, MapAccess, Visitor};
use serde_json::value::RawValue;
use ui::table::{Cell, Rows};

use super::index::{Index, PAGES};
use super::{
    CSV, Cells, Kind, LEADING, PACE, ReadRows, RowRead, SCAN, Scanned, TableSource, TableView,
    widen_figure,
};
use crate::filetype::Kind as FileKind;
use crate::system::work::{Job, Work};
use crate::views::Preview;
use crate::views::file::dot;
use crate::views::paged::PageCache;

/// The max columns that a jsonl table shows before hiding the rest.
const MAX_COLUMNS: usize = 256;
/// The first lines of a JSON file among which its first two objects are sought.
const SNIFFED: usize = 16;
/// The heading of the column of the lines that are not objects.
const LINE: &str = "(line)";

/// The table of a text of JSON Lines.
pub(crate) static JSON_LINES: Preview = Preview {
    offers: |doc| doc.kind() == Some(FileKind::JsonLines) || sniff(doc.text()),
    build: Some(|doc, ctx| Box::new(TableView::new(JsonLines::scanning(doc.text().clone(), ctx)))),
    ..CSV
};

/// Whether `text` opens with two objects on lines of their own.
///
/// No JSON document opens so, because a comma or a bracket follows every object inside one.
pub(crate) fn sniff(text: &Rope) -> bool {
    let mut lines = text.lines().take(SNIFFED).filter_map(ends);
    lines.next() == Some((b'{', b'}')) && lines.next().is_some_and(|(first, _)| first == b'{')
}

/// Returns the first and the last byte of `line` that are not whitespace.
fn ends(line: RopeSlice) -> Option<(u8, u8)> {
    let first = line.bytes().find(|b| !b.is_ascii_whitespace())?;
    let mut back = line.bytes_at(line.len_bytes());
    let last = std::iter::from_fn(|| back.prev()).find(|b| !b.is_ascii_whitespace())?;
    Some((first, last))
}

/// A key of an object.
#[derive(Deserialize)]
struct Key<'t>(#[serde(borrow)] Cow<'t, str>);

/// The fields of one object in the order of the text.
type Fields<'t> = Vec<(Cow<'t, str>, &'t str)>;

/// A visitor that adds the fields of an object to a list.
struct Collect<'a, 't>(&'a mut Fields<'t>);

impl<'t> Visitor<'t> for Collect<'_, 't> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an object")
    }

    fn visit_map<A: MapAccess<'t>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(Key(key)) = map.next_key()? {
            self.0.push((key, map.next_value::<&'t RawValue>()?.get()));
        }
        Ok(())
    }
}

/// The content of one line.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Line {
    /// An object, whose fields were read.
    Object,
    /// Any other JSON value.
    Value,
    /// Text that is not JSON, such as a line that is still being written.
    Malformed,
}

/// Reads `line` into `fields` where it is an object.
fn parse<'t>(line: &'t str, fields: &mut Fields<'t>) -> Line {
    fields.clear();
    let mut json = serde_json::Deserializer::from_str(line);
    let (read, kind) = match line.starts_with('{') {
        true => (json.deserialize_map(Collect(fields)), Line::Object),
        false => (IgnoredAny::deserialize(&mut json).map(drop), Line::Value),
    };
    match read.and_then(|()| json.end()) {
        Ok(()) => kind,
        Err(_) => Line::Malformed,
    }
}

/// The columns of the table in the order that their keys are first seen.
///
/// The first is [`LINE`], which the table leaves out where every line is an object.
#[derive(Clone)]
struct Columns {
    names: Vec<String>,
    by_key: HashMap<String, usize>,
    /// Whether some line is not an object.
    has_line: bool,
}

impl Default for Columns {
    fn default() -> Columns {
        Columns { names: vec![LINE.to_string()], by_key: HashMap::new(), has_line: false }
    }
}

impl Columns {
    /// Looks up `key` and tries field `n` first because objects mostly share their keys' order.
    fn get(&self, key: &str, n: usize) -> Option<usize> {
        match self.names.get(n + 1) {
            Some(name) if name == key => Some(n + 1),
            _ => self.by_key.get(key).copied(),
        }
    }

    /// Counts the leading columns that the table leaves out.
    fn hidden(&self) -> usize {
        usize::from(!self.has_line)
    }

    /// Drops the columns from column `len` on, and the column of lines where `has_line` is false.
    fn truncate(&mut self, len: usize, has_line: bool) {
        self.names.truncate(len);
        self.by_key.retain(|_, at| *at < len);
        self.has_line = has_line;
    }
}

/// The last row found and what was found before it.
#[derive(Clone, Copy, Default)]
struct Last {
    /// The byte that the row starts at.
    start: usize,
    columns: usize,
    has_line: bool,
    malformed: usize,
    clipped: bool,
}

/// The findings of the scan of a text so far.
#[derive(Clone, Default)]
pub struct Scan {
    columns: Arc<Columns>,
    index: Index,
    last: Last,
    /// The rows that are not JSON.
    malformed: usize,
    /// Whether some keys have no column, because the table has as many as it may.
    clipped: bool,
    /// The most decimals of a number in each column, to which every number of the column is padded when drawn.
    places: Vec<usize>,
    leading: Arc<Cells>,
    done: bool,
}

impl Scan {
    /// The rows found.
    #[cfg(all(test, unix))]
    pub fn len(&self) -> usize {
        self.index.rows
    }

    /// Returns the findings without the last row.
    ///
    /// More text may belong to the last row, as where a log was read in the middle of a write.
    fn reopened(mut self) -> Scan {
        if self.index.rows == 0 {
            return Scan::default();
        }
        let Last { start, columns, has_line, malformed, clipped } = self.last;
        self.index.reopen(start);
        self.done = false;
        (self.malformed, self.clipped) = (malformed, clipped);
        self.places.truncate(columns);
        if (self.columns.names.len(), self.columns.has_line) != (columns, has_line) {
            Arc::make_mut(&mut self.columns).truncate(columns, has_line);
        }
        if self.leading.len() > self.index.rows {
            Arc::make_mut(&mut self.leading).truncate(self.index.rows);
        }
        self
    }

    /// Counts the row of `line` at byte `start` and adds the columns of its keys.
    fn row<'t>(&mut self, line: &'t str, start: usize, fields: &mut Fields<'t>) {
        let (columns, malformed, clipped) =
            (self.columns.names.len(), self.malformed, self.clipped);
        let has_line = self.columns.has_line;
        self.last = Last { start, columns, has_line, malformed, clipped };
        let kind = parse(line, fields);
        if kind == Line::Object {
            for (n, (key, value)) in fields.iter().enumerate() {
                let Some(column) = self.columns.get(key, n).or_else(|| self.add(key)) else {
                    self.clipped = true;
                    continue;
                };
                if figure(value) {
                    widen_figure(&mut self.places, column, value);
                }
            }
        } else if !self.columns.has_line {
            Arc::make_mut(&mut self.columns).has_line = true;
        }
        self.malformed += usize::from(kind == Line::Malformed);
        if self.index.rows < LEADING {
            write(Arc::make_mut(&mut self.leading), &self.columns, (line, kind), fields);
        }
        self.index.add(start);
    }

    /// Adds a column for `key` where the table has room for one.
    fn add(&mut self, key: &str) -> Option<usize> {
        // The columns are shared with the frame, so a full table is checked before they are copied.
        let at = self.columns.names.len();
        if at > MAX_COLUMNS {
            return None;
        }
        let columns = Arc::make_mut(&mut self.columns);
        columns.names.push(key.to_string());
        columns.by_key.insert(key.to_string(), at);
        Some(at)
    }
}

/// Whether the JSON `value` is a number.
fn figure(value: &str) -> bool {
    value.starts_with(|c: char| c == '-' || c.is_ascii_digit())
}

/// Adds a row of `line` to `cells` with each of its `fields` in its column.
fn write(cells: &mut Cells, columns: &Columns, (line, kind): (&str, Line), fields: &Fields) {
    cells.start_row();
    for value in arranged(columns, (line, kind), fields) {
        match value {
            None => cells.push(Kind::Empty, ""),
            Some(value) if kind == Line::Malformed => cells.push(Kind::Label, value),
            Some(value) => push_value(cells, value),
        }
    }
}

/// Arranges `line` as the JSON in each column.
fn arranged<'t>(
    columns: &Columns,
    (line, kind): (&'t str, Line),
    fields: &Fields<'t>,
) -> Vec<Option<&'t str>> {
    let mut row = Vec::new();
    let mut set = |column: Option<usize>, value| {
        let Some(column) = column else { return };
        row.resize(row.len().max(column + 1), None);
        row[column] = Some(value);
    };
    match kind {
        Line::Object => (fields.iter().enumerate())
            .for_each(|(n, (key, value))| set(columns.get(key, n), *value)),
        Line::Value | Line::Malformed => set(Some(0), line),
    }
    row
}

/// Adds the cell of the JSON `value`.
fn push_value(cells: &mut Cells, value: &str) {
    let (kind, text) = content(value);
    cells.push(kind, &text);
}

/// Reads the JSON `value` as the text of its cell.
fn content(value: &str) -> (Kind, Cow<'_, str>) {
    let Some(inner) = value.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) else {
        return match value {
            "null" => (Kind::Empty, "".into()),
            _ if figure(value) => (Kind::Figure, value.into()),
            _ => (Kind::Label, value.into()),
        };
    };
    // A string of digits stays text, because an id such as `007` is not a number.
    let text = match inner.contains('\\') {
        true => serde_json::from_str(value).map_or(Cow::Borrowed(inner), Cow::Owned),
        false => Cow::Borrowed(inner),
    };
    match text.trim().is_empty() {
        true => (Kind::Empty, "".into()),
        false => (Kind::Label, text),
    }
}

/// Lists the lines of `text` that are not blank.
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    text.split_inclusive('\n').filter_map(move |line| {
        let start = at;
        at += line.len();
        let line = line.trim_ascii();
        (!line.is_empty()).then_some((start, line))
    })
}

/// Scans `text` for its rows and columns after the rows in `found`.
///
/// Where `job` is given, the findings are sent after the first part, then after the first part of each [`PACE`], then at the end.
pub fn scan(text: &Rope, part: usize, mut found: Scan, job: Option<&Job<Scan>>) -> Scan {
    let len = text.len_bytes();
    let mut sent: Option<Instant> = None;
    while found.index.scanned < len && !job.is_some_and(Job::cancelled) {
        let from = found.index.scanned;
        let target = (from + part).min(len);
        let to = match target == len {
            true => len,
            false => text.line_to_byte(text.byte_to_line(target) + 1),
        };
        let slice = String::from(text.byte_slice(from..to));
        let mut fields = Fields::new();
        lines(&slice).for_each(|(start, line)| found.row(line, from + start, &mut fields));
        found.index.scanned = to;
        let due = sent.is_none_or(|at| at.elapsed() >= PACE);
        if let Some(job) = job.filter(|_| due && to < len) {
            job.send(found.clone());
            sent = Some(Instant::now());
        }
    }
    found.done = found.index.scanned >= len;
    if let Some(job) = job {
        job.send(found.clone());
    }
    found
}

/// Reads the cells of the rows in `bytes` of `text`.
fn read(text: &Rope, bytes: Range<usize>, columns: &Columns) -> Cells {
    let slice = String::from(text.byte_slice(bytes));
    let (mut cells, mut fields) = (Cells::default(), Fields::new());
    for (_, line) in lines(&slice) {
        let kind = parse(line, &mut fields);
        write(&mut cells, columns, (line, kind), &fields);
    }
    cells
}

/// The rows of a text of JSON Lines.
pub struct JsonLines {
    text: Rope,
    /// The scan of the text off the frame.
    scanning: Option<Work<Scan>>,
    found: Scan,
    /// The pages of rows after the leading rows.
    pages: PageCache<Cells>,
    /// The [`Rows::key`] of the table.
    key: u64,
}

impl JsonLines {
    /// Makes a table of `text` as `found` scanned it.
    pub fn new(text: Rope, found: Scan, ctx: &egui::Context) -> JsonLines {
        let (pages, key) = (PageCache::new(ctx, PAGES), ui::table::fresh_key());
        JsonLines { text, scanning: None, found, pages, key }
    }

    /// Starts a table of `text` whose rows are scanned off the frame from now on.
    fn scanning(text: Rope, ctx: &egui::Context) -> JsonLines {
        let mut table = JsonLines::new(Rope::new(), Scan::default(), ctx);
        table.rescan(text, Scan::default(), ctx);
        table
    }

    /// Starts the scan of `text` after the rows in `found`.
    fn rescan(&mut self, text: Rope, found: Scan, ctx: &egui::Context) {
        let scanned = text.clone();
        self.text = text;
        self.scanning = Some(Work::start(ctx, None, move |job| {
            scan(&scanned, SCAN, found, Some(job));
            Ok(())
        }));
    }
}

impl Scanned for JsonLines {
    fn update(&mut self) -> bool {
        let Some(found) = self.scanning.as_mut().and_then(|work| work.take().pop()) else {
            return false;
        };
        let before = std::mem::replace(&mut self.found, found);
        // The last page may have more rows now, and the last row more text.
        self.pages.refresh(before.index.pages.len().saturating_sub(1) as u64);
        let (old, new) = (&before.columns, &self.found.columns);
        let same =
            Arc::ptr_eq(old, new) || (&old.names, old.has_line) == (&new.names, new.has_line);
        if !same || before.places != self.found.places || before.index.rows <= LEADING {
            self.key = ui::table::fresh_key();
        }
        true
    }

    fn grow(&mut self, text: Rope, ctx: &egui::Context) {
        self.rescan(text, self.found.clone().reopened(), ctx);
    }

    fn restart(&mut self, text: Rope, ctx: &egui::Context) {
        *self = JsonLines::scanning(text, ctx);
    }

    fn found(&self) -> (&Rope, &Index) {
        (&self.text, &self.found.index)
    }

    fn starts(&self, part: &str) -> Vec<usize> {
        lines(part).map(|(start, _)| start).collect()
    }
}

impl TableSource for JsonLines {
    fn heads(&self) -> &[String] {
        let columns = &self.found.columns;
        &columns.names[columns.hidden()..]
    }

    /// Whether the scan runs on.
    fn more(&self) -> Option<bool> {
        (self.found.done || self.found.index.scanned > 0).then_some(!self.found.done)
    }

    /// Counts the column of the lines that are not objects.
    fn added(&self) -> usize {
        usize::from(self.found.columns.has_line)
    }

    fn reader(&self) -> ReadRows {
        let (text, index) = (self.text.clone(), self.found.index.clone());
        let columns = Arc::clone(&self.found.columns);
        Box::new(move |range, each| {
            super::walk(&text, &index, range, |part, first, range| {
                let mut fields = Fields::new();
                let rows = lines(part).enumerate().map(|(n, (_, line))| (first + n, line));
                for (at, line) in rows.filter(|(at, _)| range.contains(at)) {
                    let kind = parse(line, &mut fields);
                    let cells: Vec<Cow<str>> = arranged(&columns, (line, kind), &fields)
                        .into_iter()
                        .skip(columns.hidden())
                        .map(|value| match value {
                            Some(value) if kind == Line::Malformed => value.into(),
                            value => value.map_or("".into(), |value| content(value).1),
                        })
                        .collect();
                    if !each(RowRead { at, cells: &cells, line: Some(line) }) {
                        return false;
                    }
                }
                true
            });
            Ok(())
        })
    }

    fn status(&self, ui: &mut Ui) {
        if self.found.malformed > 0 {
            let lines = crate::window::quantity(self.found.malformed, "line");
            let verb = if self.found.malformed == 1 { "is" } else { "are" };
            dot(ui);
            ui::hint(ui, &format!("{lines} {verb} not JSON"));
        }
        if self.found.clipped {
            dot(ui);
            ui::hint(ui, &format!("First {MAX_COLUMNS} columns"));
        }
    }
}

impl Rows for JsonLines {
    fn len(&self) -> usize {
        self.found.index.rows
    }

    fn prepare(&mut self, visible: Range<usize>) {
        let (found, text) = (&self.found, &self.text);
        let page = |at: u64| {
            let (text, bytes) = (text.clone(), found.index.page(at as usize));
            let columns = Arc::clone(&found.columns);
            move || Ok(read(&text, bytes, &columns))
        };
        let in_view = found.index.in_view(visible, found.leading.len());
        self.pages.prepare(in_view, page, |_| {});
    }

    fn row(&self, r: usize) -> impl Iterator<Item = Cell<'_>> {
        let cells = super::page_row(&self.found.leading, &self.pages, &self.found.index, r);
        let hidden = self.found.columns.hidden();
        cells.into_iter().flat_map(move |(cells, r)| cells.row(r, &self.found.places).skip(hidden))
    }

    fn key(&self) -> Option<u64> {
        Some(self.key)
    }
}

#[cfg(test)]
mod tests {
    use super::super::index::{PAGE_BYTES, PAGE_ROWS};
    use super::*;
    use crate::testing::{assert_window_idle, draw_until, notice, opened_in, soon};
    use crate::window::{Command, On};

    /// Scans the whole of `text` in parts of 64 bytes.
    fn scanned(text: &str) -> (Rope, Scan) {
        let text = Rope::from(text);
        let found = scan(&text, 64, Scan::default(), None);
        (text, found)
    }

    fn table(text: &str) -> JsonLines {
        let (text, found) = scanned(text);
        JsonLines::new(text, found, &egui::Context::default())
    }

    /// Lists the cells of row `r`.
    fn cells(table: &JsonLines, r: usize) -> Vec<String> {
        (table.row(r))
            .map(|cell| match cell {
                Cell::Label(text) => format!("'{text}'"),
                Cell::Figure(text) | Cell::Constant(text) => text.into_owned(),
                Cell::Empty => String::new(),
            })
            .collect()
    }

    #[test]
    fn a_column_is_each_key_in_the_order_first_seen_and_a_cell_keeps_the_type_of_its_value() {
        let table = table(concat!(
            r#"{"zip": "02134", "n": 1, "ok": true, "gone": null}"#,
            "\r\n\n",
            r#"{"n": 2.25, "zip": "say \"hi\"\n", "more": {"a": [1, 2]}}"#,
            "\n",
            r#"{"zip": "", "more": -1e3, "zip": "last"}"#,
        ));
        assert_eq!(table.heads(), ["zip", "n", "ok", "gone", "more"]);
        assert_eq!(cells(&table, 0), ["'02134'", "1.00", "'true'", ""]);
        assert_eq!(cells(&table, 1), ["'say \"hi\"\n'", "2.25", "", "", r#"'{"a": [1, 2]}'"#]);
        assert_eq!(cells(&table, 2), ["'last'", "", "", "", "-1e3"]);
        assert_eq!(table.len(), 3);
    }

    #[test]
    fn a_line_that_is_not_an_object_is_shown_whole_in_a_column_of_its_own() {
        let table = table("{\"(line)\": 1}\n[1, 2]\n7\n{\"cut\": \n\"text\"\n");
        assert_eq!(table.heads(), ["(line)", "(line)"]);
        let rows: Vec<_> = (0..table.len()).map(|r| cells(&table, r)).collect();
        assert_eq!(
            rows,
            [vec!["", "1"], vec!["'[1, 2]'"], vec!["7"], vec!["'{\"cut\":'"], vec!["'text'"]]
        );
        assert_eq!(table.found.malformed, 1);
    }

    #[test]
    fn a_table_has_at_most_so_many_columns_and_says_so() {
        let text: String = (0..MAX_COLUMNS + 5).map(|n| format!("{{\"k{n}\": {n}}}\n")).collect();
        let table = table(&text);
        assert_eq!((table.heads().len(), table.len()), (MAX_COLUMNS, MAX_COLUMNS + 5));
        assert!(table.found.clipped && cells(&table, MAX_COLUMNS + 1).is_empty());
    }

    /// Rows that fill many pages, some by their count and some by a few long lines.
    fn long() -> String {
        (0..3000)
            .map(|n| match n {
                1000..1008 => {
                    format!("{{\"n\": {n}, \"long\": \"{}\"}}\n", "x".repeat(PAGE_BYTES / 3))
                }
                1008..1060 => format!("{{\"n\": {n}, \"long\": \"{}\"}}\n", "y".repeat(PAGE_BYTES)),
                _ => format!("{{\"n\": {n}}}\n\n"),
            })
            .collect()
    }

    #[test]
    fn each_row_near_the_view_is_read_off_the_frame_by_pages_of_bounded_rows_and_bytes() {
        let mut table = table(&long());
        assert_eq!(table.len(), 3000);
        for page in table.found.index.pages.windows(2) {
            let (rows, bytes) = (page[1].0 - page[0].0, page[1].1 - page[0].1);
            assert!(rows <= PAGE_ROWS && (rows == 1 || bytes <= 2 * PAGE_BYTES), "{rows}, {bytes}");
        }
        assert!(cells(&table, 2999).is_empty(), "a page is read once it is in view");
        // The second view has more pages than are kept out of view.
        for view in [600..640, 1005..1045, 2960..3000, 3..20, 250..300] {
            soon(|| {
                table.prepare(view.clone());
                view.clone().all(|r| !cells(&table, r).is_empty())
            });
            for r in view.clone() {
                assert_eq!(cells(&table, r)[0], r.to_string());
                let length = table.row(r).nth(1).map_or(0, |cell| match cell {
                    Cell::Label(text) => text.len(),
                    _ => 0,
                });
                assert!(length < 10_000, "a cell keeps only what is drawn of it: {length}");
            }
            // Nothing in view is evicted and read again.
            table.prepare(view.clone());
            assert!(view.clone().all(|r| !cells(&table, r).is_empty()));
        }
    }

    #[test]
    fn a_scan_that_goes_on_from_any_start_of_a_text_finds_what_a_scan_of_the_whole_finds() {
        let mut text = String::from("{\"a\": 1}\n\n[1]\n{\"b\": \"é\", \"a\": 2.5}\r\n{\"bad\n");
        (0..LEADING + 4).for_each(|n| text.push_str(&format!("{{\"c{}\":{n}}}\n", n / 200)));
        let (whole, expected) = scanned(&text);
        let facts = |found: &Scan| {
            let table = JsonLines::new(whole.clone(), found.clone(), &egui::Context::default());
            let leading: Vec<_> = (0..found.leading.len()).map(|r| cells(&table, r)).collect();
            let columns =
                (found.columns.names.clone(), found.columns.has_line, found.places.clone());
            let counts = (found.index.rows, found.malformed, found.index.scanned, found.done);
            (columns, counts, found.index.pages.clone(), leading)
        };
        let ends =
            (0..80).chain(text.len() - 90..text.len()).filter(|&at| text.is_char_boundary(at));
        for end in ends {
            let (_, start) = scanned(&text[..end]);
            let found = scan(&whole, 64, start.reopened(), None);
            assert_eq!(facts(&found), facts(&expected), "grown from byte {end}");
        }
    }

    #[test]
    fn a_json_file_offers_a_table_only_where_it_opens_as_json_lines() {
        let sniffed = |text: &str| sniff(&Rope::from(text));
        assert!(sniffed("{\"a\": 1}\n{\"a\": 2}\n") && sniffed("\n {\"a\": 1} \r\n\r\n  {"));
        for other in [
            "",
            "{}",
            "{\"a\": 1}\n",
            "{\n  \"a\": {}\n}\n",
            "[\n{}\n{}\n",
            "{\"a\": {}\n}",
            "{\"a\": {}},\n{}",
        ] {
            assert!(!sniffed(other), "{other:?}");
        }
        let files = [
            ("rows.json", "{\"a\": 1}\n{\"a\": 2}\n"),
            ("one.json", "{\"a\": 1}\n"),
            ("one.jsonl", "{\"a\": 1}\n"),
        ];
        for (name, offered) in [("rows.json", true), ("one.json", false), ("one.jsonl", true)] {
            let (screen, mut app) = opened_in(&format!("jsonl-offer-{name}"), &files, name);
            assert_eq!(app.runs(Command::ShowTable, On::Shown), offered, "{name}");
            if offered {
                app.run_command(&screen.ctx, Command::ShowTable, On::Shown);
                draw_until(&screen, &mut app, |shot| {
                    shot.has("A") && shot.texts().iter().any(|w| w.contains("row"))
                });
            }
        }
    }

    #[test]
    fn a_table_keeps_its_rows_in_sight_while_its_file_grows_and_then_stays_idle() {
        let rows = |from: usize, to: usize| -> String {
            (from..to).map(|n| format!("{{\"name\": \"r{n}\"}}\n")).collect()
        };
        let (screen, mut app) = opened_in("jsonl-grows", &[("d.jsonl", &rows(0, 3))], "d.jsonl");
        app.run_command(&screen.ctx, Command::ShowTable, On::Shown);
        draw_until(&screen, &mut app, |shot| shot.has("3 rows"));
        // The second write ends in the middle of a line, which the third ends.
        for (text, count, last) in [
            (rows(0, 5), "5 rows", "r4"),
            (rows(0, 5) + "{\"name\": ", "6 rows", "{\"name\":"),
            (rows(0, 2000), "2,000 rows", "r1999"),
        ] {
            std::fs::write(app.root().join("d.jsonl"), text).unwrap();
            notice(&app, "d.jsonl");
            draw_until(&screen, &mut app, |shot| {
                assert!(!shot.has("Opening…"), "{shot:?}");
                shot.has(count) && shot.has(last)
            });
        }
        assert_window_idle(&screen, &mut app);
        // An edit that is not at the end scans the text anew.
        app.text("d.jsonl").splice(0..rows(0, 1).len(), "{\"other\": 1}\n");
        draw_until(&screen, &mut app, |shot| shot.has("OTHER") && shot.has("2,000 rows"));
    }
}

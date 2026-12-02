//! The one read-only [`TableView`], over a [`TableSource`] of rows.
//!
//! The rows are the text of a CSV or TSV, the objects of JSON Lines, or a Parquet file. None is read whole into the
//! table. The rows of a text are found once by a [`Scanned`] source, which goes on from the rows found where the text
//! only grows. The cells are then read off the frame, a page or a block of rows at a time. Only the rows in view and
//! the leading rows that size the columns are kept as cells.

use std::borrow::Cow;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use arrow_cast::display::{ArrayFormatter, FormatOptions};
use egui::Ui;
use parquet::arrow::arrow_reader::{
    ArrowReaderMetadata, ArrowReaderOptions, ParquetRecordBatchReaderBuilder, RowSelection,
    RowSelector,
};
use parquet::file::metadata::PageIndexPolicy;
use ropey::Rope;
use ui::table::{Band, BandCard, Cell, Rows};

use crate::views::file::readonly_status;
use crate::views::paged::PageCache;
use crate::views::{Opener, Preview};

mod csv;
mod index;
pub(crate) mod jsonl;
mod view;

pub use csv::Csv;
#[cfg(test)]
pub use csv::scan;
use index::Index;
pub use view::TableView;

/// The rows of a Parquet file that one read gives.
const BLOCK: usize = 1024;
/// The blocks of a Parquet file cached besides its first.
const CACHE: usize = 16;
/// The most bytes of a text that its scan copies at once.
pub const SCAN: usize = 16 << 20;
/// The time that the scan of a text goes between sending what it found.
const PACE: Duration = Duration::from_millis(100);
/// The leading rows of a table that `ui::table` measures its columns on.
const LEADING: usize = 256;
/// The most decimals that a number pads the others of its column to.
///
/// A number with more, such as 0.30000000000000004, is an accident of binary floats rather than a precision.
const MAX_DECIMALS: usize = 8;

/// The kind of content that the text of a cell has.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Empty,
    Label,
    Figure,
}

/// Classifies the cell `text` and gives the text that it shows.
fn kind(text: &str) -> (Kind, &str) {
    let trimmed = text.trim();
    match trimmed {
        "" => (Kind::Empty, ""),
        t if t.parse::<f64>().is_ok() && t.bytes().any(|b| b.is_ascii_digit()) => (Kind::Figure, t),
        _ => (Kind::Label, text),
    }
}

/// Raises the decimals of `column` in `places` to those of the cell `text` where it is a plain number.
pub(crate) fn widen(places: &mut Vec<usize>, column: usize, text: &str) {
    if let (Kind::Figure, content) = kind(text) {
        widen_figure(places, column, content);
    }
}

/// Raises the decimals of `column` in `places` to those of the number `text` where it is a plain one.
fn widen_figure(places: &mut Vec<usize>, column: usize, text: &str) {
    if let Some(n) = decimal_places(text).filter(|&n| n <= MAX_DECIMALS) {
        if places.len() <= column {
            places.resize(column + 1, 0);
        }
        places[column] = places[column].max(n);
    }
}

/// Rows of cells and the kind of each.
///
/// Every cell's text is stored in one string that the cells point into, cut to what a table ever draws.
#[derive(Clone, Default)]
struct Cells {
    text: String,
    /// The bytes of `text` and the kind of each cell, row after row.
    cells: Vec<(u32, u32, Kind)>,
    /// The index in `cells` of the first cell of each row.
    rows: Vec<u32>,
}

impl Cells {
    fn len(&self) -> usize {
        self.rows.len()
    }

    /// Starts a row.
    fn start_row(&mut self) {
        self.rows.push(u32::try_from(self.cells.len()).unwrap_or(u32::MAX));
    }

    /// Drops the rows from row `len` on.
    fn truncate(&mut self, len: usize) {
        let Some(&first) = self.rows.get(len) else { return };
        let end = self.cells.get(first as usize).map_or(self.text.len(), |cell| cell.0 as usize);
        self.text.truncate(end);
        self.cells.truncate(first as usize);
        self.rows.truncate(len);
    }

    /// Adds a cell to the last row.
    fn cell(&mut self, text: &str) {
        let (kind, content) = kind(text);
        self.push(kind, content);
    }

    /// Adds a cell of `content` to the last row.
    fn push(&mut self, kind: Kind, content: &str) {
        let content = ui::table::cut(content);
        let Ok(end) = u32::try_from(self.text.len() + content.len()) else { return };
        let start = end - content.len() as u32;
        self.text.push_str(content);
        self.cells.push((start, end, kind));
    }

    /// Lists the cells of row `r` padded to the decimals in `places`.
    fn row<'a>(&'a self, r: usize, places: &'a [usize]) -> impl Iterator<Item = Cell<'a>> {
        let start = self.rows[r] as usize;
        let end = self.rows.get(r + 1).map_or(self.cells.len(), |&e| e as usize);
        self.cells[start..end].iter().enumerate().map(move |(c, &(from, to, kind))| {
            let text = &self.text[from as usize..to as usize];
            match kind {
                Kind::Empty => Cell::Empty,
                Kind::Label => Cell::Label(Cow::Borrowed(text)),
                Kind::Figure => Cell::Figure(padded(text, places.get(c).copied().unwrap_or(0))),
            }
        })
    }
}

/// A Parquet file's rows that are read off the frame a block at a time.
pub struct Parquet {
    file: Arc<Layout>,
    heads: Vec<String>,
    /// The first block that is read as the file opens and always kept.
    first: Cells,
    blocks: PageCache<Cells>,
    places: Vec<usize>,
    /// The [`Rows::key`] of the file.
    key: u64,
}

/// The parts of a Parquet file that each read of a block off the frame shares.
struct Layout {
    path: PathBuf,
    metadata: ArrowReaderMetadata,
    /// The row that each row group starts at.
    groups: Vec<usize>,
    rows: usize,
}

impl Parquet {
    /// The Parquet file at `path` with its metadata and first block read.
    pub fn open(path: &Path, ctx: &egui::Context) -> Result<Parquet, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        // The offset index lets a read of a block skip to the pages that hold it, where the file has one.
        let options = ArrowReaderOptions::new().with_offset_index_policy(PageIndexPolicy::Optional);
        let metadata = ArrowReaderMetadata::load(&file, options).map_err(|e| e.to_string())?;
        let heads = (metadata.schema().fields().iter())
            .map(|f| format!("{} ({})", f.name(), f.data_type()))
            .collect();
        let sizes = metadata.metadata().row_groups().iter().map(|g| g.num_rows() as usize);
        let groups: Vec<usize> =
            sizes.scan(0, |at, n| Some(std::mem::replace(at, *at + n))).collect();
        let rows = metadata.metadata().file_metadata().num_rows() as usize;
        let file = Arc::new(Layout { path: path.to_path_buf(), metadata, groups, rows });
        let first = if rows == 0 { Cells::default() } else { block(&file, 0)? };
        let (mut places, blocks) = (Vec::new(), PageCache::new(ctx, CACHE));
        widen_all(&mut places, &first);
        Ok(Parquet { file, heads, first, blocks, places, key: ui::table::fresh_key() })
    }
}

/// Raises the decimals of each column in `places` to those of its numbers in `cells`.
fn widen_all(places: &mut Vec<usize>, cells: &Cells) {
    for (c, cell) in (0..cells.len()).flat_map(|r| cells.row(r, &[]).enumerate()) {
        if let Cell::Figure(text) = cell {
            widen(places, c, &text);
        }
    }
}

impl TableSource for Parquet {
    fn heads(&self) -> &[String] {
        &self.heads
    }

    fn status(&self, ui: &mut Ui) {
        readonly_status(ui, "Could not read some rows", self.blocks.failed.as_deref());
    }

    fn reader(&self) -> ReadRows {
        let file = Arc::clone(&self.file);
        Box::new(move |rows, each| {
            let mut going = true;
            for at in rows.start / BLOCK..rows.end.div_ceil(BLOCK) {
                let mut row = at * BLOCK;
                read_block(&file, at, |cells| {
                    if going && rows.contains(&row) {
                        going = each(RowRead { at: row, cells, line: None });
                    }
                    row += 1;
                })?;
                if !going {
                    break;
                }
            }
            Ok(())
        })
    }
}

/// Reads the cells of block `at` of `file`.
fn block(file: &Layout, at: usize) -> Result<Cells, String> {
    let mut cells = Cells::default();
    read_block(file, at, |row| {
        cells.start_row();
        row.iter().for_each(|value| cells.cell(value));
    })?;
    Ok(cells)
}

/// Calls `each` with the values of every row of block `at` of `file`.
fn read_block(file: &Layout, at: usize, mut each: impl FnMut(&[Cow<str>])) -> Result<(), String> {
    let (groups, rows) = (&file.groups, file.rows);
    let (start, end) = (at * BLOCK, ((at + 1) * BLOCK).min(rows));
    if groups.is_empty() {
        return Err("the file has no row groups".into());
    }
    // The row groups that hold the block, and its rows counted from the first of them.
    let (first, last) =
        (groups.partition_point(|&g| g <= start) - 1, groups.partition_point(|&g| g < end) - 1);
    let selection = RowSelection::from(vec![
        RowSelector::skip(start - groups[first]),
        RowSelector::select(end - start),
    ]);
    let opened = std::fs::File::open(&file.path).map_err(|e| e.to_string())?;
    let reader = ParquetRecordBatchReaderBuilder::new_with_metadata(opened, file.metadata.clone())
        .with_row_groups((first..=last).collect())
        .with_row_selection(selection)
        .with_batch_size(BLOCK)
        .build()
        .map_err(|e| e.to_string())?;
    let options = FormatOptions::default().with_null("");
    for batch in reader {
        let batch = batch.map_err(|e| e.to_string())?;
        let columns: Vec<ArrayFormatter> = (batch.columns().iter())
            .map(|column| ArrayFormatter::try_new(column.as_ref(), &options))
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        for row in 0..batch.num_rows() {
            let values: Vec<_> =
                columns.iter().map(|c| Cow::Owned(c.value(row).to_string())).collect();
            each(&values);
        }
    }
    Ok(())
}

impl Rows for Parquet {
    fn len(&self) -> usize {
        self.file.rows
    }

    fn prepare(&mut self, visible: Range<usize>) {
        let in_view = (visible.start / BLOCK).max(1) as u64..visible.end.div_ceil(BLOCK) as u64;
        let (file, places) = (&self.file, &mut self.places);
        let read = |at: u64| {
            let file = Arc::clone(file);
            move || block(&file, at as usize)
        };
        let key = &mut self.key;
        self.blocks.prepare(in_view, read, |cells| {
            let before = places.clone();
            widen_all(places, cells);
            if *places != before {
                *key = ui::table::fresh_key();
            }
        });
    }

    fn row(&self, r: usize) -> impl Iterator<Item = Cell<'_>> {
        let cells = if r < BLOCK { Some(&self.first) } else { self.blocks.get((r / BLOCK) as u64) };
        cells.into_iter().flat_map(move |cells| {
            let r = r % BLOCK;
            (r < cells.len()).then(|| cells.row(r, &self.places)).into_iter().flatten()
        })
    }

    fn key(&self) -> Option<u64> {
        Some(self.key)
    }
}

/// Counts the decimals of `text` where `text` is a plain number of digits, signs and a point.
fn decimal_places(text: &str) -> Option<usize> {
    let plain = text.bytes().all(|b| b.is_ascii_digit() || b"+-.".contains(&b));
    (plain && text.parse::<f64>().is_ok()).then(|| text.split_once('.').map_or(0, |(_, f)| f.len()))
}

/// The number `text` written to `decimals` decimals where it is a plain number with fewer.
pub(crate) fn padded(text: &str, decimals: usize) -> Cow<'_, str> {
    match decimal_places(text).filter(|n| *n < decimals) {
        Some(n) => {
            let point = if text.contains('.') { "" } else { "." };
            Cow::Owned(format!("{text}{point}{}", "0".repeat(decimals - n)))
        }
        None => Cow::Borrowed(text),
    }
}

/// A row as a [`ReadRows`] gives it.
pub struct RowRead<'a> {
    pub at: usize,
    /// The whole text of each cell so that a number is not padded.
    pub cells: &'a [Cow<'a, str>],
    /// The line of the text that is the whole row.
    pub line: Option<&'a str>,
}

/// A read of rows in order off the frame.
pub type ReadRows =
    Box<dyn FnOnce(Range<usize>, &mut dyn FnMut(RowRead) -> bool) -> Result<(), String> + Send>;

/// The rows of a table and the headings of its columns, whichever format they are read from.
pub trait TableSource: Rows + Send + 'static {
    /// Lists the heading of each column.
    fn heads(&self) -> &[String];

    /// Whether more rows may follow those found so far.
    fn more(&self) -> Option<bool> {
        Some(false)
    }

    /// Counts the columns that the source adds before those of the file.
    fn added(&self) -> usize {
        0
    }

    /// Lists the bands of the codemap down the table's right edge.
    ///
    /// A table without a codemap has no bands.
    fn bands(&self) -> &[Band] {
        &[]
    }

    /// Describes band `band` of the codemap for its card.
    fn band_card(&self, _band: usize) -> Option<BandCard> {
        None
    }

    /// Draws what the status line says of it after the count.
    fn status(&self, _: &mut Ui) {}

    /// Makes a read of any of the rows found so far.
    fn reader(&self) -> ReadRows;
}

/// A source whose rows a scan finds in a text off the frame.
pub(crate) trait Scanned: TableSource {
    /// Receives what the scan found since, and returns whether there was anything.
    fn update(&mut self) -> bool;

    /// Replaces the text with a longer `text` and scans only its new end.
    fn grow(&mut self, text: Rope, ctx: &egui::Context);

    /// Replaces the text with `text`, and scans the whole of it.
    fn restart(&mut self, text: Rope, ctx: &egui::Context);

    /// Borrows the text with the rows found in it so far.
    fn found(&self) -> (&Rope, &Index);

    /// Lists the byte of `part` that each of its rows starts at.
    fn starts(&self, part: &str) -> Vec<usize>;
}

/// Calls `each` with the text of every page that has some of `rows` until `each` returns false.
fn walk(
    text: &Rope,
    index: &Index,
    rows: Range<usize>,
    mut each: impl FnMut(&str, usize, &Range<usize>) -> bool,
) {
    let rows = rows.start..rows.end.min(index.rows);
    if rows.is_empty() {
        return;
    }
    for at in index.page_of(rows.start)..=index.page_of(rows.end - 1) {
        let part = String::from(text.byte_slice(index.page(at)));
        if !each(&part, index.pages[at].0, &rows) {
            return;
        }
    }
}

/// Finds the cells that have row `r` among the `leading` rows or the `pages` read.
fn page_row<'a>(
    leading: &'a Cells,
    pages: &'a PageCache<Cells>,
    index: &Index,
    r: usize,
) -> Option<(&'a Cells, usize)> {
    if r < leading.len() {
        return Some((leading, r));
    }
    let page = index.page_of(r);
    let r = r - index.pages[page].0;
    // A page read before the text grew may have fewer rows.
    pages.get(page as u64).filter(|cells| r < cells.len()).map(|cells| (cells, r))
}

/// The table of a CSV file.
pub(crate) static CSV: Preview = Preview {
    command: crate::window::Command::ShowTable,
    glyph: ui::icon::TABLE,
    name: "Table",
    offers: |_| true,
    opens: |_| false,
    build: Some(|doc, ctx| Box::new(TableView::new(Csv::scanning(doc.text().clone(), None, ctx)))),
};

/// The table of a TSV file.
pub(crate) static TSV: Preview = Preview {
    build: Some(|doc, ctx| {
        Box::new(TableView::new(Csv::scanning(doc.text().clone(), Some(b'\t'), ctx)))
    }),
    ..CSV
};

/// The opener of a Parquet file's table.
pub(crate) const PARQUET: Opener = Opener {
    open: |file, ctx| Ok(Box::new(TableView::new(Parquet::open(file, ctx.ctx)?))),
    verb: "read",
};

#[cfg(test)]
mod tests;

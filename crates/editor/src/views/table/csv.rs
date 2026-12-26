//! The table of a CSV or TSV.
//!
//! One scan off the frame finds the rows. The cells are then read a page of rows at a time, also off the frame.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use ropey::Rope;
use ui::table::{Cell, Rows};

use super::index::{Index, PAGES};
use super::{Cells, LEADING, PACE, ReadRows, RowRead, SCAN, Scanned, TableSource, widen};
use crate::system::work::{Job, Work};
use crate::views::paged::PageCache;

/// The bytes that may part the fields of a CSV.
const SEPARATORS: [u8; 4] = *b",;\t|";
/// The leading rows of a CSV that its separator is sought in.
const SNIFFED_ROWS: usize = 16;
/// The most bytes of a CSV that its separator is sought in.
const SNIFFED_BYTES: usize = 64 << 10;

/// Detects the byte that parts the fields of `text`.
///
/// The separator is the one that parts the most rows into as many fields as the headings, and then into the most fields.
pub(crate) fn separator(text: &Rope) -> u8 {
    let end = text.byte_to_char(SNIFFED_BYTES.min(text.len_bytes()));
    let start = String::from(text.slice(..end));
    let score = |sep: u8| {
        let (mut widths, mut fields) = (Vec::new(), 0);
        lex::csv::fields_from(&start, sep, true, |_, ends, _| {
            fields += 1;
            if ends && widths.len() < SNIFFED_ROWS {
                widths.push(fields);
            }
            fields = if ends { 0 } else { fields };
        });
        let heads = widths.first().copied().filter(|&heads| heads > 1)?;
        Some((widths.iter().filter(|&&width| width == heads).count(), heads))
    };
    // The last of equal scores is the greatest, so the likeliest separator is tried last.
    SEPARATORS.into_iter().rev().max_by_key(|&sep| score(sep)).unwrap_or(b',')
}

/// The findings of the scan of the text of a CSV so far.
#[derive(Clone, Default)]
pub struct CsvScan {
    /// The byte that parts the fields.
    pub(super) sep: Option<u8>,
    pub(super) heads: Vec<String>,
    /// The rows under the heads.
    pub(super) index: Index,
    /// The byte that the last of the rows starts at.
    last: usize,
    /// The most decimals of a number in each column, to which every number of the column is padded when drawn.
    pub(super) places: Vec<usize>,
    leading: Arc<Cells>,
    done: bool,
}

impl CsvScan {
    /// The rows found under the heads.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.index.rows
    }

    /// Returns the findings without the last row.
    ///
    /// More text may belong to the last row, because the row may have had no line end or an open quote.
    pub(super) fn reopened(mut self) -> CsvScan {
        if self.index.rows == 0 {
            return CsvScan::default();
        }
        self.index.reopen(self.last);
        self.done = false;
        self.shorten();
        self
    }

    /// Drops the leading rows that are not found, such as one whose quotes are still open.
    fn shorten(&mut self) {
        if self.leading.len() > self.index.rows {
            Arc::make_mut(&mut self.leading).truncate(self.index.rows);
        }
    }
}

/// Scans `text` for its rows after the rows in `found`.
///
/// Where `job` is given, the findings are sent after the first part, then after the first part of each [`PACE`], then at the end.
pub fn scan(text: &Rope, part: usize, mut found: CsvScan, job: Option<&Job<CsvScan>>) -> CsvScan {
    let sep = *found.sep.get_or_insert_with(|| separator(text));
    let (len, mut from, mut size) = (text.len_bytes(), found.index.scanned, part);
    let mut sent: Option<Instant> = None;
    while from < len && !job.is_some_and(Job::cancelled) {
        let target = (from + size).min(len);
        let to = match target == len {
            true => len,
            false => text.line_to_byte(text.byte_to_line(target) + 1),
        };
        let slice = String::from(text.byte_slice(from..to));
        // The row being read, which counts only once it ends.
        let (mut column, mut heads) = (0, Vec::new());
        let open = lex::csv::fields_from(&slice, sep, to == len, |field, ends, start| {
            match found.heads.is_empty() {
                true => heads.push(field.into_owned()),
                false => {
                    widen(&mut found.places, column, &field);
                    if found.index.rows < LEADING {
                        let leading = Arc::make_mut(&mut found.leading);
                        if column == 0 {
                            leading.start_row();
                        }
                        leading.cell(&field);
                    }
                }
            }
            column += 1;
            if !ends {
                return;
            }
            if heads.is_empty() {
                found.index.add(from + start);
                found.last = from + start;
            } else {
                found.heads = std::mem::take(&mut heads);
            }
            column = 0;
        });
        found.shorten();
        match open {
            // A row longer than the part is read again in a part twice as large.
            Some(0) => size *= 2,
            Some(start) => (from, size) = (from + start, part),
            None => (from, size) = (to, part),
        }
        found.index.scanned = from;
        let due = sent.is_none_or(|at| at.elapsed() >= PACE);
        if let Some(job) = job.filter(|_| open != Some(0) && due && from < len) {
            job.send(found.clone());
            sent = Some(Instant::now());
        }
    }
    found.done = from >= len;
    if let Some(job) = job {
        job.send(found.clone());
    }
    found
}

/// Calls `each` with the fields of every row of `part` until `each` returns false.
fn rows(part: &str, sep: u8, mut each: impl FnMut(&[Cow<str>]) -> bool) {
    let (mut row, mut going) = (Vec::new(), true);
    lex::csv::fields_from(part, sep, true, |field, ends, _| {
        if !going {
            return;
        }
        row.push(field);
        if ends {
            going = each(&row);
            row.clear();
        }
    });
}

/// The rows of a CSV or TSV under the heads of its first row.
pub struct Csv {
    text: Rope,
    /// The separator that its format names.
    sep: Option<u8>,
    /// The scan of the text off the frame.
    scanning: Option<Work<CsvScan>>,
    found: CsvScan,
    /// The pages of rows after the leading rows.
    pages: PageCache<Cells>,
    /// The [`Rows::key`] of the table.
    key: u64,
}

impl Csv {
    /// Makes a table of `text` as `found` scanned it.
    pub fn new(text: Rope, found: CsvScan, ctx: &egui::Context) -> Csv {
        let (pages, key) = (PageCache::new(ctx, PAGES), ui::table::fresh_key());
        Csv { text, sep: None, scanning: None, found, pages, key }
    }

    /// Starts a table of `text` whose rows are scanned off the frame from now on.
    pub(super) fn scanning(text: Rope, sep: Option<u8>, ctx: &egui::Context) -> Csv {
        let mut csv = Csv::new(Rope::new(), CsvScan::default(), ctx);
        csv.sep = sep;
        csv.rescan(text, CsvScan::default(), ctx);
        csv
    }

    /// Starts the scan of `text` after the rows in `found`.
    fn rescan(&mut self, text: Rope, mut found: CsvScan, ctx: &egui::Context) {
        let scanned = text.clone();
        self.text = text;
        found.sep = found.sep.or(self.sep);
        self.scanning = Some(Work::start(ctx, None, move |job| {
            scan(&scanned, SCAN, found, Some(job));
            Ok(())
        }));
    }

    /// The byte that parts its fields.
    fn parted_by(&self) -> u8 {
        self.found.sep.unwrap_or(b',')
    }
}

impl Scanned for Csv {
    fn update(&mut self) -> bool {
        let Some(found) = self.scanning.as_mut().and_then(|work| work.take().pop()) else {
            return false;
        };
        let before = std::mem::replace(&mut self.found, found);
        // The last page may have more rows now, and the last row more text.
        self.pages.refresh(before.index.pages.len().saturating_sub(1) as u64);
        let same = before.heads == self.found.heads && before.places == self.found.places;
        if !same || before.index.rows <= LEADING {
            self.key = ui::table::fresh_key();
        }
        true
    }

    fn grow(&mut self, text: Rope, ctx: &egui::Context) {
        self.rescan(text, self.found.clone().reopened(), ctx);
    }

    fn restart(&mut self, text: Rope, ctx: &egui::Context) {
        *self = Csv::scanning(text, self.sep, ctx);
    }

    fn found(&self) -> (&Rope, &Index) {
        (&self.text, &self.found.index)
    }

    fn starts(&self, part: &str) -> Vec<usize> {
        let (mut starts, mut fresh) = (Vec::new(), true);
        lex::csv::fields_from(part, self.parted_by(), true, |_, ends, start| {
            if fresh {
                starts.push(start);
            }
            fresh = ends;
        });
        starts
    }
}

impl TableSource for Csv {
    fn heads(&self) -> &[String] {
        &self.found.heads
    }

    /// Whether the scan runs on.
    fn more(&self) -> Option<bool> {
        (self.found.done || self.found.index.scanned > 0).then_some(!self.found.done)
    }

    fn reader(&self) -> ReadRows {
        let (text, index, sep) = (self.text.clone(), self.found.index.clone(), self.parted_by());
        Box::new(move |range, each| {
            super::walk(&text, &index, range, |part, at, range| {
                let (mut at, mut going) = (at, true);
                rows(part, sep, |cells| {
                    if range.contains(&at) {
                        going = each(RowRead { at, cells, line: None });
                    }
                    at += 1;
                    going && at < range.end
                });
                going
            });
            Ok(())
        })
    }
}

/// Reads the cells of the rows in `bytes` of `text`.
fn read(text: &Rope, bytes: Range<usize>, sep: u8) -> Cells {
    let mut cells = Cells::default();
    rows(&String::from(text.byte_slice(bytes)), sep, |row| {
        cells.start_row();
        row.iter().for_each(|field| cells.cell(field));
        true
    });
    cells
}

impl Rows for Csv {
    fn len(&self) -> usize {
        self.found.index.rows
    }

    fn prepare(&mut self, visible: Range<usize>) {
        let (text, index, sep) = (&self.text, &self.found.index, self.parted_by());
        let page = |at: u64| {
            let (text, bytes) = (text.clone(), index.page(at as usize));
            move || Ok(read(&text, bytes, sep))
        };
        let in_view = index.in_view(visible, self.found.leading.len());
        self.pages.prepare(in_view, page, |_| {});
    }

    fn row(&self, r: usize) -> impl Iterator<Item = Cell<'_>> {
        let cells = super::page_row(&self.found.leading, &self.pages, &self.found.index, r);
        cells.into_iter().flat_map(|(cells, r)| cells.row(r, &self.found.places))
    }

    fn key(&self) -> Option<u64> {
        Some(self.key)
    }
}

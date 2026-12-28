//! The view of a table, whichever source its rows have, with the copy, the find and the place that the view keeps.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use egui::{Context, Ui};
use ui::code::Query;
use ui::table::{CellAt, Found, Grid, Selected, Unit as Picked};

use super::index::PAGE_BYTES;
use super::{PACE, ReadRows, Scanned, TableSource};
use crate::document::{Doc, Text};
use crate::focus::{Focused, Selection};
use crate::system::clipboard::{self, Content};
use crate::system::work::{self, Job, Outcome, Work};
use crate::system::{ClipboardResult, Clipping};
use crate::views::file::{dot, downcast};
use crate::views::{FileCtx, FileView, Place, PreviewCtx, PreviewState, Spot, Unit, View, Views};
use crate::window::{Effect, Shared, quantity, thousands};

/// The most matches that a search keeps, though it counts them all.
const MAX_MATCHES: usize = if cfg!(test) { 100 } else { 100_000 };
/// The pages whose rows' starts are cached.
const CACHED_STARTS: usize = 4;

/// The cells that a search has found so far.
#[derive(Clone, Debug, Default, PartialEq)]
struct Matches {
    cells: Vec<CellAt>,
    total: usize,
    /// The rows searched.
    rows: usize,
    /// The cells and the total before the last row searched.
    before: (usize, usize),
}

impl Matches {
    /// Drops the matches of the last row.
    fn reopened(mut self) -> Matches {
        (self.rows, self.total) = (self.rows.saturating_sub(1), self.before.1);
        self.cells.truncate(self.before.0);
        self
    }
}

/// A search of the rows for the query of the find bar.
struct Search {
    query: Query,
    /// The source's [`TableSource::added`] when the search started.
    added: usize,
    /// Whether the rows have grown or changed since the search started.
    behind: bool,
    work: Option<Work<Matches>>,
    matches: Matches,
    /// Whether the query is not a valid regular expression.
    wrong: bool,
}

/// Searches `rows` with `query` in the first `columns` columns.
fn run_search(
    read: ReadRows,
    (rows, columns): (usize, usize),
    query: &Query,
    mut matches: Matches,
    job: &Job<Matches>,
) -> Result<(), String> {
    let Some(pattern) = query.pattern() else { return Ok(()) };
    let mut sent = Instant::now();
    read(matches.rows..rows, &mut |row| {
        matches.before = (matches.cells.len(), matches.total);
        for (column, text) in row.cells.iter().enumerate().take(columns) {
            if query.spans(&pattern, text).next().is_some() {
                matches.total += 1;
                if matches.cells.len() < MAX_MATCHES {
                    matches.cells.push((row.at, column));
                }
            }
        }
        matches.rows = row.at + 1;
        if sent.elapsed() >= PACE {
            job.send(matches.clone());
            sent = Instant::now();
        }
        !job.cancelled()
    })?;
    job.send(matches);
    Ok(())
}

/// Writes `selected` as text that pastes into a spreadsheet.
///
/// Whole columns come under their `heads`, and one cell is copied as the file has it. Whole rows of a source that has a
/// line for each row are those lines.
fn copied(
    read: ReadRows,
    (selected, heads): (&Selected, &[String]),
    copy_size: usize,
) -> Result<String, String> {
    let Selected { rows, columns, unit } = selected;
    let one = rows.len() == 1 && columns.len() == 1 && *unit == Picked::Cells;
    let (mut out, mut full) = (String::new(), false);
    if *unit == Picked::Columns {
        let heads = columns.clone().map(|c| heads.get(c).map_or("", String::as_str));
        push_row(&mut out, heads);
    }
    read(rows.clone(), &mut |row| {
        let cells = columns.clone().map(|c| row.cells.get(c).map_or("", |cell| &**cell));
        match row.line.filter(|_| *unit == Picked::Rows) {
            Some(line) => {
                out.push_str(line);
                out.push('\n');
            }
            None if one => out.extend(cells),
            None => push_row(&mut out, cells),
        }
        full = out.len() > copy_size;
        !full
    })?;
    if full {
        return Err(format!("The selection is larger than {} MB", copy_size >> 20));
    }
    if !one && out.ends_with('\n') {
        out.pop();
    }
    Ok(out)
}

/// Adds a line of `cells` to `out`.
fn push_row<'a>(out: &mut String, cells: impl Iterator<Item = &'a str>) {
    for (n, cell) in cells.enumerate() {
        if n > 0 {
            out.push('\t');
        }
        match cell.contains(['\t', '\n', '\r']) || cell.starts_with('"') {
            true => out.extend(["\"", &cell.replace('"', "\"\""), "\""]),
            false => out.push_str(cell),
        }
    }
    out.push('\n');
}

/// Counts `selected` in its unit, such as "3 rows".
fn described(selected: &Selected) -> String {
    let (rows, columns) = (selected.rows.len(), selected.columns.len());
    match selected.unit {
        Picked::Rows => quantity(rows, "row"),
        Picked::Columns => quantity(columns, "column"),
        Picked::Cells => quantity(rows * columns, "cell"),
    }
}

/// The table view of a source.
pub struct TableView<S> {
    pub source: S,
    grid: Grid,
    /// The [`TableSource::added`] that the columns of the selection were numbered with.
    added: usize,
    search: Option<Search>,
    /// The copy read off the frame.
    copying: Option<Work<(String, String)>>,
    /// The window's [`Limits::copy_size`](crate::system::Limits::copy_size) as of its last frame.
    copy_size: usize,
    /// Whether the table scrolls to the end as rows are found, because the last row was in sight as the text grew.
    following: bool,
    /// The caret of the text that the selection of the table was last matched with.
    caret: usize,
    /// The first byte of each row of a few pages.
    starts: RefCell<HashMap<usize, Arc<Vec<usize>>>>,
}

impl<S: TableSource> TableView<S> {
    pub fn new(source: S) -> TableView<S> {
        TableView {
            added: source.added(),
            source,
            grid: Grid::default(),
            search: None,
            copying: None,
            copy_size: 0,
            following: false,
            caret: 0,
            starts: RefCell::default(),
        }
    }

    /// Locates the cursor, or else the first cell of the row at the top.
    pub(crate) fn cell(&self) -> CellAt {
        self.grid.cursor().unwrap_or((self.top_row(), 0))
    }

    /// Finds the row at the top of the table as last drawn.
    pub(crate) fn top_row(&self) -> usize {
        // The place of a row far down is rounded, and may fall just short of the row.
        self.grid.scrolled().0.round() as usize
    }

    /// Selects the cell `at`, scrolls to it and takes the keys.
    ///
    /// A cell out of sight lands under the first few rows, so that the rows that follow it show too.
    pub(crate) fn go_to(&mut self, at: CellAt) {
        const OVER: usize = 2;
        let (top, _, fit) = self.grid.scrolled();
        if !(top..top + fit - 1.0).contains(&(at.0 as f32)) {
            self.grid.scroll_to(at.0.saturating_sub(OVER) as f32);
        }
        self.grid.select(at);
        self.grid.focus();
    }

    /// Draws the table so that it fills its pane.
    fn draw(&mut self, ui: &mut Ui, shared: &mut Shared, page_keys: bool) {
        self.copy_size = shared.limits.copy_size;
        let (mut texts, outcome) = work::poll(&mut self.copying);
        match (texts.pop(), outcome) {
            (Some((text, note)), _) => shared.copy(ui.ctx(), Content::Text(text), note),
            (None, Some(Outcome::Failed(why))) => {
                shared.toasts.push(clipboard::copied(Err(why)));
            }
            _ => {}
        }
        let added = self.source.added();
        if added != self.added {
            self.grid.shift_columns(added as isize - self.added as isize);
            self.added = added;
        }
        if let Some(search) = &mut self.search
            && let Some(matches) = work::poll(&mut search.work).0.pop()
        {
            search.matches = matches;
        }
        let more = self.source.more() == Some(true);
        let found = self.search.as_ref().map(|search| Found {
            cells: &search.matches.cells,
            total: search.matches.total,
            searching: !search.wrong && (search.work.is_some() || search.behind || more),
            wrong: search.wrong,
        });
        let heads: Vec<String> = self.source.heads().to_vec();
        let heads: Vec<&str> = heads.iter().map(String::as_str).collect();
        let heads = ui::table::Heads::flat(&heads);
        let page = ui.available_rect_before_wrap();
        self.grid.mapped = !self.source.bands().is_empty();
        ui::table::show(ui, &heads, &mut self.source, &mut self.grid, found, page_keys);
        if self.grid.mapped {
            let card = |band| self.source.band_card(band);
            ui::table::codemap(ui, page, self.source.bands(), &mut self.grid, card);
        }
        self.seek(ui.ctx());
    }

    /// Starts the search for the find's query where the query or the rows changed, and drops it once the find closes.
    fn seek(&mut self, ctx: &Context) {
        let query = &self.grid.find.query;
        if !self.grid.find.open || query.text.is_empty() {
            self.search = None;
            return;
        }
        let added = self.source.added();
        let before = self.search.take_if(|s| s.query != *query || s.added != added);
        let fresh = before.is_some() || self.search.is_none();
        let search = self.search.get_or_insert_with(|| Search {
            query: query.clone(),
            added,
            behind: false,
            work: None,
            matches: Matches::default(),
            wrong: query.pattern().is_none(),
        });
        if search.wrong || !(fresh || search.behind && search.work.is_none()) {
            return;
        }
        search.behind = false;
        let (read, query) = (self.source.reader(), query.clone());
        let matches = std::mem::take(&mut search.matches).reopened();
        // The matches found stay in sight until the search sends more.
        search.matches = matches.clone();
        let size = (self.source.len(), self.grid.size().1);
        let body = move |job: &Job<Matches>| run_search(read, size, &query, matches, job);
        search.work = Some(Work::start(ctx, None, body));
    }

    /// Starts to copy the selection off the frame, and the frame after the copy ends puts the text on the clipboard.
    fn start_copy(&mut self, ctx: &Context) {
        let Some(selected) = self.grid.selected() else { return };
        let (read, heads) = (self.source.reader(), self.source.heads().to_vec());
        let copy_size = self.copy_size;
        self.copying = Some(Work::start(ctx, None, move |job| {
            job.send((copied(read, (&selected, &heads), copy_size)?, described(&selected)));
            Ok(())
        }));
    }
}

impl<S: TableSource> View for TableView<S> {
    fn status(&mut self, ui: &mut Ui) {
        let Some(more) = self.source.more() else { return };
        let rows = quantity(self.source.len(), "row");
        dot(ui);
        ui::hint(ui, &format!("{rows}{}", if more { " so far…" } else { "" }));
        self.source.status(ui);
    }

    /// Counts the table's rows as places.
    fn places(&self) -> Option<(Unit, u64, u64)> {
        self.source.more().map(|_| (Unit::Row, 0, self.source.len() as u64))
    }

    fn go(&mut self, place: Place) {
        self.grid.select_row(place.at as usize);
        self.grid.scroll_to(place.at as f32);
    }

    fn copies(&self) -> bool {
        self.grid.selected().is_some()
    }

    fn copy_selection(&mut self, ctx: &Context) {
        self.start_copy(ctx);
    }
}

/// A table of a file.
impl<S: TableSource> FileView for TableView<S> {
    fn show(&mut self, ui: &mut Ui, ctx: FileCtx) -> Vec<Effect> {
        if ctx.focus.takes(ui.ctx(), ctx.id) {
            self.grid.focus();
        }
        self.draw(ui, ctx.shared, ctx.page_keys);
        Vec::new()
    }

    fn selection(&mut self) -> Option<Box<dyn Selection + '_>> {
        Some(Box::new(self))
    }

    /// Keeps the selection, the find and the widths of the columns before the file was read again.
    fn keep(&mut self, old: &dyn FileView) {
        if let Some(old) = downcast::<TableView<S>>(old) {
            self.grid = old.grid.clone();
        }
    }
}

/// The cells selected.
impl<S: TableSource> Selection for &mut TableView<S> {
    fn is_empty(&self) -> bool {
        self.grid.selected().is_none()
    }

    /// Describes one cell by the place, and any other selection by the first and last row or by the size.
    fn summary(&self) -> Option<String> {
        let selected = self.grid.selected()?;
        let Selected { rows, columns, unit } = &selected;
        let row = thousands(rows.start + 1);
        Some(match unit {
            Picked::Cells if rows.len() * columns.len() == 1 => {
                format!("Row {row}, Column {}", columns.start + 1)
            }
            Picked::Cells => format!("{} × {} selected", thousands(rows.len()), columns.len()),
            Picked::Rows if rows.len() == 1 => format!("Row {row}"),
            Picked::Rows => {
                format!("Rows {row}–{} ({})", thousands(rows.end), described(&selected))
            }
            Picked::Columns => format!("{} selected", described(&selected)),
        })
    }

    fn select_all(&mut self) {
        self.grid.select_all();
    }

    fn clear(&mut self) {
        self.grid.clear();
    }

    /// Copies the selection while the table or the page has the keys, and leaves the copy of the find's box to egui.
    fn copy(&mut self, clipping: &Clipping) -> Option<ClipboardResult> {
        let keys = match clipping.focused {
            Focused::Page => true,
            Focused::Widget => self.grid.has_focus(clipping.ctx),
            _ => false,
        };
        if !keys || self.is_empty() {
            return None;
        }
        self.start_copy(clipping.ctx);
        Some(ClipboardResult::Handled)
    }
}

impl<S: Scanned> TableView<S> {
    /// The byte that each row of page `page` starts at.
    fn starts(&self, page: usize) -> Arc<Vec<usize>> {
        let mut cache = self.starts.borrow_mut();
        if cache.len() >= CACHED_STARTS && !cache.contains_key(&page) {
            cache.clear();
        }
        let read = || {
            let (text, index) = self.source.found();
            let Range { start, end } = index.page(page);
            // No row of a page starts after so many bytes, though its last row may be much longer.
            let end = end.min(start + PAGE_BYTES);
            let end = text.char_to_byte(text.byte_to_char(end)).max(start);
            let part = String::from(text.byte_slice(start..end));
            Arc::new(self.source.starts(&part).into_iter().map(|at| start + at).collect())
        };
        Arc::clone(cache.entry(page).or_insert_with(read))
    }

    /// The byte that row `row` starts at.
    fn byte_of(&self, row: usize) -> usize {
        let index = self.source.found().1;
        if row >= index.rows {
            return index.scanned;
        }
        let page = index.page_of(row);
        let start = self.starts(page).get(row - index.pages[page].0).copied();
        start.unwrap_or(index.pages[page].1)
    }

    /// Finds the row that has `line` of the text.
    fn row_of(&self, line: usize) -> Option<usize> {
        let (text, index) = self.source.found();
        let byte = text.line_to_byte(line.min(text.len_lines()));
        let page = index.page_at(byte)?;
        let before = self.starts(page).partition_point(|&start| start <= byte);
        Some((index.pages[page].0 + before.saturating_sub(1)).min(index.rows.saturating_sub(1)))
    }

    /// Counts the lines of the text before row `row`.
    fn line_of(&self, row: usize) -> usize {
        self.source.found().0.byte_to_line(self.byte_of(row))
    }

    /// Finds the lines from the start of row `row` to the start of the next.
    fn lines_of(&self, row: usize) -> Range<f32> {
        let start = self.line_of(row);
        start as f32..self.line_of(row + 1).max(start + 1) as f32
    }

    /// Places `line` of the text among the rows.
    fn row_at(&self, line: f32) -> f32 {
        let Some(row) = self.row_of(line as usize) else { return 0.0 };
        let lines = self.lines_of(row);
        row as f32 + ((line - lines.start) / (lines.end - lines.start)).clamp(0.0, 1.0)
    }

    /// Places `row` and a part of the way through it among the lines of the text.
    fn line_at(&self, row: f32) -> f32 {
        if row <= 0.0 {
            return 0.0;
        }
        let lines = self.lines_of(row as usize);
        lines.start + row.fract() * (lines.end - lines.start)
    }

    /// Whether the scan has found the rows up to `line`.
    fn reached(&self, line: usize) -> bool {
        let (text, index) = self.source.found();
        let end = text.line_to_byte(line.saturating_add(1).min(text.len_lines()));
        self.source.more() == Some(false) || end <= index.scanned
    }

    /// Scrolls to where `views` wants the table and follows the code's caret.
    ///
    /// A place past the rows found so far waits for the scan to reach it, unless the person scrolls first.
    fn place(&mut self, ui: &Ui, updated: bool, doc: &mut Doc, views: &mut Views) {
        let turned = ui.rect_contains_pointer(ui.max_rect())
            && ui.input(|i| i.smooth_scroll_delta != egui::Vec2::ZERO);
        self.following &= !turned;
        let aim = views.scroll.target.take();
        if self.following {
            self.grid.scroll_to(f32::MAX);
            // The scan of what was added sends its first rows after the text grows.
            self.following = !updated || self.source.more() == Some(true);
        } else if let Some(aim) = aim {
            let (_, last_top, fit) = self.grid.scrolled();
            match aim.spot {
                Spot::Line(line) if !self.reached(line as usize) => {
                    views.scroll.target = (!turned).then_some(aim);
                }
                _ => {
                    let place = |spot| {
                        Some(match spot {
                            Spot::Line(line) => self.row_at(line),
                            Spot::Part(part) => part * last_top,
                        })
                    };
                    // A table that was never drawn does not know its end yet.
                    let row = match fit > 0.0 {
                        true => aim.place(place, (0.0, last_top)),
                        false => place(aim.spot),
                    };
                    if let Some(row) = row {
                        self.grid.scroll_to(row);
                    }
                }
            }
        }
        let text = Text::new(doc, &mut views.text);
        let caret = text.selection().1;
        let line = text.text().char_to_line(caret);
        if caret != self.caret && self.reached(line) {
            self.caret = caret;
            let row = self.row_of(line);
            if let Some(row) = row.filter(|&row| self.grid.cursor().is_none_or(|at| at.0 != row)) {
                self.grid.select_row(row);
            }
        }
    }

    /// Notes in `views` the lines in sight, and moves the caret of the code to a cursor that left the row `before`.
    fn note(&mut self, before: Option<usize>, doc: &mut Doc, views: &mut Views) {
        // The place that a table still waits for is the one that its code goes back to.
        if views.scroll.target.is_some() {
            return;
        }
        let (top, last_top, fit) = self.grid.scrolled();
        let ends = ((top / fit).min(1.0), ((last_top - top) / fit).clamp(0.0, 1.0));
        let span = (Spot::Line(0.0), Spot::Line(self.line_at(last_top)));
        views.scroll.record(Spot::Line(self.line_at(top)), ends, span);
        let row = self.grid.cursor().map(|at| at.0).filter(|&row| row < self.source.len());
        if let Some(row) = row.filter(|_| row != before) {
            let mut text = Text::new(doc, &mut views.text);
            self.caret = text.text().byte_to_char(self.byte_of(row).min(text.text().len_bytes()));
            text.set_selection((self.caret, self.caret));
        }
    }
}

/// The table of a text shows as opening until its scan finds some rows.
impl<S: Scanned> PreviewState for TableView<S> {
    fn show(&mut self, ui: &mut Ui, ctx: PreviewCtx) -> Vec<Effect> {
        let updated = self.source.update();
        if updated {
            self.starts.get_mut().clear();
            self.search.iter_mut().for_each(|search| search.behind = true);
        }
        if self.source.more().is_none() {
            ui::loading(ui, "Opening…", ctx.shared.limits.refresh);
            return Vec::new();
        }
        let PreviewCtx { doc, views, shared, page_keys, focus, .. } = ctx;
        if focus {
            self.grid.focus();
        }
        self.place(ui, updated, doc, views);
        let before = self.grid.cursor().map(|at| at.0);
        self.draw(ui, shared, page_keys);
        self.note(before, doc, views);
        Vec::new()
    }

    /// Scans the text again, and keeps the selection, the find and the widths of the columns.
    fn stale(mut self: Box<Self>, doc: &Doc, ctx: &Context) -> Option<Box<dyn PreviewState>> {
        self.source.restart(doc.text().clone(), ctx);
        (self.search, self.following) = (None, false);
        self.starts.get_mut().clear();
        Some(self)
    }

    fn grown(mut self: Box<Self>, doc: &Doc, ctx: &Context) -> Option<Box<dyn PreviewState>> {
        self.following |= self.source.more() == Some(false) && self.grid.shows_end();
        self.source.grow(doc.text().clone(), ctx);
        self.starts.get_mut().clear();
        Some(self)
    }

    fn selection<'a>(&'a mut self, _: Text<'a>) -> Option<Box<dyn Selection + 'a>> {
        Some(Box::new(self))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::soon;
    use crate::views::table::{Csv, scan};

    #[test]
    fn the_search_of_a_table_that_goes_on_after_its_last_row_finds_what_a_whole_search_finds() {
        let ctx = egui::Context::default();
        let query = ui::code::Query { text: "x".into(), ..Default::default() };
        let matches = |text: &str, from: Matches| {
            let text = ropey::Rope::from(text);
            let found = scan(&text, 64, Default::default(), None);
            let (rows, csv) = (found.len(), Csv::new(text, found, &ctx));
            let (read, query) = (csv.reader(), query.clone());
            let mut work = work::Work::start(&ctx, None, move |job| {
                run_search(read, (rows, 2), &query, from, job)
            });
            let mut last = None;
            soon(|| {
                last = work.take().pop().or(last.take());
                work.outcome().is_some()
            });
            last.unwrap()
        };
        let text: String =
            (0..400).map(|n| format!("x{n},{}\n", if n % 3 == 0 { "x" } else { "" })).collect();
        let whole = matches(&format!("a,b\n{text}"), Default::default());
        assert_eq!((whole.total, whole.cells.len()), (534, MAX_MATCHES));
        for end in [5, 40, 300, text.len() - 3] {
            let part = matches(&format!("a,b\n{}", &text[..end]), Default::default());
            assert_eq!(matches(&format!("a,b\n{text}"), part.reopened()), whole, "from byte {end}");
        }
    }
}

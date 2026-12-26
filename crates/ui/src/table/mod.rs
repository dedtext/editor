//! A read-only table of figures.
//!
//! A table that fills a pane keeps a [`Grid`] for the selection, the find and the widths that a drag gave columns.
//!
//! A gutter on the left numbers the rows from 1, or names them where the table does, and stays in sight as the table
//! scrolls across.
//! Every column is as wide as its content, with names to the left and figures to the right. Where the columns are wider
//! than the pane together, the widest columns of names are narrowed to fit it, down to a least width.
//! A cell says what it contains, never its look.
//!
//! A [`rich`] table among prose is the exception.

mod codemap;
mod editable;
mod grid;
mod sample;

use egui::text::LayoutJob;
use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Galley, Id, Painter,
    Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2,
};
use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::theme::{BODY, GUTTER, HINT, TRACKING};

pub use editable::{
    Editable, Row, answer, editable, filter, link, muted_link, problem, swatch, typed,
    typed_with_hint, value,
};

pub use codemap::{Band, BandCard, codemap};
pub use grid::{CellAt, Found, Grid, Selected, Unit};
pub(crate) use sample::rows as sample_rows;
pub use sample::{Sample, cell, grouped, sample};

/// The number of a table's leading rows that its columns are measured on.
const MEASURED: usize = 256;

/// The most chars of a cell that are laid out.
const MAX_CHARS: usize = 1000;

/// The least width in rows' heights that a column of names is narrowed to.
const NARROWEST: f32 = 10.0;

/// The least width in rows' heights that a drag narrows a column to.
const DRAGGED: f32 = 1.5;

/// The points on either side of a column's edge that a drag takes the edge by.
const EDGE: f32 = 4.0;

/// Cuts `text` to the chars of a cell that a table ever draws, so that a source need not keep the rest.
pub fn cut(text: &str) -> &str {
    // A text of so few bytes has no more chars.
    if text.len() <= MAX_CHARS {
        return text;
    }
    text.char_indices().nth(MAX_CHARS).map_or(text, |(end, _)| &text[..end])
}

/// Returns a number that no call returned before, for a [`Rows::key`].
pub fn fresh_key() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// One cell of a table.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell<'a> {
    Label(Cow<'a, str>),
    Figure(Cow<'a, str>),
    /// A word that stands for a number, such as `nan`, set as a figure in the color of constants.
    Constant(Cow<'a, str>),
    Empty,
}

/// The rows of a table.
///
/// A table read in parts gives a row that it has not read as no cells, which draws as a blank row.
pub trait Rows {
    fn len(&self) -> usize;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Readies the rows `visible` that the table draws next.
    fn prepare(&mut self, visible: Range<usize>) {
        _ = visible;
    }

    /// Lists the cells of row `r`.
    fn row(&self, r: usize) -> impl Iterator<Item = Cell<'_>>;

    /// Names row `r` in the gutter, such as by a data frame's index, or none where the gutter numbers it from 1.
    fn label(&self, r: usize) -> Option<Cow<'_, str>> {
        _ = r;
        None
    }

    /// A name as wide as that of any row.
    ///
    /// A table whose later rows have wider names than its leading rows has one.
    fn widest_label(&self) -> Option<Cow<'_, str>> {
        None
    }

    /// Identifies the headings with the leading rows and their names.
    ///
    /// The columns are measured again only where the key changes, and on every frame where it is none.
    fn key(&self) -> Option<u64> {
        None
    }
}

impl Rows for [Vec<Cell<'_>>] {
    fn len(&self) -> usize {
        <[_]>::len(self)
    }

    fn row(&self, r: usize) -> impl Iterator<Item = Cell<'_>> {
        self[r].iter().map(Cell::borrowed)
    }
}

/// The headings of a table's columns, in one row or in levels.
///
/// A column's heading is its path of levels, outermost first and its own name last. Neighboring columns whose paths
/// start the same share one heading over them, as the grouped columns of a data frame do.
pub struct Heads<'a> {
    columns: Vec<Vec<&'a str>>,
}

impl<'a> Heads<'a> {
    /// Headings of one level.
    pub fn flat(names: &[&'a str]) -> Heads<'a> {
        Heads { columns: names.iter().map(|name| vec![*name]).collect() }
    }

    /// Headings in levels, each column's path outermost first.
    pub fn levels(columns: Vec<Vec<&'a str>>) -> Heads<'a> {
        Heads { columns }
    }

    /// Counts the rows that the headings take.
    fn depth(&self) -> usize {
        self.columns.iter().map(Vec::len).max().unwrap_or(1).max(1)
    }

    /// Looks up column `c`'s heading at level `l`.
    fn at(&self, c: usize, l: usize) -> &'a str {
        let Some(path) = self.columns.get(c) else { return "" };
        let skip = self.depth() - path.len();
        if l < skip { "" } else { path[l - skip] }
    }

    /// Groups the columns into runs that share each upper level's heading.
    fn groups(&self, columns: usize) -> Vec<(usize, usize, usize, &'a str)> {
        let mut found = Vec::new();
        for l in 0..self.depth() - 1 {
            let mut start = 0;
            while start < columns {
                let same = |c: usize| (0..=l).all(|k| self.at(c, k) == self.at(start, k));
                let end = (start + 1..columns).find(|&c| !same(c)).unwrap_or(columns);
                if !self.at(start, l).is_empty() {
                    found.push((l, start, end, self.at(start, l)));
                }
                start = end;
            }
        }
        found
    }
}

impl Cell<'_> {
    /// The cell with its text borrowed from this one.
    pub fn borrowed(&self) -> Cell<'_> {
        match self {
            Cell::Label(s) => Cell::Label(Cow::Borrowed(s)),
            Cell::Figure(s) => Cell::Figure(Cow::Borrowed(s)),
            Cell::Constant(s) => Cell::Constant(Cow::Borrowed(s)),
            Cell::Empty => Cell::Empty,
        }
    }

    fn align(&self) -> Option<Align> {
        match self {
            Cell::Label(_) => Some(Align::LEFT),
            Cell::Figure(_) | Cell::Constant(_) => Some(Align::RIGHT),
            Cell::Empty => None,
        }
    }

    fn text(&self) -> Option<&str> {
        match self {
            Cell::Label(s) | Cell::Figure(s) | Cell::Constant(s) => Some(s),
            Cell::Empty => None,
        }
    }
}

/// Draws a table in the rest of its pane under headings that stay visible.
///
/// `grid` keeps the selection, the find and the place. `found` has the matches of the find's query, none while the
/// query is empty. The table takes the keys while it has the focus, and where `page_keys` says that no other part of
/// the window has them.
pub fn show(
    ui: &mut Ui,
    heads: &Heads,
    rows: &mut (impl Rows + ?Sized),
    grid: &mut Grid,
    found: Option<Found>,
    page_keys: bool,
) -> Response {
    let t = crate::theme(ui);
    let over = ui.available_rect_before_wrap();
    grid.fit = (over.height() / t.row - heads.depth() as f32).max(1.0);
    grid.last_top = (rows.len() as f32 - grid.fit).max(0.0);
    if let Some(found) = found {
        grid.land(found);
    }
    let id = ui.scope_id().with("table-columns");
    // The bar comes first, so that a step to a match scrolls on this frame.
    if grid.find.open {
        grid.bar(ui, id, over, found);
    }
    let mut scroll = egui::ScrollArea::both().id_salt("table-pane").auto_shrink(false);
    // A scroll area keeps its offset within the size of its content on its last frame, so a first frame cannot scroll.
    if !grid.drawn && grid.target.is_some() {
        ui.ctx().request_repaint();
    } else if let Some(row) = grid.target.take() {
        scroll = scroll.vertical_scroll_offset(t.row * row.clamp(0.0, grid.last_top));
    }
    let full = Some((&mut *grid, found, page_keys));
    let output = scroll.show(ui, |ui| drawn(ui, id, heads, rows, full));
    grid.top = output.state.clamped_offset().y / t.row;
    grid.drawn = true;
    output.inner
}

/// Draws a table at the height of its rows among other content.
///
/// The table scrolls across where wider than its pane. `id` tells apart the tables of one pane.
pub fn inline(ui: &mut Ui, id: Id, heads: &Heads, rows: &mut (impl Rows + ?Sized)) -> Response {
    let columns = id.with("table-columns");
    sideways(ui, id.with("table-inline"), None, |ui, _| drawn(ui, columns, heads, rows, None)).0
}

/// The columns of a table as measured on the headings and the leading rows.
struct Columns {
    aligns: Vec<Align>,
    widths: Vec<f32>,
    /// The width of the widest name of a leading row.
    names: f32,
}

impl Columns {
    /// Measures `rows` under `heads`, or reuses the columns cached in `id` where they were measured under the same key.
    fn cached(ui: &Ui, id: Id, heads: &Heads, rows: &(impl Rows + ?Sized)) -> Arc<Columns> {
        let Some(key) = rows.key() else { return Arc::new(Columns::measured(ui, heads, rows)) };
        // The widths are rounded to the pixels of the screen, so another scale has others.
        let key = (key, ui.ctx().pixels_per_point().to_bits());
        let cache = ui.data(|d| d.get_temp::<((u64, u32), Arc<Columns>)>(id));
        if let Some((_, columns)) = cache.filter(|(measured, _)| *measured == key) {
            return columns;
        }
        let columns = Arc::new(Columns::measured(ui, heads, rows));
        crate::window_memory::store(ui.ctx(), id, (key, Arc::clone(&columns)));
        columns
    }

    fn measured(ui: &Ui, heads: &Heads, rows: &(impl Rows + ?Sized)) -> Columns {
        let t = crate::theme(ui);
        let pad = padding(ui);
        let sample: Vec<Vec<Cell>> =
            (0..rows.len().min(MEASURED)).map(|r| rows.row(r).collect()).collect();
        let count = heads.columns.len().max(sample.iter().map(Vec::len).max().unwrap_or(0));
        let aligns = aligns(&sample, count);
        let bottom = heads.depth() - 1;
        let mut widths: Vec<f32> =
            (0..count).map(|c| head(ui, heads.at(c, bottom)).size().x).collect();
        for row in &sample {
            for (c, cell) in row.iter().enumerate() {
                let width = cell.text().map_or(0.0, |text| layout(ui, cell, text).size().x);
                widths[c] = widths[c].max(width);
            }
        }
        for (c, width) in widths.iter_mut().enumerate() {
            *width = (*width + 2.0 * pad + lead(&aligns, c, t.gap)).ceil();
        }
        // A group's heading wider than its columns widens the last of them.
        for (_, start, end, text) in heads.groups(count) {
            let width = head(ui, text).size().x + 2.0 * pad + lead(&aligns, start, t.gap);
            let short = width - widths[start..end].iter().sum::<f32>();
            if short > 0.0 {
                widths[end - 1] += short.ceil();
            }
        }
        let names = (0..rows.len().min(MEASURED))
            .filter_map(|r| rows.label(r))
            .chain(rows.widest_label())
            .map(|name| name_width(ui, name.into_owned()))
            .fold(0.0, f32::max);
        Columns { aligns, widths, names }
    }

    /// Fits the columns to `room` where they are wider.
    ///
    /// No column becomes narrower than `min_width`, so a table of many columns may still be wider than `room`.
    /// A column keeps the width that `chosen` has for the column.
    fn fitted(&self, room: f32, min_width: f32, chosen: &[Option<f32>]) -> Vec<f32> {
        let chosen = |c: usize| chosen.get(c).copied().flatten();
        let mut widths: Vec<f32> =
            self.widths.iter().enumerate().map(|(c, &width)| chosen(c).unwrap_or(width)).collect();
        let is_name = |c: usize| self.aligns[c] == Align::LEFT && chosen(c).is_none();
        narrow(&mut widths, is_name, room, min_width);
        widths
    }
}

/// Picks how each of `count` columns sets its cells by its first cell that is not empty.
///
/// A column without such a cell is set to the right, as a column of figures is.
fn aligns(rows: &[Vec<Cell>], count: usize) -> Vec<Align> {
    let align = |c| rows.iter().find_map(|r| r.get(c).and_then(Cell::align));
    (0..count).map(|c| align(c).unwrap_or(Align::RIGHT)).collect()
}

/// Narrows the widest of the columns `is_name` in `widths` so that all fit `room`, down to `min_width`.
///
/// The other columns keep their widths, so the columns may still be wider than `room`.
pub(crate) fn narrow(
    widths: &mut [f32],
    is_name: impl Fn(usize) -> bool,
    room: f32,
    min_width: f32,
) {
    let (mut names, mut figures) = (Vec::new(), 0.0);
    for (c, &width) in widths.iter().enumerate() {
        if is_name(c) { names.push(width) } else { figures += width }
    }
    let widest = cap(&names, room - figures);
    if let Some(widest) = widest.map(|width| width.floor().max(min_width)) {
        let names = widths.iter_mut().enumerate().filter(|(c, _)| is_name(*c));
        names.for_each(|(_, width)| *width = width.min(widest));
    }
}

/// Puts `text` on one line and cuts it to the chars that a cell draws.
fn flat(text: &str) -> String {
    cut(text).replace(['\n', '\r', '\t'], " ")
}

/// The space at either side of the text of a cell.
fn padding(ui: &Ui) -> f32 {
    (crate::theme(ui).gap * 0.6).round()
}

/// The space before column `c`.
fn lead(aligns: &[Align], c: usize, gap: f32) -> f32 {
    let after = c > 0 && (aligns[c - 1], aligns[c]) == (Align::RIGHT, Align::LEFT);
    if after { gap } else { 0.0 }
}

/// Lays out a column's heading.
fn head(ui: &Ui, text: &str) -> Arc<Galley> {
    let mut job = crate::text::eyebrow_job(ui, cut(text));
    job.sections.iter_mut().for_each(|s| s.format.extra_letter_spacing = TRACKING * 0.5);
    ui.painter().layout_job(job)
}

/// Measures the name or the number of a row in the gutter.
fn name_width(ui: &Ui, text: String) -> f32 {
    let font = FontId::monospace(GUTTER);
    ui.painter().layout_no_wrap(text, font, crate::theme(ui).muted).size().x
}

/// Draws the table at the cursor of `ui`.
///
/// The headings and stripes of such a table run on to the right of the view. The columns are kept in `id` as measured.
/// Only the cells in sight are laid out, so that a frame costs the same for any count of rows and columns.
fn drawn(
    ui: &mut Ui,
    id: Id,
    heads: &Heads,
    rows: &mut (impl Rows + ?Sized),
    full: Option<(&mut Grid, Option<Found>, bool)>,
) -> Response {
    let (mut grid, found, page_keys) = match full {
        Some((grid, found, page_keys)) => (Some(grid), found, page_keys),
        None => (None, None, false),
    };
    let fill = grid.is_some();
    let t = crate::theme(ui);
    let measured = Columns::cached(ui, id, heads, &*rows);
    let (align, columns) = (&measured.aligns, measured.aligns.len());
    let depth = heads.depth();
    let pad = padding(ui);
    let number = FontId::monospace(GUTTER);
    let digits = "0".repeat(rows.len().max(1).to_string().len());
    let gutter = (name_width(ui, digits).max(measured.names) + 2.0 * pad).ceil();
    let chosen = grid.as_ref().map_or_else(Vec::new, |grid| grid.chosen_widths(heads, columns));
    let inset = grid.as_ref().map_or(0.0, |grid| grid.inset(&t));
    let room = ui.available_width() - gutter - inset;
    let widths = measured.fitted(room, t.row * NARROWEST, &chosen);
    let lead = |c: usize| lead(align, c, t.gap);
    let width: f32 = gutter + widths.iter().sum::<f32>() + inset;
    let height = t.row * (rows.len() + depth) as f32;
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let whole = ui.clip_rect();
    let filled = if fill { rect.with_max_x(rect.right().max(whole.right())) } else { rect };
    if fill {
        // The room under the last row and past the last column takes a press too, which focuses the table.
        response = ui.interact(filled.union(whole), id.with("cells"), Sense::click_and_drag());
    }
    let painter = ui.painter_at(filled.expand(1.0));
    let lefts: Vec<f32> = (widths.iter())
        .scan(rect.left() + gutter, |x, w| Some(std::mem::replace(x, *x + w)))
        .collect();
    let cell_rect = |r: usize, c: usize| {
        Rect::from_min_size(
            pos2(lefts[c] + lead(c), rect.top() + t.row * r as f32),
            Vec2::new(widths[c] - lead(c), t.row),
        )
    };
    let place = |r: Rect, galley: &Galley, align: Align| -> Pos2 {
        let x = across(r.left() + pad, r.width() - 2.0 * pad, galley, align);
        pos2(x, r.center().y - galley.size().y * 0.5)
    };
    // The gutter stays at the left of the view, and the cells scrolled under it are cut at its edge.
    let numbers = Rect::from_min_size(
        pos2(rect.left().max(whole.left()), rect.top()),
        Vec2::new(gutter, height),
    );
    let clip = whole.with_min_x(numbers.right());
    ui.set_clip_rect(clip);
    let header = rect.top().max(clip.top());
    // The columns in sight.
    let seen = lefts.partition_point(|&left| left <= clip.left()).saturating_sub(1)
        ..lefts.partition_point(|&left| left < clip.right());
    // The row of the table at `y`, counting the rows of the headings.
    let row_at = |y: f32| ((y - rect.top()) / t.row).max(0.0) as usize;
    let first = row_at(clip.top()).saturating_sub(depth).min(rows.len());
    let visible = first..(row_at(clip.bottom()) + 1).saturating_sub(depth).min(rows.len());
    if let Some(grid) = &mut grid {
        grid.size = (rows.len(), columns);
        grid.keys(ui, &response, page_keys, found);
        // A place past an edge of the table is its cell nearest to that edge, so that a drag may leave the table.
        grid.pointer(ui, &response, |at| {
            let (last_row, last) = (rows.len().checked_sub(1)?, columns.checked_sub(1)?);
            let row = (((at.y - rect.top()) / t.row).floor() - depth as f32).max(0.0) as usize;
            let column = lefts.partition_point(|&left| left <= at.x).saturating_sub(1);
            let unit = match () {
                () if at.y < header + t.row * depth as f32 => Unit::Columns,
                () if at.x < numbers.right() => Unit::Rows,
                () => Unit::Cells,
            };
            Some(((row.min(last_row), column.min(last)), unit))
        });
        if std::mem::take(&mut grid.reveal)
            && let Some((row, column)) = grid.cursor()
            && let Some(selected) = grid.selected()
        {
            let (row, column) = (row.min(rows.len() - 1), column.min(columns - 1));
            let mut cell = cell_rect(row + depth, column);
            // The headings and the gutter lie over the view's edges, so the cell is brought out from under them.
            cell.min -= Vec2::new(gutter + lead(column), t.row * depth as f32);
            if selected.unit == Unit::Rows {
                (cell.min.x, cell.max.x) = (whole.left(), whole.left());
            }
            if selected.unit == Unit::Columns {
                (cell.min.y, cell.max.y) = (whole.top(), whole.top());
            }
            // The codemap lies over the right edge.
            cell.max.x += inset;
            // A column wider than the view shows its start.
            cell.max.x = cell.max.x.min(cell.min.x + whole.width());
            ui.ctx().request_repaint();
            ui.scroll_to_rect_animation(cell, None, egui::style::ScrollAnimation::none());
        }
    }
    rows.prepare(visible.clone());
    let rows = &*rows;
    let selected = grid.as_ref().and_then(|grid| grid.selected());
    let cursor = grid.as_ref().filter(|grid| grid.has_focus(ui.ctx())).and_then(|g| g.cursor());
    let current = grid.as_ref().zip(found).and_then(|(grid, found)| grid.current(found));
    let matches = found.map_or(&[][..], |found| found.cells);
    for i in visible.clone() {
        let r = i + depth;
        let band = Rect::from_min_size(
            pos2(rect.left(), rect.top() + t.row * r as f32),
            Vec2::new(width, t.row),
        );
        if !band.intersects(clip) {
            continue;
        }
        if i % 2 == 1 {
            let stripe = band.with_max_x(filled.right());
            painter.rect_filled(stripe, CornerRadius::ZERO, t.stripe());
        }
        let full_cell = |c: usize| {
            let size = Vec2::new(widths[c], t.row);
            Rect::from_min_size(pos2(lefts[c], band.top()), size).intersect(clip)
        };
        if let Some(selected) = selected.as_ref().filter(|s| s.rows.contains(&i)) {
            let first = full_cell(selected.columns.start.max(seen.start).min(columns - 1));
            let last = full_cell((selected.columns.end - 1).min(seen.end.saturating_sub(1)));
            if selected.columns.start < seen.end && seen.start < selected.columns.end {
                painter.rect_filled(first.union(last), CornerRadius::ZERO, t.selected_code());
            }
        }
        let from = matches.partition_point(|&cell| cell < (i, seen.start));
        let mut current_column = None;
        for (k, &(_, c)) in
            matches[from..].iter().enumerate().take_while(|(_, cell)| **cell < (i, seen.end))
        {
            let is_current = current == Some(from + k);
            current_column = current_column.or(is_current.then_some(c));
            let color = if is_current { t.found_current } else { t.found() };
            painter.rect_filled(full_cell(c), CornerRadius::ZERO, color);
        }
        if let Some((_, c)) = cursor.filter(|&(row, c)| row == i && seen.contains(&c)) {
            let stroke = Stroke::new(1.0, t.accent);
            painter.rect_stroke(full_cell(c), CornerRadius::ZERO, stroke, StrokeKind::Inside);
        }
        for (c, cell) in rows.row(i).enumerate().take(seen.end).skip(seen.start) {
            let r = cell_rect(r, c);
            let hovered = ui.rect_contains_pointer(r);
            let id = response.id.with((i, c));
            let Some(text) = cell.text() else { continue };
            let galley = layout(ui, &cell, text);
            let color = match &cell {
                _ if current_column == Some(c) => t.found_current_text,
                Cell::Constant(_) => t.syntax.of(lex::Token::Keyword),
                _ => t.text,
            };
            let line = (place(r, &galley, align[c]), galley, color);
            match align[c] {
                // A cell is cut at its edge as a tree's row is cut at the edge of the pane.
                _ if !hovered => {
                    painter.with_clip_rect(r.intersect(clip)).galley(line.0, line.1, line.2)
                }
                // A label too long for its column runs on in place over the cells after it under the pointer.
                Align::LEFT => {
                    let row = r.with_max_x(rect.right());
                    crate::text::run_on(ui, id, true, line, (row, r.right()), t.surface);
                }
                // A figure too wide for its column runs back in place over the cells before it.
                _ => crate::text::run_back(ui, id, line, (r, r.left()), t.surface),
            }
        }
    }
    ui.set_clip_rect(whole);
    let painter = ui.painter_at(filled.expand(1.0));
    painter.rect_filled(numbers.intersect(whole), CornerRadius::ZERO, t.surface);
    for i in visible.clone() {
        let middle = rect.top() + t.row * ((i + depth) as f32 + 0.5);
        let at = pos2(numbers.right() - pad, middle);
        let name = rows.label(i).map_or_else(|| (i + 1).to_string(), Cow::into_owned);
        let picked = selected.as_ref().is_some_and(|s| s.rows.contains(&i));
        let color = if picked { t.text } else { t.muted };
        painter.text(at, Align2::RIGHT_CENTER, name, number.clone(), color);
    }
    let band = Rect::from_min_size(
        pos2(rect.left(), header),
        Vec2::new(filled.width(), t.row * depth as f32),
    );
    painter.rect_filled(band, CornerRadius::ZERO, t.surface);
    let heads_painter = painter.with_clip_rect(painter.clip_rect().with_min_x(numbers.right()));
    let lowered =
        |r: Rect, l: usize| r.translate(Vec2::new(0.0, header - rect.top() + t.row * l as f32));
    for c in seen.clone() {
        let galley = head(ui, heads.at(c, depth - 1));
        let r = lowered(cell_rect(0, c), depth - 1);
        // A heading is cut at the edge of its column as a cell is, and starts at its left where it is cut.
        let cut = galley.size().x > r.width() - 2.0 * pad;
        let align = if cut { Align::LEFT } else { align[c] };
        let within = heads_painter.with_clip_rect(heads_painter.clip_rect().intersect(r));
        within.galley(place(r, &galley, align), galley, t.muted);
    }
    // A group's heading sits at the left of its columns, over a hairline that spans them.
    for (l, start, end, text) in heads.groups(columns) {
        if end <= seen.start || seen.end <= start {
            continue;
        }
        let r = lowered(cell_rect(0, start), l);
        let galley = head(ui, text);
        heads_painter.galley(place(r, &galley, Align::LEFT), galley, t.muted);
        let span = (r.left() + pad)..=(lefts[end - 1] + widths[end - 1] - pad);
        hairline(&heads_painter, span, r.bottom(), t.line.gamma_multiply(0.6));
    }
    painter.vline(
        numbers.right() - 0.5,
        rect.top().max(whole.top())..=rect.bottom(),
        Stroke::new(1.0, t.line),
    );
    hairline(&painter, filled.x_range(), header + t.row * depth as f32, t.line);
    if let Some(grid) = grid {
        for c in seen {
            let edge = lefts[c] + widths[c];
            if edge < numbers.right() || edge > whole.right() + EDGE {
                continue;
            }
            let at = Rect::from_x_y_ranges(edge - EDGE..=edge + EDGE, band.y_range());
            let handle = ui.interact(at, id.with(("edge", c)), Sense::click_and_drag());
            if handle.hovered() || handle.dragged() {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                painter.vline(edge - 0.5, band.y_range(), Stroke::new(1.0, t.accent));
            }
            // A double click fits the column to its content, or to the view where the content is wider.
            if handle.double_clicked() {
                let room = whole.width() - gutter;
                grid.give(heads, &widths, c, measured.widths[c].min(room));
            } else if let Some(at) = handle.interact_pointer_pos().filter(|_| handle.dragged()) {
                grid.give(heads, &widths, c, (at.x - lefts[c]).max(t.row * DRAGGED).round());
            }
        }
    }
    response
}

/// Lays out `text` on one line in the face of `cell`, a label proportional and a figure monospaced.
fn layout(ui: &Ui, cell: &Cell, text: &str) -> Arc<Galley> {
    let family = if matches!(cell, Cell::Label(_)) {
        FontFamily::Proportional
    } else {
        FontFamily::Monospace
    };
    // The painter gives the text its color.
    ui.painter().layout_no_wrap(flat(text), FontId::new(HINT, family), Color32::PLACEHOLDER)
}

/// Places the left of `galley` across `room` from `left` as `align` sets it.
fn across(left: f32, room: f32, galley: &Galley, align: Align) -> f32 {
    left + (room - galley.size().x) * align.to_factor()
}

/// Paints a hairline across `x` that lies inside the edge at `bottom`.
fn hairline(painter: &Painter, x: impl Into<egui::Rangef>, bottom: f32, color: Color32) {
    painter.hline(x, bottom - 0.5, Stroke::new(1.0, color));
}

/// Shows what `add` draws and scrolls sideways where that is wider.
///
/// The edges fade `fade` deep fully into the ground where `fade` is given, and in egui's own half fade otherwise.
/// The scrolled part is as tall as what `add` draws, since the view of a scroll area as tall as its room is endless.
fn sideways<R>(
    ui: &mut Ui,
    id: Id,
    fade: Option<f32>,
    add: impl FnOnce(&mut Ui, f32) -> R,
) -> (Response, R) {
    let width = ui.available_width();
    let room = Rect::from_min_size(ui.cursor().min, vec2(width, f32::INFINITY));
    let mut inside = ui.new_child(UiBuilder::new().max_rect(room));
    if let Some(size) = fade {
        inside.spacing_mut().scroll.fade = egui::style::ScrollFadeStyle { strength: 1.0, size };
    }
    let scroll = egui::ScrollArea::horizontal().id_salt(id).auto_shrink([true, true]);
    let output = scroll.show(&mut inside, |ui| add(ui, width));
    let size = vec2(output.content_size.x.min(width), output.content_size.y);
    (ui.allocate_exact_size(size, Sense::hover()).1, output.inner)
}

/// A cell of a [`Rich`] table.
pub(crate) struct RichCell {
    pub text: LayoutJob,
    /// The chars of its text that each link covers and the link's target.
    pub links: Vec<(Range<usize>, String)>,
    /// The chars of its text that each span of code covers.
    pub codes: Vec<Range<usize>>,
}

/// A table among prose, such as a Markdown document's.
///
/// Each column is as wide as its widest cell, until the table is wider than its pane. Then the widest columns are
/// narrowed to an even width and their cells wrap.
pub(crate) struct Rich {
    /// The alignment of each column's cells.
    aligns: Vec<Align>,
    rows: Vec<Vec<RichCell>>,
    /// The space around the text of each cell.
    pad: f32,
    row: f32,
    drop: f32,
}

impl Rich {
    /// Builds a table of `rows`.
    pub fn new(ui: &Ui, aligns: Vec<Align>, rows: Vec<Vec<RichCell>>) -> Rich {
        let code = |family: &FontFamily| {
            *family == FontFamily::Monospace || *family == crate::theme::mono_semibold()
        };
        let formats = rows.iter().flatten().flat_map(|cell| &cell.text.sections);
        let prose = formats.map(|s| &s.format).find(|format| !code(&format.font_id.family));
        let em = prose.map_or(BODY, |format| format.font_id.size);
        let natural = ui.fonts_mut(|f| f.row_height(&FontId::proportional(em)));
        let row = prose.and_then(|format| format.line_height).unwrap_or(natural);
        let drop = ((row - natural) * 0.5).max(0.0).round();
        Rich { aligns, rows, pad: (0.5 * em).round(), row, drop }
    }

    /// Estimates the size of the table at `width` without a layout.
    pub fn estimate(&self, width: f32) -> Vec2 {
        vec2(width, self.rows.len() as f32 * (self.row + 2.0 * self.pad))
    }

    /// Draws its rows from the cursor of `ui`.
    fn drawn(&self, ui: &mut Ui, width: f32) -> Option<String> {
        let t = crate::theme(ui);
        let pad = self.pad;
        let layout = |mut job: LayoutJob, width: f32| {
            job.wrap.max_width = width;
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let columns = self.aligns.len().max(self.rows.iter().map(Vec::len).max().unwrap_or(0));
        let mut widths = vec![0.0f32; columns];
        for row in &self.rows {
            for (c, cell) in row.iter().enumerate() {
                let size = layout(cell.text.clone(), f32::INFINITY).size().x;
                widths[c] = widths[c].max(size.ceil());
            }
        }
        let available = width - 2.0 * pad * columns as f32;
        narrow(&mut widths, |_| true, available, (self.row * 3.0).round());
        let align = |c: usize| self.aligns.get(c).copied().unwrap_or(Align::LEFT);
        // Each row of a wrapped cell is aligned as its column is, not only the cell as a whole.
        let rows: Vec<Vec<_>> = (self.rows.iter())
            .map(|row| {
                let cells = row.iter().zip(&widths).enumerate();
                let cells = cells.map(|(c, (cell, &width))| {
                    let mut job = cell.text.clone();
                    job.halign = align(c);
                    layout(job, width)
                });
                cells.collect()
            })
            .collect();
        let heights: Vec<f32> = (rows.iter())
            .map(|row| row.iter().map(|g| g.size().y).fold(self.row, f32::max) + 2.0 * pad)
            .collect();
        let inner = widths.iter().map(|w| w + 2.0 * pad).sum::<f32>();
        let size = vec2(inner, heights.iter().sum());
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let mut inside = ui.new_child(UiBuilder::new().max_rect(rect));
        let (left, mut top, mut clicked) = (rect.left(), rect.top(), None);
        for (r, (row, height)) in rows.into_iter().zip(&heights).enumerate() {
            let mut x = left;
            for (c, galley) in row.into_iter().enumerate() {
                let at = pos2(across(x + pad, widths[c], &galley, align(c)), top + pad + self.drop);
                let cell = &self.rows[r][c];
                let link =
                    crate::code::spans(ui, &mut inside, galley, at, &cell.codes, &cell.links);
                clicked = clicked.or(link);
                x += widths[c] + 2.0 * pad;
            }
            top += height;
            // A hairline under each row but the last.
            if r + 1 < heights.len() {
                hairline(inside.painter(), left..=left + inner, top, t.line);
            }
        }
        clicked
    }
}

/// Draws `table` at the cursor and gives the target of a clicked link.
///
/// A table that is still wider than its room once the columns wrap scrolls sideways by itself, keyed by `id`.
/// An edge that hides some of its columns fades fully into the ground.
pub(crate) fn rich(ui: &mut Ui, id: Id, table: &Rich) -> (Response, Option<String>) {
    sideways(ui, id, Some((table.row * 1.5).round()), |ui, width| table.drawn(ui, width))
}

/// Finds the width that the widest of `widths` narrow to so that all fit.
///
/// The narrower stay whole, and it is none where every width fits whole.
pub(crate) fn cap(widths: &[f32], room: f32) -> Option<f32> {
    let mut sorted = widths.to_vec();
    sorted.sort_by(f32::total_cmp);
    let mut rest = room;
    for (i, width) in sorted.iter().enumerate() {
        let share = rest / (sorted.len() - i) as f32;
        if *width > share {
            return Some(share);
        }
        rest -= width;
    }
    None
}

#[cfg(test)]
mod tests;

//! The rows that a pane shows.
//!
//! The hidden lines of a command's output take one row.
//!
//! Hiding changes only the view, so the scrollback keeps every line.

use std::collections::BTreeMap;
use std::ops::Range;

use super::screen::{Point, Screen};

/// The content of one row of the pane.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RowContent {
    Line(usize),
    /// The row of the hidden lines of the output of the command `id`.
    Fold {
        id: u64,
        lines: Range<usize>,
    },
}

/// The rows of a pane, from its top.
#[derive(Debug)]
pub(crate) struct Layout {
    pub(crate) rows: Vec<RowContent>,
}

/// Lists the lines of output that each command of `hidden` hides.
///
/// `hidden` gives the count of lines that show at the end of a command's output, since the result is there. A command
/// that runs, or whose output has scrolled out of the scrollback, does not hide any.
pub(crate) fn folds(screen: &Screen, hidden: &BTreeMap<u64, usize>) -> Vec<(u64, Range<usize>)> {
    if hidden.is_empty() || screen.alternate() {
        return Vec::new();
    }
    (screen.commands().iter().enumerate())
        .filter_map(|(at, command)| {
            let shown = hidden.get(&command.id)?;
            let lines = screen.output_lines(at)?;
            let end = lines.end.saturating_sub(*shown);
            (lines.start < end).then_some((command.id, lines.start..end))
        })
        .collect()
}

/// Moves the foot of a view that falls inside a fold to an edge of the fold.
///
/// A view that moves `up` takes the top edge.
pub(crate) fn snap(folds: &[(u64, Range<usize>)], bottom: usize, up: bool) -> usize {
    match folds.iter().find(|(_, lines)| lines.start < bottom && bottom < lines.end) {
        Some((_, lines)) if up => lines.start,
        Some((_, lines)) => lines.end,
        None => bottom,
    }
}

impl Layout {
    /// Lays out `count` rows that end before the line `bottom`.
    ///
    /// Where the rows above `bottom` do not fill the pane, the lines after `bottom` fill it.
    pub(crate) fn new(
        folds: &[(u64, Range<usize>)],
        bottom: usize,
        total: usize,
        count: usize,
    ) -> Layout {
        let fold = |line: usize| folds.iter().find(|(_, lines)| lines.contains(&line));
        // A foot inside a fold shows the whole fold.
        let bottom = snap(folds, bottom.min(total), false);
        let mut rows = Vec::with_capacity(count);
        let mut line = bottom;
        while rows.len() < count && line > 0 {
            match fold(line - 1) {
                Some((id, lines)) => {
                    rows.push(RowContent::Fold { id: *id, lines: lines.clone() });
                    line = lines.start;
                }
                None => {
                    rows.push(RowContent::Line(line - 1));
                    line -= 1;
                }
            }
        }
        rows.reverse();
        let mut line = bottom;
        while rows.len() < count && line < total {
            match fold(line) {
                Some((id, lines)) => {
                    rows.push(RowContent::Fold { id: *id, lines: lines.clone() });
                    line = lines.end;
                }
                None => {
                    rows.push(RowContent::Line(line));
                    line += 1;
                }
            }
        }
        Layout { rows }
    }

    /// The line on the top row, or the first line of the fold there.
    pub(crate) fn first(&self) -> usize {
        self.rows.first().map_or(0, |row| self.line_near(row))
    }

    /// The line after the one on the last row.
    pub(crate) fn end(&self) -> usize {
        match self.rows.last() {
            Some(RowContent::Line(line)) => line + 1,
            Some(RowContent::Fold { lines, .. }) => lines.end,
            None => 0,
        }
    }

    /// The row that shows `line`, or the row that hides it.
    pub(crate) fn row_of(&self, line: usize) -> Option<usize> {
        self.rows.iter().position(|row| match row {
            RowContent::Line(at) => *at == line,
            RowContent::Fold { lines, .. } => lines.contains(&line),
        })
    }

    /// Finds the row that shows `line` itself. A hidden line does not have one.
    pub(crate) fn row_showing(&self, line: usize) -> Option<usize> {
        self.rows.iter().position(|row| *row == RowContent::Line(line))
    }

    /// Finds the line on `row`. The row of hidden lines has no line.
    pub(crate) fn line_at(&self, row: usize) -> Option<usize> {
        match self.rows.get(row)? {
            RowContent::Line(line) => Some(*line),
            RowContent::Fold { .. } => None,
        }
    }

    /// Finds the line on `row`, or on the nearest row of the pane.
    ///
    /// A row of hidden lines gives the first of them.
    pub(crate) fn line_clamped(&self, row: isize) -> usize {
        let last = self.rows.len().saturating_sub(1);
        let row = usize::try_from(row.max(0)).unwrap_or(0).min(last);
        self.rows.get(row).map_or(0, |row| self.line_near(row))
    }

    fn line_near(&self, row: &RowContent) -> usize {
        match row {
            RowContent::Line(line) => *line,
            RowContent::Fold { lines, .. } => lines.start,
        }
    }

    /// Reads the rows of the screen that the pane draws.
    ///
    /// Each row of hidden lines is empty, as does a line after the end of the screen.
    pub(crate) fn grid_rows(&self, screen: &Screen) -> Vec<ui::terminal::Row> {
        let mut out = Vec::with_capacity(self.rows.len());
        let mut at = 0;
        while at < self.rows.len() {
            match &self.rows[at] {
                RowContent::Fold { .. } => {
                    out.push(ui::terminal::Row::default());
                    at += 1;
                }
                RowContent::Line(first) => {
                    // A run of lines without hidden ones among them is read from the screen at once.
                    let run = (self.rows[at..].iter().enumerate())
                        .take_while(|(k, row)| **row == RowContent::Line(first + k))
                        .count();
                    let read = screen.rows(*first, first + run);
                    let blank = run - read.len();
                    out.extend(read);
                    out.extend(std::iter::repeat_with(ui::terminal::Row::default).take(blank));
                    at += run;
                }
            }
        }
        out
    }

    /// Maps the span between two points onto rows.
    ///
    /// A point above the pane takes the start of the top row, and a point below it the end of the last row.
    pub(crate) fn span(&self, from: Point, to: Point, cols: usize) -> Option<ui::terminal::Span> {
        let (first, end) = (self.first(), self.end());
        if to.line < first || from.line >= end || self.rows.is_empty() {
            return None;
        }
        let start = match from.line < first {
            true => (0, 0),
            false => (self.row_of(from.line)?, from.col),
        };
        let stop = match to.line >= end {
            true => (self.rows.len() - 1, cols),
            false => (self.row_of(to.line)?, to.col),
        };
        Some((start, stop))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fold_takes_one_row_and_the_lines_above_fill_the_pane() {
        let folds = [(7, 3..8)];
        let layout = Layout::new(&folds, 10, 10, 5);
        let rows = [
            RowContent::Line(1),
            RowContent::Line(2),
            RowContent::Fold { id: 7, lines: 3..8 },
            RowContent::Line(8),
            RowContent::Line(9),
        ];
        assert_eq!(layout.rows, rows);
        assert_eq!(
            (layout.row_of(5), layout.row_showing(5), layout.line_at(3)),
            (Some(2), None, Some(8))
        );
        assert_eq!((layout.first(), layout.end()), (1, 10));
    }

    #[test]
    fn a_view_at_the_top_fills_from_the_lines_below_its_foot() {
        let layout = Layout::new(&[(1, 1..4)], 2, 8, 4);
        let rows = [
            RowContent::Line(0),
            RowContent::Fold { id: 1, lines: 1..4 },
            RowContent::Line(4),
            RowContent::Line(5),
        ];
        assert_eq!(layout.rows, rows);
    }

    #[test]
    fn a_foot_inside_a_fold_moves_to_the_edge_in_the_way_of_the_scroll() {
        let folds = [(1, 10..20)];
        assert_eq!(
            (snap(&folds, 15, true), snap(&folds, 15, false), snap(&folds, 25, true)),
            (10, 20, 25)
        );
    }
}

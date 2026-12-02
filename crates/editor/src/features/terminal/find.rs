//! Find over a terminal's scrollback and screen.

use std::time::{Duration, Instant};

use ui::page_find::{Found, PageFind};

use super::screen::{Point, Screen};

/// The find of one terminal.
#[derive(Default)]
pub(crate) struct Find {
    pub(crate) page: PageFind,
    /// The first cell and the cell after the last of each match, in the order of the lines.
    pub(crate) matches: Vec<(Point, Point)>,
    pub(crate) current: Option<usize>,
    found: Option<Found>,
    /// When the matches were found, and the count of the lines evicted then.
    ///
    /// A line evicted later moves each match up.
    searched: Option<(Instant, usize)>,
}

impl Find {
    /// Draws the card while it is open and searches again after a change.
    ///
    /// It searches output that keeps coming at most every `refresh`, and returns the line that a step moved to.
    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        id: egui::Id,
        screen: &Screen,
        (changed, refresh): (Instant, Duration),
    ) -> Option<usize> {
        if !self.page.bar.open {
            return None;
        }
        let requests = ui::page_find::bar(ui, id, &mut self.page, self.found.as_ref(), false);
        if requests.closed {
            (self.matches, self.current, self.found, self.searched) =
                (Vec::new(), None, None, None);
            return None;
        }
        let stale = self.searched.is_none_or(|(at, _)| changed > at && at.elapsed() >= refresh);
        if requests.search || stale {
            self.search(screen);
            if requests.search {
                // A new query lands on the match nearest the end, where the newest output is.
                self.current = self.matches.len().checked_sub(1);
            }
        } else if changed > self.searched.map_or(changed, |(at, _)| at) {
            ui.ctx().request_repaint_after(refresh);
        }
        let step = requests.step?;
        let count = self.matches.len();
        if count == 0 {
            return None;
        }
        let current = match (self.current, step) {
            (None, _) => {
                if step {
                    0
                } else {
                    count - 1
                }
            }
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
        };
        self.current = Some(current);
        self.update_found();
        Some(self.matches[current].0.line)
    }

    fn search(&mut self, screen: &Screen) {
        let query = &self.page.bar.query;
        self.matches.clear();
        let wrong = match query.pattern() {
            Some(pattern) if !query.text.is_empty() => {
                let (_, rows) = screen.size();
                let lines = screen.history() + rows;
                for (line, row) in screen.rows(0, lines).iter().enumerate() {
                    let text: String = row.cells.iter().map(|cell| cell.ch).collect();
                    // The column of each char, since a wide char takes two.
                    let mut cols = Vec::with_capacity(row.cells.len() + 1);
                    let mut col = 0;
                    for (cell, (at, _)) in row.cells.iter().zip(text.char_indices()) {
                        cols.push((at, col));
                        col += if cell.wide { 2 } else { 1 };
                    }
                    cols.push((text.len(), col));
                    let column =
                        |byte: usize| cols.iter().find(|(at, _)| *at >= byte).map_or(col, |c| c.1);
                    for span in query.spans(&pattern, &text) {
                        let from = Point { line, col: column(span.start) };
                        self.matches.push((from, Point { line, col: column(span.end) }));
                    }
                }
                None
            }
            Some(_) => None,
            None => Some("Not a valid regular expression".to_string()),
        };
        self.current = self.current.filter(|&at| at < self.matches.len());
        self.searched = Some((Instant::now(), screen.evicted()));
        self.found = Some(Found { wrong, ..Found::default() });
        self.update_found();
    }

    fn update_found(&mut self) {
        let total = self.matches.len() as u64;
        let found = self.found.get_or_insert_with(Found::default);
        (found.total, found.current) = (total, self.current);
    }

    /// Lists the matches on the rows of `layout`.
    ///
    /// The flag of each match marks the current one. A match that a fold hides does not show.
    pub(crate) fn visible_spans(
        &self,
        screen: &Screen,
        layout: &super::fold::Layout,
    ) -> Vec<(ui::terminal::Span, bool)> {
        let shift =
            self.searched.map_or(0, |(_, evicted)| screen.evicted().saturating_sub(evicted));
        (self.matches.iter().enumerate())
            .filter_map(|(at, (from, to))| {
                let row = layout.row_showing(from.line.checked_sub(shift)?)?;
                Some((((row, from.col), (row, to.col)), Some(at) == self.current))
            })
            .collect()
    }
}

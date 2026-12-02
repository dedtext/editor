//! The state of a table that fills a pane.
//!
//! The owner keeps a [`Grid`] between frames, and the table answers keys and the pointer through the grid. A copy and
//! the search for the query belong to the owner, because only the owner reads the rows out of sight.

use std::collections::HashMap;
use std::ops::Range;

use egui::{Context, Event, EventFilter, Id, Key, Modifiers, Pos2, Rect, Response, Ui};

use super::Heads;

use crate::find;

/// The kind of the parts of a selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    #[default]
    Cells,
    /// Whole rows.
    Rows,
    /// Whole columns.
    Columns,
}

/// The cells selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    pub rows: Range<usize>,
    pub columns: Range<usize>,
    pub unit: Unit,
}

impl Selected {
    pub(super) fn contains(&self, row: usize, column: usize) -> bool {
        self.rows.contains(&row) && self.columns.contains(&column)
    }
}

/// The row and column of a cell.
pub type CellAt = (usize, usize);

#[derive(Clone, Copy, Debug)]
struct Selection {
    /// The cell that the selection started at.
    anchor: CellAt,
    /// The cell of the cursor.
    head: CellAt,
    unit: Unit,
}

/// The matches of the find's query.
#[derive(Clone, Copy, Debug)]
pub struct Found<'a> {
    /// The cells that match, row by row.
    pub cells: &'a [CellAt],
    /// The count of every match.
    pub total: usize,
    pub searching: bool,
    /// Whether the query is meant as a regular expression and is not a valid one.
    pub wrong: bool,
}

/// The state of a table between frames.
#[derive(Clone, Debug, Default)]
pub struct Grid {
    selection: Option<Selection>,
    /// The widths that a person gave columns.
    widths: HashMap<(String, usize), f32>,
    pub find: find::Bar,
    /// Whether a [`super::codemap`] covers the right edge of the table.
    pub mapped: bool,
    /// The row that the next frame scrolls to the top.
    pub(super) target: Option<f32>,
    /// Whether the next frame scrolls the cursor into view.
    pub(super) reveal: bool,
    focusing: bool,
    /// The id that the table was last drawn with.
    id: Option<Id>,
    /// The id of the box of the find bar.
    find_box: Option<Id>,
    /// Whether the table was drawn before.
    pub(super) drawn: bool,
    /// The row at the top of the table and the last that could be there.
    pub(super) top: f32,
    pub(super) last_top: f32,
    /// The rows and the columns, as last drawn.
    pub(super) size: (usize, usize),
    /// The rows that fit under the headings.
    pub(super) fit: f32,
}

impl Grid {
    /// Finds the cells selected among the rows and columns last drawn.
    pub fn selected(&self) -> Option<Selected> {
        let (rows, columns) = self.size;
        let Selection { anchor, head, unit } = self.selection?;
        let span = |a: usize, b: usize, len: usize| {
            let last = len.checked_sub(1)?;
            Some(a.min(b).min(last)..a.max(b).min(last) + 1)
        };
        let (mut across, mut down) =
            (span(anchor.1, head.1, columns)?, span(anchor.0, head.0, rows)?);
        match unit {
            Unit::Cells => {}
            Unit::Rows => across = 0..columns,
            Unit::Columns => down = 0..rows,
        }
        Some(Selected { rows: down, columns: across, unit })
    }

    /// Locates the cursor, none where nothing is selected.
    pub fn cursor(&self) -> Option<CellAt> {
        self.selection.map(|selection| selection.head)
    }

    /// Selects the one cell `at` and scrolls it into view.
    pub fn select(&mut self, at: CellAt) {
        self.selection = Some(Selection { anchor: at, head: at, unit: Unit::Cells });
        self.reveal = true;
    }

    /// Selects row `row` whole.
    pub fn select_row(&mut self, row: usize) {
        self.selection = Some(Selection { anchor: (row, 0), head: (row, 0), unit: Unit::Rows });
    }

    /// Selects every column, and so also the rows that are added later.
    pub fn select_all(&mut self) {
        let head = (0, self.size.1.saturating_sub(1));
        self.selection = Some(Selection { anchor: (0, 0), head, unit: Unit::Columns });
    }

    /// Measures the room that the columns leave for a codemap.
    pub(super) fn inset(&self, t: &crate::Theme) -> f32 {
        if self.mapped { crate::codemap::width(t) } else { 0.0 }
    }

    /// Counts the rows and the columns.
    pub fn size(&self) -> (usize, usize) {
        self.size
    }

    pub fn clear(&mut self) {
        self.selection = None;
    }

    /// Moves the selection by `by` columns.
    pub fn shift_columns(&mut self, by: isize) {
        if let Some(selection) = &mut self.selection {
            selection.anchor.1 = selection.anchor.1.saturating_add_signed(by);
            selection.head.1 = selection.head.1.saturating_add_signed(by);
        }
    }

    /// Scrolls the next frame so that `row` is the first under the headings, or as near to it as the rows reach.
    pub fn scroll_to(&mut self, row: f32) {
        self.target = Some(row);
    }

    /// The row at the top, the last row that could be there and the rows that fit.
    pub fn scrolled(&self) -> (f32, f32, f32) {
        (self.top, self.last_top, self.fit)
    }

    /// Whether the last row was in sight when the table was last drawn.
    pub fn shows_end(&self) -> bool {
        self.fit > 0.0 && self.top >= self.last_top - 0.5
    }

    /// Whether the table had the keys when last drawn.
    pub fn has_focus(&self, ctx: &Context) -> bool {
        self.id.is_some_and(|id| ctx.memory(|m| m.has_focus(id)))
    }

    /// Focuses the table on the next frame.
    pub fn focus(&mut self) {
        self.focusing = true;
    }

    /// Lists the widths that a person gave the `count` columns under `heads`.
    pub(super) fn chosen_widths(&self, heads: &Heads, count: usize) -> Vec<Option<f32>> {
        if self.widths.is_empty() {
            return vec![None; count];
        }
        names(heads, count).iter().map(|name| self.widths.get(name).copied()).collect()
    }

    /// Gives column `c` the width `width` and fixes the others in place.
    ///
    /// The other columns are fixed at their widths, so that they stay in place as this one is dragged.
    pub(super) fn give(&mut self, heads: &Heads, widths: &[f32], c: usize, width: f32) {
        for (at, name) in names(heads, widths.len()).into_iter().enumerate() {
            self.widths.insert(name, if at == c { width } else { widths[at] });
        }
    }

    /// Focuses the table on a press and answers keys while it has the focus.
    ///
    /// The table also takes the keys where `page_keys`, which says that no other part of the window has them.
    pub(super) fn keys(
        &mut self,
        ui: &Ui,
        response: &Response,
        page_keys: bool,
        found: Option<Found>,
    ) {
        let id = response.id;
        self.id = Some(id);
        let pressed = response.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed())
            || response.clicked()
            || response.secondary_clicked();
        if pressed || std::mem::take(&mut self.focusing) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let focused = ui.memory(|m| m.has_focus(id));
        if focused {
            let filter = EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: self.find.open || self.selection.is_some(),
                ..Default::default()
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        }
        let boxed = self.find_box.is_some_and(|find_box| ui.memory(|m| m.has_focus(find_box)));
        if self.find.open && (focused || page_keys || boxed) {
            let step = ui.input_mut(|i| {
                let mut pressed = |shift| {
                    i.consume_key(Modifiers::COMMAND | shift, Key::G)
                        || i.consume_key(shift, Key::F3)
                };
                let back = pressed(Modifiers::SHIFT);
                (back || pressed(Modifiers::NONE)).then_some(!back)
            });
            if let Some((forward, found)) = step.zip(found) {
                self.step(forward, found);
            }
        }
        if !focused && !page_keys || crate::menu::takes_keys(ui.ctx()) {
            return;
        }
        let mut taken = Vec::new();
        for event in ui.input(|i| i.events.clone()) {
            let Event::Key { key, pressed: true, modifiers, .. } = event else { continue };
            if self.key(key, modifiers) {
                taken.push((modifiers, key));
            }
        }
        if !taken.is_empty() && !self.find.aim {
            ui.memory_mut(|m| m.request_focus(id));
        }
        ui.input_mut(|i| {
            for (modifiers, key) in taken {
                i.consume_key(modifiers, key);
            }
        });
    }

    /// Whether the table takes one press of `key`.
    fn key(&mut self, key: Key, modifiers: Modifiers) -> bool {
        match key {
            Key::F if modifiers.command && !modifiers.shift && !modifiers.alt => {
                self.find.focus();
                return true;
            }
            Key::A if modifiers.command => {
                self.select_all();
                return true;
            }
            Key::Escape if self.find.open => {
                self.find.open = false;
                return true;
            }
            Key::Escape => return self.selection.take().is_some(),
            _ => {}
        }
        let (rows, columns) = self.size;
        let (Some(last_row), Some(last)) = (rows.checked_sub(1), columns.checked_sub(1)) else {
            return false;
        };
        if modifiers.alt {
            return false;
        }
        let page = (self.fit as usize).saturating_sub(1).max(1);
        // A first arrow with nothing selected selects the first cell in sight.
        let start = self.selection.is_none();
        let (row, column) = self.cursor().unwrap_or((self.top.ceil() as usize, 0));
        let target = match key {
            Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight if start => (row, 0),
            Key::ArrowUp if modifiers.command => (0, column),
            Key::ArrowDown if modifiers.command => (last_row, column),
            Key::ArrowLeft if modifiers.command => (row, 0),
            Key::ArrowRight if modifiers.command => (row, last),
            Key::ArrowUp => (row.saturating_sub(1), column),
            Key::ArrowDown => (row + 1, column),
            Key::ArrowLeft => (row, column.saturating_sub(1)),
            Key::ArrowRight => (row, column + 1),
            Key::PageUp => (row.saturating_sub(page), column),
            Key::PageDown => (row + page, column),
            Key::Home if modifiers.command => (0, 0),
            Key::End if modifiers.command => (last_row, last),
            Key::Home => (row, 0),
            Key::End => (row, last),
            _ => return false,
        };
        self.reach((target.0.min(last_row), target.1.min(last)), modifiers.shift);
        self.reveal = true;
        true
    }

    /// Moves the cursor to `head`.
    fn reach(&mut self, head: CellAt, extending: bool) {
        let extended = self.selection.filter(|_| extending);
        self.selection = Some(match extended {
            Some(selection) => Selection { head, ..selection },
            None => Selection { anchor: head, head, unit: Unit::Cells },
        });
    }

    /// Selects by pointer.
    ///
    /// A press selects, and a drag or a Shift press extends the selection from the anchor. A right press in the
    /// selection leaves the selection, so that a menu acts on every cell.
    pub(super) fn pointer(
        &mut self,
        ui: &Ui,
        response: &Response,
        at: impl Fn(Pos2) -> Option<(CellAt, Unit)>,
    ) {
        let Some((cell, unit)) = response.interact_pointer_pos().and_then(at) else { return };
        let primary = ui.input(|i| i.pointer.primary_pressed());
        // A press and its release may come in one frame, which ends with the button up.
        if response.is_pointer_button_down_on() && primary || response.clicked() {
            match self.selection.filter(|_| ui.input(|i| i.modifiers.shift)) {
                Some(selection) => self.selection = Some(Selection { head: cell, ..selection }),
                None => self.selection = Some(Selection { anchor: cell, head: cell, unit }),
            }
        } else if response.dragged_by(egui::PointerButton::Primary)
            && let Some(selection) = &mut self.selection
            && selection.head != cell
        {
            selection.head = cell;
            // A drag past an edge of the table scrolls on.
            self.reveal = true;
        }
        let inside = self.selected().is_some_and(|s| s.contains(cell.0, cell.1));
        if response.secondary_clicked() && !inside {
            self.selection = Some(Selection { anchor: cell, head: cell, unit });
        }
    }

    /// Selects the next match in the direction of `forward` and wraps at either end.
    fn step(&mut self, forward: bool, found: Found) {
        if let Some(&cell) = find::step(found.cells, |&cell| cell, self.cursor(), forward) {
            self.select(cell);
        }
    }

    /// Moves the selection to the first match at or after it.
    pub(super) fn land(&mut self, found: Found) {
        if !self.find.landing {
            return;
        }
        let from = self.cursor().unwrap_or((self.top.ceil() as usize, 0));
        let (next, waits) = find::land(found.cells, |&cell| cell, from, found.searching);
        if let Some(&cell) = next {
            self.select(cell);
        }
        self.find.landing = waits;
    }

    /// Locates in `found` the match that the cursor is on.
    pub(super) fn current(&self, found: Found) -> Option<usize> {
        let Selection { anchor, head, unit } = self.selection?;
        let one = anchor == head && unit == Unit::Cells;
        found.cells.binary_search(&head).ok().filter(|_| one)
    }

    /// Draws the find bar at the top right of `over` and answers its keys.
    pub(super) fn bar(&mut self, ui: &Ui, id: Id, over: Rect, found: Option<Found>) {
        self.find_box = Some(id.with("find box"));
        let current = found.and_then(|found| self.current(found));
        let wrong = found.is_some_and(|f| f.wrong).then_some(find::WRONG);
        let status = found
            .map(|f| find::count(wrong, f.searching, current, f.total as u64))
            .unwrap_or_default();
        let corner = find::card_corner(ui, over);
        let requests = find::show(ui, id, corner, &mut self.find, status, find::query_toggles);
        // The table takes the focus back under the id of its own response, since `id` keeps only its columns' state.
        self.focusing |= requests.closed;
        if let Some((forward, found)) = requests.step.zip(found) {
            self.step(forward, found);
        }
    }
}

/// Names each of the `count` columns under `heads` by the heading and the place among the columns of that heading.
fn names(heads: &Heads, count: usize) -> Vec<(String, usize)> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let name = |c: usize| {
        let path = heads.columns.get(c).map_or_else(String::new, |path| path.join("\u{0}"));
        let nth = seen.entry(path.clone()).or_default();
        *nth += 1;
        (path, *nth)
    };
    (0..count).map(name).collect()
}

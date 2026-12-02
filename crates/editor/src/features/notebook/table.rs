//! The whole table of a name in a notebook's kernel, in a tab of its own.
//!
//! The tab reads the rows in view from the kernel a block at a time, and reads them again once the kernel answers its
//! names after a run.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::mpsc::{Receiver, TryRecvError};

use egui::Ui;
use ui::button::{Finding, TallyKind};
use ui::table::{Band, BandCard, Cell, Rows, Sample};

use super::NotebookSessions;
use super::kernel::Fetcher;
use super::slices::{Mark, Part, Slices};
use crate::document::DocId;
use crate::focus::ViewId;
use crate::views::file::dot;
use crate::views::table::{ReadRows, RowRead, TableSource, TableView, padded, widen};
use crate::views::{FileCtx, FileView};
use crate::window::{Effect, Tab, TabContent, Window};
use crate::workspace::FilePath;

/// The start of the path of a table's tab.
///
/// No file has a path that starts so.
const PREFIX: &str = "\0\u{1}variable/";

/// The rows that a request reads at once.
const BLOCK: usize = 200;
/// The most blocks that a table caches.
///
/// Past the limit, the table drops the blocks farthest from the view.
const CACHED: usize = 32;

/// Whether `path` is the path of a table's tab.
pub(crate) fn owns(path: &str) -> bool {
    path.starts_with(PREFIX)
}

/// The rows of a table in a kernel.
pub(crate) struct KernelTable {
    name: String,
    heads: Vec<String>,
    total: usize,
    /// The [`Sample::widest`] of the table.
    widest: String,
    /// The first rows of the table, shown until their block is read.
    first: Vec<(String, Vec<String>)>,
    /// The rows read in each block.
    blocks: HashMap<usize, Vec<(String, Vec<String>)>>,
    /// The request of each block that waits on the kernel.
    asked: HashMap<usize, Receiver<Option<Sample>>>,
    fetcher: Option<Fetcher>,
    /// The decimals that a column's numbers among the rows read have at most.
    ///
    /// Every number of the column is padded to them.
    places: Vec<usize>,
    /// The [`Rows::key`] of the headings and the rows read.
    ///
    /// The key changes where the columns would measure differently.
    key: u64,
    /// Whether the kernel no longer has a table by the name.
    gone: bool,
    /// The slices of an array of more than two dimensions.
    slices: Slices,
    /// The band of the slices to request next. Once every band is read, there is none.
    next: Option<usize>,
    /// The request of slices that waits on the kernel.
    measuring: Option<Receiver<Option<Part>>>,
}

impl KernelTable {
    fn new(name: &str, sample: &Sample) -> KernelTable {
        KernelTable {
            name: name.to_string(),
            heads: sample.columns.clone(),
            total: sample.total,
            widest: sample.widest.clone(),
            first: sample.rows.clone(),
            blocks: HashMap::new(),
            asked: HashMap::new(),
            fetcher: None,
            places: Vec::new(),
            key: ui::table::fresh_key(),
            gone: false,
            slices: Slices::default(),
            next: Some(0),
            measuring: None,
        }
    }

    /// Drops the rows read, so that the rows in view are read again from the table `sample` begins.
    fn renew(&mut self, sample: Option<&Sample>) {
        (self.blocks, self.asked, self.places) = (HashMap::new(), HashMap::new(), Vec::new());
        self.gone = sample.is_none();
        (self.next, self.measuring) = (Some(0), None);
        self.slices.restart();
        if let Some(sample) = sample {
            self.found(sample);
            self.first.clone_from(&sample.rows);
            self.key = ui::table::fresh_key();
        }
    }

    /// Keeps the headings and the count of the rows of `sample`.
    fn found(&mut self, sample: &Sample) {
        if self.heads != sample.columns || self.widest != sample.widest {
            self.heads.clone_from(&sample.columns);
            self.widest.clone_from(&sample.widest);
            self.key = ui::table::fresh_key();
        }
        self.total = sample.total;
    }

    /// Keeps the rows that the kernel sent since the last call.
    fn receive(&mut self) {
        let mut replies = Vec::new();
        self.asked.retain(|&block, reply| match reply.try_recv() {
            Ok(found) => (replies.push((block, found)), false).1,
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        for (block, found) in replies {
            match found {
                Some(sample) => {
                    self.found(&sample);
                    let before = self.places.clone();
                    for (_, cells) in &sample.rows {
                        cells
                            .iter()
                            .enumerate()
                            .for_each(|(c, cell)| widen(&mut self.places, c, cell));
                    }
                    // The columns were measured without rows, or with fewer decimals.
                    if self.blocks.is_empty() || self.places != before {
                        self.key = ui::table::fresh_key();
                    }
                    self.blocks.insert(block, sample.rows);
                }
                None => self.gone = true,
            }
        }
    }

    /// Keeps the slices that the kernel sent, and requests the next once no other request waits.
    fn measure(&mut self) {
        match self.measuring.as_ref().map(Receiver::try_recv) {
            Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(Some(part))) => self.next = self.slices.add(part),
            Some(Ok(None)) => {
                self.slices.clear();
                self.next = None;
            }
            // A request that ended without a reply is made again.
            Some(Err(TryRecvError::Disconnected)) | None => {}
        }
        let request = |start| self.fetcher.as_ref().map(|f| f.slices(&self.name, start));
        self.measuring = self.next.and_then(request);
    }

    /// Drops the blocks farthest from `visible` past the most that it keeps.
    fn trim(&mut self, visible: &Range<usize>) {
        if self.blocks.len() <= CACHED {
            return;
        }
        let at = visible.start / BLOCK;
        let mut blocks: Vec<usize> = self.blocks.keys().copied().collect();
        blocks.sort_by_key(|block| block.abs_diff(at));
        blocks[CACHED..].iter().for_each(|block| _ = self.blocks.remove(block));
    }

    fn cells(&self, r: usize) -> Option<&(String, Vec<String>)> {
        match self.blocks.get(&(r / BLOCK)) {
            Some(block) => block.get(r % BLOCK),
            None => self.first.get(r),
        }
    }
}

impl Rows for KernelTable {
    fn len(&self) -> usize {
        self.total
    }

    fn prepare(&mut self, visible: Range<usize>) {
        self.receive();
        let Some(fetcher) = &self.fetcher else { return };
        let end = visible.end.min(self.total);
        if visible.start >= end {
            return;
        }
        for block in visible.start / BLOCK..=(end - 1) / BLOCK {
            if !self.blocks.contains_key(&block) && !self.asked.contains_key(&block) {
                let rows = block * BLOCK..((block + 1) * BLOCK).min(self.total);
                self.asked.insert(block, fetcher.rows(&self.name, rows));
            }
        }
        self.trim(&visible);
    }

    fn row(&self, r: usize) -> impl Iterator<Item = Cell<'_>> {
        let cells = self.cells(r).into_iter().flat_map(|(_, cells)| cells.iter().enumerate());
        cells.map(|(c, text)| match ui::table::cell(text) {
            Cell::Figure(_) if text.parse().is_ok_and(|n: f64| !n.is_finite()) => {
                Cell::Constant(Cow::Borrowed(text))
            }
            Cell::Figure(_) => Cell::Figure(padded(text, self.places.get(c).copied().unwrap_or(0))),
            cell => cell,
        })
    }

    fn label(&self, r: usize) -> Option<Cow<'_, str>> {
        // A row not read yet has a blank label, because its place from 1 may not be its label.
        Some(Cow::Borrowed(self.cells(r).map_or("", |(label, _)| label.as_str())))
    }

    fn widest_label(&self) -> Option<Cow<'_, str>> {
        (!self.widest.is_empty()).then_some(Cow::Borrowed(self.widest.as_str()))
    }

    fn key(&self) -> Option<u64> {
        Some(self.key)
    }
}

impl TableSource for KernelTable {
    fn heads(&self) -> &[String] {
        &self.heads
    }

    fn bands(&self) -> &[Band] {
        &self.slices.bands
    }

    fn band_card(&self, band: usize) -> Option<BandCard> {
        self.slices.card(&self.name, band)
    }

    fn reader(&self) -> ReadRows {
        let (fetcher, name) = (self.fetcher.clone(), self.name.clone());
        Box::new(move |rows, each| {
            let fetcher = fetcher.ok_or("The notebook's Python is not running.")?;
            let mut at = rows.start;
            while at < rows.end {
                let part = at..(at + BLOCK * 8).min(rows.end);
                let found = fetcher.rows(&name, part).recv().ok().flatten();
                let found = found.ok_or("The kernel no longer has the table.")?;
                if found.rows.is_empty() {
                    break;
                }
                for (_, cells) in &found.rows {
                    let cells: Vec<Cow<str>> =
                        cells.iter().map(|c| Cow::Borrowed(c.as_str())).collect();
                    if !each(RowRead { at, cells: &cells, line: None }) {
                        return Ok(());
                    }
                    at += 1;
                }
            }
            Ok(())
        })
    }
}

/// The tab of a table in a kernel.
pub(crate) struct TableTab {
    doc: DocId,
    name: String,
    view: TableView<KernelTable>,
    /// The [`super::session::Session::inspections`] that the rows were read at.
    inspections: u32,
}

/// The tabs of tables in kernels.
#[derive(Default)]
pub(crate) struct TableTabs {
    tabs: HashMap<String, TableTab>,
    /// The count of tabs opened so far. The count numbers each path.
    opened: u64,
}

impl NotebookSessions {
    /// Shows the tab of the table `name` in the kernel of `doc`.
    ///
    /// A tab that is not open yet opens in the pane of `variables`, or by the notebook if that tab is popped out.
    pub(crate) fn open_table(
        &mut self,
        window: &mut Window,
        variables: ViewId,
        (doc, name): (DocId, &str),
    ) {
        let open = self.tables.tabs.iter().find(|(_, tab)| tab.doc == doc && tab.name == name);
        if let Some(view) = open.and_then(|(path, _)| window.tabs.iter().find(|t| t.path() == path))
        {
            let view = view.id();
            window.tabs.show_view(view);
            window.tabs.raise(view);
            return;
        }
        let pane = window.tabs.pane_of(variables).or_else(|| window.tabs.led_pane());
        let Some(pane) = pane else { return };
        let Some(session) = self.sessions.get(&doc) else { return };
        let found = session.variables.iter().find(|v| v.name == name);
        let Some(sample) = found.and_then(|v| v.sample.as_deref()) else { return };
        self.tables.opened += 1;
        let path = format!("{PREFIX}{}", self.tables.opened);
        let table = TableTab {
            doc,
            name: name.to_string(),
            view: TableView::new(KernelTable::new(name, sample)),
            inspections: session.inspections,
        };
        self.tables.tabs.insert(path.clone(), table);
        window.tabs.push_to(pane, Tab::new(path, None, TabContent::Page));
    }

    /// Titles the tab of `path` by the name of its table.
    pub(crate) fn table_title(&self, path: &str) -> String {
        self.tables.tabs.get(path).map_or_else(|| "Table".into(), |tab| tab.name.clone())
    }

    /// Draws what the status line says of the table of the tab of `path`.
    ///
    /// An array of slices adds the codemap's statistic, the slice at the top and the counts of the slices marked.
    pub(crate) fn table_status(&mut self, ui: &mut Ui, path: &str) {
        let Some(tab) = self.tables.tabs.get_mut(path) else { return };
        crate::views::View::status(&mut tab.view, ui);
        let Some(band) = tab.view.source.slices.band_at(tab.view.top_row()) else { return };
        let slices = &mut tab.view.source.slices;
        dot(ui);
        if ui::button::status(ui, &format!("Codemap: {}", slices.statistic.name())).clicked() {
            slices.cycle();
        }
        dot(ui);
        ui::hint(ui, &slices.expression(&tab.name, band));
        if !slices.marks.is_empty() {
            dot(ui);
        }
        let mut picked = None;
        for (id, kind) in [("outliers", TallyKind::Outliers), ("non-finite", TallyKind::NonFinite)]
        {
            let marks: Vec<&Mark> = slices.marks.iter().filter(|mark| mark.kind == kind).collect();
            let words: Vec<String> =
                marks.iter().map(|mark| slices.describe(&tab.name, mark)).collect();
            let found = words.iter().map(|words| Finding { message: words, ..Finding::default() });
            let found: Vec<Finding> = found.collect();
            picked = picked.or(ui::button::tally(ui, id, &found, kind).map(|k| marks[k].at));
        }
        if let Some(at) = picked {
            tab.view.go_to(at);
        }
    }

    /// Whether the table of the tab of `path` has a slice marked.
    pub(crate) fn marks_table(&self, path: &str) -> bool {
        self.tables.tabs.get(path).is_some_and(|tab| !tab.view.source.slices.marks.is_empty())
    }

    /// Selects the next cell that a slice of the table of `path` is marked for, or the one before unless `forward`.
    pub(crate) fn step_table(&mut self, path: &str, forward: bool) {
        let Some(tab) = self.tables.tabs.get_mut(path) else { return };
        if let Some(at) = tab.view.source.slices.step(tab.view.cell(), forward) {
            tab.view.go_to(at);
        }
    }

    /// Drops the table of each tab that has closed.
    pub(super) fn close_tables(&mut self, window: &Window) {
        self.tables.tabs.retain(|path, _| window.tabs.iter().any(|tab| tab.path() == path));
    }

    /// Draws the table of the tab of `view`.
    pub(crate) fn table_page(
        &mut self,
        ui: &mut Ui,
        window: &mut Window,
        (view, page_keys): (ViewId, bool),
    ) -> Vec<Effect> {
        let path = window.tabs.path(view).map(FilePath::to_string).unwrap_or_default();
        let Some(tab) = self.tables.tabs.get_mut(&path) else { return Vec::new() };
        let Some(session) = self.sessions.get(&tab.doc) else {
            ui.centered_and_justified(|ui| ui::hint(ui, "The notebook of this table has closed."));
            return Vec::new();
        };
        let source = &mut tab.view.source;
        source.fetcher = session.fetcher();
        if tab.inspections != session.inspections {
            tab.inspections = session.inspections;
            let found = session.variables.iter().find(|v| v.name == tab.name);
            source.renew(found.and_then(|v| v.sample.as_deref()));
        }
        source.receive();
        source.measure();
        let hint = match () {
            _ if source.gone => {
                Some(format!("The kernel no longer has a table named {}.", tab.name))
            }
            _ if source.fetcher.is_none() => {
                Some("Run a cell to read the table's rows.".to_string())
            }
            _ => None,
        };
        if let Some(hint) = hint {
            ui.centered_and_justified(|ui| ui::hint(ui, &hint));
            return Vec::new();
        }
        let Window { focus, shared, .. } = window;
        let file = FileCtx { path: &path, id: view, focus, undo: false, page_keys, shared };
        tab.view.show(ui, file)
    }
}

//! Notebooks and the sessions that run their cells.
//!
//! A notebook is a Python file with a `# %%` marker line, divided into cells as Jupytext's percent format divides it.
//! Its cells run in a kernel, one Python process that keeps the notebook's names between runs. A run of a cell first
//! runs the cells that it needs, by the rule in [`session`]. Each cell keeps its last execution, whose output fades once
//! it may no longer match the code.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, Mutex};

use egui::{Key, KeyboardShortcut, Modifiers, Ui};
use lex::notebook::CellKind;
use marker::name;
use ropey::Rope;
use ui::RunState;
use ui::code::{Band, CodeEditor, LineKey, Spine};
use ui::menu::MenuItem;

use crate::document::diagnostics::{Diagnostic, FileDiagnostics, line_failure};
use crate::document::doc::{Encode, Stamp, line};
use crate::document::marks::{self, Layer, Reset};
use crate::document::{Doc, DocId, Splice};
use crate::filetype::{Kind, Outputs};
use crate::focus::ViewId;
use crate::system::Limits;
use crate::system::work;
use crate::system::{Revision, Seen};
use crate::views::output::{self, Rich, RunOutputAction, running_label};
use crate::window::{CodePress, Effect, Extension, Window};
use crate::workspace::FilePath;
use crate::workspace::paths;
use session::{Activity, CellId, Execution, Session, Snap};

pub(crate) use kernel::OLDEST as OLDEST_PYTHON;
pub(crate) use session::{Mark, Mode};

pub(crate) mod cells;
mod kernel;
pub(crate) mod magic;
mod marker;
pub(crate) mod rich;
pub(crate) mod saved;
mod sections;
mod session;
mod slices;
pub(crate) mod table;
pub(crate) mod variables;

/// A cell of a notebook from its marker line up to the next marker.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Cell {
    /// The id that [`carry`] keeps while its marker line lasts.
    pub(crate) id: CellId,
    pub(crate) kind: CellKind,
    /// The marker line and the banners directly around that line.
    pub(crate) head: Range<usize>,
    pub(crate) marker: Range<usize>,
    title: String,
    body: Range<usize>,
    /// The hash of its lines.
    hash: u64,
    /// The height and the key's rect from the top as last drawn.
    drawn: Option<(u64, f32, Option<egui::Rect>)>,
}

#[cfg(test)]
impl Cell {
    pub(crate) fn drawn(&self) -> bool {
        self.drawn.is_some()
    }
}

/// Splits the Python file `text` into cells when it is a notebook.
pub(crate) fn cells(text: &Rope) -> Vec<Cell> {
    // Most Python files are no notebook, which is found without copying the text, a mark split across two chunks too.
    let mut last = ' ';
    let mut marked = text.chunks().map(|chunk| {
        let found = chunk.contains("%%") || last == '%' && chunk.starts_with('%');
        last = chunk.chars().next_back().unwrap_or(last);
        found
    });
    if !marked.any(|found| found) {
        return Vec::new();
    }
    // The cells are numbered by lines between `\n`s, where the rope breaks them too, which a lone `\r` does not end.
    let rope = text;
    let line = |k: usize| match k < rope.len_lines() {
        true => rope.line_to_char(k),
        false => rope.len_chars(),
    };
    let text = &String::from(text);
    let (found, split) = (lex::notebook::cells(text), text.split('\n').collect::<Vec<_>>());
    let first = |k: usize| found.get(k).map_or(split.len(), |(_, head, ..)| head.start);
    let start = |k: usize| line(first(k));
    let cell = |(k, (marker, head, kind, title)): (usize, &(Option<_>, Range<_>, _, String))| {
        let marker = marker.map_or(0..0, |m| line(m)..line(m + 1));
        let head = line(head.start)..line(head.end);
        let (hash, title) = (egui::util::hash(&split[first(k)..first(k + 1)]), title.clone());
        let (body, id) =
            (head.end..start(k + 1), if head.is_empty() { LEADING } else { fresh_id() });
        Cell { id, kind: *kind, body, head, marker, title, hash, drawn: None }
    };
    found.iter().enumerate().map(cell).collect()
}

/// The key under which a notebook writes the uncounted failures of its cells.
pub(crate) const NOTEBOOK: &str = "notebook";

/// The id of the lines before the first marker.
const LEADING: CellId = 1;

/// A new cell's id that no other cell has had.
fn fresh_id() -> CellId {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(LEADING + 1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Copies the ids and drawings of the cells of `before` onto `cells`.
///
/// A cell keeps the id that `markers` gives the marker line that starts where its own marker starts. Splitting a cell
/// keeps the id on the upper part, and joining two keeps the upper one's. Any other cell keeps the new id that
/// [`cells`] gave it.
pub(crate) fn carry(before: &[Cell], cells: &mut [Cell], markers: &[(Range<usize>, CellId)]) {
    let drawn: HashMap<u64, _> = before.iter().map(|cell| (cell.hash, cell.drawn)).collect();
    let ids: HashMap<usize, CellId> =
        markers.iter().map(|(marker, id)| (marker.start, *id)).collect();
    for cell in cells {
        cell.drawn = drawn.get(&cell.hash).copied().flatten();
        if !cell.head.is_empty() {
            cell.id = ids.get(&cell.marker.start).copied().unwrap_or(cell.id);
        }
    }
}

/// The cells of a text, found again by every splice.
#[derive(Default)]
pub(crate) struct Cells(Vec<Cell>);

impl Cells {
    /// Splits the text into cells again.
    fn refresh(&mut self, context: &marks::Context<'_>, markers: &[(Range<usize>, CellId)]) {
        // A buffer is not on disk, so it has no cells.
        if context.kind == Some(Kind::Python)
            && crate::workspace::paths::untitled(context.path).is_none()
        {
            let mut cells = cells(context.text);
            carry(&self.0, &mut cells, markers);
            self.0 = cells;
        } else {
            self.0.clear();
        }
    }
}

impl Layer for Cells {
    /// Finds the cells again after `splice`.
    ///
    /// The view shows code while its caret stays on the line of a first marker typed into a text without cells.
    fn moved(&mut self, splice: &Splice, context: &mut marks::Context<'_>) {
        let unmarked = self.0.is_empty();
        // Each cell keeps its id where its marker line outlives the splice, moved to where the splice leaves it.
        let mut markers: Vec<_> = self.0.iter().map(|c| (c.marker.clone(), c.id)).collect();
        markers.retain(|(marker, _)| !marker.is_empty());
        splice.moved(context.text, &mut markers);
        self.refresh(context, &markers);
        let Some(view) = context.view.as_deref_mut() else { return };
        let line = context.text.byte_to_line(splice.at + splice.inserted.len());
        let start = context.text.line_to_char(line);
        if self.0.is_empty() {
            view.pending_marker = None;
        } else if unmarked && self.0.iter().any(|cell| cell.marker.start == start) {
            view.pending_marker = Some(line);
        }
    }

    fn reset(&mut self, reset: Reset, context: &mut marks::Context<'_>) {
        if let Some(view) = context.view.as_deref_mut().filter(|_| reset == Reset::Text) {
            view.pending_marker = None;
        }
        if reset != Reset::Kind {
            let markers: Vec<_> = self.0.iter().map(|c| (c.marker.clone(), c.id)).collect();
            self.refresh(context, &markers);
        }
    }
}

/// The cells of a text.
impl Doc {
    pub(crate) fn cells(&self) -> &[Cell] {
        &self.layers().cells.0
    }

    pub(crate) fn cells_mut(&mut self) -> &mut [Cell] {
        &mut self.layers_mut().cells.0
    }
}

/// Searches `cells` for the cell that char `at` is in.
pub(crate) fn containing(cells: &[Cell], at: usize) -> Option<usize> {
    cells.iter().rposition(|cell| cell.head.start <= at)
}

/// Copies the chars `range` of `text`, cut at the end of `text`.
fn chars(text: &Rope, range: Range<usize>) -> String {
    let end = range.end.min(text.len_chars());
    String::from(text.slice(range.start.min(end)..end))
}

/// Records the execution of `cell` of the notebook `doc` in the folder `root`.
fn record(session: &Session, root: &Path, doc: &Doc, cell: &Cell) -> Option<saved::CellRecord> {
    let execution = session.executions.get(&cell.id).filter(|_| cell.kind == CellKind::Code)?;
    let file = root.join(doc.path());
    let folder = file.parent().unwrap_or(root);
    Some(saved::record(execution, &chars(doc.text(), cell.body.clone()), folder))
}

/// Converts the chars `range` of `text` to bytes.
fn bytes(text: &Rope, range: Range<usize>) -> Range<usize> {
    let byte = |at: usize| text.char_to_byte(at.min(text.len_chars()));
    byte(range.start)..byte(range.end)
}

/// Names `cell` of `text` in a message.
fn cell_name(text: &Rope, cell: &Cell) -> String {
    let (cell_title, range) = (name(&cell.title), editable(text, cell, None));
    let line = |at: usize| line(text, at) + 1;
    let (first, last) = (line(range.start), line(range.end));
    match (cell_title.is_empty(), first == last) {
        (false, _) => cell_title.to_string(),
        (true, true) => format!("Line {first}"),
        (true, false) => format!("Lines {first}–{last}"),
    }
}

/// The most blank lines that a block hides at the end of its cell.
const HIDDEN_BLANK_LINES: usize = 2;

/// The cell magic that starts the code cell `cell` of `text`, such as `%%latex`.
pub(crate) fn cell_magic(text: &Rope, cell: &Cell) -> Option<magic::Magic> {
    if cell.kind != CellKind::Code || cell.head.is_empty() {
        return None;
    }
    let body =
        text.slice(cell.body.start.min(text.len_chars())..cell.body.end.min(text.len_chars()));
    let head: String = body.lines().take(2).map(String::from).collect();
    magic::parse(&head)
}

/// Measures the chars of `cell` that its block shows.
///
/// That is the body less the one blank line after the marker and at most [`HIDDEN_BLANK_LINES`] at the end.
///
/// A bare magic of a language that the picker names, such as `%%latex`, is not shown either.
///
/// The blank lines from a `caret` typed in the cell to its edge stay. The line after the marker also shows while the
/// caret starts the line under it.
///
/// It reads only the first line of the body and the blank chars at its end.
pub(crate) fn editable(text: &Rope, cell: &Cell, caret: Option<usize>) -> Range<usize> {
    let last = cell.body.end.min(text.len_chars());
    let begin = cell.body.start.min(last);
    let at = caret.filter(|at| cell.body.contains(at)).map(|at| at - cell.body.start);
    // The rope breaks lines only at `\n`, so the end of the line that the body starts on is its first `\n`.
    let next = text.char_to_line(begin) + 1;
    let first = (next < text.len_lines()).then(|| text.line_to_char(next) - 1);
    let first = first.filter(|&n| n < last && !cell.head.is_empty()).map(|n| n - begin);
    let blank = first.filter(|&n| text.slice(begin..begin + n).chars().all(char::is_whitespace));
    let start = blank.filter(|&n| at.is_none_or(|at| at > n + 1)).map_or(0, |n| n + 1);
    let picked = cell_magic(text, cell).filter(|magic| magic.picked().is_some());
    let start = picked.map_or(start, |magic| (magic.line.end + 1).min(last - begin).max(start));
    // The blank chars at the end are read backward, with the `\n`s among them from the last.
    let (mut end, mut breaks, mut back) = (last - begin, Vec::new(), text.chars_at(last));
    while end > at.unwrap_or(0).max(start) {
        match back.prev() {
            Some(c) if c.is_whitespace() => end -= 1,
            _ => break,
        }
        if text.char(begin + end) == '\n' {
            breaks.push(end);
        }
    }
    end = breaks.get(HIDDEN_BLANK_LINES + 1).map_or(end, |n| n + 1);
    cell.body.start + start..cell.body.start + end
}

/// The sessions of every open notebook.
#[derive(Default)]
pub(crate) struct NotebookSessions {
    pub(crate) sessions: HashMap<DocId, Session>,
    /// The folder where a `.py` notebook keeps its outputs.
    pub(crate) outputs: Option<std::path::PathBuf>,
    /// The folder of the cache of cells' results.
    pub(crate) results: Option<std::path::PathBuf>,
    /// The [`session::ran`] of each cell's code.
    rans: std::cell::RefCell<HashMap<u64, u64>>,
    /// The document of each markdown cell that the last frame rendered.
    documents: HashMap<u64, ui::code::Document>,
    /// The headings that are folded in each notebook.
    folded: HashMap<DocId, HashSet<CellId>>,
    /// The state of each tab's view of a notebook's cells.
    pub(crate) cells_views: HashMap<ViewId, cells::CellsView>,
    /// The notebook whose moved cells take new ids and where its folded headings now start.
    refold: Option<(DocId, Vec<usize>)>,
    /// The stamp at which each notebook's saved outputs were last read.
    read: HashMap<DocId, (Stamp, work::Work<saved::SavedRuns>)>,
    /// The write of the outputs of each `.py` notebook to its file in the outputs folder.
    writes: HashMap<std::path::PathBuf, work::Work<()>>,
    /// The moves of outputs files that follow notebooks moved on disk, and the removal of those whose notebook is gone.
    tidying: Vec<work::Work<()>>,
    /// The revision of the tabs that the sessions were last reconciled with.
    reconciled: Seen<Revision>,
    /// The folders where a change may change a file that a cell read.
    pub(crate) watched: Arc<Mutex<BTreeSet<String>>>,
    /// The folders of `watched` where the watcher saw a change since the last frame.
    ///
    /// The empty folder is touched where the watcher failed or a stream went live, which compares every file read.
    pub(crate) touched: Arc<Mutex<BTreeSet<String>>>,
    /// The revision of each session that `watched` was last gathered at.
    gathered: Seen<HashMap<DocId, Revision>>,
    /// The keys of the code cells of the notebook that is drawn as code.
    keys: CellKeys,
    /// The run that a key in the tab band requests.
    banded: Option<(Option<usize>, Mode)>,
    /// The cell whose run ⌘⏎, ⇧⏎ or ⌥⏎ requests in the notebook that is drawn as code.
    shortcut: Option<(usize, RunKey)>,
    /// Whether the Variables key in the tab band was pressed.
    variables_key: bool,
    /// The state of the Variables view of each notebook.
    variables_view: variables::VariablesView,
    /// The tabs of tables in kernels.
    tables: table::TableTabs,
}

/// The text that a cell printed.
///
/// A line of a result is colored as Python, and a printed line only at its numbers and at `True`, `False` and `None`.
/// A line that the program colored keeps only its own colors.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Output {
    pub(crate) text: String,
    pub(crate) runs: Vec<lex::ansi::Run>,
    pub(crate) tokens: Vec<(Range<usize>, lex::Token)>,
    /// The images, tables and math that it showed under its text.
    pub(crate) rich: Vec<Rich>,
}

/// An output is hashed by its lengths and rich parts because an output only grows.
impl std::hash::Hash for Output {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (self.text.len(), self.runs.len(), self.tokens.len(), &self.rich).hash(state);
    }
}

impl Output {
    /// Adds `line` on a line of its own.
    fn push(
        &mut self,
        line: &str,
        runs: Vec<lex::ansi::Run>,
        tokens: Vec<(Range<usize>, lex::Token)>,
    ) {
        let at = self.text.len();
        self.text.push_str(line);
        let runs = runs.into_iter().map(|run| lex::ansi::Run {
            start: run.start + at,
            end: run.end + at,
            ..run
        });
        self.runs.extend(runs);
        self.tokens.extend(
            tokens.into_iter().map(|(range, token)| (range.start + at..range.end + at, token)),
        );
    }
}

/// The state that a notebook's session shows in its cells as they are now.
pub(crate) struct Overlay {
    /// The mark of each code cell that ran or waits to.
    pub(crate) marks: Vec<Option<Mark>>,
    /// The stretch of the spine into each cell's key.
    pub(crate) stretches: Vec<Spine>,
    /// The output of the last execution of each cell.
    pub(crate) printed: Vec<Option<Arc<Output>>>,
    /// Why each cell failed.
    pub(crate) failures: Vec<Option<(Option<usize>, String)>>,
    /// The activity of Python.
    pub(crate) activity: Activity,
}

/// The activity of a notebook's Python, in the words that the window's status line gives after the language server.
pub(crate) struct PythonStatus {
    /// The muted words before and after the name of the cell running, and that name.
    pub(crate) words: (String, String, String),
    pub(crate) state: ui::status::SessionState,
}

impl NotebookSessions {
    /// Returns what the status line says of the Python of the notebook `doc`.
    pub(crate) fn python_status(&self, doc: &Doc) -> Option<PythonStatus> {
        let activity = self.sessions.get(&doc.id())?.activity();
        let words = |before: &str, after: String| (before.to_string(), String::new(), after);
        let words = match &activity {
            Activity::Nothing => return None,
            Activity::Starting => words("Starting Python…", String::new()),
            Activity::Idle(python) => {
                let version = python.split('.').take(2).collect::<Vec<_>>().join(".");
                words(&format!("Python {version}"), String::new())
            }
            Activity::Running(id, time) => {
                let after = running_label(*time).map(|t| format!(" ({t})")).unwrap_or_default();
                let cell = doc.cells().iter().find(|c| c.id == *id);
                let name = cell.map(|cell| cell_name(doc.text(), cell)).unwrap_or_default();
                ("Running ".to_string(), name, after)
            }
            Activity::Unstarted => words("Python did not start", String::new()),
            Activity::Exited => words("Python exited", String::new()),
            Activity::Last(at) => words(
                &format!("Last run {}", saved::when(*at, std::time::SystemTime::now())),
                String::new(),
            ),
        };
        let state = match activity {
            Activity::Starting | Activity::Running(..) => ui::status::SessionState::Busy,
            Activity::Unstarted | Activity::Exited => ui::status::SessionState::Failed,
            Activity::Last(_) => ui::status::SessionState::Ended,
            _ => ui::status::SessionState::Ready,
        };
        Some(PythonStatus { words, state })
    }
}

/// Snapshots the code cells of `cells` of `text`.
pub(crate) fn snaps(text: &Rope, cells: &[Cell]) -> Vec<Snap> {
    let code = cells.iter().filter(|c| c.kind == CellKind::Code);
    let snap = |cell: &Cell| {
        let code = chars(text, cell.body.clone());
        let marker = chars(text, cell.marker.clone()).trim_end().to_string();
        Snap {
            id: cell.id,
            line: line(text, cell.body.start),
            ran: session::ran(&code),
            marker,
            code,
        }
    };
    code.map(snap).collect()
}

impl NotebookSessions {
    /// Hashes `cell` of `text` into its [`session::ran`].
    fn ran(&self, text: &Rope, cell: &Cell) -> u64 {
        let mut rans = self.rans.borrow_mut();
        if rans.len() > 4096 {
            rans.clear();
        }
        *rans.entry(cell.hash).or_insert_with(|| session::ran(&chars(text, cell.body.clone())))
    }

    /// Requests a run by `mode` of cell `target` of the notebook `path`.
    pub(crate) fn run(
        &mut self,
        limits: &Limits,
        (root, context): (&Path, Option<&Path>),
        (path, doc, cells): (&FilePath, &Doc, &[Cell]),
        (target, mode): (Option<usize>, Mode),
    ) {
        let file = root.join(path);
        let session = (self.sessions.entry(doc.id()))
            .or_insert_with(|| Session::new(root.to_path_buf(), file.clone(), limits));
        (session.root, session.file, session.kind, session.results) =
            (root.to_path_buf(), file, doc.kind(), self.results.clone());
        session.context = context.map(Path::to_path_buf);
        let mode = if target.is_none() { Mode::All } else { mode };
        let target = target.and_then(|k| cells.get(k)).map(|c| c.id);
        session.run(snaps(doc.text(), cells), target, mode);
    }

    /// Starts `run` in the notebook of `view` and pins its tab.
    pub(crate) fn start(&mut self, window: &mut Window, view: ViewId, run: (Option<usize>, Mode)) {
        window.tabs.typed(view);
        let Some(doc) = window.tabs.doc_in(view) else { return };
        let (folder, file) = (window.folder_of(doc.path()), (doc.path(), doc, doc.cells()));
        let context = window.context(doc.path()).and_then(|c| c.path().map(Path::to_path_buf));
        let place = (folder.as_path(), context.as_deref());
        self.run(&window.shared.limits, place, file, run);
        window.ctx.request_repaint();
    }

    /// Handles what each session's processes sent, and starts what its runs need next.
    ///
    /// Once a notebook has run, it also asks what the cells of its doc, which `docs` gives, bind and read.
    ///
    /// A file that a cell read is compared with its stamp once the watcher sees a change in its folder. Every such file
    /// is compared when the window is focused again, because a file outside the workspace has no watcher.
    pub(crate) fn pump<'d>(
        &mut self,
        ctx: &egui::Context,
        docs: impl Fn(DocId) -> Option<&'d Doc>,
    ) {
        self.pass_touched(ctx);
        for (&id, session) in &mut self.sessions {
            session.pump(ctx);
            if session.executions.is_empty() {
                continue;
            }
            let Some(doc) = docs(id) else { continue };
            let rans = self.rans.get_mut();
            let text = doc.text();
            let mut ran = |cell: &Cell| {
                *rans
                    .entry(cell.hash)
                    .or_insert_with(|| session::ran(&chars(text, cell.body.clone())))
            };
            let code = doc.cells().iter().filter(|c| c.kind == CellKind::Code);
            let keys: Vec<(&Cell, u64)> = code.map(|cell| (cell, ran(cell))).collect();
            if session.restores() {
                session.adopt(&keys.iter().map(|(cell, ran)| (cell.id, *ran)).collect::<Vec<_>>());
            }
            let missing: Vec<Snap> = (keys.into_iter())
                .filter(|&(_, ran)| session.lacks(ran))
                .map(|(cell, ran)| {
                    let code = chars(text, cell.body.clone());
                    Snap { id: cell.id, line: 0, ran, marker: String::new(), code }
                })
                .collect();
            session.analyze(ctx, &missing);
        }
        self.gather_watched();
    }

    /// Passes the folders that the watcher saw a change in to each session.
    fn pass_touched(&mut self, ctx: &egui::Context) {
        let touched = std::mem::take(&mut *work::lock(&self.touched));
        let back = ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true)));
        if back || !touched.is_empty() {
            let all = back || touched.contains("");
            self.sessions.values_mut().for_each(|session| session.mark_stale(&touched, all));
        }
    }

    /// Keeps the folders that the watcher passes on to the sessions current with the files that their cells read.
    fn gather_watched(&mut self) {
        let revisions = self.sessions.iter().map(|(id, session)| (*id, session.revision)).collect();
        if self.gathered.changed(revisions) {
            let folders = self.sessions.values().flat_map(Session::folders);
            let folders: BTreeSet<String> = folders.map(str::to_string).collect();
            let mut watched = work::lock(&self.watched);
            if *watched != folders {
                *watched = folders;
            }
        }
    }

    /// Loads the outputs `saved` into the session of `doc`.
    ///
    /// An `.ipynb` cell's outputs are those of the cell at its place. A `.py` notebook's are matched by the hash of the
    /// code that ran, and else by the place among the code cells. A new kernel counts on from the highest count.
    pub(crate) fn restore(
        &mut self,
        limits: &Limits,
        root: &Path,
        doc: &Doc,
        saved: saved::SavedRuns,
    ) {
        if saved.records.is_empty() && !self.sessions.contains_key(&doc.id()) {
            return;
        }
        let (text, path) = (doc.text(), doc.path().clone());
        let code: Vec<usize> =
            (0..doc.cells().len()).filter(|&k| doc.cells()[k].kind == CellKind::Code).collect();
        let rans: Vec<u64> = code.iter().map(|&k| self.ran(text, &doc.cells()[k])).collect();
        let session = (self.sessions.entry(doc.id()))
            .or_insert_with(|| Session::new(root.to_path_buf(), root.join(&path), limits));
        session.kind = doc.kind();
        // The outputs of a file that changed on disk replace those that its cells had.
        doc.cells().iter().for_each(|cell| _ = session.executions.remove(&cell.id));
        let mut taken = vec![false; code.len()];
        let mut placed = Vec::new();
        for record in &saved.records {
            let at = match saved.every_cell {
                true => code.iter().position(|&k| k == record.index),
                false => {
                    let same = |c: usize| !taken[c] && record.ran == Some(rans[c]);
                    (0..code.len())
                        .find(|&c| same(c))
                        .or(Some(record.index).filter(|&c| c < code.len() && !taken[c]))
                }
            };
            if let Some(c) = at {
                taken[c] = true;
                placed.push((c, record));
            }
        }
        for (c, record) in placed {
            let cell = &doc.cells()[code[c]];
            let key = (record.count, record.ran.unwrap_or(rans[c]), line(text, cell.body.start));
            let mut execution =
                Execution::restored(key, (record.state, record.elapsed), record.parts.clone());
            // A file's path was saved from the notebook's folder.
            let notebook = root.join(&path);
            let folder = notebook.parent().unwrap_or(root);
            let file = |f: &kernel::PathStamp| {
                let path = FilePath::from(&*folder.join(&f.path)).to_string();
                kernel::PathStamp { path, ..f.clone() }
            };
            execution.files = record.files.iter().map(file).collect();
            session.restore(cell.id, execution);
        }
        (session.last_run, session.variables) = (saved.last_run, saved.variables.clone());
        (session.synced, session.recorded) = (session.revision, false);
    }

    /// Keeps the saved outputs of the notebooks `docs` current with their sessions.
    ///
    /// A change to the outputs of a file that a codec writes makes it dirty, and its save writes them. A `.py`
    /// notebook's outputs are written to the outputs folder once its run ends.
    pub(crate) fn sync<'d>(
        &mut self,
        (ctx, limits): (&egui::Context, &Limits),
        doc_root: impl Fn(&Doc) -> std::path::PathBuf,
        docs: impl Iterator<Item = &'d mut Doc>,
    ) {
        for doc in docs {
            self.read_saved(ctx, limits, &doc_root(doc), doc);
            let Some(session) = self.sessions.get_mut(&doc.id()) else { continue };
            // A file that a codec writes keeps its outputs, and otherwise they are written once a run ends.
            let inside = Kind::codec(doc.path()).is_some();
            if session.revision == session.synced || session.busy() && !inside {
                continue;
            }
            session.synced = session.revision;
            if inside {
                (session.recorded, doc.extra_changed) = (true, true);
            } else if let Some(folder) = &self.outputs {
                let root = doc_root(doc);
                let path = root.join(doc.path());
                let file = saved::file(folder, &path);
                let code = doc.cells().iter().filter(|c| c.kind == CellKind::Code);
                let write = saved::write_file(
                    ctx,
                    (file.clone(), path),
                    code.map(|cell| record(session, &root, doc, cell)).collect(),
                    saved::metadata(session.last_run, &session.variables),
                );
                self.writes.insert(file, write);
            }
        }
    }

    /// Moves the outputs file of each `.py` notebook in `moves` off the frame, to the name of the notebook's new path.
    fn follow(&mut self, ctx: &egui::Context, moves: &[(FilePath, Option<FilePath>)]) {
        self.tidying.retain_mut(|work| (work.take(), work.outcome().is_none()).1);
        let Some(outputs) = self.outputs.clone() else { return };
        let moves: Vec<(std::path::PathBuf, std::path::PathBuf)> = (moves.iter())
            .filter_map(|(from, to)| Some((from.as_str().into(), to.as_ref()?.as_str().into())))
            .collect();
        if !moves.is_empty() {
            self.tidying.push(work::Work::start(ctx, None, move |_| {
                moves.iter().for_each(|(from, to)| saved::relocate(&outputs, from, to));
                Ok(())
            }));
        }
    }

    /// Removes off the frame the outputs of each notebook that is gone.
    ///
    /// Only the first call of the process removes any.
    pub(crate) fn tidy(&mut self, ctx: &egui::Context) {
        static TIDIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let Some(outputs) = self.outputs.clone() else { return };
        if !TIDIED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            self.tidying.push(work::Work::start(ctx, None, move |_| {
                saved::tidy(&outputs);
                Ok(())
            }));
        }
    }

    /// Reads the outputs that are kept for `doc` whenever the doc takes its file from disk.
    fn read_saved(&mut self, ctx: &egui::Context, limits: &Limits, root: &Path, doc: &Doc) {
        if doc.cells().is_empty() || !paths::on_disk(doc.path()) {
            return;
        }
        let (id, stamp, every_cell) =
            (doc.id(), doc.read_stamp(), Kind::codec(doc.path()).is_some());
        let file = match every_cell {
            true => Some(root.join(doc.path())),
            false => {
                self.outputs.as_ref().map(|outputs| saved::file(outputs, &root.join(doc.path())))
            }
        };
        let Some(file) = file else { return };
        if self.read.get(&id).is_none_or(|(read, _)| *read != stamp) {
            let read =
                move |job: &work::Job<_>| Ok(_ = job.send(saved::read_file(&file, every_cell)));
            self.read.insert(id, (stamp, work::Work::start(ctx, None, read)));
        }
        let saved = self.read.get_mut(&id).and_then(|(_, work)| work.take().pop());
        // A run under way keeps its outputs.
        if let Some(saved) = saved.filter(|_| !self.running(id)) {
            self.restore(limits, root, doc, saved);
        }
    }

    /// Returns an encoder for `doc`.
    pub(crate) fn encoder(&self, root: &Path, doc: &Doc) -> Option<Encode> {
        let codec = Kind::codec(doc.path())?;
        let outputs = self.sessions.get(&doc.id()).filter(|s| s.recorded).map(|session| {
            let cells = doc.cells().iter().map(|cell| record(session, root, doc, cell));
            let metadata =
                session.last_run.map(|_| saved::metadata(session.last_run, &session.variables));
            (cells.collect::<Vec<_>>(), metadata)
        });
        Some(Box::new(move |text, original| {
            let outputs = outputs.map(|(cells, metadata)| Outputs {
                cells: cells
                    .iter()
                    .map(|cell| cell.as_ref().map(saved::CellRecord::json))
                    .collect(),
                metadata,
            });
            (codec.encode)(text, original, outputs.as_ref())
        }))
    }

    /// Starts the notebook `doc` over: its run stops, its Python ends, and every output and count goes.
    pub(crate) fn clear(&mut self, doc: DocId) {
        if let Some(session) = self.sessions.get_mut(&doc) {
            session.clear();
        }
    }

    /// Removes the output of cell `k` of `cells` of the notebook `doc`.
    pub(crate) fn clear_cell(&mut self, doc: DocId, cells: &[Cell], k: usize) {
        if let (Some(session), Some(cell)) = (self.sessions.get_mut(&doc), cells.get(k)) {
            session.clear_cell(cell.id);
        }
    }

    /// Whether a run of the notebook `doc` goes or waits.
    pub(crate) fn running(&self, doc: DocId) -> bool {
        self.sessions.get(&doc).is_some_and(Session::busy)
    }

    /// Whether the notebook `doc` shows any output or count.
    pub(crate) fn shows(&self, doc: DocId) -> bool {
        self.sessions.get(&doc).is_some_and(|s| !s.executions.is_empty() || s.busy())
    }

    /// Stops the run of the notebook `doc`, interrupting the cell running and dropping the runs that wait.
    pub(crate) fn stop(&mut self, doc: DocId) {
        if let Some(session) = self.sessions.get_mut(&doc) {
            session.stop();
        }
    }

    /// Does `pick` for the output of cell `k` of `doc`.
    ///
    /// Copy is done in the menu that picks Copy, from the output that the menu copies.
    pub(crate) fn act(
        &mut self,
        (doc, cells): (&Doc, &[Cell]),
        k: usize,
        pick: RunOutputAction,
    ) -> Option<Mode> {
        match pick {
            RunOutputAction::RunOrStop if self.running(doc.id()) => self.stop(doc.id()),
            RunOutputAction::Run | RunOutputAction::RunOrStop => return Some(Mode::Needed),
            RunOutputAction::RunOnly => return Some(Mode::Only),
            RunOutputAction::RunAbove => return Some(Mode::Above),
            RunOutputAction::RunBelow => return Some(Mode::Below),
            RunOutputAction::Clear => self.clear_cell(doc.id(), cells, k),
            RunOutputAction::Copy | RunOutputAction::OpenAll => {}
        }
        None
    }

    /// Returns what the session of `doc` shows in its cells.
    pub(crate) fn overlay(&self, doc: &Doc, cells: &[Cell]) -> Option<Overlay> {
        let session = self.sessions.get(&doc.id())?;
        let text = doc.text();
        let code: Vec<usize> =
            (0..cells.len()).filter(|&k| cells[k].kind == CellKind::Code).collect();
        let keys: Vec<(CellId, u64)> =
            code.iter().map(|&k| (cells[k].id, self.ran(text, &cells[k]))).collect();
        let (marks, stretches) = session.marks(&keys);
        let mut overlay = Overlay {
            marks: vec![None; cells.len()],
            stretches: vec![Spine::Rest; cells.len()],
            printed: vec![None; cells.len()],
            failures: vec![None; cells.len()],
            activity: session.activity(),
        };
        for ((&k, mark), stretch) in code.iter().zip(marks).zip(stretches) {
            (overlay.marks[k], overlay.stretches[k]) = (mark, stretch);
            let Some(execution) = session.executions.get(&cells[k].id) else { continue };
            let output = Some(Arc::clone(&execution.output));
            overlay.printed[k] = output.filter(|o| !o.text.is_empty() || !o.rich.is_empty());
            overlay.failures[k] = self.failure(text, &cells[k], execution);
        }
        Some(overlay)
    }

    /// Reports how the last run `execution` of `cell` in `text` failed.
    ///
    /// The failure keeps its place in the cell as the cell moves, while the cell still has the line and its code.
    fn failure(
        &self,
        text: &Rope,
        cell: &Cell,
        execution: &Execution,
    ) -> Option<(Option<usize>, String)> {
        let (at, message) = execution.failure.clone()?;
        let now = at.and_then(|at| (at + line(text, cell.body.start)).checked_sub(execution.line));
        let end = line(text, cell.body.end.max(cell.body.start + 1) - 1);
        let ran = execution.ran == self.ran(text, cell);
        Some((now.filter(|&n| ran && n <= end), message))
    }

    /// Returns where the cells of `doc` failed.
    pub(crate) fn diagnostics(&self, doc: &Doc) -> Vec<Diagnostic> {
        let Some(session) = self.sessions.get(&doc.id()) else { return Vec::new() };
        let text = doc.text();
        let code = doc.cells().iter().filter(|cell| cell.kind == CellKind::Code);
        let executed = code.filter_map(|cell| Some((cell, session.executions.get(&cell.id)?)));
        let failed = executed.filter_map(|(cell, execution)| self.failure(text, cell, execution));
        let lines = failed.filter_map(|(line, message)| Some((line?, message)));
        lines.map(|(line, message)| line_failure(text, line, &message)).collect()
    }
}

/// The keys of a notebook's code cells in its code view.
#[derive(Default)]
pub(crate) struct CellKeys {
    /// The line of each key and the place of its band among the editor's bands.
    cells: Vec<(usize, usize, usize)>,
    report: Option<Overlay>,
    /// Whether a run of the notebook goes.
    running: bool,
}

impl Extension for NotebookSessions {
    /// Ends the session and drops the folds and failures of each closed notebook.
    ///
    /// It then takes what each session's processes sent, keeps the saved outputs current, and writes where cells failed.
    fn reconcile(&mut self, window: &mut Window) {
        let (tabs, diagnostics) = (&window.tabs, &mut window.diagnostics);
        if self.reconciled.changed(tabs.revision()) {
            let open = |id: &DocId| tabs.documents.get(*id).is_some();
            self.sessions.retain(|id, session| open(id) || (session.end(), false).1);
            self.folded.retain(|id, _| open(id));
            self.cells_views.retain(|view, _| tabs.tab_by_id(*view).is_some());
            self.read.retain(|id, _| open(id));
            diagnostics.retain(NOTEBOOK, |path| tabs.documents.id(path).is_some());
            self.close_tables(window);
        }
        self.follow(&window.ctx, &window.moves);
        let (tabs, folders) = (&window.tabs, &window.folders);
        self.pump(&window.ctx, |id| tabs.documents.get(id));
        let doc_root =
            |doc: &Doc| crate::workspace::folders::run_folder(folders, doc.path(), doc.project());
        self.sync((&window.ctx, &window.shared.limits), doc_root, window.tabs.docs_mut());
        for doc in window.tabs.docs() {
            let (version, found) = (doc.version(), self.diagnostics(doc));
            let file = FileDiagnostics { version, utf16: false, tallied: false, found };
            window.diagnostics.set(NOTEBOOK, doc.path(), file);
        }
    }

    /// Adds to `editor` the key and the band of each code cell of `doc`.
    ///
    /// A key is at the marker of its cell and runs the notebook through the cell, and its band shows the output.
    fn gutter(
        &mut self,
        ui: &mut Ui,
        (view, doc, at): (ViewId, &Doc, usize),
        editor: &mut CodeEditor,
    ) {
        let (text, running) = (doc.text(), self.running(doc.id()));
        let report = self.overlay(doc, doc.cells());
        let caret = containing(doc.cells(), at);
        let mut cells = Vec::new();
        for (k, cell) in doc.cells().iter().enumerate().filter(|(_, c)| c.kind == CellKind::Code) {
            let range = editable(text, cell, None);
            let first = line(text, cell.marker.start);
            let last = if range.is_empty() { first } else { line(text, range.end) };
            let mark = report.as_ref().and_then(|s| s.marks[k].as_ref());
            let output =
                report.as_ref().is_some_and(|r| r.printed[k].is_some() || r.failures[k].is_some());
            editor.keys.push(run_key(mark, first, (running, output)));
            let (status, faded) =
                (mark.map(|m| (m.shown_state(), m.status())), mark.is_some_and(|m| m.faded));
            cells.push((first, editor.bands.len(), k));
            editor.bands.push(Band {
                lines: first..last + 1,
                current: caret == Some(k),
                status,
                faded,
            });
        }
        // In a notebook's code cell, ⌘⏎, ⇧⏎ and ⌥⏎ run the cell that has the caret, as they do in its cells.
        let focused = ui.memory(|m| m.has_focus(crate::focus::code_view(view).with("code")));
        let cell = caret.filter(|&k| focused && doc.cells()[k].kind == CellKind::Code);
        self.shortcut = cell.and_then(|k| Some((k, ui.input_mut(run_shortcut)?)));
        self.keys = CellKeys { cells, report, running };
    }

    fn printed(&self, doc: &Doc, band: usize) -> Option<output::RunOutput<'_>> {
        let &(_, _, k) = self.keys.cells.iter().find(|c| c.1 == band)?;
        Some(printed(doc.path(), self.keys.report.as_ref()?, k, self.keys.running))
    }

    /// Draws the keys of the notebook `doc` in the tab band.
    ///
    /// The keys stand in both views of a text with cells, and none in a text without them. Run Cell runs the code cell
    /// that has the caret at `caret`, and it is disabled where no code cell has the caret. Stop and Clear act at once.
    /// Variables lists the kernel's names in a tab of the other pane.
    fn band(&mut self, ui: &mut egui::Ui, doc: &Doc, caret: usize) {
        if doc.cells().is_empty() {
            return;
        }
        let (id, running) = (doc.id(), self.running(doc.id()));
        let cell = code_cell(doc.cells(), caret);
        let all = ui::button::run_or_stop(ui, ui::icon::FAST_FORWARD, "Run All", running).clicked();
        let key = |ui: &mut egui::Ui| ui::button::glyphed(ui, ui::icon::PLAY, "Run Cell", None);
        let one = ui.add_enabled(cell.is_some() && !running, key).clicked();
        let clear = |ui: &mut egui::Ui| ui::button::glyphed(ui, ui::icon::BROOM, "Clear", None);
        if ui.add_enabled(self.shows(id), clear).clicked() {
            self.clear(id);
        }
        self.variables_key |=
            ui::button::glyphed(ui, ui::icon::BRACKETS_CURLY, "Variables", None).clicked();
        self.banded = match (all, running) {
            (true, true) => (self.stop(id), None).1,
            (true, false) => Some((None, Mode::All)),
            (false, _) => cell.filter(|_| one).map(|k| (Some(k), Mode::Needed)),
        };
    }

    /// Starts the runs that the keys of `view` and the tab band ask for.
    ///
    /// A key runs the notebook through its cell, and an Option-click runs only the cell.
    fn pressed(&mut self, window: &mut Window, view: ViewId, code: CodePress) -> Option<Effect> {
        // Run Cell goes on as ⇧⏎ does.
        if let Some(run) = self.banded.take() {
            self.start(window, view, run);
            if let (Some(k), Mode::Needed) = run {
                step_caret(window, view, k, RunKey::Next);
            }
        }
        let variables = std::mem::take(&mut self.variables_key)
            .then_some(Effect::Command(crate::window::Command::ShowVariables));
        let only = window.ctx.input(|i| i.modifiers.alt);
        let cells = &self.keys.cells;
        let cell = |at, of: fn(&(usize, usize, usize)) -> usize| cells.iter().find(|c| of(c) == at);
        let (key, block) =
            (|line| Some(cell(line, |c| c.0)?.2), |band| Some(cell(band, |c| c.1)?.2));
        for (k, pick) in output::presses(code, &KEY_PICKS, key, block) {
            let Some(doc) = window.tabs.doc_in(view) else { continue };
            let mode = if pick == RunOutputAction::Run && only {
                Some(Mode::Only)
            } else {
                self.act((doc, doc.cells()), k, pick)
            };
            if let Some(mode) = mode {
                self.start(window, view, (Some(k), mode));
                step_caret(window, view, k, RunKey::Stay);
            }
        }
        if let Some((k, key)) = self.shortcut.take() {
            self.start(window, view, (Some(k), Mode::Needed));
            step_caret(window, view, k, key);
        }
        variables
    }

    /// Shows what the status line says of the Python of the notebook `doc`.
    fn status(&mut self, ui: &mut egui::Ui, window: &mut Window, path: &str) -> Option<Effect> {
        self.item(ui, window, path, false)
    }

    /// Ends every notebook's processes, as the editor quits.
    fn exit(&mut self) {
        self.sessions.values_mut().for_each(Session::end);
    }
}

impl NotebookSessions {
    /// Whether the Python of the notebook `path` starts or runs a cell.
    pub(crate) fn busy(&self, window: &Window, path: &str) -> bool {
        let status = window.tabs.doc(path).and_then(|doc| self.python_status(doc));
        status.is_some_and(|status| status.state == ui::status::SessionState::Busy)
    }

    /// Shows what the status line says of the Python of the notebook `path`, only its ring where `collapsed`.
    ///
    /// - A click on the name of the cell running goes to that cell, and follows its run again.
    /// - An idle kernel in another context than the notebook's offers to restart in the notebook's.
    pub(crate) fn item(
        &mut self,
        ui: &mut egui::Ui,
        window: &mut Window,
        path: &str,
        collapsed: bool,
    ) -> Option<Effect> {
        let doc = window.tabs.doc(path)?;
        let context = window.context(path);
        let current = context.as_ref().and_then(|c| c.path());
        if let Some(session) = self.sessions.get_mut(&doc.id())
            && let Some(stale) = session.stale_context(current)
        {
            let name = |stale: &Path| context.as_ref().and_then(|c| c.contexts.name(stale));
            let (lead, name) = match stale {
                Some(stale) => ("Ran in", name(stale).unwrap_or_default().to_string()),
                None => ("Ran with", crate::system::PYTHON.to_string()),
            };
            if ui::stale_run(ui, lead, &name, "Restart") {
                session.end();
            }
            return None;
        }
        let status = self.python_status(doc)?;
        let (before, name, after) = &status.words;
        let words = (before.as_str(), name.as_str(), after.as_str());
        if ui::status::session(ui, words, status.state, collapsed).clicked()
            && let Some(session) = self.sessions.get_mut(&doc.id())
        {
            session.watch();
            session.scroll_to = session.running_cell();
        }
        None
    }
}

/// Searches `cells` for the code cell that has the caret at `at`.
fn code_cell(cells: &[Cell], at: usize) -> Option<usize> {
    containing(cells, at).filter(|&k| cells[k].kind == CellKind::Code)
}

/// Moves the caret to where `key` goes after the cell `k` of the notebook of `view` drawn as code.
///
/// ⇧⏎ goes into the next cell, ⌥⏎ and ⇧⏎ on the last cell add a cell to go into, and the rest go into the cell.
fn step_caret(window: &mut Window, view: ViewId, k: usize, key: RunKey) {
    window.focus.move_to(Some(view));
    let Some(doc) = window.tabs.doc_in(view) else { return };
    let caret = match key.added(k, doc.cells().len()) {
        Some(at) => {
            let (edits, caret) = cells::added(doc.text(), doc.cells(), at, CellKind::Code);
            let Some(mut text) = window.tabs.text_mut(view) else { return };
            edits.iter().for_each(|(range, inserted)| text.splice(range.clone(), inserted));
            caret
        }
        None if key == RunKey::Next => match cells::neighbor(doc.text(), doc.cells(), k, true) {
            Some((_, caret)) => caret,
            None => return,
        },
        None => match window.tabs.tab_by_id(view).map(|tab| tab.views.text.selection.1) {
            Some(at) if containing(doc.cells(), at) != Some(k) => {
                let Some(cell) = doc.cells().get(k) else { return };
                editable(doc.text(), cell, None).start
            }
            _ => return,
        },
    };
    let Some(doc) = window.tabs.doc_in(view) else { return };
    let line = doc.text().char_to_line(caret);
    let at = (line, caret - doc.text().line_to_char(line));
    // The view keeps its own caret, so the caret goes to the new cell as a reveal.
    window.revealing.request(Some(view), at..at, true);
}

impl RunKey {
    /// Places the cell that the key adds after a run of the cell `k` of `count`.
    pub(crate) fn added(self, k: usize, count: usize) -> Option<usize> {
        match self {
            RunKey::Insert => Some(k + 1),
            RunKey::Next if k + 1 == count => Some(count),
            RunKey::Next | RunKey::Stay => None,
        }
    }
}

/// A key that runs the cell with the caret, and where the caret goes once the run starts.
///
/// Each key runs the cell after the cells that it needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunKey {
    /// ⌘⏎ keeps the caret in the cell.
    Stay,
    /// ⇧⏎ moves to the next cell, or to a new cell after the last.
    Next,
    /// ⌥⏎ adds a cell under it and moves there.
    Insert,
}

/// Consumes the ⌘⏎, ⇧⏎ or ⌥⏎ press of this frame.
pub(crate) fn run_shortcut(input: &mut egui::InputState) -> Option<RunKey> {
    let shortcut = |modifiers| KeyboardShortcut::new(modifiers, Key::Enter);
    match () {
        _ if ui::shortcut::consume(input, &shortcut(Modifiers::COMMAND)) => Some(RunKey::Stay),
        _ if ui::shortcut::consume(input, &shortcut(Modifiers::SHIFT)) => Some(RunKey::Next),
        _ if ui::shortcut::consume(input, &shortcut(Modifiers::ALT)) => Some(RunKey::Insert),
        _ => None,
    }
}

/// The pick of each action of the menu of a cell's key, in the order of [`key_actions`].
pub(crate) const KEY_PICKS: [RunOutputAction; 5] = [
    RunOutputAction::RunOrStop,
    RunOutputAction::RunOnly,
    RunOutputAction::RunAbove,
    RunOutputAction::RunBelow,
    RunOutputAction::Clear,
];

/// Lists in groups the actions of a cell's key menu.
fn key_actions(running: bool, output: bool) -> Vec<Vec<MenuItem>> {
    let run = if running {
        MenuItem::new("Stop", false)
    } else {
        MenuItem { shortcut: Some("⇧⏎".into()), ..MenuItem::new("Run", false) }
    };
    vec![
        vec![
            run,
            MenuItem::new("Run only this cell", running),
            MenuItem::new("Run Above", running),
            MenuItem::new("Run Below", running),
        ],
        vec![MenuItem::new("Clear Cell", running || !output)],
    ]
}

/// The key at `line` that runs a notebook's cell.
///
/// An Option-click runs only that cell. Its menu offers the runs that the menu of the cell's output offers, where
/// `running` says a run goes and `output` says the cell has an output to clear.
pub(crate) fn run_key(
    mark: Option<&Mark>,
    line: usize,
    (running, output): (bool, bool),
) -> LineKey {
    LineKey {
        state: mark.map_or(RunState::Ready, |m| m.state),
        faded: mark.is_some_and(|m| m.faded),
        actions: key_actions(running, output),
        ..LineKey::new(line, "Run Cell")
    }
}

/// Returns what the last execution of cell `k` of `path` printed.
pub(crate) fn printed<'s>(
    path: &str,
    overlay: &'s Overlay,
    k: usize,
    running: bool,
) -> output::RunOutput<'s> {
    let output = overlay.printed.get(k).and_then(Option::as_ref);
    let why = overlay.failures.get(k).and_then(Option::as_ref).map(|(_, why)| why.as_str());
    output::RunOutput {
        id: egui::Id::unique(("output", path, k)),
        text: output.map_or("", |output| &output.text),
        runs: output.map_or(&[], |output| &output.runs),
        tokens: output.map_or(&[], |output| &output.tokens),
        rich: output.map_or(&[], |output| &output.rich),
        why,
        faded: overlay.marks.get(k).and_then(Option::as_ref).is_some_and(|m| m.faded),
        running,
        run: "Run".to_string(),
        cell: true,
    }
}

#[cfg(test)]
mod tests;

//! One notebook's kernel and the runs of its cells.
//!
//! A run of a cell first runs what the cell needs, by a rule of dataflow in the order of the document:
//!
//!   1. for each name that the cell reads, the nearest cell above that binds the name supplies it;
//!   2. that cell runs first unless the cell is current and the kernel's value of the name is the cell's;
//!   3. the cells needed run in the order of the document.
//!
//! A cell is current where the code that it has now passed in this kernel, with inputs that are current too.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use ui::RunState;
use ui::code::Spine;

use super::Output;
use super::kernel::{
    Analysis, ExecuteReply, Failure, Message, PathStamp, Process, Python, Status, Waiter,
};
use crate::filetype::Kind;
use crate::system::Limits;
use crate::system::Revision;
use crate::system::storage::hash;
use crate::system::work::{self, Work};
use crate::views::output::{Rich, ended_label, running_label};
use crate::workspace::FilePath;

/// A cell's id that lasts through edits of its notebook.
pub(crate) type CellId = u64;

/// A code cell and the code that a run reads.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Snap {
    pub(crate) id: CellId,
    /// The line from 0 that its code starts at in the file.
    pub(crate) line: usize,
    /// Its marker line, such as `# %% Load`, and its code.
    pub(crate) marker: String,
    pub(crate) code: String,
    /// The hash of its code without comments and spacing.
    pub(crate) ran: u64,
}

/// The kind of run that is requested.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    /// The cell, after the cells that it needs.
    Needed,
    /// The cell by itself, against the names that the kernel has.
    Only,
    /// Every cell, in a new kernel.
    All,
    /// Every cell above the cell.
    Above,
    /// The cell and every cell below it.
    Below,
    /// The cell and every cell below it through the cell with this id.
    Section(CellId),
}

/// A run that waits for the previous run to end.
#[derive(Debug, Clone)]
struct Request {
    target: Option<CellId>,
    mode: Mode,
    cells: Vec<Snap>,
}

/// A cell's last execution.
#[derive(Debug)]
pub(crate) struct Execution {
    pub(crate) count: u32,
    /// The kernel that ran it, counted from 1.
    pub(crate) kernel: u32,
    pub(crate) ran: u64,
    /// The line from 0 that its code started at.
    pub(crate) line: usize,
    /// The marker line and the code that ran.
    pub(crate) marker: String,
    pub(crate) code: String,
    /// The printed text, which each frame's overlay shares.
    pub(crate) output: std::sync::Arc<Output>,
    /// The failing line from 0 of the file at the time of the run, and the message.
    ///
    /// The line is none where Python itself ended, which no line is known to have caused.
    pub(crate) failure: Option<(Option<usize>, String)>,
    pub(crate) state: RunState,
    pub(crate) started: Instant,
    pub(crate) elapsed: Option<Duration>,
    /// The cell and the count of the execution that bound each name that it read.
    pub(crate) inputs: HashMap<String, (CellId, u32)>,
    /// The parts that it printed and showed.
    pub(crate) parts: Vec<Part>,
    /// Whether it is from a session before the notebook was opened.
    pub(crate) restored: bool,
    /// The files that the cell read and the folders that the cell listed.
    pub(crate) files: Vec<PathStamp>,
    /// Whether the cell stays out of the cache because it wrote a file or opened a socket or a database.
    pub(crate) effects: bool,
    /// Whether its names were loaded from the cache rather than run.
    pub(crate) cached: bool,
    printing: Printing,
}

/// A piece of what a cell's execution printed or showed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Part {
    /// Printed text, in pieces that need not end lines.
    Stream(String),
    /// The value that ended the cell, in the text that `pprint` writes.
    Result(String),
    /// A value that `display` showed.
    Display(String),
    /// A failure, and its line from 0 of the cell where the line is known.
    Error(Failure, Option<usize>),
    /// A result or a display with more than text, such as an image or HTML.
    Rich(std::sync::Arc<serde_json::Value>),
}

/// The state of the lines that a cell's output is read into.
#[derive(Debug, Default)]
struct Printing {
    /// The style that the lines read so far leave set.
    reader: lex::ansi::Reader,
    /// The state of the Python lexer after the last line where that line was of a result.
    result: Option<lex::LineState>,
    /// Printed text after the last line break.
    partial: String,
    /// The lines read so far.
    lines: usize,
}

/// The kernel's process and its Python version.
struct Kernel {
    process: Process,
    python: Option<String>,
    /// The context at the kernel's start.
    context: Option<PathBuf>,
}

/// The activity of a notebook's Python.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Activity {
    Nothing,
    Starting,
    /// It runs no cell, with its version.
    Idle(String),
    /// It has not started since the notebook opened, and a saved run last ended at this time.
    Last(SystemTime),
    /// It runs the cell with this name, for this long.
    Running(CellId, Duration),
    /// Python is missing, is too old, or failed as the kernel started.
    Unstarted,
    Exited,
}

/// The run of a cell that its status gives after its count.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Run {
    Done(Duration),
    Running(Duration),
    Waiting,
    Edited,
    Stale,
    Stopped,
    Cached,
}

/// A code cell's mark.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mark {
    pub(crate) count: Option<u32>,
    pub(crate) run: Run,
    /// The state of its last execution.
    pub(crate) state: RunState,
    /// Whether its output may no longer match its code.
    pub(crate) faded: bool,
    /// The names whose change left the cell stale.
    pub(crate) cause: Vec<(String, Option<CellId>)>,
    /// The files that it read which changed since.
    pub(crate) files: Vec<String>,
}

impl Mark {
    /// The status at the end of its cell, such as `[7] 1.4s`, `[*] waiting` or `[7] stale`.
    pub(crate) fn status(&self) -> String {
        let count = self.count.map_or("[*]".to_string(), |n| format!("[{n}]"));
        let label = match &self.run {
            Run::Done(time) => ended_label(*time),
            Run::Running(time) => running_label(*time).unwrap_or_default(),
            Run::Waiting => "waiting".to_string(),
            Run::Edited => "edited".to_string(),
            Run::Stale => "stale".to_string(),
            Run::Stopped => "stopped".to_string(),
            Run::Cached => "cached".to_string(),
        };
        match label.is_empty() {
            true => count,
            false => format!("{count} {label}"),
        }
    }

    /// Picks the state that its status shows.
    pub(crate) fn shown_state(&self) -> RunState {
        match self.run {
            Run::Running(_) => RunState::Running,
            Run::Stale => RunState::Changed,
            Run::Waiting | Run::Edited | Run::Stopped => RunState::Ready,
            Run::Done(_) | Run::Cached => self.state,
        }
    }
}

/// A deleted cell whose names are still in the kernel.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ghost {
    pub(crate) id: CellId,
    pub(crate) names: Vec<String>,
    /// The marker line and the code that ran, and the line from 0 that the code started at then.
    pub(crate) marker: String,
    pub(crate) code: String,
    pub(crate) line: usize,
}

/// The cells of the latest run, for the spine.
#[derive(Debug, Clone, Default)]
struct Latest {
    cells: HashSet<CellId>,
    /// The cell that ran last.
    last: Option<CellId>,
}

#[derive(Default)]
pub(crate) struct Session {
    kernel: Option<Kernel>,
    /// The process that answers what cells bind and read.
    analyzer: Option<Process>,
    analyses: HashMap<u64, Analysis>,
    requested: HashSet<u64>,
    /// The kernels started so far.
    kernels: u32,
    /// The highest execution count so far.
    count: u32,
    pub(crate) executions: HashMap<CellId, Execution>,
    /// The cell and the count of the execution that last bound each name in the kernel.
    bound: HashMap<String, (CellId, u32)>,
    queue: VecDeque<Request>,
    /// The cells of the run at the front that are still to run.
    ///
    /// Each comes with the names that it binds and the cache file that stands in for running the cell.
    planned: VecDeque<(Snap, Vec<String>, Option<PathBuf>)>,
    /// The cell running, with what it binds.
    running: Option<(CellId, Vec<String>)>,
    latest: Latest,
    /// When Stop interrupted the cell that is running.
    interrupted: Option<Instant>,
    /// How Python ended without being asked to, [`Activity::Unstarted`] or [`Activity::Exited`].
    exited: Option<Activity>,
    /// The folder of the workspace, and the notebook's path within it and in full.
    pub(crate) root: PathBuf,
    pub(crate) file: PathBuf,
    /// The notebook's kind.
    pub(crate) kind: Option<Kind>,
    /// The context of the notebook that the next Python starts in, such as an environment.
    pub(crate) context: Option<PathBuf>,
    /// The cell whose failure the view goes to.
    pub(crate) jump: Option<CellId>,
    /// Whether the view still follows the last requested run.
    ///
    /// While it is true, a followed run keeps its running cell in view, and a failure is shown once the run ends.
    pub(crate) watching: bool,
    /// Whether the run going keeps its running cell in view, as Run All, Run Above and Run Below do.
    pub(crate) following: bool,
    /// The cell that a run scrolls into view when the cell is off screen.
    pub(crate) scroll_to: Option<CellId>,
    /// The last version that Python reported.
    python: Option<String>,
    /// A count that each change to the executions raises.
    pub(crate) revision: Revision,
    /// The revision that the saved outputs of the session's document are of.
    pub(crate) synced: Revision,
    /// Whether the executions changed since they were read with the file, so that a save of an `.ipynb` writes them.
    pub(crate) recorded: bool,
    /// When a cell last ended, in this session or in the one that the outputs were saved by.
    pub(crate) last_run: Option<SystemTime>,
    /// Each name in the kernel's namespace as it last answered.
    pub(crate) variables: Vec<super::kernel::Variable>,
    /// A count that each new answer of `variables` raises.
    pub(crate) inspections: u32,
    /// The members of names that were requested since the kernel last listed `variables`.
    ///
    /// A member is keyed by its name and the place of a member at each step, and is none until the kernel replies.
    members: HashMap<(String, Vec<usize>), Option<super::kernel::Variable>>,
    /// The requests for a table's rows that wait on their replies.
    waiting: super::kernel::Waiting,
    /// A deleted cell's code that is restored as a new cell.
    restoring: Option<(CellId, u64)>,
    /// The folder of the cache of results.
    pub(crate) results: Option<PathBuf>,
    /// The files that a cell read which changed since.
    changed_files: HashSet<String>,
    /// The files that a cell read whose stamps are to be compared again, because a change was seen in their folders.
    due: HashSet<String>,
    /// The comparison that runs off the frame.
    comparing: Option<Work<Vec<Restamp>>>,
    /// The Python that a result's key names, found once for each kernel.
    interpreter: Option<String>,
    /// The time that a cell runs before its bindings are cached.
    pub(crate) cache_after: Duration,
    cache_size: u64,
    /// When the cache of results is next trimmed.
    evict_at: Option<Instant>,
    /// The trim of the cache of results that is going.
    evicting: Option<work::Work<()>>,
    /// The cells of the run that is going.
    run_cells: Vec<Snap>,
    /// The files that the code of each [`ran`] read when it last ran.
    read: HashMap<u64, Vec<PathStamp>>,
}

/// A file that a cell read, and its stamp now.
type Restamp = (String, Option<PathStamp>);

/// Hashes `code` without its comments and the spacing that Python ignores.
///
/// Spacing inside a line is dropped where it does not part two words, and blank lines are dropped. Indentation stays.
pub(crate) fn ran(code: &str) -> u64 {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let (mut state, mut normalized) = (lex::LineState::default(), String::new());
    for line in code.split('\n') {
        let lexed = Kind::Python.lang().map(|python| lex::line(python, state, line));
        let (tokens, next) = lexed.unwrap_or((Vec::new(), state));
        state = next;
        let kind = |at: usize| tokens.iter().find(|(r, _)| r.contains(&at)).map(|(_, t)| *t);
        let indent = line.len() - line.trim_start().len();
        let (mut text, mut space) = (line[..indent].to_string(), false);
        for (at, c) in line.char_indices().skip_while(|(at, _)| *at < indent) {
            match kind(at) {
                Some(lex::Token::Comment) => continue,
                Some(lex::Token::String | lex::Token::Docstring) => {}
                _ if c.is_whitespace() => {
                    space = true;
                    continue;
                }
                _ => {}
            }
            if space && text.chars().next_back().is_some_and(word) && word(c) {
                text.push(' ');
            }
            space = false;
            text.push(c);
        }
        if !text.trim().is_empty() {
            normalized.push_str(&text);
            normalized.push('\n');
        }
    }
    hash(normalized.as_bytes())
}

impl Session {
    pub(crate) fn new(root: PathBuf, file: PathBuf, limits: &Limits) -> Session {
        let (cache_after, cache_size) = (CACHE_AFTER, limits.disk_budget);
        Session { root, file, cache_after, cache_size, ..Session::default() }
    }

    /// The Python that the session's next process starts.
    fn python(&self) -> Python {
        Python::new(self.kind, (&self.root, self.context.as_deref()))
    }

    /// The context that the idle kernel started in if it is not `current`.
    pub(crate) fn stale_context(&self, current: Option<&Path>) -> Option<Option<&Path>> {
        let kernel = self.kernel.as_ref().filter(|_| self.running.is_none())?;
        (kernel.context.as_deref() != current).then_some(kernel.context.as_deref())
    }

    /// Requests a run of `target` by `mode` over `cells`.
    pub(crate) fn run(&mut self, cells: Vec<Snap>, target: Option<CellId>, mode: Mode) {
        self.exited = None;
        // An analyzer that ended may start now, as once a person installs Python or picks another environment.
        if self.analyzer.take_if(|analyzer| analyzer.outcome().is_some()).is_some() {
            self.requested.clear();
        }
        self.watching = true;
        // A cell run with what it needs is watched in its own place.
        self.following |= matches!(mode, Mode::All | Mode::Above | Mode::Below | Mode::Section(_));
        if matches!(mode, Mode::Needed | Mode::Only) {
            self.scroll_to = target;
        }
        self.queue.push_back(Request { target, mode, cells });
    }

    /// Hands the view back to the reader, who scrolled, clicked or typed, and stops following the run and its failure.
    pub(crate) fn release(&mut self) {
        (self.watching, self.following, self.jump, self.scroll_to) = (false, false, None, None);
    }

    /// The cell that last bound `name` in the kernel.
    pub(crate) fn binder(&self, name: &str) -> Option<CellId> {
        self.bound.get(name).map(|(id, _)| *id)
    }

    /// Looks up the member at the places of `path` below the name `name`.
    ///
    /// The member is none until the kernel replies.
    pub(crate) fn member(&self, name: &str, path: &[usize]) -> Option<&super::kernel::Variable> {
        self.members.get(&(name.to_string(), path.to_vec()))?.as_ref()
    }

    /// Requests the member of [`Session::member`] from the kernel unless the member was requested already.
    pub(crate) fn ask_member(&mut self, name: &str, path: &[usize]) {
        let key = (name.to_string(), path.to_vec());
        if !self.members.contains_key(&key)
            && let Some(kernel) = &self.kernel
        {
            kernel.process.members(name, path);
            self.members.insert(key, None);
        }
    }

    /// Makes a way to request the rows of the kernel's tables.
    ///
    /// A session without a kernel has none.
    pub(crate) fn fetcher(&self) -> Option<super::kernel::Fetcher> {
        Some(self.kernel.as_ref()?.process.fetcher(&self.waiting))
    }

    /// Whether a kernel runs, so that its names are those of this session rather than of a saved one.
    pub(crate) fn live(&self) -> bool {
        self.kernel.is_some()
    }

    /// The cell running.
    pub(crate) fn running_cell(&self) -> Option<CellId> {
        self.running.as_ref().map(|(id, _)| *id)
    }

    /// Follows the run going again.
    pub(crate) fn watch(&mut self) {
        (self.watching, self.following) = (true, self.busy());
    }

    /// Loads into the cell `id` an earlier session's execution and counts on from it.
    ///
    /// The files that the execution read are compared with their stamps now, as they may have changed since.
    pub(crate) fn restore(&mut self, id: CellId, execution: Execution) {
        self.count = self.count.max(execution.count);
        self.read.entry(execution.ran).or_insert_with(|| execution.files.clone());
        self.due.extend(execution.files.iter().map(|f| f.path.clone()));
        self.executions.insert(id, execution);
        self.revision.bump();
    }

    /// The deleted cells whose names are still in the kernel.
    pub(crate) fn ghosts(&self, ids: &HashSet<CellId>) -> Vec<Ghost> {
        let mut ghosts: Vec<Ghost> = Vec::new();
        let mut names: Vec<(&String, CellId)> = (self.bound.iter())
            .filter(|(_, (id, _))| !ids.contains(id))
            .map(|(name, (id, _))| (name, *id))
            .collect();
        names.sort();
        for (name, id) in names {
            match ghosts.iter_mut().find(|g| g.id == id) {
                Some(ghost) => ghost.names.push(name.clone()),
                None => {
                    let Some(execution) = self.executions.get(&id) else { continue };
                    let (marker, code) = (execution.marker.clone(), execution.code.clone());
                    ghosts.push(Ghost {
                        id,
                        names: vec![name.clone()],
                        marker,
                        code,
                        line: execution.line,
                    });
                }
            }
        }
        ghosts.sort_by_key(|g| g.line);
        ghosts
    }

    /// Deletes from the kernel the names that the deleted cell `id` bound.
    pub(crate) fn forget(&mut self, id: CellId) {
        let names: Vec<String> = (self.bound.iter())
            .filter(|(_, (by, _))| *by == id)
            .map(|(name, _)| name.clone())
            .collect();
        if let Some(kernel) = &self.kernel {
            kernel.process.forget(&names);
            kernel.process.inspect();
        }
        names.iter().for_each(|name| _ = self.bound.remove(name));
        self.revision.bump();
    }

    /// Notes that the deleted cell `id` is being restored, so that the cell of its code takes over its names.
    pub(crate) fn restoring(&mut self, id: CellId) {
        self.restoring = self.executions.get(&id).map(|e| (id, e.ran));
    }

    /// Whether a deleted cell is being restored.
    pub(crate) fn restores(&self) -> bool {
        self.restoring.is_some()
    }

    /// Moves the execution and the names of the deleted cell onto a restored cell.
    ///
    /// The restored cell is the first of `cells` with the code of the cell being restored and no execution of its own.
    pub(crate) fn adopt(&mut self, cells: &[(CellId, u64)]) {
        let Some((from, ran)) = self.restoring else { return };
        let Some(&(to, _)) =
            cells.iter().find(|(id, r)| *r == ran && !self.executions.contains_key(id))
        else {
            return;
        };
        self.restoring = None;
        let Some(execution) = self.executions.remove(&from) else { return };
        self.executions.insert(to, execution);
        let rename = |(id, _): &mut (CellId, u32)| {
            if *id == from {
                *id = to;
            }
        };
        self.bound.values_mut().for_each(rename);
        let inputs = self.executions.values_mut().flat_map(|e| e.inputs.values_mut());
        inputs.for_each(rename);
        self.revision.bump();
    }

    /// Lists the stamps of the files and folders that the cells read.
    fn read_files(&self) -> impl Iterator<Item = &PathStamp> {
        self.executions.values().filter(|e| !e.cached).flat_map(|e| &e.files)
    }

    /// The folders where a change may change a file that a cell read.
    ///
    /// They are the folders of the files read and the folders that a cell listed.
    pub(crate) fn folders(&self) -> impl Iterator<Item = &str> {
        self.read_files().flat_map(|f| [crate::workspace::paths::parent(&f.path), &f.path[..]])
    }

    /// Marks each file that a cell read in one of the folders `touched` to be compared again, or every one where `all`.
    pub(crate) fn mark_stale(&mut self, touched: &BTreeSet<String>, all: bool) {
        let parent = crate::workspace::paths::parent;
        let inside =
            |f: &&PathStamp| all || touched.contains(parent(&f.path)) || touched.contains(&f.path);
        let due: Vec<String> = self.read_files().filter(inside).map(|f| f.path.clone()).collect();
        self.due.extend(due);
    }

    /// Collects the stamps that the running comparison found.
    fn compare(&mut self, ctx: &egui::Context) {
        let found: HashMap<String, Option<PathStamp>> =
            work::poll(&mut self.comparing).0.into_iter().flatten().collect();
        if !found.is_empty() {
            let differs =
                |f: &PathStamp| found.get(&f.path).is_some_and(|now| now.as_ref() != Some(f));
            let differing: HashSet<String> =
                self.read_files().filter(|f| differs(f)).map(|f| f.path.clone()).collect();
            let mut changed = self.changed_files.clone();
            changed.retain(|path| !found.contains_key(path));
            changed.extend(differing);
            if changed != self.changed_files {
                self.changed_files = changed;
                self.revision.bump();
            }
        }
        if self.comparing.is_some() || self.due.is_empty() {
            return;
        }
        let due = std::mem::take(&mut self.due);
        self.comparing = Some(Work::start(ctx, None, move |job| {
            let stamps = due.into_iter().map(|path| {
                let now = PathStamp::now(&path);
                (path, now)
            });
            job.send(stamps.collect());
            Ok(())
        }));
    }

    /// Pickles into the cache what the cell `id` of the run going bound.
    fn store(&mut self, id: CellId) {
        let Some(folder) = self.results.clone() else { return };
        let Some(k) = self.run_cells.iter().position(|c| c.id == id) else { return };
        let cells = std::mem::take(&mut self.run_cells);
        let keys: Vec<(CellId, u64)> = cells.iter().map(|c| (c.id, c.ran)).collect();
        let flow = Flow::new(self, &keys);
        let python = self.interpreter();
        let key = flow.key((self, &python), k, &mut vec![None; cells.len()]);
        let pure = self.analysis(cells[k].ran).is_some_and(|a| a.pure);
        let names: Vec<String> = flow.binds[k].iter().cloned().collect();
        self.run_cells = cells;
        let (Some(key), true, Some(kernel)) = (key, pure, &self.kernel) else { return };
        kernel.process.store(id, &names, &folder.join(format!("{key:016x}.pickle")));
        // The store lands first, so that the newest result is never the one that goes.
        self.evict_at = Some(Instant::now() + EVICT_AFTER);
    }

    /// Sweeps the caches off the frame, among them the cache of results.
    fn trim_cache(&mut self, ctx: &egui::Context) {
        let due = self.evict_at.is_some_and(|at| Instant::now() >= at);
        let Some(folder) = self.results.clone().filter(|_| due) else { return };
        self.evict_at = None;
        crate::system::caches::shelve(folder);
        self.evicting = Some(crate::system::caches::sweep(ctx, self.cache_size));
    }

    /// Whether a run goes or waits.
    pub(crate) fn busy(&self) -> bool {
        self.running.is_some() || !self.planned.is_empty() || !self.queue.is_empty()
    }

    /// Returns how long the cell running has run.
    pub(crate) fn running_for(&self) -> Option<Duration> {
        let (id, _) = self.running.as_ref()?;
        Some(self.executions.get(id)?.started.elapsed())
    }

    /// Stops the run: the cell running is interrupted, and the runs that wait are dropped.
    pub(crate) fn stop(&mut self) {
        (self.queue, self.planned) = (VecDeque::new(), VecDeque::new());
        if let Some(kernel) = &self.kernel
            && self.running.is_some()
        {
            kernel.process.interrupt();
            self.interrupted.get_or_insert_with(Instant::now);
        }
    }

    /// Starts over: the run stops, Python ends, and every output and count goes.
    pub(crate) fn clear(&mut self) {
        self.end_kernel();
        (self.queue, self.planned, self.running) = (VecDeque::new(), VecDeque::new(), None);
        (self.executions, self.count, self.latest) = (HashMap::new(), 0, Latest::default());
        (self.exited, self.jump, self.last_run) = (None, None, None);
        self.revision.bump();
    }

    /// Removes the output of the cell `id`, and keeps the kernel's names.
    pub(crate) fn clear_cell(&mut self, id: CellId) {
        if let Some(execution) = self.executions.get_mut(&id) {
            (execution.output, execution.failure) = (std::sync::Arc::default(), None);
            (execution.parts, execution.printing) = (Vec::new(), Printing::default());
            if self.jump == Some(id) {
                self.jump = None;
            }
            self.revision.bump();
        }
    }

    /// Ends Python and every process of the session.
    pub(crate) fn end(&mut self) {
        self.stop();
        self.end_kernel();
        if let Some(mut analyzer) = self.analyzer.take() {
            analyzer.kill();
        }
    }

    fn end_kernel(&mut self) {
        if let Some(mut kernel) = self.kernel.take() {
            kernel.process.kill();
        }
        self.interpreter = None;
        self.bound.clear();
        self.members.clear();
        // The requests that still wait end without a reply.
        self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner).1.clear();
        self.interrupted = None;
        if let Some((id, _)) = self.running.take()
            && let Some(execution) = self.executions.get_mut(&id)
        {
            execution.state = RunState::Stopped;
            execution.elapsed = Some(execution.started.elapsed());
        }
    }

    /// Handles what the processes sent, and starts what the runs need next.
    pub(crate) fn pump(&mut self, ctx: &egui::Context) {
        if let Some(analyzer) = &mut self.analyzer {
            for message in analyzer.take() {
                if let Message::Analyzed(found) = message {
                    self.analyses.extend(found);
                }
            }
        }
        let messages = self.kernel.as_mut().map(|k| k.process.take()).unwrap_or_default();
        // A table's rows reach its tab through a channel, which the tab reads as it draws.
        if messages.iter().any(|message| matches!(message, Message::Rows(..) | Message::Slices(..)))
        {
            ctx.request_repaint();
        }
        messages.into_iter().for_each(|message| self.read(message));
        if let Some(outcome) = self.kernel.as_ref().and_then(|k| k.process.outcome()) {
            let why = match outcome {
                work::Outcome::Failed(why) => why.clone(),
                _ => "Python exited".to_string(),
            };
            let started = self.kernel.as_ref().is_some_and(|k| k.python.is_some());
            let stopped = self.interrupted.is_some();
            let running = self.running.as_ref().map(|(id, _)| *id);
            self.end_kernel();
            // A Python that exits because its cell was stopped did not fail.
            if !stopped {
                if let Some(execution) = running.and_then(|id| self.executions.get_mut(&id)) {
                    execution.flush();
                    execution.failure.get_or_insert((None, why));
                    execution.state = RunState::Failed;
                }
                self.exited = Some(if started { Activity::Exited } else { Activity::Unstarted });
            }
            (self.queue, self.planned) = (VecDeque::new(), VecDeque::new());
        }
        let grace = work::limits(ctx).stop_grace;
        if self.interrupted.is_some_and(|at| at.elapsed() >= grace) {
            self.end_kernel();
        } else if self.interrupted.is_some() {
            ctx.request_repaint_after(grace);
        }
        self.compare(ctx);
        if self.running.is_none() && self.planned.is_empty() {
            self.plan(ctx);
        }
        if self.running.is_none() {
            self.next(ctx);
        }
        if self.running.is_some() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        self.trim_cache(ctx);
        // A followed run that ends shows its last cell with all that it printed, which ended after the cell did.
        if self.following && !self.busy() {
            self.scroll_to = self.latest.last;
        }
        self.following &= self.busy();
    }

    /// Sends the analyzer each of `cells` whose analysis is unknown, starting the analyzer on first need.
    pub(crate) fn analyze(&mut self, ctx: &egui::Context, cells: &[Snap]) {
        let missing: Vec<(u64, String)> =
            (cells.iter()).filter(|c| self.lacks(c.ran)).map(|c| (c.ran, c.code.clone())).collect();
        if missing.is_empty() {
            return;
        }
        let dir = self.file.parent().unwrap_or(&self.root).to_path_buf();
        if self.analyzer.is_none() {
            self.analyzer = Some(Process::start(ctx, &self.python(), &dir));
        }
        let Some(analyzer) = &self.analyzer else { return };
        analyzer.analyze(&missing);
        self.requested.extend(missing.iter().map(|(key, _)| *key));
    }

    /// Resolves the path and the modified time of the notebook's Python.
    ///
    /// It is found again only once the kernel ends, and a result of one Python is never loaded into another.
    fn interpreter(&mut self) -> String {
        let (python, root) = (self.python(), &self.root);
        let found = || {
            let python = PathBuf::from(python.program);
            // A project's own Python is a link to a shared one, so its own path tells two environments apart.
            let real = dunce::canonicalize(&python).ok().filter(|_| !python.starts_with(root));
            let real = real.unwrap_or(python);
            let changed = std::fs::metadata(&real).and_then(|m| m.modified()).ok();
            let since = changed.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
            format!("{}\0{}", FilePath::from(&real), since.map_or(0, |d| d.as_nanos()))
        };
        self.interpreter.get_or_insert_with(found).clone()
    }

    /// Whether the code whose [`ran`] is `ran` is still to be analyzed.
    pub(crate) fn lacks(&self, ran: u64) -> bool {
        !self.analyses.contains_key(&ran) && !self.requested.contains(&ran)
    }

    /// Recalls the analyzer's answer for the code whose [`ran`] is `ran`.
    fn analysis(&self, ran: u64) -> Option<&Analysis> {
        self.analyses.get(&ran)
    }

    /// Whether every one of `cells` is analyzed, or the analyzer has ended so that none will be.
    fn analyzed(&self, cells: &[Snap]) -> bool {
        let ended = self.analyzer.as_ref().is_some_and(|a| a.outcome().is_some());
        ended || cells.iter().all(|c| self.analyses.contains_key(&c.ran))
    }

    /// Plans the run at the front of the queue once its cells are analyzed.
    fn plan(&mut self, ctx: &egui::Context) {
        let Some(request) = self.queue.front() else { return };
        if !self.analyzed(&request.cells) {
            let cells = request.cells.clone();
            self.analyze(ctx, &cells);
            return;
        }
        let Some(request) = self.queue.pop_front() else { return };
        self.run_cells = request.cells.clone();
        let keys: Vec<(CellId, u64)> = request.cells.iter().map(|c| (c.id, c.ran)).collect();
        let flow = Flow::new(self, &keys);
        let at = request.target.and_then(|id| request.cells.iter().position(|c| c.id == id));
        let last = request.cells.len();
        let chosen: BTreeSet<usize> = match (request.mode, at) {
            (Mode::All, _) => {
                self.end_kernel();
                (0..last).collect()
            }
            (Mode::Only, Some(k)) => BTreeSet::from([k]),
            (Mode::Needed, Some(k)) => flow.needed(self, BTreeSet::from([k])),
            (Mode::Above, Some(k)) => (0..k).collect(),
            (Mode::Below, Some(k)) => flow.needed(self, (k..last).collect()),
            (Mode::Section(end), Some(k)) => {
                flow.needed(self, (k..=through(&request.cells, k, end)).collect())
            }
            (_, None) => BTreeSet::new(),
        };
        // A cell that runs as the input of another loads its names where the cache has them, and a cell asked for by
        // itself always runs.
        let cached = matches!(request.mode, Mode::Needed | Mode::Below | Mode::Section(_));
        let end = match request.mode {
            Mode::Below => Some(last),
            Mode::Section(end) => at.map(|k| through(&request.cells, k, end) + 1),
            _ => None,
        };
        let mut keys = vec![None; last];
        let python = match self.results.is_some() && cached {
            true => self.interpreter(),
            false => String::new(),
        };
        let mut cache = |k: usize| {
            let targeted = at.is_some_and(|at| k == at || end.is_some_and(|end| k > at && k < end));
            let folder = self.results.as_ref().filter(|_| cached && !targeted)?;
            let key = flow.key((self, &python), k, &mut keys)?;
            let file = folder.join(format!("{key:016x}.pickle"));
            file.exists().then_some(file)
        };
        let planned: VecDeque<_> = (chosen.into_iter())
            .map(|k| (request.cells[k].clone(), flow.binds[k].iter().cloned().collect(), cache(k)))
            .collect();
        self.planned = planned;
        self.latest = Latest::default();
    }

    /// Starts the next cell planned, and Python first where it is not running.
    fn next(&mut self, ctx: &egui::Context) {
        let Some((snap, binds, cache)) = self.planned.pop_front() else { return };
        if self.kernel.is_none() {
            let dir = self.file.parent().unwrap_or(&self.root).to_path_buf();
            let process = Process::start(ctx, &self.python(), &dir);
            let context = self.context.clone();
            self.kernel = Some(Kernel { process, python: None, context });
            (self.kernels, self.bound, self.exited) = (self.kernels + 1, HashMap::new(), None);
        }
        let Some(kernel) = &self.kernel else { return };
        // A module of the workspace that a cell imported and that changed since is imported again.
        let modules: Vec<String> = (self.executions.get(&snap.id).into_iter())
            .flat_map(|e| &e.files)
            .filter(|f| f.path.ends_with(".py") && self.changed_files.contains(&f.path))
            .map(|f| f.path.clone())
            .collect();
        if !modules.is_empty() {
            kernel.process.reload(&modules);
        }
        // A cell loaded from the cache keeps what it last printed.
        let before = self.executions.get(&snap.id).filter(|e| e.ran == snap.ran && cache.is_some());
        let parts = before.map(|e| e.parts.clone()).unwrap_or_default();
        self.count += 1;
        let reads = self.analysis(snap.ran).map(|a| a.reads.clone()).unwrap_or_default();
        let inputs = reads.iter().filter_map(|r| Some((r.clone(), *self.bound.get(r)?))).collect();
        let file = FilePath::from(&self.file);
        let at = (snap.line, snap.code.as_str());
        kernel.process.execute((snap.id, &file), at, self.count, cache.as_deref());
        let mut execution = Execution {
            kernel: self.kernels,
            marker: snap.marker.clone(),
            code: snap.code.clone(),
            inputs,
            ..Execution::new((self.count, snap.ran, snap.line), RunState::Running)
        };
        parts.into_iter().for_each(|part| execution.add(part));
        self.executions.insert(snap.id, execution);
        self.latest.cells.insert(snap.id);
        self.latest.last = Some(snap.id);
        self.running = Some((snap.id, binds));
    }

    /// Applies `message` from the kernel.
    fn read(&mut self, message: Message) {
        match message {
            Message::Hello(python) => {
                if let Some(kernel) = &mut self.kernel {
                    kernel.python = Some(python.clone());
                }
                self.python = Some(python);
            }
            Message::Crash(text) => {
                let running = self.running.as_ref().filter(|_| self.interrupted.is_none());
                if let Some(execution) = running.and_then(|(id, _)| self.executions.get_mut(id)) {
                    execution.add(Part::Stream(text));
                }
            }
            Message::Stream(id, text) => {
                if let Some(execution) = self.executions.get_mut(&id) {
                    execution.add(Part::Stream(text));
                }
            }
            Message::Display(id, text, result) => {
                if let Some(execution) = self.executions.get_mut(&id) {
                    execution.add(if result { Part::Result(text) } else { Part::Display(text) });
                }
            }
            Message::Rich(id, mut output) => {
                if let Some(execution) = self.executions.get_mut(&id) {
                    if output["output_type"] == "execute_result" {
                        output["execution_count"] = execution.count.into();
                    }
                    execution.add(Part::Rich(std::sync::Arc::new(output)));
                }
            }
            Message::Error(id, failure) => {
                if let Some(execution) = self.executions.get_mut(&id) {
                    let line = failure.line.and_then(|n| (n - 1).checked_sub(execution.line));
                    execution.add(Part::Error(failure, line));
                }
            }
            Message::Reply(id, ExecuteReply { status, elapsed, cached, files, effects }) => {
                let binds = match self.running.take() {
                    Some((running, binds)) if running == id => binds,
                    other => {
                        self.running = other;
                        Vec::new()
                    }
                };
                self.interrupted = None;
                let Some(execution) = self.executions.get_mut(&id) else { return };
                execution.flush();
                execution.elapsed = Some(elapsed);
                execution.state = match status {
                    Status::Ok => RunState::Passed,
                    Status::Error => RunState::Failed,
                    Status::Aborted => RunState::Stopped,
                };
                (execution.cached, execution.effects) = (cached, effects);
                if !cached {
                    self.read.insert(execution.ran, files.clone());
                    execution.files = files;
                    execution.files.iter().for_each(|f| _ = self.changed_files.remove(&f.path));
                }
                let count = execution.count;
                let slow =
                    elapsed >= self.cache_after && status == Status::Ok && !cached && !effects;
                if slow {
                    self.store(id);
                }
                binds.into_iter().for_each(|name| _ = self.bound.insert(name, (id, count)));
                // The kernel answers before the next cell of the run starts, so a long run shows its names as it goes.
                if let Some(kernel) = &self.kernel {
                    kernel.process.inspect();
                }
                self.last_run = Some(SystemTime::now());
                self.revision.bump();
                if status != Status::Ok {
                    (self.queue, self.planned) = (VecDeque::new(), VecDeque::new());
                    self.jump = (status == Status::Error && self.watching).then_some(id);
                }
            }
            Message::Analyzed(found) => self.analyses.extend(found),
            Message::Variable(variables) => {
                self.variables = variables;
                self.members.clear();
                self.inspections += 1;
                self.revision.bump();
            }
            Message::Members(name, path, found) => {
                // A member that is gone has no members of its own.
                if let Some(member) = self.members.get_mut(&(name, path)) {
                    *member = Some(found.unwrap_or_default());
                    self.revision.bump();
                }
            }
            Message::Rows(id, found) => {
                if let Some(Waiter::Rows(reply)) = self.waiter(id) {
                    _ = reply.send(found);
                }
            }
            Message::Slices(id, found) => {
                if let Some(Waiter::Slices(reply)) = self.waiter(id) {
                    _ = reply.send(found);
                }
            }
        }
    }

    /// Removes the request `id` from those that wait.
    fn waiter(&self, id: u64) -> Option<Waiter> {
        self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner).1.remove(&id)
    }

    /// Returns what the status line says.
    pub(crate) fn activity(&self) -> Activity {
        match (&self.kernel, &self.running) {
            (Some(_), Some((id, _))) => {
                Activity::Running(*id, self.running_for().unwrap_or_default())
            }
            (Some(Kernel { python: Some(python), .. }), None) => Activity::Idle(python.clone()),
            (Some(_), None) => Activity::Starting,
            (None, _) => match (&self.exited, self.last_run) {
                (Some(exited), _) => exited.clone(),
                (None, Some(at)) if self.executions.values().all(|e| e.restored) => {
                    Activity::Last(at)
                }
                _ => Activity::Nothing,
            },
        }
    }

    /// Computes the mark and the spine of each code cell of `keys`.
    ///
    /// A key is a cell's id and its [`ran`] as the notebook is now. A cell that never ran has no mark.
    ///
    /// A stretch is drawn only between two cells of the latest run, and rests once either is edited or stale.
    pub(crate) fn marks(&self, keys: &[(CellId, u64)]) -> (Vec<Option<Mark>>, Vec<Spine>) {
        let flow = Flow::new(self, keys);
        let waiting: HashSet<CellId> = (self.planned.iter().map(|(snap, ..)| snap.id))
            .chain(self.queue.iter().filter_map(|request| request.target))
            .collect();
        let execution = |k: usize| self.executions.get(&keys[k].0);
        let edited = |k: usize| execution(k).is_some_and(|e| e.ran != keys[k].1);
        let mut causes: Vec<Vec<(String, Option<CellId>)>> = vec![Vec::new(); keys.len()];
        let changed = |k: usize| -> Vec<String> {
            let files = execution(k).into_iter().filter(|e| !e.cached).flat_map(|e| &e.files);
            files.filter(|f| self.changed_files.contains(&f.path)).map(|f| f.path.clone()).collect()
        };
        let files: Vec<Vec<String>> = (0..keys.len()).map(changed).collect();
        for k in 0..keys.len() {
            let Some(ran) = execution(k) else { continue };
            for name in flow.reads(k) {
                let supplier = flow.supplier(k, &name);
                let had = ran.inputs.get(&name).copied();
                let changed = match supplier {
                    // A cell restored from a session before this one recorded no inputs, so only a supplier run or
                    // changed since leaves it stale.
                    Some(s) if ran.restored => {
                        execution(s).is_some_and(|e| !e.restored)
                            || edited(s)
                            || !causes[s].is_empty()
                    }
                    Some(s) => {
                        let now = execution(s).map(|e| (keys[s].0, e.count));
                        had != now || edited(s) || !causes[s].is_empty()
                    }
                    // A name that a deleted cell bound, which the kernel may still hold.
                    None => had.is_some_and(|(id, _)| !flow.ids.contains(&id)),
                };
                if changed {
                    causes[k].push((name, supplier.map(|s| keys[s].0)));
                }
            }
            // A supplier that read a file which changed leaves its readers stale too.
            if causes[k].is_empty() {
                let stale = |s: &usize| !files[*s].is_empty();
                let names = flow
                    .reads(k)
                    .into_iter()
                    .filter(|n| flow.supplier(k, n).as_ref().is_some_and(stale));
                causes[k]
                    .extend(names.map(|n| (n.clone(), flow.supplier(k, &n).map(|s| keys[s].0))));
            }
        }
        let mark = |k: usize| {
            let id = keys[k].0;
            let running = self.running.as_ref().is_some_and(|(r, _)| *r == id);
            let (edited, cause, files) = (edited(k), causes[k].clone(), files[k].clone());
            let run = match execution(k) {
                _ if running => Run::Running(self.running_for().unwrap_or_default()),
                _ if waiting.contains(&id) => Run::Waiting,
                None => return None,
                Some(_) if edited => Run::Edited,
                Some(_) if !cause.is_empty() || !files.is_empty() => Run::Stale,
                Some(Execution { state: RunState::Stopped, .. }) => Run::Stopped,
                Some(Execution { cached: true, .. }) => Run::Cached,
                Some(ran) => Run::Done(ran.elapsed.unwrap_or_default()),
            };
            let finished = !matches!(run, Run::Running(_) | Run::Waiting);
            let count = execution(k).map(|e| e.count).filter(|_| finished);
            let state =
                execution(k).filter(|_| finished || running).map_or(RunState::Ready, |e| e.state);
            let faded = edited || !cause.is_empty() || !files.is_empty();
            Some(Mark { count, faded, run, state, cause, files })
        };
        let marks: Vec<Option<Mark>> = (0..keys.len()).map(mark).collect();
        let ran = |k: usize| {
            self.latest.cells.contains(&keys[k].0) && marks[k].as_ref().is_some_and(|m| !m.faded)
        };
        let stretches = (0..keys.len())
            .map(|k| match k.checked_sub(1).filter(|&above| ran(above) && ran(k)) {
                None => Spine::Rest,
                // Each stretch says how the cell below it went, so only the one into the cell running is in the accent.
                Some(_) => match marks[k].as_ref().map(|m| m.state) {
                    Some(RunState::Passed) => Spine::Passed,
                    Some(RunState::Failed) => Spine::Failed,
                    Some(RunState::Running) => Spine::Running,
                    _ => Spine::Rest,
                },
            })
            .collect();
        (marks, stretches)
    }
}

impl Execution {
    /// Returns an execution that has printed nothing.
    fn new((count, ran, line): (u32, u64, usize), state: RunState) -> Execution {
        Execution {
            count,
            kernel: 0,
            ran,
            line,
            marker: String::new(),
            code: String::new(),
            output: std::sync::Arc::default(),
            failure: None,
            state,
            started: Instant::now(),
            elapsed: None,
            inputs: HashMap::new(),
            parts: Vec::new(),
            restored: false,
            files: Vec::new(),
            effects: false,
            cached: false,
            printing: Printing::default(),
        }
    }

    /// The execution that a session before this one saved.
    ///
    /// The code starts at `line` of the current file, and the run ended as `state` after `elapsed` and printing `parts`.
    pub(crate) fn restored(
        (count, ran, line): (u32, u64, usize),
        (state, elapsed): (RunState, Option<Duration>),
        parts: Vec<Part>,
    ) -> Execution {
        let mut execution =
            Execution { elapsed, restored: true, ..Execution::new((count, ran, line), state) };
        parts.into_iter().for_each(|part| execution.add(part));
        execution.flush();
        execution
    }

    /// Adds `part` to the printed output and draws the part there.
    fn add(&mut self, part: Part) {
        match &part {
            Part::Stream(text) => {
                // The lines are read in one pass and the rest kept after.
                let mut partial = std::mem::take(&mut self.printing.partial);
                partial.push_str(text);
                let mut start = 0;
                while let Some(end) = partial[start..].find('\n').map(|n| start + n) {
                    self.line_of(partial[start..end].trim_end_matches('\r'), false);
                    start = end + 1;
                }
                partial.drain(..start);
                self.printing.partial = partial;
            }
            Part::Result(text) | Part::Display(text) => {
                self.flush();
                text.split('\n').for_each(|line| self.line_of(line, true));
            }
            // An image, a table or math stands for the text that a rich output also has, such as `<Figure size 640x480>`.
            Part::Rich(output) => {
                self.flush();
                match Rich::from_output(output, self.output.text.len()) {
                    Some(rich) => std::sync::Arc::make_mut(&mut self.output).rich.push(rich),
                    None => {
                        let text = super::saved::joined(&output["data"]["text/plain"]);
                        text.split('\n').for_each(|line| self.line_of(line, true));
                    }
                }
            }
            Part::Error(failure, line) => {
                self.flush();
                let traceback = failure.traceback.trim_end_matches('\n');
                let lines = traceback.split('\n').filter(|_| !traceback.is_empty());
                lines.for_each(|line| self.line_of(line, false));
                self.failure = Some((Some(self.line + line.unwrap_or(0)), failure.message.clone()));
            }
        }
        match (self.parts.last_mut(), part) {
            (Some(Part::Stream(last)), Part::Stream(text)) => last.push_str(&text),
            (_, part) => self.parts.push(part),
        }
    }

    /// Ends the printed text that a line break has not ended yet.
    fn flush(&mut self) {
        if !self.printing.partial.is_empty() {
            let line = std::mem::take(&mut self.printing.partial);
            self.line_of(line.trim_end_matches('\r'), false);
        }
    }

    /// Adds the line `raw` to its output.
    fn line_of(&mut self, raw: &str, result: bool) {
        let printing = &mut self.printing;
        let (text, runs) = printing.reader.line(raw);
        let tokens = match (runs.is_empty(), result) {
            (false, _) => Vec::new(),
            (true, true) => {
                let state = printing.result.unwrap_or_default();
                let lexed = Kind::Python.lang().map(|python| lex::line(python, state, &text));
                let (tokens, state) = lexed.unwrap_or((Vec::new(), state));
                printing.result = Some(state);
                // A result that is a string alone on its line is a value, which the lexer would take for a docstring.
                let value = |(range, token)| match token {
                    lex::Token::Docstring => (range, lex::Token::String),
                    _ => (range, token),
                };
                tokens.into_iter().map(value).collect()
            }
            (true, false) => lex::literals(Kind::Python.constants(), &text),
        };
        if !result {
            printing.result = None;
        }
        if printing.lines > 0 {
            std::sync::Arc::make_mut(&mut self.output).text.push('\n');
        }
        printing.lines += 1;
        std::sync::Arc::make_mut(&mut self.output).push(&text, runs, tokens);
    }
}

/// The names that the cells of a run bind and read.
struct Flow {
    ids: Vec<CellId>,
    /// The names that each cell binds.
    binds: Vec<BTreeSet<String>>,
    /// Whether each cell may read any name.
    dynamic: Vec<bool>,
    reads: Vec<Vec<String>>,
    rans: Vec<u64>,
}

impl Flow {
    /// Traces the flow of the cells `keys`.
    fn new(session: &Session, keys: &[(CellId, u64)]) -> Flow {
        let empty = Analysis::default();
        // A cell whose code does not parse binds and reads what it did when it last ran.
        let analysis = |(id, ran): &(CellId, u64)| {
            let ran = session.analysis(*ran).filter(|a| !a.error);
            let before = || session.executions.get(id).and_then(|e| session.analysis(e.ran));
            ran.or_else(before).unwrap_or(&empty)
        };
        let analyses: Vec<&Analysis> = keys.iter().map(analysis).collect();
        let imported: HashSet<&String> = analyses.iter().flat_map(|a| &a.imports).collect();
        let binds = (analyses.iter())
            .map(|a| {
                let mutated = a.mutates.iter().filter(|n| !imported.contains(n));
                a.binds.iter().chain(&a.imports).chain(mutated).cloned().collect()
            })
            .collect();
        Flow {
            ids: keys.iter().map(|(id, _)| *id).collect(),
            binds,
            dynamic: analyses.iter().map(|a| a.dynamic).collect(),
            reads: analyses.iter().map(|a| a.reads.clone()).collect(),
            rans: keys.iter().map(|(_, ran)| *ran).collect(),
        }
    }

    /// The names that cell `k` reads.
    fn reads(&self, k: usize) -> Vec<String> {
        match self.dynamic[k] {
            true => self.binds[..k]
                .iter()
                .flatten()
                .cloned()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            false => self.reads[k].clone(),
        }
    }

    /// The nearest cell above cell `k` that binds `name`.
    fn supplier(&self, k: usize, name: &str) -> Option<usize> {
        (0..k).rev().find(|&s| self.binds[s].contains(name))
    }

    /// Hashes the inputs of cell `k` into its key in the cache.
    ///
    /// The key hashes the cell's code, the Python `python`, the files read as they are now, and the key of each cell
    /// that supplies an input.
    fn key(
        &self,
        (session, python): (&Session, &str),
        k: usize,
        memo: &mut Vec<Option<Option<u64>>>,
    ) -> Option<u64> {
        if let Some(known) = memo[k] {
            return known;
        }
        memo[k] = Some(None);
        let mut parts = vec![format!("{:016x}", self.rans[k]), python.to_string()];
        for file in session.read.get(&self.rans[k])? {
            let now = PathStamp::now(&file.path)?;
            parts.push(format!("{}\0{}\0{}", now.path, now.size, now.modified));
        }
        for name in self.reads(k) {
            if let Some(s) = self.supplier(k, &name) {
                parts.push(format!("{name}\0{:016x}", self.key((session, python), s, memo)?));
            }
        }
        let key = hash(parts.join("\n").as_bytes());
        memo[k] = Some(Some(key));
        Some(key)
    }

    /// Adds to `chosen` every cell that they need.
    fn needed(&self, session: &Session, mut chosen: BTreeSet<usize>) -> BTreeSet<usize> {
        let mut current = vec![None; self.ids.len()];
        loop {
            let mut bound: HashMap<&str, CellId> =
                session.bound.iter().map(|(name, (id, _))| (name.as_str(), *id)).collect();
            let mut added = Vec::new();
            for &k in &chosen {
                for name in self.reads(k) {
                    let Some(s) = self.supplier(k, &name) else { continue };
                    let supplied = bound.get(name.as_str()) == Some(&self.ids[s]);
                    if !chosen.contains(&s) && !(supplied && self.current(session, s, &mut current))
                    {
                        added.push(s);
                    }
                }
                for name in &self.binds[k] {
                    bound.insert(name, self.ids[k]);
                }
            }
            if added.is_empty() {
                return chosen;
            }
            chosen.extend(added);
        }
    }

    /// Whether cell `s` passed in this kernel with its current code and current inputs.
    fn current(&self, session: &Session, s: usize, memo: &mut Vec<Option<bool>>) -> bool {
        if let Some(known) = memo[s] {
            return known;
        }
        let execution = session.executions.get(&self.ids[s]);
        let read = |e: &Execution| {
            e.cached || e.files.iter().all(|f| !session.changed_files.contains(&f.path))
        };
        let fresh = execution.filter(|e| read(e)).is_some_and(|e| {
            e.state == RunState::Passed
                && e.kernel == session.kernels
                && session.kernel.is_some()
                && e.ran == self.rans[s]
        });
        let known = fresh
            && self.reads(s).iter().all(|name| match self.supplier(s, name) {
                None => true,
                Some(u) => {
                    let had = execution.and_then(|e| e.inputs.get(name));
                    let now = session.executions.get(&self.ids[u]).map(|e| (self.ids[u], e.count));
                    had.copied() == now && self.current(session, u, memo)
                }
            });
        memo[s] = Some(known);
        known
    }
}

/// The time that a cell runs before its bindings are cached.
const CACHE_AFTER: Duration = Duration::from_secs(1);

/// How long after a result is stored the cache of results is trimmed.
const EVICT_AFTER: Duration = Duration::from_secs(5);

/// Locates among `cells` the cell `end` that a section's run ends at, or `from` where `end` comes before `from`.
fn through(cells: &[Snap], from: usize, end: CellId) -> usize {
    cells.iter().rposition(|c| c.id == end).filter(|&e| e >= from).unwrap_or(from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pump_trims_the_cache_of_results_off_the_frame_once_the_trim_is_due() {
        let files = [("old.pickle", "aaaa"), ("new.pickle", "bbbb")];
        let folder = crate::testing::folder("notebook-cache-trim", &files);
        let hour_ago = SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(folder.join("old.pickle"))
            .and_then(|file| file.set_modified(hour_ago))
            .unwrap();
        let later = Some(Instant::now() + EVICT_AFTER);
        let results = Some(folder.clone());
        let mut session = Session { results, cache_size: 4, evict_at: later, ..Session::default() };
        let ctx = egui::Context::default();
        session.pump(&ctx);
        assert!(session.evicting.is_none());
        session.evict_at = Some(Instant::now());
        session.pump(&ctx);
        let mut trim = session.evicting.take().unwrap();
        crate::testing::soon(|| (trim.take(), trim.outcome().is_some()).1);
        assert!(!folder.join("old.pickle").exists() && folder.join("new.pickle").exists());
    }
}

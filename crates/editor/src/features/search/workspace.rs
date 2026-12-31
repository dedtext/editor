//! Find in Workspace.
//!
//! - The search starts again as the query, a toggle or the files change, and as a walk finds other files.
//! - An ignored folder that the tree shows open is searched until the next Find in Workspace, even once it closes.
//! - An open file that changes after the search is searched again alone.
//! - While the tab is shown, the tree shows only the files with matches, each with its count.
//! - Replace All applies the replacement of every match on the page, once it is confirmed. It leaves out the files
//!   that git ignores until a person brings them back.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use egui::Ui;
use regex::Regex;
use ui::code::Query;
use ui::code::workspace_search::{self as page, Field, Form, Line, Press, Tally};
use ui::multifile::{Multifile, Sizes, Style};

use crate::document::Position;
use crate::document::edits::{FileEdits, Messages};
use crate::features::files::tree::FileTree;
use crate::features::palette::FileCorpus;
use crate::features::search::{self, Corpus, Hit, Hits, OpenedFolders};
use crate::filetype::Kind;
use crate::focus::ViewId;
use crate::system::Limits;
use crate::system::work::{self, Work};
use crate::window::{Choices, Confirmation, Paths, Tab, TabContent, Tabs, Window};
use crate::workspace::FilePath;
use crate::workspace::{files, folders, paths};

/// The path of the tab of Find in Workspace.
pub(crate) const SEARCH: &str = "\0\u{1}find";

const REPLACE_ALL: Messages = Messages {
    name: "Replace in Workspace",
    changed: "changed after the search",
    done: "Replaced in",
    unfinished: "Could not finish the replace",
    left: "These files changed since the search, so the replace left them as they were",
};

/// The prompt that asks whether to replace every match of Find in Workspace.
#[derive(Debug, PartialEq)]
struct ReplaceAll;

/// The state of Find in Workspace.
#[derive(Default)]
pub(crate) struct Searching {
    pub(crate) form: Form,
    /// The query, the filter and the files of the walk that the running or last search read.
    searched: Option<(Query, String, FileCorpus)>,
    /// The folders that the tree showed open at any time since the last Find in Workspace.
    opened: OpenedFolders,
    /// The paths of the tree when `opened` was last updated.
    ///
    /// It is none where `opened` starts over from the folders that the tree shows open.
    opened_at: Option<Paths>,
    work: Option<Work<Vec<Hits>>>,
    /// The version of each open file that the search read.
    versions: HashMap<FilePath, i32>,
    /// The files with matches, sorted by path.
    pub(super) results: Vec<Hits>,
    /// The paths of `results`.
    paths: Vec<Arc<str>>,
    /// Whether `results` are those of the last search.
    pub(super) outdated: bool,
    /// When the running search started.
    pub(super) started: Option<Instant>,
    /// The tally of the page once the last search ended.
    settled: Option<Tally>,
    /// The files with matches that the search sent since the last merge into `results`.
    pending: Vec<Hits>,
    /// When the pending files were last merged into the results.
    pub(super) merged: Option<Instant>,
    /// The query's pattern.
    pattern: Option<(Query, Regex)>,
    /// The lines of each file whose matches the replacement leaves out.
    ///
    /// A line of none leaves out the whole file.
    excluded: BTreeMap<FilePath, BTreeSet<Option<usize>>>,
    /// The files with matches that git ignores, less those that a person brought back.
    ///
    /// The replacement leaves them out.
    ignored: BTreeSet<FilePath>,
    folded: BTreeSet<FilePath>,
    /// The match that the last step went to.
    current: Option<(FilePath, usize)>,
    /// The box of the bar that the next frame focuses.
    focus: Option<Field>,
    /// The file and the match that the page scrolls to on its next frame.
    scroll_to: Option<(FilePath, Option<usize>)>,
    /// Whether Replace All was pressed and waits for the count of the matches before it asks to be confirmed.
    confirming: bool,
    /// Whether a replace changed the files, so that the search starts again once its writes end.
    stale: bool,
    /// The rows of the tree of the files with matches.
    rows: Option<Vec<files::Row>>,
    /// Whether the results changed since the rows were last built.
    rows_stale: bool,
    rows_job: Option<Work<Vec<files::Row>>>,
    /// The count of the matches by path.
    counts: HashMap<FilePath, usize>,
    /// The layout of the page. A file in it is an index in `results`.
    layout: Option<Multifile<usize, Part>>,
}

/// One part of a file of the page of results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Part {
    /// These lines of the file.
    Excerpt(Range<usize>),
    /// The mark between two excerpts.
    Skip,
}

impl Searching {
    /// Drops the results, their tree and their counts.
    fn clear(&mut self) {
        (self.rows, self.rows_job, self.rows_stale, self.layout, self.merged) =
            (None, None, false, None, None);
        self.results.clear();
        self.paths.clear();
        self.pending.clear();
        self.counts.clear();
    }

    /// Whether the replacement leaves out the matches of `line` of `path`, or every match of `path` where it is none.
    fn excludes(&self, path: &str, line: Option<usize>) -> bool {
        if self.form.replacing && self.ignored.contains(path) {
            return true;
        }
        let lines = self.excluded.get(path);
        lines.is_some_and(|lines| {
            lines.contains(&None) || line.is_some_and(|l| lines.contains(&Some(l)))
        })
    }

    /// Lists the matches of `found` that the replacement changes.
    pub(super) fn included<'a>(&'a self, found: &'a Hits) -> impl Iterator<Item = &'a Hit> {
        let whole = !self.excludes(&found.path, None);
        let hits = found.hits.iter().filter(move |_| whole);
        hits.filter(|hit| !self.excludes(&found.path, Some(hit.start.0)))
    }

    /// Leaves out or brings back the matches of `line` of `path` or of the whole file.
    ///
    /// A line brought back in a file that is left out leaves out the other lines of the file.
    pub(super) fn toggle(&mut self, path: &str, line: Option<usize>) {
        if self.excludes(path, None) {
            self.ignored.remove(path);
            self.excluded.remove(path);
            let found = self.results.iter().find(|found| found.path == *path);
            if let (Some(line), Some(found)) = (line, found) {
                let starts = found.hits.iter().map(|hit| hit.start.0);
                let others: BTreeSet<_> = starts.filter(|&at| at != line).map(Some).collect();
                if !others.is_empty() {
                    self.excluded.insert(FilePath::from(path), others);
                }
            }
            return;
        }
        let lines = self.excluded.entry(FilePath::from(path)).or_default();
        if !lines.remove(&line) {
            lines.insert(line);
        }
        self.excluded.retain(|_, lines| !lines.is_empty());
    }

    /// Returns what the bar says of the search.
    fn tally(&self) -> Tally {
        let query = &self.form.query;
        if query.text.is_empty() {
            return Tally::Idle;
        }
        if query.pattern().is_none() {
            return Tally::Wrong;
        }
        let matches = self.results.iter().map(|h| h.total).sum();
        let on_page = self.results.iter().map(|h| h.hits.len()).sum();
        match self.work.is_some() {
            true => Tally::Searching { matches, on_page },
            false => Tally::Found { matches, files: self.results.len(), on_page },
        }
    }

    /// The page's status.
    fn status(&self) -> Tally {
        let tally = self.tally();
        match (tally, self.settled) {
            (Tally::Searching { .. }, Some(settled))
                if self.outdated && self.results.is_empty() =>
            {
                settled
            }
            _ => tally,
        }
    }

    /// Swaps the last search's results and exclusions for those of the running one.
    ///
    /// The tree keeps its rows until a job builds those of the new results.
    fn renew(&mut self) {
        self.results.clear();
        self.paths.clear();
        self.counts.clear();
        self.excluded.clear();
        self.ignored.clear();
        (self.layout, self.current, self.rows_stale, self.outdated) = (None, None, true, false);
    }

    /// The query's pattern.
    fn regex(&mut self) -> Option<&Regex> {
        if self.pattern.as_ref().is_none_or(|(query, _)| *query != self.form.query) {
            let regex = self.form.query.pattern();
            self.pattern = regex.map(|regex| (self.form.query.clone(), regex));
        }
        self.pattern.as_ref().map(|(_, regex)| regex)
    }

    /// Updates `opened` from `tree` and starts the search again where it changed.
    fn update_opened(&mut self, tree: &FileTree, folders: &[PathBuf]) {
        if self.opened_at.as_ref().is_some_and(|paths| Arc::ptr_eq(paths, &tree.paths)) {
            return;
        }
        let mut opened = match self.opened_at.replace(Arc::clone(&tree.paths)) {
            Some(_) => self.opened.clone(),
            None => OpenedFolders::new(),
        };
        opened.retain(|folder, _| {
            let inside = |around: &PathBuf| paths::under(folder, &FilePath::from(around));
            folders.iter().any(inside) && !tree.listing.entered(folder)
        });
        for (folder, children) in &tree.contents {
            let files = children.paths.iter().filter(|path| !path.ends_with('/'));
            opened.insert(folder.clone(), files.cloned().collect());
        }
        opened.retain(|_, files| !files.is_empty());
        if opened != self.opened {
            (self.opened, self.searched) = (opened, None);
        }
    }

    /// Puts the matches of one file among the results in the order of their paths, or takes the file out where none.
    fn put(&mut self, found: Hits, listing: &files::Listing) {
        let at = self.results.binary_search_by(|h| h.path.cmp(&found.path));
        if let Ok(at) = at {
            let old = (self.results[at].path.clone(), self.results[at].total);
            self.count(&old.0, old.1, false);
        }
        if found.total > 0 {
            self.count(&found.path, found.total, true);
        }
        match (at, found.total > 0) {
            (Ok(at), true) => self.results[at] = found,
            (Ok(at), false) => _ = (self.results.remove(at), self.paths.remove(at)),
            (Err(at), true) => {
                if listing.ignores(&found.path) {
                    self.ignored.insert(found.path.clone());
                }
                self.paths.insert(at, Arc::from(found.path.as_str()));
                self.results.insert(at, found);
            }
            (Err(_), false) => return,
        }
        (self.rows_stale, self.layout) = (true, None);
    }

    /// Merges the pending files into the results.
    fn merge(&mut self, listing: &files::Listing) {
        let pending = std::mem::take(&mut self.pending);
        let ignored = pending.iter().map(|found| &found.path).filter(|path| listing.ignores(path));
        self.ignored.extend(ignored.cloned());
        for found in &pending {
            self.count(&found.path, found.total, true);
        }
        self.paths.extend(pending.iter().map(|found| Arc::from(found.path.as_str())));
        self.results.extend(pending);
        self.results.sort_by(|a, b| a.path.cmp(&b.path));
        self.paths.sort();
        (self.rows_stale, self.layout, self.merged) = (true, None, Some(Instant::now()));
    }

    /// Adds `total` matches to the counts of the file `path` and of the folders above it, or takes them away.
    fn count(&mut self, path: &str, total: usize, adding: bool) {
        for key in paths::ancestors(path).chain([path]) {
            match self.counts.get_mut(key) {
                Some(count) if adding => *count += total,
                Some(count) => *count = count.saturating_sub(total),
                None if adding => _ = self.counts.insert(FilePath::from(key), total),
                None => {}
            }
        }
    }

    /// Counts the matches on the page before the current one, in the order that a step walks them.
    fn current_index(&self) -> Option<usize> {
        let (path, hit) = self.current.as_ref()?;
        let file = self.results.iter().position(|h| h.path == *path)?;
        let before: usize = self.results[..file].iter().map(|h| h.hits.len()).sum();
        (*hit < self.results[file].hits.len()).then_some(before + hit)
    }

    /// Steps to the next match, or the previous one, wrapping at either end, and scrolls the page to it.
    fn step(&mut self, forward: bool) {
        let count: usize = self.results.iter().map(|h| h.hits.len()).sum();
        if count == 0 {
            return;
        }
        let next = match (self.current_index(), forward) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
        };
        let (mut file, mut hit) = (0, next);
        while hit >= self.results[file].hits.len() {
            hit -= self.results[file].hits.len();
            file += 1;
        }
        let path = self.results[file].path.clone();
        self.current = Some((path.clone(), hit));
        self.scroll_to = Some((path, Some(hit)));
    }

    /// The time left before the running search's pending files show.
    ///
    /// The last results stay for [`Limits::quiet`], so that a quick search swaps them at once rather than shrinking the
    /// tree and the page to its first files. After that, the files merge at most every [`Limits::refresh`].
    pub(super) fn wait(&self, limits: &Limits) -> Duration {
        match (self.outdated, self.started, self.merged) {
            (true, Some(at), _) => limits.quiet.saturating_sub(at.elapsed()),
            (false, _, Some(at)) => limits.refresh.saturating_sub(at.elapsed()),
            _ => Duration::ZERO,
        }
    }

    /// Lays out the files of the page.
    fn multifile(&self, sizes: Sizes) -> Multifile<usize, Part> {
        // A heading stands half as far from the code as one file stands from the next.
        let style = Style { under: 2.5, below: 5.0, ..Style::default() };
        let mut multifile = Multifile::new(sizes, style);
        // A file past the matches that the search kept has none to show, which the note over the page counts.
        let files = self.results.iter().enumerate().filter(|(_, found)| !found.hits.is_empty());
        for (file, found) in files {
            let folded = self.folded.contains(&found.path);
            multifile.push(file, if folded { Vec::new() } else { parts(found) });
        }
        multifile
    }

    /// Finds where the file `path` starts on the page, or the line of its match `hit` where `hit` is some.
    fn top_of(
        &self,
        multifile: &Multifile<usize, Part>,
        (path, hit): (&str, Option<usize>),
    ) -> f32 {
        let mut files = multifile.files.iter();
        let Some(file) = files.find(|f| self.results[f.file].path == path) else { return 0.0 };
        let hit = hit.and_then(|hit| self.results[file.file].hits.get(hit));
        let line = hit.and_then(|hit| {
            multifile.line_top(file, |part| match part {
                Part::Excerpt(lines) => {
                    lines.contains(&hit.start.0).then(|| hit.start.0 - lines.start)
                }
                Part::Skip => None,
            })
        });
        line.unwrap_or(multifile.heading_top(file))
    }
}

/// Lists the excerpts of `found` and the marks between them after the height of each in lines.
pub(super) fn parts(found: &Hits) -> Vec<(usize, Part)> {
    let mut parts = Vec::new();
    for lines in runs(found.lines.keys().copied()) {
        parts.extend((!parts.is_empty()).then_some((1, Part::Skip)));
        parts.push((lines.len(), Part::Excerpt(lines)));
    }
    parts
}

/// Measures the width in digits of the largest line number that the excerpts of `found` show.
fn digits(found: &Hits) -> usize {
    found.lines.keys().last().map_or(1, |n| (n + 1).to_string().len())
}

/// Groups the sorted `numbers` into runs of consecutive numbers.
fn runs(numbers: impl Iterator<Item = usize>) -> Vec<Range<usize>> {
    let mut runs: Vec<Range<usize>> = Vec::new();
    for number in numbers {
        match runs.last_mut() {
            Some(run) if run.end == number => run.end += 1,
            _ => runs.push(number..number + 1),
        }
    }
    runs
}

/// Converts the chars `chars` of `text` to bytes.
fn bytes(text: &str, chars: Range<usize>) -> Range<usize> {
    let byte = |at: usize| lex::lines::byte_at(text, at);
    byte(chars.start)..byte(chars.end)
}

/// The state of Find in Workspace.
#[derive(Default)]
pub(crate) struct WorkspaceSearch {
    /// The search that Find in Workspace runs.
    pub(crate) searching: Option<Searching>,
}

impl WorkspaceSearch {
    /// Lists the files with matches as rows while the tree shows them.
    ///
    /// The tree shows them while the tab of a query is the tab of `tabs` shown, and not while that tab is popped out.
    pub(crate) fn tree_search(
        &self,
        tabs: &Tabs,
    ) -> Option<(&[files::Row], &HashMap<FilePath, usize>)> {
        let searching = self.searching.as_ref().filter(|s| !s.form.query.text.is_empty())?;
        (tabs.active_path().map(FilePath::as_str) == Some(SEARCH))
            .then_some((self.rows(), &searching.counts))
    }

    /// Lists the rows of the tree of the files with matches.
    pub(crate) fn rows(&self) -> &[files::Row] {
        self.searching.as_ref().and_then(|s| s.rows.as_deref()).unwrap_or_default()
    }

    /// Returns whether a step through the matches of the search can run.
    pub(crate) fn steps(&self) -> bool {
        self.searching.as_ref().is_some_and(|s| s.results.iter().any(|h| !h.hits.is_empty()))
    }

    /// Shows the tab of Find in Workspace and focuses its query.
    ///
    /// The selection of the file on the page becomes the query, as [`ui::code::Query::seed`] says.
    /// If `replacing` is true, the replace row opens, and it takes the focus where there is a query.
    /// A tab that was closed starts with the toggles of the find used last, and an open one keeps its own.
    pub(crate) fn find(&mut self, tabs: &mut Tabs, ctx: &egui::Context, replacing: bool) {
        let active = tabs.active_tab().map(Tab::id);
        let selection = active.and_then(|view| tabs.selection(view));
        let range = selection.filter(|s| !s.is_empty()).and_then(|selection| {
            let (anchor, head) = *selection.text_ranges()?.ranges.first()?;
            Some(anchor.min(head)..anchor.max(head))
        });
        let doc = tabs.active_tab().and_then(|tab| tabs.doc_of(tab));
        let selected = range.zip(doc).map(|(range, doc)| String::from(doc.text().slice(range)));
        let searching = self.searching.get_or_insert_with(Searching::default);
        searching.opened_at = None;
        let query = &mut searching.form.query;
        if !tabs.contains(SEARCH) {
            ui::code::recall::toggles(ctx).put(query);
        }
        if let Some(seeded) = selected.and_then(|s| ui::code::Query::seed(&s, query.regex)) {
            query.text = seeded;
        }
        searching.form.replacing |= replacing;
        let replaces = replacing && !searching.form.query.text.is_empty();
        searching.focus = Some(if replaces { Field::Replacement } else { Field::Query });
        if !tabs.contains(SEARCH) {
            tabs.insert(0, Tab::new(SEARCH.to_owned(), None, TabContent::Page));
        }
        show(tabs);
        if let Some(view) = popped_out(tabs) {
            tabs.raise(view);
        }
    }

    /// Labels the Find in Workspace tab with its query.
    pub(crate) fn title(&self) -> String {
        let query = self.searching.as_ref().map_or("", |s| s.form.query.text.as_str());
        if query.is_empty() { "Find in Workspace".to_owned() } else { format!("Find: {query}") }
    }
}

/// Looks for the tab of Find in Workspace among the popped-out tabs.
fn popped_out(tabs: &Tabs) -> Option<ViewId> {
    tabs.popped_out().into_iter().find(|(tab, _)| tab.path() == SEARCH).map(|(tab, _)| tab.id())
}

/// Shows the tab of Find in Workspace in its pane.
///
/// A popped-out tab already shows, so the pane keeps the tab that it shows.
fn show(tabs: &mut Tabs) {
    if popped_out(tabs).is_none() {
        tabs.show(SEARCH);
    }
}

impl WorkspaceSearch {
    /// Restarts the search where files changed and gathers the matches found.
    pub(crate) fn poll(&mut self, cx: &mut Window, tree: &FileTree) {
        let Some(searching) = &mut self.searching else { return };
        if let Some((ReplaceAll, _)) = cx.modal.take() {
            searching.replace_all(cx);
        }
        if !cx.tabs.contains(SEARCH) {
            (searching.work, searching.searched) = (None, None);
            return searching.clear();
        }
        if searching.stale && cx.workspace.applying.is_none() {
            (searching.stale, searching.searched) = (false, None);
        }
        searching.update_opened(tree, &cx.folders);
        let same = searching.searched.as_ref().is_some_and(|(query, filter, walked)| {
            (query, filter) == (&searching.form.query, &tree.filter)
                && Arc::ptr_eq(walked, &tree.listing.files)
        });
        if !same {
            searching.start(cx, tree);
        }
        if searching.work.is_some() {
            let (found, outcome) = work::poll(&mut searching.work);
            searching.pending.extend(found.into_iter().flatten());
            let (ended, pending) = (outcome.is_some(), !searching.pending.is_empty());
            let wait = searching.wait(&cx.shared.limits);
            if ended || pending && wait.is_zero() {
                if searching.outdated {
                    searching.renew();
                }
                if pending {
                    searching.merge(&tree.listing);
                }
            } else if pending {
                // The search may send nothing more for a while, so the files wake the window once they are due.
                cx.ctx.request_repaint_after(wait);
            }
            if ended {
                searching.settled = Some(searching.tally());
            }
        }
        if searching.work.is_none() {
            searching.search_changed(&cx.tabs, &tree.listing);
        }
        searching.build_rows(&cx.ctx, &cx.folders, cx.shared.limits.frame_rows);
    }

    /// Shows the tab of Find in Workspace and steps its page to the next match, or the previous one.
    ///
    /// A popped-out tab steps in its own window, and the keys stay where they are.
    pub(crate) fn step(&mut self, tabs: &mut Tabs, forward: bool) {
        if let Some(searching) = self.searching.as_mut() {
            searching.step(forward);
            show(tabs);
        }
    }

    /// Counts the matches of the search and their files.
    #[cfg(test)]
    pub(crate) fn counts(&self) -> Option<(usize, usize)> {
        match self.searching.as_ref()?.tally() {
            Tally::Found { matches, files, .. } => Some((matches, files)),
            _ => None,
        }
    }

    /// Draws the page of Find in Workspace in `view`.
    ///
    /// The page scrolls to the file `shown`, and asks to confirm a replace. It returns the file and chars of the match
    /// whose line was clicked.
    pub(crate) fn page(
        &mut self,
        ui: &mut Ui,
        window: &mut Window,
        (view, shown): (ViewId, Option<FilePath>),
    ) -> Option<(FilePath, Range<Position>)> {
        let Window { tabs, folders, focus, modal, shared, .. } = window;
        let searching = self.searching.as_mut()?;
        if focus.takes(ui.ctx(), view) {
            searching.focus = Some(Field::Query);
        }
        if let Some(path) = shown {
            searching.scroll_to = Some((path, None));
        }
        let id = ui::window_id(ui.ctx(), "find in workspace");
        let (tally, field) = (searching.tally(), searching.focus.take());
        let at = searching.current_index();
        let asks = page::bar(ui, id, &mut searching.form, (tally, at), field);
        if asks.next || asks.previous {
            searching.step(asks.next);
        }
        searching.confirming |= asks.replace_all;
        ui.add(egui::Separator::default().spacing(0.0));
        let empty = searching.results.is_empty();
        page::status(ui, searching.status(), empty);
        let pressed = (!empty).then(|| searching.results(ui, id, (tabs, folders))).flatten();
        // A replace asked for while the search runs is confirmed once its count of matches is known.
        if searching.confirming
            && let Tally::Found { .. } = tally
        {
            searching.confirming = false;
            let counts = searching.results.iter().map(|found| searching.included(found).count());
            let (files, matches) =
                counts.filter(|&n| n > 0).fold((0, 0), |(files, all), n| (files + 1, all + n));
            if files == 0 {
                let why = "Every match is left out of the replacement";
                shared.toasts.push(Err(why.to_owned()));
                return pressed;
            }
            let plural = |n: usize, one: &str, many: &str| {
                format!("{n} {}", if n == 1 { one } else { many })
            };
            let title = format!(
                "Replace {} in {}?",
                plural(matches, "match", "matches"),
                plural(files, "file", "files")
            );
            let detail =
                "An open file keeps the change unsaved, and the other files are written now";
            let choices = Choices::Confirm("Replace".into());
            modal.confirm(Confirmation::new(ReplaceAll, title, detail, choices));
            // The window that a popped-out tab left asks the question.
            if tabs.popped() {
                crate::window::raise(ui.ctx(), ui.ctx().parent_viewport_id());
            }
        }
        pressed
    }
}

impl Searching {
    /// Stores the rows that the running job built.
    fn build_rows(&mut self, ctx: &egui::Context, folders: &[PathBuf], frame_rows: usize) {
        if let Some(rows) = work::poll(&mut self.rows_job).0.pop() {
            self.rows = Some(rows);
        }
        if !self.rows_stale || self.rows_job.is_some() {
            return;
        }
        let (paths, sections) = (self.paths.clone(), folders::sections(folders));
        self.rows_stale = false;
        let open = |_: &str| true;
        let build = move || {
            let tree = files::sections(&paths, "", &sections);
            files::section_rows(&tree, (&open, &|_: &str| false), &BTreeMap::new())
        };
        // A tree of few files is built on the frame.
        if self.paths.len() <= frame_rows {
            self.rows = Some(build());
            return;
        }
        self.rows_job = Some(Work::start(ctx, None, move |job| {
            job.send(build());
            Ok(())
        }));
    }

    /// Starts a search of what the form asks, dropping the results of the last one.
    fn start(&mut self, cx: &Window, tree: &FileTree) {
        // The results of the last search stay a while as this one runs, but a query without a search ends now.
        self.pending.clear();
        (self.merged, self.outdated, self.started) = (None, true, Some(Instant::now()));
        let (filter, query) = (tree.filter.clone(), self.form.query.clone());
        let walked = Arc::clone(&tree.listing.files);
        let docs = cx.tabs.docs();
        let open: search::Open =
            docs.map(|d| (d.path().clone(), (d.version(), d.text().clone()))).collect();
        self.versions = open.iter().map(|(path, (version, _))| (path.clone(), *version)).collect();
        self.searched = Some((query.clone(), filter.clone(), Arc::clone(&walked)));
        self.work = None;
        if query.text.is_empty() {
            self.clear();
            self.renew();
            return;
        }
        let (folders, opened) = (cx.folders.to_vec(), self.opened.clone());
        let corpus = Corpus { folders, walked, opened, open };
        let work =
            Work::start(&cx.ctx, None, move |job| search::search(&corpus, &query, &filter, job));
        self.work = Some(work);
    }

    /// Searches again each open file whose version differs from the one that the search read.
    fn search_changed(&mut self, tabs: &Tabs, listing: &files::Listing) {
        let docs = tabs.docs().filter(|d| paths::on_disk(d.path()));
        let changed: Vec<_> =
            docs.filter(|d| self.versions.get(d.path()) != Some(&d.version())).collect();
        if changed.is_empty() || self.form.query.text.is_empty() {
            return;
        }
        let query = self.form.query.clone();
        let Some(regex) = self.regex().cloned() else { return };
        for doc in changed {
            let others = self.results.iter().filter(|h| h.path != doc.path());
            let stored = AtomicUsize::new(others.map(|h| h.hits.len()).sum());
            // A file that grew past the largest searched loses its matches, as an empty text has none.
            let large = doc.text().len_bytes() as u64 > search::LARGEST;
            let text = if large { String::new() } else { String::from(doc.text()) };
            let found =
                search::hits(doc.path(), Some(doc.version()), &text, (&query, &regex), &stored);
            self.versions.insert(doc.path().clone(), doc.version());
            self.put(found, listing);
        }
    }

    /// Draws the results in view and returns the clicked match or the start of the clicked line.
    fn results(
        &mut self,
        ui: &mut Ui,
        id: egui::Id,
        (tabs, folders): (&Tabs, &[PathBuf]),
    ) -> Option<(FilePath, Range<Position>)> {
        let sizes = Sizes::from_ui(ui);
        // The layout is taken for the frame, since a press on it changes the state that it was laid out from.
        let multifile = self.layout.take().filter(|multifile| multifile.sizes() == sizes);
        let multifile = multifile.unwrap_or_else(|| self.multifile(sizes));
        let scroll_to = self.scroll_to.take();
        let offset = scroll_to
            .map(|(path, hit)| self.top_of(&multifile, (&path, hit)) - sizes.heading * 3.0);
        let with = self.form.replacing.then(|| self.form.replacement.clone());
        let query = self.form.query.clone();
        let regex = self.regex().cloned();
        let (mut pressed, mut folds) = (None, false);
        multifile.show(ui, "find in workspace results", offset, |ui, &file, part| {
            let found = &self.results[file];
            match part {
                None => {
                    let kind = tabs.kind(&found.path);
                    let excluded = self.excludes(&found.path, None);
                    let tag = Kind::tag_for(&found.path, kind);
                    let label = folders::label(folders, &found.path);
                    let hidden = self.folded.contains(&found.path).then_some(found.total);
                    match page::heading(ui, &label, tag, excluded, hidden) {
                        Some(Press::Fold) => {
                            let path = found.path.clone();
                            if !self.folded.remove(&path) {
                                self.folded.insert(path);
                            }
                            folds = true;
                        }
                        Some(Press::Exclude) => self.toggle(&found.path.clone(), None),
                        _ => {}
                    }
                }
                Some(Part::Skip) => page::skip(ui, digits(found)),
                Some(Part::Excerpt(numbers)) => {
                    let kind = tabs.kind(&found.path);
                    let excluded_file = self.excludes(&found.path, None);
                    let current = self
                        .current
                        .as_ref()
                        .filter(|(p, _)| *p == found.path)
                        .map(|(_, hit)| *hit);
                    let lines: Vec<Line> = numbers
                        .clone()
                        .filter_map(|number| {
                            let text = found.lines.get(&number)?;
                            let on: Vec<usize> = (0..found.hits.len())
                                .filter(|&k| {
                                    (found.hits[k].start.0..=found.hits[k].end.0).contains(&number)
                                })
                                .collect();
                            let spans = on.iter().map(|&k| {
                                let hit = &found.hits[k];
                                let from = if hit.start.0 == number { hit.start.1 } else { 0 };
                                let to = if hit.end.0 == number { hit.end.1 } else { usize::MAX };
                                let last = hit.end.0 == number;
                                let preview =
                                    with.as_ref().zip(regex.as_ref()).filter(|_| last).map(
                                        |(with, regex)| {
                                            search::replacement(found, hit, (&query, regex), with)
                                        },
                                    );
                                (bytes(text, from..to), preview)
                            });
                            let excluded =
                                excluded_file || self.excludes(&found.path, Some(number));
                            let current = current.and_then(|hit| on.iter().position(|&k| k == hit));
                            Some(Line { number, text, spans: spans.collect(), excluded, current })
                        })
                        .collect();
                    let lang = kind.and_then(Kind::lang);
                    let salt = id.with((&found.path, numbers.start));
                    match page::excerpt(ui, salt, &lines, lang, digits(found)) {
                        Some((k, Press::Open)) => {
                            let number = lines[k].number;
                            let hit = found.hits.iter().find(|h| h.start.0 == number);
                            let place = hit.map_or((number, 0)..(number, 0), |h| h.start..h.end);
                            pressed = Some((found.path.clone(), place));
                        }
                        Some((k, Press::Exclude)) => {
                            let (path, number) = (found.path.clone(), lines[k].number);
                            self.toggle(&path, Some(number));
                        }
                        _ => {}
                    }
                }
            }
        });
        // A fold changes the height of its file, so the page is laid out again.
        if !folds {
            self.layout = Some(multifile);
        }
        pressed
    }

    /// Replaces every match that the page shows and the replacement does not leave out.
    fn replace_all(&mut self, cx: &mut Window) {
        let query = self.form.query.clone();
        let with = self.form.replacement.clone();
        let Some(regex) = self.regex().cloned() else { return };
        let files = self.results.iter().filter(|found| self.included(found).next().is_some());
        let files = files.map(|found| {
            let (edits, replaces) = (self.included(found))
                .map(|hit| {
                    let new = search::replacement(found, hit, (&query, &regex), &with);
                    ((hit.start, hit.end, new), hit.text.clone())
                })
                .unzip();
            FileEdits {
                path: found.path.clone(),
                version: found.version,
                edits,
                replaces: Some(replaces),
            }
        });
        let tabs = (&mut cx.tabs, &cx.folders[..]);
        match cx.workspace.apply(&cx.ctx, tabs, (files.collect(), false), REPLACE_ALL) {
            Ok(()) => self.stale = true,
            Err(why) => cx.shared.toasts.push(Err(format!("Could not replace\n{why}"))),
        }
    }
}

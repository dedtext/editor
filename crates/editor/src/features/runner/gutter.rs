//! The run keys in the gutter of a code view and their output.
//!
//! A key runs one of the file's runnables. A test's key shows how the test went in the latest run of the test, its own
//! or the file's Run Tests, and the lines where tests failed are squiggled.
//! What the file's Run Tests printed is shown in a drawer at the foot of the file rather than in a block.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use egui::Ui;
use ui::RunState;
use ui::code::{Band, CodeEditor, LineKey, Related};

use crate::document::Doc;
use crate::document::diagnostics::{self, FileDiagnostics};
use crate::features::runner::{RUNNER, Ran, Runner, Target, same_file, unit};
use crate::focus::ViewId;
use crate::system::clipboard;
use crate::views::RunOutputAction;
use crate::views::output::{self, RunOutput};
use crate::window::{CodePress, Effect, Extension, Tabs, Window};
use crate::workspace::FilePath;
use crate::workspace::paths;

impl Runner {
    /// Hashes what the failures depend on.
    fn stamp(&self, tabs: &Tabs) -> u64 {
        let mut hasher = DefaultHasher::new();
        tabs.revision().hash(&mut hasher);
        tabs.docs().for_each(|doc| (doc.id(), doc.version()).hash(&mut hasher));
        for ran in &self.runs {
            (ran.doc, &ran.path, ran.version, ran.started, ran.read).hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Does `pick` for the key or the output of the run of `target`.
    ///
    /// Copy and Open All are done where they are picked, from what the output shows.
    pub(crate) fn pick(
        &mut self,
        window: &mut Window,
        view: ViewId,
        target: Target,
        pick: RunOutputAction,
    ) -> Option<Effect> {
        match pick {
            RunOutputAction::Run | RunOutputAction::RunOrStop if target.drawn() => {
                return self.run_drawn(window, view, target);
            }
            RunOutputAction::Run | RunOutputAction::RunOrStop => {
                self.run_or_stop(window, view, target)
            }
            RunOutputAction::Clear => {
                self.forget(window.tabs.path(view).map_or("", FilePath::as_str), &target)
            }
            RunOutputAction::Copy
            | RunOutputAction::OpenAll
            | RunOutputAction::RunOnly
            | RunOutputAction::RunAbove
            | RunOutputAction::RunBelow => {}
        }
        None
    }

    /// Shows the output of a run of the file's whole unit in a drawer.
    ///
    /// The drawer slides up when such a run opens it, and shuts at its close key or a drag past the least height.
    /// Shutting the drawer also stops a run that is going. The drawer fits and grows with the output, as far as
    /// [`DRAWER_SHARE`] of `ui`, and then scrolls. A drag of the edge sets a height that the drawer keeps from then on.
    pub(crate) fn drawer(
        &mut self,
        ui: &mut Ui,
        window: &mut Window,
        view: ViewId,
    ) -> Option<Effect> {
        let doc = window.tabs.doc_in(view)?;
        let drawn = self.drawers.get(&view)?;
        let (version, mut open, dragged) = (doc.version(), drawn.open, drawn.height);
        let target = drawn.target.clone()?;
        let ran = self.get(doc.path(), &target)?;
        let t = ui::theme(ui);
        let height = ui.available_height();
        let printed = ran_printed(ran, version);
        let menu = printed.menu();
        let groups: Vec<&[ui::menu::Action<'_, RunOutputAction>]> =
            menu.iter().map(Vec::as_slice).collect();
        let status = ran.status();
        // A run from another context than the file's own is stale, and one that only reads runs again.
        let path = doc.path().clone();
        let current = window.context(&path).and_then(|c| c.path().map(Path::to_path_buf));
        let folder = window.scope(&path).folder.unwrap_or_else(|| window.folder_of(&path));
        let moved = !ran.running() && ran.context.is_some() && ran.context != current;
        if moved && target.tool.read_only {
            return self.run_drawn(window, view, target);
        }
        let name = |context: &Path| crate::filetype::context::name_in(&folder, context);
        let origin = ran.origin.as_ref().map(|origin| name(&origin.root));
        let stale = ran.context.as_deref().filter(|_| moved).map(name);
        let drawer = ui::Drawer {
            status: (ran.state(), &status),
            text: printed.text,
            colors: (printed.runs, printed.tokens),
            why: printed.why,
            faded: printed.faded || stale.is_some(),
            actions: &groups,
            origin: origin.as_deref(),
            stale: stale.as_deref(),
        };
        let id = egui::Id::unique(("drawer", view));
        let range = t.row * 3.0..=(height - t.row * 4.0).max(t.row * 3.0);
        // The contents measure the height that they need as they are drawn, so it is the last frame's that is fitted.
        let content_height: Option<f32> = ui.data(|d| d.get_temp(id.with("content height")));
        let fitted =
            content_height.map_or(*range.start(), |h| h.min((height * DRAWER_SHARE).round()));
        let size = dragged.unwrap_or(fitted).clamp(*range.start(), *range.end()).round();
        // A panel keeps its state under its salt within the ui that shows it.
        let panel_id = ui.scope_id().with(id);
        let mut state = egui::containers::panel::PanelState::load(ui.ctx(), panel_id)
            .unwrap_or(egui::containers::panel::PanelState { outer_rect: egui::Rect::ZERO });
        state.outer_rect.set_height(size);
        ui.data_mut(|d| d.insert_persisted(panel_id, state));
        let panel = egui::Panel::bottom(id)
            .resizable(true)
            .drag_to_open(false)
            .show_separator_line(false)
            .size_range(range)
            .frame(egui::Frame::NONE);
        let report =
            panel.show_collapsible(ui, &mut open, |ui| ui::drawer(ui, printed.id, &drawer));
        let copied = printed.copied(ui.ctx());
        let events = report.map(|report| report.inner);
        let close = events.as_ref().is_some_and(|e| e.close);
        if let Some(events) = &events
            && content_height.is_none_or(|h| (h - events.height).abs() > 0.5)
        {
            ui.data_mut(|d| d.insert_temp(id.with("content height"), events.height));
            ui.ctx().request_repaint();
        }
        // The panel stores a size other than the one given only where its edge was dragged and let go.
        let stored_height =
            egui::containers::panel::PanelState::load(ui.ctx(), panel_id).map(|s| s.size().y);
        let resized = stored_height.filter(|stored| open && (stored - size).abs() > 1.0);
        let drawer = self.drawers.entry(view).or_default();
        let shut = std::mem::replace(&mut drawer.open, open && !close) && !drawer.open;
        drawer.height = resized.or(drawer.height);
        // The drawer is the only place that shows the run's output, so shutting it stops a run that is going.
        if shut {
            self.stop(doc.path(), &target);
        }
        // The name of the origin opens the card of the file's context, whose pick plans the module again from there.
        if let Some(name) = events.as_ref().and_then(|e| e.origin.as_ref()) {
            crate::features::context::card(ui, name, window, &path);
        }
        let again = events.as_ref().is_some_and(|e| e.again);
        let reveal = if again { self.run_drawn(window, view, target.clone()) } else { None };
        let picked = match events.and_then(|e| e.action) {
            Some(RunOutputAction::Copy) => {
                window.shared.copy(
                    ui.ctx(),
                    clipboard::Content::Text(copied),
                    clipboard::OUTPUT.into(),
                );
                None
            }
            Some(RunOutputAction::OpenAll) => (self
                .get(window.tabs.path(view).map_or("", FilePath::as_str), &target))
            .map(|ran| Effect::NewUntitled(ran.output.clone())),
            Some(pick) => self.pick(window, view, target, pick),
            None => None,
        };
        reveal.or(picked)
    }

    /// Picks the key of the innermost block around the caret of `view`, outside a text with cells.
    pub(crate) fn key_at_caret(window: &Window, view: ViewId) -> Option<Target> {
        let tab = window.tabs.tab_by_id(view)?;
        let doc = window.tabs.doc_of(tab).filter(|doc| doc.cells().is_empty())?;
        let text = doc.text();
        let line = text.char_to_line(tab.views.text.selection.1.min(text.len_chars()));
        let (_, found) = doc.runnables()?;
        let around = found.iter().filter(|r| r.line <= line && line <= r.end);
        around.max_by_key(|r| r.line).map(|r| r.target.clone())
    }

    /// Picks the action that the tab band of `view` offers for the whole unit, such as Build or Run Tests.
    pub(crate) fn file_action(window: &Window, view: ViewId) -> Option<Target> {
        let doc = window.tabs.doc_in(view).filter(|doc| doc.cells().is_empty())?;
        let (path, found) = (doc.path(), doc.runnables().map_or(&[][..], |(_, f)| f.as_slice()));
        let tests = || found.iter().find(|r| r.target.tests()).and_then(|r| r.target.whole_unit());
        unit(doc.kind(), path, found).filter(|_| paths::on_disk(path)).or_else(tests)
    }

    /// Runs `target` and opens the drawer, or stops the run that is going.
    ///
    /// A run of the file's tests first scrolls to a test, by the reveal that it returns.
    pub(crate) fn run_drawn(
        &mut self,
        window: &mut Window,
        view: ViewId,
        target: Target,
    ) -> Option<Effect> {
        let reveal = if self
            .get(window.tabs.path(view).map_or("", FilePath::as_str), &target)
            .is_some_and(Ran::running)
        {
            None
        } else {
            let drawer = self.drawers.entry(view).or_default();
            (drawer.open, drawer.target) = (true, Some(target.clone()));
            target.every_test().then(|| test_to_reveal(&window.tabs, view)).flatten()
        };
        self.run_or_stop(window, view, target);
        reveal
    }

    /// Stops the run of `target` if one is going, and otherwise runs it once the file is saved.
    fn run_or_stop(&mut self, window: &mut Window, view: ViewId, target: Target) {
        let Some(path) = window.tabs.path(view).cloned() else { return };
        if self.get(&path, &target).is_some_and(Ran::running) {
            return self.stop(&path, &target);
        }
        window.tabs.typed(view);
        let Some(doc) = window.tabs.doc_in(view) else { return };
        let constants = doc.kind().map_or(&[][..], crate::filetype::Kind::constants);
        self.request((doc.id(), &path, constants), target);
        // The command reads the file from disk, so it starts once the file is saved.
        if doc.dirty() {
            window.tabs.save(&window.ctx, &path);
        }
    }
}

impl Extension for Runner {
    /// Stops and forgets the runs, drawers and failures of closed documents and views.
    ///
    /// Then the runs take what they printed, and those whose files are saved start. Where the runs of each open file
    /// failed is written again once a run, the tabs or the version of an open file changed.
    fn reconcile(&mut self, window: &mut Window) {
        let (tabs, diagnostics) = (&window.tabs, &mut window.diagnostics);
        if self.reconciled.changed(tabs.revision()) {
            self.runs.retain_mut(|r| {
                let Some(doc) = tabs.documents.get(r.doc) else { return false };
                if r.path != doc.path() {
                    r.path = doc.path().clone();
                }
                true
            });
            self.drawers.retain(|view, _| tabs.iter().any(|tab| tab.id() == *view));
            diagnostics.retain(RUNNER, |path| tabs.documents.id(path).is_some());
        }
        self.pump();
        for doc in window.tabs.docs().filter(|d| !d.dirty()) {
            if !self.waiting(doc.path()) {
                continue;
            }
            let found = doc.runnables().into_iter().flat_map(|(_, found)| found);
            let keys: Vec<Target> = found.map(|r| r.target.clone()).collect();
            let folder = window.folder_of(doc.path());
            let context = window.context(doc.path()).and_then(|c| c.path().map(Path::to_path_buf));
            self.start(&window.ctx, &folder, (doc.path(), doc.version(), &keys), context);
        }
        let (tabs, diagnostics) = (&window.tabs, &mut window.diagnostics);
        if !self.failure_stamp.changed(self.stamp(tabs)) {
            return;
        }
        for doc in tabs.docs() {
            let (path, text) = (doc.path(), doc.text());
            let runs = self.runs.iter().filter(|r| r.path == path && r.version == doc.version());
            let mut lines = BTreeMap::new();
            for failure in runs.flat_map(Ran::failures).filter(|f| same_file(&f.file, path)) {
                let message = if failure.message.is_empty() { "Failed" } else { &failure.message };
                lines.entry(failure.line).or_insert((message, failure.verb));
            }
            let lines = lines.into_iter().filter(|(line, _)| *line < text.len_lines());
            let found = lines.map(|(line, (message, verb))| {
                let mut found = diagnostics::line_failure(text, line, message);
                // The card says where the run failed, as a link to the line.
                let label = format!("{verb} line {}", line + 1);
                let at = Some((label, path.to_string(), found.start));
                found.why.related =
                    vec![Related { message: String::new(), replacements: Vec::new(), at }];
                found
            });
            let (version, found) = (doc.version(), found.collect());
            let file = FileDiagnostics { version, utf16: false, tallied: false, found };
            diagnostics.set(RUNNER, path, file);
        }
    }

    /// Adds to `editor` the key of each runnable of `doc`.
    fn gutter(&mut self, _: &mut Ui, (_, doc, _): (ViewId, &Doc, usize), editor: &mut CodeEditor) {
        let path = doc.path();
        let runnables = doc.runnables().map_or(&[][..], |(_, found)| found.as_slice());
        let mut bands = std::mem::take(&mut self.keys);
        bands.clear();
        for runnable in runnables {
            let target_run = self.get(path, &runnable.target);
            let running = target_run.is_some_and(Ran::running);
            let label = if running { "Stop".to_string() } else { runnable.target.label() };
            // A run of the whole unit, such as Run Tests, shows its output in the drawer, so it marks the keys that it
            // runs and draws no block.
            let unit = runnable.target.whole_unit().and_then(|unit| self.get(path, &unit));
            let latest = latest(target_run, unit);
            let mut key = LineKey {
                glyph: if running { ui::icon::STOP } else { ui::icon::PLAY },
                alternate: target_run.filter(|_| !running).map(|_| "Clear Output".to_string()),
                state: latest.map_or(RunState::Ready, |r| {
                    key_state(r, &runnable.target, target_run.is_some_and(|o| std::ptr::eq(o, r)))
                }),
                faded: latest.is_some_and(|r| r.version != doc.version()),
                ..LineKey::new(runnable.line, label)
            };
            // A block shows what the latest run that covers it found of it, which may be a run from another file of
            // its unit.
            if let (Some(marks), Some(_), false) =
                (runnable.target.tool.marks, &runnable.target.name, running)
                && let Some(ran) = self.covering(path, &runnable.target)
                && let Some((state, note)) = marks(ran, runnable)
            {
                let faded = ran.path == path && ran.version != doc.version();
                (key.state, key.note, key.faded) = (state, note, faded);
            }
            let faded = key.faded;
            editor.keys.push(key);
            // A band ends at the line that its block is drawn under, which two bands cannot share.
            let lines = runnable.line..runnable.end + 1;
            if let Some(ran) = target_run.filter(|_| !runnable.target.drawn())
                && !editor.bands.iter().any(|band| band.lines.end == lines.end)
            {
                bands.push((editor.bands.len(), runnable.target.clone()));
                let status = Some((ran.state(), ran.status()));
                editor.bands.push(Band { lines, current: false, status, faded });
            }
        }
        self.keys = bands;
    }

    fn printed(&self, doc: &Doc, band: usize) -> Option<RunOutput<'_>> {
        let (_, target) = self.keys.iter().find(|(b, _)| *b == band)?;
        Some(ran_printed(self.get(doc.path(), target)?, doc.version()))
    }

    /// Draws the run keys of the file `doc` in the tab band.
    ///
    /// A key turns to Stop while its run goes. A notebook has neither key, since its unit is its cells.
    fn band(&mut self, ui: &mut Ui, doc: &Doc, _: usize) {
        let (path, found) = (doc.path(), doc.runnables().map_or(&[][..], |(_, f)| f.as_slice()));
        let shown = doc.cells().is_empty();
        // The unit needs the file on disk to read.
        let unit = unit(doc.kind(), path, found).filter(|_| shown && paths::on_disk(path));
        let tests = found.iter().find(|r| r.target.tests()).and_then(|r| r.target.whole_unit());
        let running = |target: &Target| self.get(path, target).is_some_and(Ran::running);
        let unit = unit.filter(|u| {
            let glyph = if u.every_test() { ui::icon::FAST_FORWARD } else { ui::icon::PLAY };
            ui::button::run_or_stop(ui, glyph, &u.unit_label(), running(u)).clicked()
        });
        let tests = tests.filter(|t| {
            let (glyph, running) = (ui::icon::FAST_FORWARD, running(t));
            shown && ui::button::run_or_stop(ui, glyph, "Run Tests", running).clicked()
        });
        self.pressed_target = unit.or(tests);
    }

    /// Does what was pressed in the band and the gutter of `view`.
    fn pressed(&mut self, window: &mut Window, view: ViewId, code: CodePress) -> Option<Effect> {
        let mut reveal =
            self.pressed_target.take().and_then(|target| self.run_drawn(window, view, target));
        let runnables = window.tabs.doc_in(view).and_then(Doc::runnables).map_or(&[][..], |r| &r.1);
        let key = |line| runnables.iter().find(|r| r.line == line).map(|r| r.target.clone());
        let block = |band| self.keys.iter().find(|(b, _)| *b == band).map(|(_, t)| t.clone());
        for (target, pick) in output::presses(code, &[], key, block) {
            reveal = reveal.or(self.pick(window, view, target, pick));
        }
        reveal
    }
}

/// Builds the effect that reveals the key of the next test below the screen.
fn test_to_reveal(tabs: &Tabs, view: ViewId) -> Option<Effect> {
    let tab = tabs.tab_by_id(view)?;
    let doc = tabs.doc_of(tab)?;
    let found = doc.runnables().into_iter().flat_map(|(_, found)| found);
    let lines: Vec<usize> = found.filter(|r| r.target.tests()).map(|r| r.line).collect();
    let on_screen = &tab.views.text.lines_on_screen;
    if lines.iter().any(|line| on_screen.contains(line)) {
        return None;
    }
    let below = lines.iter().find(|&&line| line >= on_screen.end);
    let &line = below.or(lines.first())?;
    Some(Effect::Reveal { path: tab.path().clone(), at: (line, 0) })
}

/// The state of the drawer of one view.
#[derive(Default)]
pub(crate) struct Drawer {
    /// Whether it is open.
    open: bool,
    /// The run that the drawer shows.
    target: Option<Target>,
    /// The height that the drawer was dragged to.
    height: Option<f32>,
}

/// The share of the height of a file that its drawer grows to as its output grows.
const DRAWER_SHARE: f32 = 0.4;

/// Returns what `ran` printed.
fn ran_printed(ran: &Ran, version: i32) -> RunOutput<'_> {
    RunOutput {
        id: egui::Id::unique(("ran", &ran.path, &ran.target)),
        text: &ran.output,
        runs: &ran.runs,
        tokens: &ran.tokens,
        rich: &[],
        why: ran.why.as_deref().filter(|_| !ran.tested()),
        faded: ran.version != version,
        running: ran.running(),
        run: ran.target.label(),
        cell: false,
    }
}

/// Picks the later of `target_run` and `all`.
fn latest<'r>(target_run: Option<&'r Ran>, all: Option<&'r Ran>) -> Option<&'r Ran> {
    target_run.into_iter().chain(all).max_by_key(|r| r.started)
}

/// Returns how `target` went in `ran`.
///
/// A key's own run shows a spinner until the run ends. A run of the file's tests shows each test as it ends, and a
/// failure with no test ended, such as a build that failed, on every test.
fn key_state(ran: &Ran, target: &Target, is_target_run: bool) -> RunState {
    match (ran.running(), ran.outcome(target)) {
        (true, _) if is_target_run => RunState::Running,
        (_, Some(state)) => state,
        (true, None) => RunState::Running,
        (false, None) if is_target_run || !ran.tested() && ran.state() == RunState::Failed => {
            ran.state()
        }
        (false, None) => RunState::Ready,
    }
}

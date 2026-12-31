//! The Diff tab of a file or a folder.
//!
//! - The tab follows the file viewed. The diff of a file swaps to that file, and the diff of a folder scrolls to it.
//! - A click on a line opens the file there.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use egui::{Event, Rect, Sense, Ui, UiBuilder, pos2};
use lex::Lexed;
use ui::button::Sidebar;
use ui::diff::{Kind, Press};
use ui::menu::Action;
use ui::multifile::{Multifile, Sizes};

use super::changed::Changed;
use super::compare::{Comparison, From, Source};
use super::layout::{self, FileLines, GapKey, Part, Revealed, Shape};
use super::read::Body;
use super::{Git, Repo};
use crate::document::Position;
use crate::filetype::{FENCES, Kind as FileKind};
use crate::focus::ViewId;
use crate::system::clipboard::Content;
use crate::system::work::{self, Work};
use crate::window::{Tab, TabContent, Tabs, Window};
use crate::workspace::{FilePath, folders, paths};

/// The path of the tab of the diff.
pub(crate) const DIFF: &str = "\0\u{1}diff";

/// The files that a diff is of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    File(FilePath),
    Folder(FilePath),
}

impl Scope {
    pub(super) fn path(&self) -> &FilePath {
        match self {
            Scope::File(path) | Scope::Folder(path) => path,
        }
    }

    /// The folder whose repository has the files.
    pub(super) fn folder(&self) -> Option<PathBuf> {
        let path = Path::new(self.path());
        if self.is_folder() { Some(path.into()) } else { path.parent().map(Path::to_path_buf) }
    }

    /// Moves the scope from the folder `from` or below it to the same place in `to`.
    pub(super) fn relocated(&self, from: &str, to: &str) -> Option<Scope> {
        let path = self.path().relocated(from, to)?;
        Some(if self.is_folder() { Scope::Folder(path) } else { Scope::File(path) })
    }

    pub(super) fn is_folder(&self) -> bool {
        matches!(self, Scope::Folder(_))
    }

    pub(super) fn has(&self, path: &str) -> bool {
        match self {
            Scope::File(file) => file == path,
            Scope::Folder(folder) => paths::under(path, folder),
        }
    }
}

/// The place that the page scrolls to once it has the file.
#[derive(Clone, Debug)]
struct Aim {
    path: FilePath,
    /// The line of the text, or none for the heading.
    line: Option<usize>,
    /// Whether the line goes to the top of the page and not a third of the way down.
    top: bool,
}

/// A selection of chars in one side of a file.
#[derive(Clone, Debug)]
struct Selection {
    path: FilePath,
    side: usize,
    anchor: (usize, usize),
    head: (usize, usize),
}

impl Selection {
    fn ends(&self) -> ((usize, usize), (usize, usize)) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    /// Clips the selection to `line`.
    fn on(&self, line: usize, text: &str) -> Option<Range<usize>> {
        let (from, to) = self.ends();
        if from == to || !(from.0..=to.0).contains(&line) {
            return None;
        }
        let start = if line == from.0 { from.1 } else { 0 };
        let end = if line == to.0 { to.1 } else { text.chars().count() };
        Some(start..end.max(start))
    }
}

/// The request of a row of the menu of the diff.
#[derive(Clone, Copy, Debug, PartialEq)]
enum MenuPick {
    Copy,
    /// Stages an unstaged change or unstages a staged one.
    Stage(u32),
}

/// The colors of a text of a file.
struct Colors {
    source: Arc<Source>,
    lexed: Lexed,
    work: Option<Work<Lexed>>,
}

/// The layout of the page, and what it is of.
struct Page {
    files: Arc<Vec<Changed>>,
    multifile: Multifile<FileLines, Part>,
}

/// The diff that is open.
#[derive(Default)]
pub(crate) struct Diff {
    pub(super) scope: Option<Scope>,
    pub(crate) side_by_side: bool,
    revealed: HashMap<GapKey, Revealed>,
    hidden: HashSet<FilePath>,
    aim: Option<Aim>,
    /// The file that the diff last followed.
    followed: Option<FilePath>,
    selection: Option<Selection>,
    /// The file and the change that the menu was opened on.
    target: Option<(FilePath, Option<u32>)>,
    page: Option<Page>,
    colors: HashMap<(FilePath, From), Colors>,
    /// How far the code is moved to the left, and the width of the widest line drawn.
    scroll: f32,
    widest: f32,
    /// The file and the line at the top of the page.
    top: Option<(FilePath, usize)>,
    /// The tree that the sidebar shows, or none until a diff opens.
    pub(super) tree: Option<Sidebar>,
    /// When the sidebar switched to the tree of the diff.
    pub(super) switched: Option<Instant>,
    /// The text that filters the tree of changed files.
    pub(crate) filter: String,
}

impl Diff {
    /// Shows the diff of `scope`, and lays the page out again.
    pub(super) fn set(&mut self, scope: Scope) {
        self.scope = Some(scope);
        (self.page, self.selection) = (None, None);
    }

    /// Sets the lines inline or side by side, and keeps the line at the top of the page there.
    pub(crate) fn set_side_by_side(&mut self, side_by_side: bool) {
        if self.side_by_side == side_by_side {
            return;
        }
        self.side_by_side = side_by_side;
        (self.page, self.selection) = (None, None);
        if self.aim.is_none() {
            let top = self.top.take();
            self.aim = top.map(|(path, line)| Aim { path, line: Some(line), top: true });
        }
    }
}

/// Searches the panes and the popped-out windows for the diff.
fn tab_id(tabs: &Tabs) -> Option<ViewId> {
    tabs.iter().find(|tab| tab.path() == DIFF).map(Tab::id)
}

/// Finds the pane that the diff follows if there is another pane.
pub(super) fn led(tabs: &Tabs) -> Option<usize> {
    let diff = tab_id(tabs)?;
    match tabs.pane_of(diff) {
        Some(at) => (tabs.panes().len() > 1).then(|| 1 - at.min(1)),
        None => tabs.led_pane(),
    }
}

/// The file that the diff follows.
pub(super) fn led_file(tabs: &Tabs) -> Option<&Tab> {
    let tab = tabs.panes().get(led(tabs)?)?.active_tab()?;
    Some(tab).filter(|tab| tab.on_disk())
}

impl Git {
    /// Whether a diff of `path` can open.
    pub(crate) fn diffs(&self, path: &str) -> bool {
        paths::on_disk(path)
            && self.known_repo(path).is_some_and(|repo: &Repo| repo.state.is_some())
    }

    /// Opens the diff of the file or the folder at `path` in the other pane.
    ///
    /// A diff that is open already shows `path` in its own place. The keys stay where they are.
    pub(crate) fn open_diff(&mut self, window: &mut Window, path: &str) {
        let scope = match Path::new(path).is_dir() {
            true => Scope::Folder(path.into()),
            false => Scope::File(path.into()),
        };
        let shown = window.tabs.active_tab().filter(|tab| tab.path() == path);
        let caret = shown.and_then(|tab| {
            let text = window.tabs.doc_of(tab)?.text();
            Some(text.char_to_line(tab.views.text.selection.1.min(text.len_chars())))
        });
        let followed = window.tabs.active_tab().filter(|tab| tab.on_disk());
        self.diff.followed = followed.map(|tab| tab.path().clone());
        // The diff of a folder starts at the file viewed where the folder has it.
        let viewed = self.diff.followed.clone().filter(|viewed| scope.has(viewed));
        self.diff.aim = viewed.map(|path| Aim { path, line: caret, top: false });
        self.diff.set(scope);
        if self.diff.tree != Some(Sidebar::Diff) {
            self.diff.tree = Some(Sidebar::Diff);
            let still = crate::system::desktop::reduces_motion();
            self.diff.switched = (!still).then(Instant::now);
        }
        let tabs = &mut window.tabs;
        match tab_id(tabs) {
            Some(open) if tabs.popout_of(open).is_some() => tabs.raise(open),
            Some(open) => tabs.show_view(open),
            None => {
                let here = tabs.focused();
                let to = match tabs.active_tab() {
                    Some(_) => tabs.other_pane(here),
                    None => here,
                };
                tabs.push_to(to, Tab::new(DIFF.to_owned(), None, TabContent::Page));
            }
        }
        // The status line shows the branch of the tab's folder.
        let folder = self.diff.scope.as_ref().and_then(Scope::folder);
        let diff = tab_id(tabs).and_then(|id| tabs.tab_mut(id));
        if let Some((tab, folder)) = diff.zip(folder) {
            tab.folder = FilePath::from(folder).to_string();
        }
        window.ctx.request_repaint();
    }

    /// Titles the tab of the diff.
    pub(crate) fn diff_title(&self) -> String {
        let path = self.diff.scope.as_ref().map_or("", |scope| scope.path());
        format!("Diff: {}", paths::name(path))
    }

    /// Lets go of the diff once its tab has closed, and follows the file viewed while it is open.
    pub(super) fn follow(&mut self, tabs: &Tabs) {
        if !tabs.contains(DIFF) {
            if self.diff.scope.is_some() {
                self.diff = Diff { side_by_side: self.diff.side_by_side, ..Diff::default() };
                self.listed = None;
            }
            return;
        }
        let Some(tab) = led_file(tabs) else { return };
        let path = tab.path().clone();
        if self.diff.followed.as_ref() == Some(&path) {
            return;
        }
        self.diff.followed = Some(path.clone());
        match &self.diff.scope {
            Some(Scope::File(shown)) if *shown != path => {
                let doc = tabs.doc_of(tab);
                let caret = doc.map(|doc| {
                    let text = doc.text();
                    text.char_to_line(tab.views.text.selection.1.min(text.len_chars()))
                });
                self.diff.set(Scope::File(path.clone()));
                self.diff.aim = Some(Aim { path, line: caret, top: false });
            }
            Some(scope @ Scope::Folder(_)) if scope.has(&path) => {
                self.diff.aim = Some(Aim { path, line: None, top: true });
            }
            _ => {}
        }
    }

    /// Draws the diff in `view`, and gives the file and the place of the line that was clicked.
    pub(crate) fn diff_page(
        &mut self,
        ui: &mut Ui,
        window: &mut Window,
        (view, page_keys): (ViewId, bool),
    ) -> Option<(FilePath, Range<Position>)> {
        let area = ui.available_rect_before_wrap();
        ui::diff::ground(ui, area);
        let scope = self.diff.scope.clone()?;
        let words = |ui: &mut Ui, words: &str| {
            ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                ui.centered_and_justified(|ui| ui::hint(ui, words));
            });
        };
        let Some(files) = self.changed(window, scope.path()) else {
            match self.known_repo(scope.path()).is_some() || !self.finding.is_empty() {
                true => ui::loading(ui, "Comparing…", window.shared.limits.refresh),
                false => words(ui, "No differences"),
            }
            return None;
        };
        let sizes = Sizes::from_ui(ui);
        // The page is taken for the frame, since a press on it changes the state that it was laid out from.
        let page = match self.diff.page.take() {
            Some(page) if Arc::ptr_eq(&page.files, &files) && page.multifile.sizes() == sizes => {
                page
            }
            _ => {
                let within = files.iter().enumerate().filter(|(_, file)| scope.has(&file.path));
                let shape = Shape {
                    side_by_side: self.diff.side_by_side,
                    folder: scope.is_folder(),
                    revealed: &self.diff.revealed,
                    hidden: &self.diff.hidden,
                    sizes,
                };
                let multifile = layout::files(within, &shape);
                Page { files, multifile }
            }
        };
        if page.multifile.files.is_empty() {
            words(ui, "No differences");
            self.diff.page = Some(page);
            return None;
        }
        let copies = page_keys && ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy)));
        let picks = self.scroll(ui, window, (view, area), &page);
        if copies || picks.menu == Some(MenuPick::Copy) {
            self.copy(window, &page);
        }
        if let (Some(MenuPick::Stage(chunk)), Some((path, _))) = (picks.menu, &self.diff.target)
            && let Some(file) = page.files.iter().find(|file| file.path == *path)
        {
            self.stage_chunk(window, file, chunk);
        }
        if !picks.changed {
            self.diff.page = Some(page);
        }
        // The file that a line opens is not scrolled to, since the line is on the page.
        if let Some((path, _)) = &picks.opened {
            self.diff.followed = Some(path.clone());
        }
        picks.opened
    }

    /// Draws the headings and the lines of `page` that are in view.
    fn scroll(
        &mut self,
        ui: &mut Ui,
        window: &Window,
        (view, area): (ViewId, Rect),
        page: &Page,
    ) -> Picks {
        let id = window.id.of(("diff", view));
        let mut picks = Picks::default();
        let multifile = &page.multifile;
        let offset = self.diff.aim.take().and_then(|aim| {
            let mut files = multifile.files.iter();
            let found = files.find(|found| page.files[found.file.at].path == aim.path)?;
            let line = aim.line.zip(page.files[found.file.at].lines());
            let line = line.map(|(new, compared)| found.file.line_of(compared, new));
            let top = line.and_then(|line| multifile.line_top(found, |part| part.index_of(line)));
            let above = if aim.top { multifile.sizes().heading } else { area.height() / 3.0 };
            Some(top.map_or(multifile.heading_top(found), |top| top - above))
        });
        self.pan(ui, area);
        let offset = multifile.show(ui, "diff", offset, |ui, file, part| match part {
            Some(part) => self.part(ui, window, id, (page, file, part), &mut picks),
            None => picks.changed |= self.heading(ui, window, &page.files[file.at]),
        });
        if let Some((file, mut parts)) = multifile.first(offset) {
            let changed = &page.files[file.at];
            let under = parts.find_map(|(part, down)| match part {
                Part::Lines(lines) => file.lines.get(lines.start + down),
                _ => None,
            });
            let new = under.zip(changed.lines()).map_or(0, |(&line, found)| new_line(found, line));
            self.diff.top = Some((changed.path.clone(), new));
        }
        let selected = self.diff.selection.as_ref().is_some_and(|s| s.anchor != s.head);
        let shortcut = ui
            .ctx()
            .format_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::C));
        let copy = Action::edit(MenuPick::Copy, ui::icon::COPY, "Copy").muted(!selected);
        let mut groups = vec![vec![copy.shortcut(Some(&shortcut))]];
        if let Some((path, Some(chunk))) = &self.diff.target
            && let Some(file) = page.files.iter().find(|file| file.path == *path)
            && Git::stages_chunks(file)
            && let Some(found) = file.lines().and_then(|found| found.chunks.get(*chunk as usize))
        {
            let name = if found.staged { "Unstage Chunk" } else { "Stage Chunk" };
            groups.push(vec![Action::new(MenuPick::Stage(*chunk), name)]);
        }
        picks.menu = ui::menu::context_at(ui, id.with("menu"), picks.menu_opens, &groups);
        picks
    }

    /// Moves long lines sideways as the pointer scrolls over `area`.
    fn pan(&mut self, ui: &Ui, area: Rect) {
        if ui.rect_contains_pointer(area) {
            self.diff.scroll -= ui.input(|i| i.smooth_scroll_delta().x);
        }
        let room = match self.diff.side_by_side {
            true => area.width() * 0.5,
            false => area.width(),
        };
        // The gutter and a margin take a part of the room.
        let max_scroll = (self.diff.widest + ui::theme(ui).gap * 8.0 - room).max(0.0);
        self.diff.scroll = self.diff.scroll.clamp(0.0, max_scroll);
    }

    /// Draws the heading of `file`, and gives whether the page has to be laid out again.
    fn heading(&mut self, ui: &mut Ui, window: &Window, file: &Changed) -> bool {
        let (added, removed) = file.counts();
        let heading = ui::diff::Heading {
            path: &folders::label(&window.folders, &file.path),
            tag: FileKind::tag_for(&file.path, window.tabs.kind(&file.path)),
            added,
            removed,
            untracked: file.untracked(),
            hidden: self.diff.hidden.contains(&file.path),
            narrows: self.diff.scope.as_ref().is_some_and(Scope::is_folder),
        };
        let top = Aim { path: file.path.clone(), line: None, top: true };
        match ui::diff::heading(ui, &heading) {
            None => return false,
            Some(Press::Toggle) => {
                if !self.diff.hidden.remove(&file.path) {
                    self.diff.hidden.insert(file.path.clone());
                    // The rest of a file that is hidden while its heading is at the top would leave the next file there.
                    if self.diff.top.as_ref().is_some_and(|(path, _)| *path == file.path) {
                        self.diff.aim = Some(top);
                    }
                }
                self.diff.selection = None;
            }
            Some(Press::Widen) => {
                self.diff.set(Scope::Folder(paths::parent(&file.path).into()));
                self.diff.aim = Some(top);
            }
            Some(Press::Narrow) => {
                self.diff.set(Scope::File(file.path.clone()));
                self.diff.aim = Some(top);
            }
        }
        ui.ctx().request_repaint();
        true
    }

    /// Draws one part of a file over the room of `ui`.
    fn part(
        &mut self,
        ui: &mut Ui,
        window: &Window,
        id: egui::Id,
        (page, file, part): (&Page, &FileLines, &Part),
        picks: &mut Picks,
    ) {
        let changed = &page.files[file.at];
        let (rect, gutter) = (ui.max_rect(), ui::multifile::gutter(ui, file.digits));
        match part {
            Part::Note(note) => ui::diff::note(ui, (rect, gutter), note),
            Part::Skip(gap, lines, shown) => {
                let row = ui::skip::row(ui, id.with(&gap.key), (rect, gutter), *lines, *shown);
                if let Some(pick) = row {
                    let revealed = self.diff.revealed.entry(gap.key.clone()).or_default();
                    *revealed = revealed.after(pick, gap);
                    (self.diff.selection, picks.changed) = (None, true);
                }
            }
            Part::Lines(lines) => {
                let Body::Lines(compared) = &changed.body else { return };
                match self.diff.side_by_side {
                    false => {
                        let place = (id, rect, gutter, 0);
                        self.lines(ui, window, place, (changed, compared, file, lines), picks);
                    }
                    true => {
                        let middle = rect.center().x.round();
                        let sides = [rect.with_max_x(middle), rect.with_min_x(middle + 1.0)];
                        for (side, half) in sides.into_iter().enumerate() {
                            let place = (id, half, gutter, side);
                            self.lines(ui, window, place, (changed, compared, file, lines), picks);
                        }
                        ui::diff::divider(ui, middle, rect.y_range());
                    }
                }
            }
        }
    }

    /// Draws the lines of one side of a file, and takes the presses on them.
    fn lines(
        &mut self,
        ui: &mut Ui,
        window: &Window,
        (id, rect, gutter, side): (egui::Id, Rect, f32, usize),
        (changed, compared, file, range): (&Changed, &Arc<Comparison>, &FileLines, &Range<usize>),
        picks: &mut Picks,
    ) {
        let height = ui::multifile::line_height(ui);
        // Only the lines in view are laid out.
        let clip = ui.clip_rect();
        let first = ((clip.top() - rect.top()).max(0.0) / height) as usize;
        let last = ((clip.bottom() - rect.top()).max(0.0) / height).ceil() as usize;
        let seen = range.start + first.min(range.len())..range.start + last.min(range.len());
        let top = rect.top() + (seen.start - range.start) as f32 * height;
        let at = |line: usize| {
            file.lines[line][side].map(|row| (row as usize, compared.rows[row as usize]))
        };
        let rows: Vec<_> = seen.clone().map(at).collect();
        for from in [From::Head, From::Index, From::Text] {
            if rows.iter().flatten().any(|(_, row)| row.from == from) {
                self.color(ui, window, (&changed.path, from), compared.source_of(from));
            }
        }
        let selection = self.diff.selection.as_ref();
        let selection = selection.filter(|s| s.side == side && s.path == changed.path);
        let side_by_side = self.diff.side_by_side;
        let lines: Vec<ui::diff::Line> = (seen.clone().zip(&rows))
            .map(|(line, row)| {
                let Some((at, row)) = row else {
                    return ui::diff::Line { kind: Kind::Blank, ..Default::default() };
                };
                let text = compared.source(row).line(row.at as usize);
                let colors = self.diff.colors.get(&(changed.path.clone(), row.from));
                let colors = colors
                    .filter(|colors| Arc::ptr_eq(&colors.source, compared.source_of(row.from)));
                let old = row.kind == Kind::Removed || (side_by_side && side == 0);
                ui::diff::Line {
                    number: if old { row.old } else { row.new }.map(|number| number as usize),
                    text,
                    tokens: colors.map_or(&[], |colors| colors.lexed.runs(row.at as usize)),
                    kind: row.kind,
                    staged: compared.is_staged(row),
                    ends: compared.ends(*at),
                    selected: selection.and_then(|s| s.on(line, text)),
                }
            })
            .collect();
        let shown = Rect::from_min_max(pos2(rect.left(), top), rect.max);
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let drawn = ui::diff::lines(ui, (shown, gutter), self.diff.scroll, &lines, pointer);
        self.diff.widest = self.diff.widest.max(drawn.widest);
        let id = id.with((&changed.path, range.start, side));
        let sensed = ui.interact(rect, id, Sense::click_and_drag());
        if sensed.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        let hit = drawn.at.map(|(line, char)| (seen.start + line, char));
        if sensed.drag_started()
            && let Some(anchor) = ui.input(|i| i.pointer.press_origin()).and_then(|origin| {
                let at = ui::diff::lines_at(ui, (shown, gutter), self.diff.scroll, &lines, origin);
                at.map(|(line, char)| (seen.start + line, char))
            })
        {
            let path = changed.path.clone();
            self.diff.selection = Some(Selection { path, side, anchor, head: anchor });
        }
        // A drag goes on over the parts after the one that it started on.
        if ui.input(|i| i.pointer.primary_down())
            && let Some(hit) = hit
            && let Some(selection) = &mut self.diff.selection
            && selection.path == changed.path
            && selection.side == side
            && ui.ctx().dragged_id().is_some()
        {
            selection.head = hit;
            ui.ctx().request_repaint();
        }
        if sensed.secondary_clicked() {
            let chunk = hit.and_then(|(line, _)| at(line)).and_then(|(_, row)| row.chunk);
            self.diff.target = Some((changed.path.clone(), chunk));
            picks.menu_opens = true;
        }
        if sensed.clicked() {
            self.diff.selection = None;
            if let Some((line, char)) = hit.filter(|_| !changed.gone) {
                let new = new_line(compared, file.lines[line]);
                // A removed line is not in the text, so its place there is the start of the line after it.
                let in_text = at(line).is_some_and(|(_, row)| row.new.is_some());
                let place = (new, if in_text { char } else { 0 });
                picks.opened = Some((changed.path.clone(), place..place));
            }
        }
    }

    /// Colors the text `source` of the file `path`, off the frame where it is long.
    fn color(
        &mut self,
        ui: &Ui,
        window: &Window,
        (path, from): (&FilePath, From),
        source: &Arc<Source>,
    ) {
        let colors = self.diff.colors.entry((path.clone(), from));
        let colors = colors.or_insert_with(|| Colors {
            source: Arc::default(),
            lexed: Lexed::default(),
            work: None,
        });
        if let Some(lexed) = work::poll(&mut colors.work).0.pop() {
            colors.lexed = lexed;
        }
        if Arc::ptr_eq(&colors.source, source) {
            return;
        }
        colors.source = Arc::clone(source);
        let Some(lang) = window.tabs.kind(path).and_then(FileKind::lang) else { return };
        if source.text.len() <= window.shared.limits.frame_bytes {
            colors.lexed.update(lang, FENCES, &source.text);
            return;
        }
        let (mut lexed, source) = (std::mem::take(&mut colors.lexed), Arc::clone(source));
        let deadline = window.shared.limits.background;
        colors.work = Some(Work::start(ui.ctx(), Some(deadline), move |job| {
            lexed.update(lang, FENCES, &source.text);
            job.send(lexed);
            Ok(())
        }));
    }

    /// Copies the selected chars.
    fn copy(&self, window: &mut Window, page: &Page) {
        let Some(selection) = self.diff.selection.as_ref() else { return };
        let mut files = page.multifile.files.iter().map(|found| &found.file);
        let Some(file) = files.find(|file| page.files[file.at].path == selection.path) else {
            return;
        };
        let Some(compared) = page.files[file.at].lines() else { return };
        let text = layout::selected(compared, &file.lines, selection.side, selection.ends());
        if !text.is_empty() {
            let ctx = window.ctx.clone();
            window.shared.copy(&ctx, Content::Text(text), "text".into());
        }
    }
}

/// The outcome of the presses on the page.
#[derive(Default)]
struct Picks {
    opened: Option<(FilePath, Range<Position>)>,
    menu: Option<MenuPick>,
    menu_opens: bool,
    /// Whether the page has to be laid out again.
    changed: bool,
}

impl Changed {
    fn lines(&self) -> Option<&Arc<Comparison>> {
        match &self.body {
            Body::Lines(compared) => Some(compared),
            Body::Note(_) => None,
        }
    }
}

/// Finds the text's line at or after `line` of the page.
fn new_line(compared: &Comparison, line: [Option<u32>; 2]) -> usize {
    let rows = line.into_iter().flatten();
    let new = rows.clone().find_map(|at| compared.rows[at as usize].new);
    let after = || {
        let at = rows.max()? as usize;
        compared.rows[at..].iter().find_map(|row| row.new)
    };
    let last = compared.text.len().saturating_sub(1);
    new.or_else(after).map_or(last, |new| new as usize)
}

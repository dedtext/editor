//! The tree's file operations, such as new files, renames, moves, copies and deletions.
//!
//! Files that Finder copies paste into the tree, and files that it drags in land in the tree or open in tabs.
//!
//! A create or a rename is one bounded call on the frame. A move, a copy or a deletion runs off it, then tabs follow.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use egui::{Response, Ui};
use ui::tree::{Entry, Highlight, Marks};

use crate::document::Doc;
use crate::document::workspace::{Change, WorkspaceHistory};
use crate::features::files::tree::FileTree;
use crate::focus::{Selection, ViewId, unfocus_widgets};
use crate::system::clipboard::Content;
use crate::system::work::{self, Outcome, Stdin, Work};
use crate::system::{Clipboard, ClipboardResult, Clipping, desktop};
use crate::window::{
    Choices, Command, Confirmation, Effect, Modal, Subject, SubjectKey, Tab, Tabs, Window, about,
    thousands,
};
use crate::workspace::FilePath;
use crate::workspace::files::{self, Folder};
use crate::workspace::folders::{self, innermost};
use crate::workspace::paths::{self, under, within};

/// The destination of each path of a move or a copy.
pub(crate) type Moves = Vec<(String, Option<String>)>;

/// The kind of a run of [`Explorer::file`].
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Op {
    Move,
    Copy,
    Trash,
    /// A move to the Trash of the paths that a drag out of the window dropped on the Trash in the Dock.
    TrashDropped,
}

/// The prompt that asks whether to move the tree's selection to the Trash.
#[derive(PartialEq)]
struct Delete;

/// The menu of every row of the tree and of the space under them.
pub(crate) const MENU: [&[Command]; 6] = [
    &[Command::NewFile, Command::NewFolder, Command::NewTerminal],
    &[Command::OpenDiff],
    &[Command::Cut, Command::Copy, Command::Paste],
    &[Command::Rename, Command::Delete],
    &[Command::CopyPath, Command::CopyRelativePath],
    &[Command::RevealInFinder],
];

/// The glyph that leads `command` in a menu.
fn glyph(command: Command) -> Option<&'static str> {
    match command {
        Command::Copy => Some(ui::icon::COPY),
        Command::Paste => Some(ui::icon::CLIPBOARD),
        _ => None,
    }
}

impl Op {
    /// Describes how the operation failed.
    fn failure(self) -> &'static str {
        match self {
            Op::Move => "Could not move",
            Op::Copy => "Could not copy",
            Op::Trash | Op::TrashDropped => "Could not delete",
        }
    }
}

/// The paths that Cut or Copy took.
pub(crate) struct TreeClip {
    paths: Vec<String>,
    /// Whether Cut took them.
    cut: bool,
    /// Their full paths.
    text: String,
}

#[derive(Default)]
pub(crate) struct Explorer {
    /// The path whose name is typed in its row, and the name typed.
    pub(crate) naming: Option<(String, String)>,
    pub(crate) picker: Option<Picker>,
    pub(crate) selection: BTreeSet<String>,
    /// The row that a shift click extends the selection from.
    anchor: Option<String>,
    /// The row that Shift and an arrow move the selection's far end from.
    head: Option<String>,
    /// The row that the tree scrolls into view on its next frame.
    pub(crate) reveal: Option<String>,
    pub(crate) clipboard: Option<TreeClip>,
    /// The drag of files from another app over the window on this frame.
    foreign: Option<Foreign>,
    /// The folder that a drag from another app lands in.
    landing: Option<String>,
    /// Each move, copy or deletion running, with its moves and the paths in the Trash that a deletion printed so far.
    running: Vec<(Work<String>, Moves, Op, Vec<String>)>,
    /// The moves that a drag dropped on a folder on this frame.
    dropped: Option<Moves>,
    /// The rename that was done on disk on this frame.
    rename: Option<(String, String)>,
}

/// A drag of files from another app, such as Finder, over the window.
struct Foreign {
    /// The position of the pointer.
    at: Option<egui::Pos2>,
    /// The paths dropped on this frame.
    dropped: Vec<PathBuf>,
    /// The folder of the tree under the pointer, found as the rows are drawn.
    over: Option<String>,
}

/// The modal that asks for the name of a new file, or a folder, and its parent.
pub(crate) struct Picker {
    folder: bool,
    /// The untitled tab whose text the new file takes.
    from: Option<ViewId>,
    parent: String,
    fixed: bool,
    unfolded: BTreeSet<String>,
    name: String,
    /// The chars of the name to select when its box next takes the focus.
    focus: Option<std::ops::Range<usize>>,
}

impl Picker {
    /// Opens the new file or folder picker in `on` or the file's folder.
    ///
    /// A `fixed` picker creates it there, as a row of the tree asks, and any other starts its tree of folders there.
    pub(crate) fn new(folder: bool, on: &str, dir: bool, fixed: bool) -> Picker {
        let parent = if dir { on } else { paths::parent(on) };
        let unfolded = [""].into_iter().chain(paths::ancestors(parent)).map(str::to_string);
        let unfolded = unfolded.collect();
        let (name, focus) = (String::new(), Some(0..0));
        Picker { folder, from: None, parent: parent.into(), fixed, unfolded, name, focus }
    }

    /// The picker that saves the untitled tab of `from` as a new file named `name` in `folder`.
    pub(crate) fn save(from: ViewId, folder: &str, name: String) -> Picker {
        let stem = name.rfind('.').filter(|&at| at > 0).unwrap_or(name.len());
        let focus = Some(0..name[..stem].chars().count());
        let from = Some(from);
        Picker { from, name, focus, ..Picker::new(false, folder, true, false) }
    }
}

struct DraggedPaths(Vec<String>);

/// Why nothing may be created by the name `name` in `folder`.
fn refused(folder: &str, name: &str) -> Option<String> {
    let at = PathBuf::from(within(folder, name));
    let what = if at.is_dir() { "Folder" } else { "File" };
    if name.trim().is_empty() || name.contains('/') {
        return Some("Enter a single name without /".into());
    }
    at.symlink_metadata().is_ok().then(|| format!("{what} `{name}` already exists"))
}

/// Whether `on` is on disk and is not one of `folders`, which cannot be moved, copied or deleted from the tree.
pub(crate) fn clippable(folders: &[PathBuf], on: &str) -> bool {
    !on.is_empty()
        && crate::workspace::folders::position(folders, on).is_none()
        && paths::on_disk(on)
}

/// Whether `path` may move into `folder`.
fn movable(path: &str, folder: &str) -> bool {
    let free = refused(folder, paths::name(path)).is_none();
    paths::parent(path) != folder && !under(folder, path) && free
}

impl Explorer {
    /// Clears the selection.
    pub(crate) fn unselect(&mut self) {
        self.selection.clear();
        (self.anchor, self.head) = (None, None);
    }

    /// Selects only `path`.
    pub(crate) fn select_alone(&mut self, path: &str) {
        (self.selection, self.anchor, self.head) = ([path.into()].into(), Some(path.into()), None);
    }

    /// Whether the selection has more than one row, `path` among them.
    pub(crate) fn many(&self, path: &str) -> bool {
        self.selection.len() > 1 && self.selection.contains(path)
    }

    /// The paths that a row's command on `path` acts on.
    pub(crate) fn targets(&self, path: &str) -> Vec<String> {
        match self.selection.contains(path) {
            true => outermost(&self.selection),
            false => vec![path.to_string()],
        }
    }

    /// Keeps the paths that a row's Cut or Copy on `on` acts on.
    ///
    /// Their full paths go on the clipboard as text. A cut says nothing. A row of one of `folders` keeps nothing.
    pub(crate) fn clip(&mut self, folders: &[PathBuf], on: &str, cut: bool) -> ClipboardResult {
        if !clippable(folders, on) {
            return ClipboardResult::Handled;
        }
        let paths = self.targets(on);
        let note = match paths.as_slice() {
            [path] => format!("`{}`", paths::name(path)),
            paths => format!("{} items", thousands(paths.len())),
        };
        let text: Vec<String> = paths.iter().map(|path| paths::native(Path::new(path))).collect();
        let text = text.join("\n");
        self.clipboard = Some(TreeClip { paths: paths.clone(), cut, text: text.clone() });
        // Only a copy puts the files, which a paste takes as copies.
        let content = if cut { Content::Text(text) } else { Content::Files(text, paths) };
        ClipboardResult::Copied { content, note: (!cut).then_some(note) }
    }

    /// Whether a paste into `on` has something to paste.
    pub(crate) fn pastes(&self, clipboard: &Clipboard, on: &str) -> bool {
        paths::on_disk(on) && (self.clipboard.is_some() || !clipboard.files().is_empty())
    }

    /// Pastes what Finder or the tree copied into `on` or the file's folder.
    ///
    /// Files that Finder copied are on the system's clipboard only while nothing was copied since, so they come first.
    /// A paste of them copies them, as a paste in Finder does. A cut forgets what it took once its move starts.
    pub(crate) fn paste(&mut self, ctx: &mut ExplorerCtx, on: &str) {
        let copied = ctx.window.shared.platform.clipboard.files();
        if !copied.is_empty() {
            let paths = copied.iter().map(|p| local(p)).collect();
            self.land(ctx, on, paths, false);
            return;
        }
        let Some(clipboard) = &self.clipboard else { return };
        let (paths, cut) = (clipboard.paths.clone(), clipboard.cut);
        if self.land(ctx, on, paths, cut) && cut {
            self.clipboard = None;
        }
    }

    /// Whether `path` is or is inside a path that Cut took.
    pub(crate) fn cut(&self, path: &str) -> bool {
        let clipboard = self.clipboard.as_ref().filter(|c| c.cut);
        clipboard.is_some_and(|c| c.paths.iter().any(|p| under(path, p)))
    }

    /// Notes `folder` as where a drag from another app lands.
    pub(crate) fn reach(&mut self, rect: egui::Rect, folder: &str) {
        if let Some(foreign) = &mut self.foreign
            && foreign.at.is_some_and(|at| rect.contains(at))
        {
            foreign.over = Some(folder.into());
        }
    }

    /// Whether a drag from another app lands in `folder`.
    pub(crate) fn lands(&self, folder: &str) -> bool {
        self.landing.as_deref() == Some(folder)
    }

    /// Forgets what Cut took.
    pub(crate) fn uncut(&mut self) {
        self.clipboard = self.clipboard.take().filter(|c| !c.cut);
    }
}

/// The first name for a copy of `name` that `free` accepts.
///
/// The words go before the extension, as Finder puts them, and after the whole of a name that starts with its only dot.
pub(crate) fn copy_name(name: &str, free: impl Fn(&str) -> bool) -> String {
    let stem = name.rfind('.').filter(|&at| at > 0).unwrap_or(name.len());
    let (stem, extension) = name.split_at(stem);
    let names = (1..).map(|n| match n {
        1 => name.to_string(),
        2 => format!("{stem} copy{extension}"),
        n => format!("{stem} copy {}{extension}", n - 1),
    });
    names.into_iter().find(|n| free(n)).unwrap_or_default()
}

/// Quotes a single path in `moves` between backticks, or counts its paths.
fn what(moves: &Moves) -> String {
    match &moves[..] {
        [(path, _)] => format!("`{}`", paths::name(path)),
        _ => format!("{} items", moves.len()),
    }
}

/// Keeps the paths of `selection` that no other of them contains.
pub(crate) fn outermost(selection: &BTreeSet<String>) -> Vec<String> {
    let inner = |p: &&String| selection.iter().any(|o| o != *p && under(p, o));
    selection.iter().filter(|p| !inner(p)).cloned().collect()
}

/// The window state that a tree row borrows besides the explorer's own.
pub(crate) struct RowCtx<'a> {
    /// The rows that the tree shows.
    pub(crate) rows: &'a [files::Row],
    /// The folders of the workspace.
    pub(crate) folders: &'a [PathBuf],
    /// The toasts that say why a name typed cannot be used.
    pub(crate) toasts: &'a mut ui::Toasts,
}

impl Explorer {
    /// Draws the row of `path` and selects it on a click.
    ///
    /// It also gives the index in `chain` of the leading folder under the pointer of a right click.
    /// Shift or Command means that the click only changed the selection. The row is not returned where the name of
    /// `path` or of a folder of its `chain` is typed in its place.
    pub(crate) fn row(
        &mut self,
        ui: &mut Ui,
        ctx: &mut RowCtx,
        depth: usize,
        (path, chain): (&str, &[String]),
        (entry, name, marks, unselected): (Entry, &str, Marks, Highlight),
    ) -> Option<(Response, Option<usize>, bool)> {
        let renaming = self.naming.as_ref().map(|n| n.0.as_str());
        if renaming.is_some_and(|p| p == path || chain.iter().any(|c| c == p)) {
            let file = matches!(entry, Entry::File { .. });
            self.naming(ui, ctx, file, |ui, name, blocked| {
                ui::tree::naming(ui, depth, entry, name, blocked)
            });
            return None;
        }
        let selection = &self.selection;
        let selected = selection.contains(path) || chain.iter().any(|c| selection.contains(c));
        let folder = matches!(entry, Entry::Folder { .. });
        let lands = folder && self.lands(path);
        let highlight = match selected || lands {
            true => Highlight::Selected { active: unselected == Highlight::Active },
            false => unselected,
        };
        // A row that Cut took is subtle as an ignored one is, until the paste moves it.
        let marks = Marks { ignored: marks.ignored || self.cut(path), ..marks };
        let (row, spans) = ui::tree::entry(ui, highlight, depth, entry, name, marks);
        self.reach(row.rect, if folder { path } else { paths::parent(path) });
        let leading: Vec<_> = spans.into_iter().zip(chain.iter().map(String::as_str)).collect();
        for &(span, folder) in &leading {
            self.reach(span, folder);
            if self.lands(folder) {
                ui::drag::onto(ui, span);
            }
        }
        let row = self.drag(ui, ctx, row, (path, &leading), (entry, depth));
        let clicked = row.interact_pointer_pos().filter(|_| row.secondary_clicked());
        let segment = clicked.and_then(|at| leading.iter().position(|(span, _)| span.contains(at)));
        let (shift, command) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
        match (row.clicked(), command) {
            (true, true) => self.toggle(path),
            (true, false) => self.select(ctx.rows, path, shift),
            _ => {}
        }
        Some((row, segment, shift || command))
    }

    /// Adds `path` to the selection or takes `path` out, as a ⌘-click does, and extends from `path` next.
    fn toggle(&mut self, path: &str) {
        if !self.selection.remove(path) {
            self.selection.insert(path.into());
        }
        (self.anchor, self.head) = (Some(path.into()), None);
    }

    /// Selects only `path`, or with `shift` every row of `rows` between it and the row clicked before.
    fn select(&mut self, rows: &[files::Row], path: &str, shift: bool) {
        let paths = || rows.iter().filter_map(files::Row::path);
        let at = |p: &str| paths().position(|o| o == p);
        match (shift, self.anchor.as_deref().and_then(at), at(path)) {
            (true, Some(from), Some(to)) => {
                let (first, last) = (from.min(to), from.max(to));
                let rows = paths().skip(first).take(last - first + 1).map(str::to_string);
                self.selection = rows.collect();
                self.head = Some(path.into());
            }
            _ => self.select_alone(path),
        }
    }

    /// Lets the row of `path` drag and lets a folder's row take a drop.
    ///
    /// A drop on the span of one of the row's `leading` folders lands in that folder rather than in `path`.
    /// Inside the window, egui draws the drag's ghost, and [`leave`] hands it to the platform at the window's edge.
    pub(crate) fn drag(
        &mut self,
        ui: &Ui,
        ctx: &mut RowCtx,
        row: Response,
        (path, leading): (&str, &[(egui::Rect, &str)]),
        (entry, depth): (Entry, usize),
    ) -> Response {
        let row = row.interact(egui::Sense::drag());
        let section =
            path.is_empty() || crate::workspace::folders::position(ctx.folders, path).is_some();
        ui::drag::source(ui, &row, || {
            let paths = self.targets(path);
            let more =
                if paths.len() > 1 { format!(" +{}", paths.len() - 1) } else { String::new() };
            let name = format!("{}{more}", paths::name(path));
            let ghost = ui::drag::Ghost::Row { entry, name, depth };
            (!section).then_some((DraggedPaths(paths), ghost))
        });
        let pointer = ui.ctx().pointer_latest_pos();
        let over = leading.iter().find(|(span, _)| pointer.is_some_and(|at| span.contains(at)));
        let (folder, area) = over.map_or((path, row.rect), |&(span, folder)| (folder, span));
        let landing = |DraggedPaths(paths): &DraggedPaths| {
            let lands = paths.iter().all(|p| movable(p, folder));
            (matches!(entry, Entry::Folder { .. }) && lands).then_some(ui::drag::Landing::Onto)
        };
        if let Some((dragged, _)) = ui::drag::target_in(ui, &row, area, landing) {
            let to = |p: &String| (p.clone(), Some(within(folder, paths::name(p))));
            self.dropped = Some(dragged.0.iter().map(to).collect());
        }
        row
    }

    /// Draws the header of the workspace folder `path` with a box for its name, and returns whether its name is typed.
    pub(crate) fn header_naming(
        &mut self,
        ui: &mut Ui,
        ctx: &mut RowCtx,
        path: &str,
        look: (bool, bool),
    ) -> bool {
        let typing = self.naming.as_ref().is_some_and(|(naming, _)| naming == path);
        if typing {
            self.naming(ui, ctx, false, |ui, name, blocked| {
                ui::tree::section_naming(ui, name, look, blocked)
            });
        }
        typing
    }

    /// Draws with `draw` the row whose name is typed and renames its path on Enter.
    ///
    /// The extension of a `file` is not selected. A toast says why a name cannot be used.
    fn naming(
        &mut self,
        ui: &mut Ui,
        ctx: &mut RowCtx,
        file: bool,
        draw: impl FnOnce(&mut Ui, (&mut String, std::ops::Range<usize>), bool) -> Option<bool>,
    ) {
        let Some((path, name)) = &mut self.naming else { return };
        // The parent of a folder at the root of the disk is the root.
        let parent = Some(paths::parent(path)).filter(|parent| !parent.is_empty()).unwrap_or("/");
        let to = within(parent, name.trim());
        let unchanged = to == *path || name.trim().is_empty();
        let why = refused(parent, name.trim()).filter(|_| !unchanged);
        let stem = name.rfind('.').filter(|&at| at > 0 && file);
        let stem = name[..stem.unwrap_or(name.len())].chars().count();
        let from = path.clone();
        match (draw(ui, (name, 0..stem), why.is_some()), why) {
            (None, _) => {}
            (Some(true), Some(why)) => ctx.toasts.push(Err(format!("Could not rename\n{why}"))),
            (Some(false), _) => self.naming = None,
            (Some(true), None) => {
                self.naming = None;
                match std::fs::rename(&from, &to) {
                    _ if unchanged => {}
                    Ok(()) => self.rename = Some((from, to)),
                    Err(why) => ctx.toasts.push(Err(format!("Could not rename\n{why}"))),
                }
            }
        }
    }
}

/// The window state that the explorer's keys and file operations borrow besides its own.
pub(crate) struct ExplorerCtx<'a> {
    pub(crate) window: &'a mut Window,
    pub(crate) tree: &'a mut FileTree,
    /// The rows of the files with matches, while the tree shows them in place of its own.
    pub(crate) found: Option<&'a [files::Row]>,
}

impl ExplorerCtx<'_> {
    /// The rows that the tree shows.
    pub(crate) fn rows(&self) -> &[files::Row] {
        self.found.unwrap_or_else(|| self.tree.shown_rows())
    }

    /// Whether the tree shows a search or a filter, either of which shows every folder's tree open.
    fn filtering(&self) -> bool {
        self.found.is_some() || !self.tree.filter.trim().is_empty()
    }

    /// Walks the folders and lists their open ignored folders again on the next frame.
    ///
    /// A walk that runs may have missed the change, so it gives way. Several refreshes in a frame start one walk.
    pub(crate) fn refresh(&mut self) {
        (self.tree.walk, self.tree.stirred) = (None, true);
        self.tree.restale();
        self.window.ctx.request_repaint();
    }

    /// Moves the folders of the workspace under `from` to `to`.
    fn move_folders(&mut self, from: &str, to: &str) {
        let mut moved = false;
        for folder in &mut self.window.folders {
            let Some(path) = FilePath::from(&*folder).relocated(from, to) else { continue };
            self.tree.watcher.unwatch(folder);
            *folder = PathBuf::from(&path);
            self.tree.watcher.watch(folder);
            moved = true;
        }
        if moved {
            self.tree.relocate(from, to, &self.window.folders);
        }
    }

    /// Moves `view`'s untitled tab to `path`.
    ///
    /// The kind of the file, and so the coloring and the server, follow from the new name. The history stays.
    pub(crate) fn save_as(&mut self, view: ViewId, path: &str) {
        let Some(from) = self.window.tabs.path(view).cloned() else { return };
        self.repath(&from, path);
        self.tree.layout.unfolded.extend(paths::ancestors(path).map(str::to_string));
        self.window.tabs.save(&self.window.ctx, path);
    }

    /// Moves the tabs of `old` to `path` and chooses their language again.
    fn repath(&mut self, old: &str, path: &str) {
        let path = &FilePath::from(path);
        self.window.tabs.repath(old, path);
        let loose = innermost(&self.window.folders, path).is_none() && paths::on_disk(path);
        let Some(doc) = self.window.tabs.doc_mut(path) else { return };
        let kind = doc.kind();
        doc.rename(path);
        doc.find_project(loose);
        if doc.kind() != kind {
            let view = crate::views::preview::opening(doc.kind(), path);
            self.window.tabs.iter_mut().filter(|t| t.path() == path).for_each(|t| t.preview = view);
        }
    }
}

impl Explorer {
    /// Finds where among `rows` the selection's far end is, which is the head, the anchor or the topmost row.
    fn cursor(&self, rows: &[files::Row]) -> Option<usize> {
        let paths = || rows.iter().map(files::Row::path);
        let at = |p: &Option<String>| p.as_deref().and_then(|p| paths().position(|o| o == Some(p)));
        let selected = || paths().position(|p| p.is_some_and(|p| self.selection.contains(p)));
        at(&self.head).or_else(|| at(&self.anchor)).or_else(selected)
    }

    /// Selects only the row of `rows` at `at`.
    fn select_row(&mut self, rows: &[files::Row], at: usize) {
        let Some(path) = rows.get(at).and_then(files::Row::path) else { return };
        self.select_alone(path);
        self.reveal = Some(path.to_string());
    }

    /// Selects only the row of `rows` above or below the selection's far end.
    ///
    /// It skips a folder's note, which has no path to select.
    pub(crate) fn step(&mut self, rows: &[files::Row], down: bool) {
        let Some(from) = self.cursor(rows) else { return };
        let has_path = |&at: &usize| rows[at].path().is_some();
        let to = match down {
            true => (from + 1..rows.len()).find(has_path),
            false => (0..from).rev().find(has_path),
        };
        if let Some(to) = to {
            self.select_row(rows, to);
        }
    }

    /// Closes the selected open folder or selects the folder that contains the selection.
    ///
    /// A filter shows every folder's tree, so the key closes nothing while one is typed.
    pub(crate) fn step_out(&mut self, ctx: &mut ExplorerCtx) {
        let filtering = ctx.filtering();
        let rows = ctx.rows();
        let Some(at) = self.cursor(rows) else { return };
        let Some(path) = rows[at].path().map(str::to_string) else { return };
        match &rows[at].item {
            files::Item::Folder(_, true) if !filtering => _ = ctx.tree.fold(&path),
            files::Item::Section(_, true) if !filtering => _ = ctx.tree.layout.folded.insert(path),
            _ => {
                let ancestor =
                    |r: &files::Row| r.path().is_some_and(|p| p != path && under(&path, p));
                if let Some(parent) = rows[..at].iter().rposition(ancestor) {
                    self.select_row(rows, parent);
                }
            }
        }
    }

    /// Opens the selected folder where that folder is closed, and else selects the first row inside the folder.
    pub(crate) fn step_in(&mut self, ctx: &mut ExplorerCtx) {
        let filtering = ctx.filtering();
        let rows = ctx.rows();
        let Some(at) = self.cursor(rows) else { return };
        let Some(path) = rows[at].path().map(str::to_string) else { return };
        match &rows[at].item {
            files::Item::Folder(_, false) if !filtering => ctx.tree.unfold(&path),
            files::Item::Section(_, false) if !filtering => {
                _ = ctx.tree.layout.folded.remove(&path)
            }
            files::Item::Folder(..) | files::Item::Section(..) => {
                let inside = rows.get(at + 1).and_then(files::Row::path);
                if inside.is_some_and(|p| p != path && under(p, &path)) {
                    self.select_row(rows, at + 1);
                }
            }
            _ => {}
        }
    }

    /// Moves keyboard focus to the tree.
    ///
    /// If no file of the tree is shown, as on the page of results, the selection stays. Without one, the first row
    /// below the headers is selected.
    pub(crate) fn focus_tree(&mut self, ctx: &mut ExplorerCtx) {
        unfocus_widgets(&ctx.window.ctx);
        ctx.window.focus.forget();
        let active = ctx.window.tabs.active_path().cloned();
        match active.filter(|p| paths::on_disk(p) && innermost(&ctx.window.folders, p).is_some()) {
            Some(path) => {
                ctx.tree.peek_at(&path, &ctx.window.folders);
                self.select_alone(&path);
                self.reveal = Some(path.to_string());
            }
            None if self.selection.is_empty() => {
                let rows = ctx.rows();
                let inner = rows.iter().position(|r| !matches!(r.item, files::Item::Section(..)));
                if let Some(at) = inner.or((!rows.is_empty()).then_some(0)) {
                    self.select_row(rows, at);
                }
            }
            None => {}
        }
    }

    /// Opens or closes the folder at the selection's far end.
    ///
    /// While the tree shows a search, the page of results scrolls to the file instead, as a click there does.
    pub(crate) fn show_selected(&mut self, ctx: &mut ExplorerCtx) -> Option<String> {
        let filtering = ctx.filtering();
        let rows = ctx.rows();
        let row = rows[self.cursor(rows)?].clone();
        let path = row.path()?.to_string();
        match row.item {
            files::Item::Folder(..) if !filtering && !ctx.tree.fold(&path) => {
                ctx.tree.unfold(&path);
            }
            files::Item::Section(..) if !filtering && !ctx.tree.layout.folded.remove(&path) => {
                ctx.tree.layout.folded.insert(path);
            }
            files::Item::File(_) if ctx.found.is_some() => ctx.tree.shown = Some(path.into()),
            files::Item::File(_) => {
                if !filtering {
                    ctx.tree.pick(&path);
                }
                return Some(path);
            }
            _ => {}
        }
        None
    }

    /// Moves the selection's far end a row and selects every row from the anchor.
    ///
    /// It skips the header of each folder of the window, which is not a file to act on. Where the anchor is not a row
    /// shown, such as after a copy selected its new paths, the topmost row selected becomes the anchor.
    pub(crate) fn extend(&mut self, rows: &[files::Row], down: bool) {
        let rows = rows.iter().filter(|r| !matches!(r.item, files::Item::Section(..)));
        let paths: Vec<&str> = rows.filter_map(files::Row::path).collect();
        let at = |p: Option<&str>| p.and_then(|p| paths.iter().position(|o| *o == p));
        let selected = || paths.iter().position(|p| self.selection.contains(*p));
        let Some(anchor) = at(self.anchor.as_deref()).or_else(selected) else { return };
        let head = at(self.head.as_deref()).unwrap_or(anchor);
        let head = if down { (head + 1).min(paths.len() - 1) } else { head.saturating_sub(1) };
        let (first, last) = (anchor.min(head), anchor.max(head));
        self.selection = paths[first..=last].iter().map(|p| p.to_string()).collect();
        let (anchor, head) = (paths[anchor].to_string(), paths[head].to_string());
        (self.anchor, self.head, self.reveal) = (Some(anchor), Some(head.clone()), Some(head));
    }

    /// Selects every row of `rows` but the header of each folder.
    pub(crate) fn select_all(&mut self, rows: &[files::Row]) {
        let rows = rows.iter().filter(|r| !matches!(r.item, files::Item::Section(..)));
        let paths: Vec<String> = rows.filter_map(files::Row::path).map(str::to_string).collect();
        let (Some(first), Some(last)) = (paths.first().cloned(), paths.last().cloned()) else {
            return;
        };
        self.selection = paths.into_iter().collect();
        (self.anchor, self.head) = (Some(first), Some(last));
    }

    /// Runs `op` off the frame on the paths of `moves`.
    ///
    /// A move or a deletion is one command on every path, followed by a move's folder. A copy is a command per path.
    pub(crate) fn file(&mut self, ctx: &ExplorerCtx, op: Op, moves: Moves) {
        let from = moves.first().map_or("", |(from, _)| from.as_str());
        let folder = folders::run_folder(
            &ctx.window.folders,
            from,
            ctx.window.tabs.doc(from).and_then(Doc::project),
        );
        let command = |args: &[&str]| work::command(args[0], &args[1..], &folder);
        let runs = match op {
            Op::Copy => {
                let copy = |(from, to): &(String, Option<String>)| {
                    let mut run = command(&["cp", "-pRn", "--"]);
                    run.arg(from).args(to);
                    run
                };
                moves.iter().map(copy).collect()
            }
            Op::Move | Op::Trash | Op::TrashDropped => {
                let trash = ctx.window.shared.platform.trash.iter().map(String::as_str);
                let program: Vec<&str> =
                    if op == Op::Move { vec!["mv", "-n", "--"] } else { trash.collect() };
                let mut run = command(&program);
                run.args(moves.iter().map(|(from, _)| from));
                if let Some((_, Some(to))) = moves.first() {
                    run.arg(paths::parent(to));
                }
                vec![run]
            }
        };
        // A deletion prints where each path went in the Trash, which an undo moves it back from.
        let work = Work::start(&ctx.window.ctx, None, move |job| {
            runs.into_iter().try_for_each(|run| {
                let mut process = job.spawn(run, Stdin::Closed)?;
                let printed = process.stdout()?;
                work::lines(printed, |line| line.is_empty() || job.send(line))?;
                process.wait()
            })
        });
        self.running.push((work, moves, op, Vec::new()));
        self.unselect();
    }

    /// Moves or copies `paths` into `on` or the folder of the file `on`.
    ///
    /// A path is absolute. Landing on a folder of `paths` puts them in its parent. A toast says why
    /// the move or copy cannot run, and the call returns false, where:
    ///
    ///   - a path is gone;
    ///   - a folder would go inside itself;
    ///   - a moved path would take a name in use.
    ///
    /// A copy takes the next free name instead.
    fn land(&mut self, ctx: &mut ExplorerCtx, on: &str, paths: Vec<String>, moving: bool) -> bool {
        let folder = if Path::new(on).is_dir() { on } else { paths::parent(on) };
        let folder = if paths.iter().any(|p| p == folder) { paths::parent(folder) } else { folder };
        let folder = folder.to_string();
        let op = if moving { Op::Move } else { Op::Copy };
        let mut names = BTreeSet::new();
        let mut moves = Moves::new();
        for path in paths.iter().filter(|p| !moving || paths::parent(p) != folder) {
            let at = PathBuf::from(path);
            let name =
                at.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let used = |n: &str| names.contains(n) || Path::new(&within(&folder, n)).exists();
            let why = match () {
                _ if at.symlink_metadata().is_err() => format!("`{name}` no longer exists"),
                _ if Path::new(&folder).starts_with(&at) => {
                    format!("`{name}` cannot go inside itself")
                }
                _ if moving && used(&name) => format!("`{name}` already exists in the folder"),
                _ => {
                    let name = if moving { name } else { copy_name(&name, |n| !used(n)) };
                    moves.push((path.clone(), Some(within(&folder, &name))));
                    names.insert(name);
                    continue;
                }
            };
            ctx.window.shared.toasts.push(Err(format!("{}\n{why}", op.failure())));
            return false;
        }
        if !folder.is_empty() {
            let open = paths::ancestors(&folder).chain([folder.as_str()]).map(str::to_string);
            ctx.tree.layout.unfolded.extend(open);
        }
        if moving {
            moves.iter().for_each(|(from, _)| ctx.tree.keep(from));
        }
        if !moves.is_empty() {
            self.file(ctx, op, moves);
        }
        true
    }

    /// Starts a frame on a drag of files from another app.
    ///
    /// The drag moves no pointer of the window, so nothing else would ask for the frames that follow it.
    pub(crate) fn foreign(&mut self, egui: &egui::Context) {
        let (hovering, dropped) = egui.input(|i| {
            let dropped = i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect();
            (!i.raw.hovered_files.is_empty(), dropped)
        });
        let dropped: Vec<PathBuf> = dropped;
        if hovering {
            egui.request_repaint();
        }
        let at = desktop::pointer(egui).or_else(|| egui.pointer_latest_pos());
        let foreign =
            (hovering || !dropped.is_empty()).then_some(Foreign { at, dropped, over: None });
        self.foreign = foreign;
    }

    /// Ends a frame on a drag of files from another app.
    ///
    /// Files dropped on the tree move into the folder under the pointer. As in Finder, they are copied instead where
    /// the key that copies is down or they are on another volume. It gives the files dropped anywhere else, which stay
    /// where they are.
    pub(crate) fn arrive(&mut self, ctx: &mut ExplorerCtx) -> Vec<PathBuf> {
        if let Some(moves) = self.dropped.take() {
            self.file(ctx, Op::Move, moves);
        }
        if let Some((from, to)) = self.rename.take() {
            self.renamed(ctx, &from, &to);
        }
        let foreign = self.foreign.take();
        let hovering = foreign.as_ref().filter(|f| f.dropped.is_empty());
        self.landing = hovering.and_then(|f| f.over.clone());
        // A pane that takes the drop, such as a terminal's, takes it out of the frame's input.
        let taken = ctx.window.ctx.input(|i| i.raw.dropped_files.is_empty());
        let Some(Foreign { dropped, over, .. }) =
            foreign.filter(|f| !f.dropped.is_empty() && !taken)
        else {
            return Vec::new();
        };
        let Some(folder) = over else { return dropped };
        // The key that copies is Option on macOS and Control elsewhere, as each platform's file manager has it.
        let copy_key_down =
            |m: egui::Modifiers| if cfg!(target_os = "macos") { m.alt } else { m.ctrl };
        let copying = desktop::copy_modifier()
            .unwrap_or_else(|| ctx.window.ctx.input(|i| copy_key_down(i.modifiers)));
        let moving = !copying && dropped.iter().all(|p| same_volume(p, &folder));
        let paths = dropped.iter().map(|p| local(p)).collect();
        self.land(ctx, &folder, paths, moving);
        Vec::new()
    }

    /// Draws the modal that names a new file or folder.
    ///
    /// It shows a tree of folders unless the parent is fixed. It gives the opening of a new file.
    pub(crate) fn picker(&mut self, ui: &mut Ui, ctx: &mut ExplorerCtx) -> Option<Effect> {
        let mut picker = self.picker.take()?;
        let (mut open, mut opened) = (true, None);
        let what = if picker.folder { "Folder" } else { "File" };
        let parent = folders::label(&ctx.window.folders, &picker.parent);
        let folders = files::sections(&ctx.tree.paths, "", &folders::sections(&ctx.window.folders));
        let (title, action) = match picker.from {
            Some(_) => ("Save File".into(), "Save".into()),
            None => (format!("New {what}"), format!("Create {what}")),
        };
        let blocker = picker.name.trim().is_empty().then_some(("Enter a name", ""));
        let submit = ui::modal::form(ui, &mut open, (&title, ""), (&action, blocker), |ui| {
            ui::modal::name(ui, &mut picker.name, picker.focus.take());
            if picker.fixed {
                ui::modal::parent(ui, &parent);
            } else {
                ui::modal::choices(ui, |ui| rows(ui, &folders, 0, &mut picker));
            }
        });
        let (name, path) = (picker.name.trim(), within(&picker.parent, picker.name.trim()));
        let at = PathBuf::from(&path);
        if submit && !name.is_empty() {
            let created = match refused(&picker.parent, name) {
                Some(why) => Err(why),
                None if picker.folder => std::fs::create_dir(at).map_err(|e| e.to_string()),
                None => std::fs::File::create_new(at).map(drop).map_err(|e| e.to_string()),
            };
            match &created {
                Err(why) => ctx.window.shared.toasts.push(Err(format!("Could not create\n{why}"))),
                Ok(()) if picker.folder => ctx
                    .tree
                    .layout
                    .unfolded
                    .extend(paths::ancestors(&path).chain([path.as_str()]).map(str::to_string)),
                Ok(()) => match picker.from {
                    Some(from) => ctx.save_as(from, &path),
                    None => {
                        ctx.tree.keep(&path);
                        opened = Some(Effect::Open { path: FilePath::from(&path), pinned: true })
                    }
                },
            }
            // The save of an untitled tab is a save rather than an action of the tree, so it is not undone here.
            if created.is_ok() && picker.from.is_none() {
                let back = Change::Trash { path: FilePath::from(&path), confirm: true };
                ctx.window.workspace.record(format!("New {what} `{name}`"), vec![back]);
            }
            ctx.refresh();
            open = created.is_err();
        }
        self.picker = open.then_some(picker);
        opened
    }

    /// Selects only the row of `path` when a right click misses the selection.
    pub(crate) fn right_click(&mut self, row: &Response, path: &str) {
        if row.secondary_clicked() && path.is_empty() {
            self.unselect();
        } else if row.secondary_clicked() && !self.selection.contains(path) {
            self.select_alone(path);
        }
    }

    /// The command chosen in the context menu of the row of `path`.
    ///
    /// The menu acts on the selection where the row is in it. The header of one of `folders` offers to close it.
    pub(crate) fn menu(
        &self,
        row: &Response,
        path: &str,
        folders: &[PathBuf],
        runs: impl Fn(Command) -> bool,
    ) -> Option<Command> {
        // Every row has a menu, which is shut on nearly every frame and long to build.
        if !ui::menu::context_open(row) {
            return None;
        }
        let many = self.many(path);
        let name = |command| {
            if command == Command::Delete && many {
                "Delete selected"
            } else {
                about(&row.ctx, command).0
            }
        };
        let action = |&command| {
            let action = match glyph(command) {
                Some(glyph) => ui::menu::Action::edit(command, glyph, name(command)),
                None => ui::menu::Action::new(command, name(command)),
            };
            action.muted(!runs(command))
        };
        // Only macOS has Finder, so elsewhere the menu leaves out Reveal in Finder. Only a folder of a repository offers
        // its diff, as a file offers its own from its code.
        let offers = |command: &&Command| match command {
            Command::RevealInFinder => cfg!(target_os = "macos"),
            Command::OpenDiff => runs(Command::OpenDiff) && Path::new(path).is_dir(),
            _ => true,
        };
        let mut groups: Vec<Vec<_>> =
            MENU.iter().map(|group| group.iter().filter(offers).map(action).collect()).collect();
        if crate::workspace::folders::position(folders, path).is_some() {
            groups.push(vec![action(&Command::CloseFolder)]);
        }
        ui::menu::context(row, &groups)
    }

    /// Asks for the name of a new file or folder by `on`, in the folder of a row of the tree where `fixed`.
    pub(crate) fn ask_new(&mut self, window: &Window, command: Command, on: &str, fixed: bool) {
        let Window { tabs, folders, .. } = window;
        // A buffer is not in any folder, so a new file by it starts in the folder that saving the buffer would.
        let mut on = match paths::on_disk(on) {
            true => on.to_string(),
            false => {
                let folder = tabs.tab(on).map(|t| t.folder.clone());
                folder.filter(|f| Path::new(f).is_dir()).unwrap_or_default()
            }
        };
        // With no file shown, it is made in the first folder, and a window of no folder makes none.
        if on.is_empty() {
            let Some(first) = folders.first() else { return };
            on = FilePath::from(first).to_string();
        }
        let dir = Path::new(&on).is_dir();
        self.picker = Some(Picker::new(command == Command::NewFolder, &on, dir, fixed));
    }

    /// Asks to confirm the deletion of the selection that `on` acts on.
    pub(crate) fn ask_delete(&self, (tabs, modal): (&Tabs, &mut Modal), on: &str) {
        let paths = self.targets(on);
        let what = match &paths[..] {
            [] => return,
            [path] => paths::name(path).to_string(),
            paths => format!("{} items", paths.len()),
        };
        let lost =
            tabs.iter().any(|t| tabs.tab_dirty(t) && paths.iter().any(|p| under(t.path(), p)));
        let lost = if lost { ". The changes that you have not saved are lost." } else { "" };
        let (title, detail) =
            (format!("Delete {what}?"), format!("Moves `{what}` to the Trash{lost}"));
        let confirmation =
            Confirmation::new(Delete, title, detail, Choices::Confirm("Delete".into()));
        modal.confirm(confirmation.about(paths.iter().map(|p| Subject::new(p, paths::name(p)))));
    }

    /// Closes the tabs of the files under the full `paths`.
    pub(crate) fn moved_out(&mut self, ctx: &mut ExplorerCtx, paths: &[PathBuf]) {
        let gone: Vec<String> = paths.iter().map(|p| local(p)).collect();
        let under_gone = |path: &str| gone.iter().any(|g| under(path, g));
        let tabs = &ctx.window.tabs;
        let clean = tabs.iter().filter(|t| !tabs.tab_dirty(t) && under_gone(t.path()));
        let clean: Vec<ViewId> = clean.map(Tab::id).collect();
        clean.into_iter().for_each(|view| ctx.window.tabs.close(view));
        ctx.window.tabs.iter_mut().filter(|t| under_gone(t.path())).for_each(|t| t.gone = true);
        self.selection.retain(|p| !under_gone(p));
        ctx.refresh();
    }

    /// Handles the prompt to delete and the file operations that ended.
    ///
    /// The paths that a drag out of the window dropped on the Trash move there off the frame. Their tabs then close as
    /// those of a drag that moved them away do. The tabs follow what ended, or a toast says why one failed.
    ///
    /// The new paths of a copy are selected.
    pub(crate) fn finish_ops(&mut self, ctx: &mut ExplorerCtx) {
        if let Some((Delete, reply)) = ctx.window.modal.take() {
            let paths = reply.subjects.into_iter().filter_map(SubjectKey::into_path);
            let moves: Moves = paths.map(|p| (p, None)).collect();
            moves.iter().for_each(|(from, _)| ctx.tree.keep(from));
            self.file(ctx, Op::Trash, moves);
        }
        let away = desktop::moved_out(&ctx.window.ctx);
        if !away.is_empty() {
            self.moved_out(ctx, &away);
        }
        let thrown = desktop::thrown_away(&ctx.window.ctx);
        if !thrown.is_empty() {
            let moves = thrown.iter().map(|p| (local(p), None)).collect();
            self.file(ctx, Op::TrashDropped, moves);
        }
        for (mut work, moves, op, mut trashed) in std::mem::take(&mut self.running) {
            trashed.extend(work.take());
            match work.outcome() {
                None => self.running.push((work, moves, op, trashed)),
                Some(Outcome::Done) if op == Op::Copy => {
                    let copies = moves.iter().filter_map(|(_, to)| to.clone());
                    let back = copies
                        .clone()
                        .map(|path| Change::Trash { path: path.into(), confirm: false });
                    ctx.window.workspace.record(format!("Copy {}", what(&moves)), back.collect());
                    self.selection = copies.collect();
                    ctx.refresh();
                }
                Some(Outcome::Done) => {
                    record_op(&mut ctx.window.workspace, op, &moves, trashed);
                    if op == Op::TrashDropped {
                        let paths: Vec<PathBuf> =
                            moves.iter().map(|(from, _)| PathBuf::from(from)).collect();
                        self.moved_out(ctx, &paths);
                    } else {
                        moves.iter().for_each(|(from, to)| self.relocate(ctx, from, to.as_deref()));
                    }
                    if moves.iter().all(|(_, to)| to.is_none()) {
                        let what = what(&moves);
                        ctx.window.shared.toasts.push(Ok(format!("Moved {what} to the Trash")));
                    }
                }
                Some(outcome) => {
                    let failure = format!("{}\n{}", op.failure(), outcome.why());
                    ctx.window.shared.toasts.push(Err(failure));
                    ctx.refresh();
                }
            }
        }
    }

    /// Records the rename of `from` to `to` that is already done on disk and moves its tabs.
    pub(crate) fn renamed(&mut self, ctx: &mut ExplorerCtx, from: &str, to: &str) {
        let back = Change::Move { from: to.into(), to: from.into() };
        ctx.window.workspace.record(format!("Rename `{}`", paths::name(from)), vec![back]);
        ctx.tree.keep(from);
        self.relocate(ctx, from, Some(to));
    }

    /// Follows each folder of the workspace that another program renamed.
    ///
    /// An operation of the tree that is running may be what moved the folder, so the check waits for the operation's end.
    pub(crate) fn follow_folders(&mut self, ctx: &mut ExplorerCtx) {
        if !self.running.is_empty() || ctx.window.workspace.undoing() {
            return;
        }
        let egui = ctx.window.ctx.clone();
        for (from, to) in ctx.tree.find_moved(&egui) {
            // The folder may have closed or moved with a folder around it since the check began.
            if ctx.window.folders.contains(&from) {
                let (from, to) = (FilePath::from(&from), FilePath::from(&to));
                ctx.window.workspace.follow(&from, &to);
                self.relocate(ctx, &from, Some(&to));
            }
        }
    }

    /// Moves the tabs, open folders, selection and clipboard under `from` to `to`, closing the tabs where it is none.
    ///
    /// The folders of the workspace under `from` move too, and are watched at their new paths.
    pub(crate) fn relocate(&mut self, ctx: &mut ExplorerCtx, from: &str, to: Option<&str>) {
        // The tabs find their projects by the folders of the workspace, so the folders move first.
        if let Some(to) = to {
            ctx.move_folders(from, to);
        }
        ctx.window.moves.push((from.into(), to.map(FilePath::from)));
        ctx.window.tabs.documents.closed.relocate(from, to);
        ctx.window.workspace.relocate(from, to);
        let landed = |path: &str| to.map(|to| format!("{to}{}", &path[from.len()..]));
        let open = ctx.window.tabs.iter().filter(|t| under(t.path(), from));
        let open: Vec<_> = open.map(|t| (t.id(), t.path().clone())).collect();
        for (view, old) in open {
            match landed(&old) {
                Some(path) => ctx.repath(&old, &path),
                None => ctx.window.tabs.close(view),
            }
        }
        let moved = |paths: BTreeSet<String>| {
            paths.into_iter().filter_map(|p| if under(&p, from) { landed(&p) } else { Some(p) })
        };
        ctx.tree.layout.unfolded = moved(std::mem::take(&mut ctx.tree.layout.unfolded)).collect();
        ctx.tree.peek.relocate(|p| if under(p, from) { landed(p) } else { Some(p.to_string()) });
        self.selection = moved(std::mem::take(&mut self.selection)).collect();
        if let Some(clipboard) = &mut self.clipboard {
            let paths = std::mem::take(&mut clipboard.paths).into_iter().collect();
            clipboard.paths = moved(paths).collect();
        }
        ctx.refresh();
    }

    /// Counts the moves, copies and deletions that are running.
    #[cfg(test)]
    pub(crate) fn running_ops(&self) -> usize {
        self.running.len()
    }
}

/// Records a move or a deletion that ended as the workspace's newest action.
///
/// A deletion is recorded only where the Trash said where each of its paths went, which an undo moves it back from.
fn record_op(workspace: &mut WorkspaceHistory, op: Op, moves: &Moves, trashed: Vec<String>) {
    let what = what(moves);
    let (name, back) = match op {
        Op::Copy => return,
        Op::Move => {
            let moved = |(old, new): &(String, Option<String>)| {
                Some((FilePath::from(old), FilePath::from(new.as_deref()?)))
            };
            let back = moves.iter().filter_map(moved).map(|(to, from)| Change::Move { from, to });
            (format!("Move {what}"), back.collect())
        }
        Op::Trash | Op::TrashDropped if trashed.len() != moves.len() => return,
        Op::Trash | Op::TrashDropped => {
            let back = moves.iter().zip(trashed).map(|((to, _), from)| {
                let from = FilePath::from(from.trim_end_matches('/'));
                Change::Restore { from, to: to.into(), confirm: false }
            });
            (format!("Delete {what}"), back.collect())
        }
    };
    workspace.record(name, back);
}

/// Resolves `path` through the canonical form of its folder.
///
/// The platform may name a folder through a link, such as `/var`, which the workspace names by its canonical form.
/// The file itself keeps its name, since it may be a link that moves as itself.
pub(crate) fn local(path: &Path) -> String {
    let folder = path.parent().and_then(|f| dunce::canonicalize(f).ok());
    let path = folder.zip(path.file_name()).map_or_else(|| path.to_path_buf(), |(f, n)| f.join(n));
    FilePath::from(&*path).to_string()
}

/// Whether `path` is on the volume of the folder `on`, so that a drag of `path` from Finder moves the file.
#[cfg(unix)]
fn same_volume(path: &Path, on: &str) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (path.symlink_metadata(), Path::new(on).metadata()) {
        (Ok(path), Ok(on)) => path.dev() == on.dev(),
        _ => true,
    }
}

/// Whether `path` is on the volume of the folder `on`.
///
/// The volume is the drive or the share that starts each canonical path.
#[cfg(not(unix))]
fn same_volume(path: &Path, on: &str) -> bool {
    let volume = |path: &Path| {
        let canonical = dunce::canonicalize(path).ok()?;
        match canonical.components().next()? {
            std::path::Component::Prefix(prefix) => Some(prefix.as_os_str().to_ascii_lowercase()),
            _ => None,
        }
    };
    match (volume(path.parent().unwrap_or(path)), volume(Path::new(on))) {
        (Some(path), Some(on)) => path == on,
        _ => true,
    }
}

/// Hands a drag of files to the platform at the window's edge.
///
/// The platform carries the files out of the window, where egui cannot draw. Their drop back on the window comes
/// back as a drop from another app, which moves them as egui's drop does.
pub(crate) fn leave(egui: &egui::Context) {
    let Some(dragged) = egui::DragAndDrop::payload::<DraggedPaths>(egui) else { return };
    if !desktop::leaving(egui) {
        return;
    }
    let paths: Vec<PathBuf> = dragged.0.iter().map(PathBuf::from).collect();
    if desktop::drag_out(egui, &paths, ui::drag::ghost_picture(egui).as_ref()) {
        egui::DragAndDrop::clear_payload(egui);
        egui.stop_dragging();
    }
}

/// Draws the rows of `folders` that a picker chooses the parent from.
fn rows(ui: &mut Ui, folders: &[Folder], depth: usize, picker: &mut Picker) {
    for inner in folders {
        let open = (!inner.folders.is_empty()).then(|| picker.unfolded.contains(&inner.head.path));
        let chosen = match picker.parent == inner.head.path {
            true => Highlight::Selected { active: false },
            false => Highlight::None,
        };
        let entry = Entry::Folder { open };
        let row = ui::tree::entry(ui, chosen, depth, entry, &inner.head.name, Marks::default()).0;
        if row.clicked() {
            picker.parent = inner.head.path.clone();
            if !picker.unfolded.remove(&inner.head.path) {
                picker.unfolded.insert(inner.head.path.clone());
            }
        }
        if open == Some(true) {
            rows(ui, &inner.folders, depth + 1, picker);
        }
    }
}

/// The tree's selection.
impl Selection for (&mut Explorer, ExplorerCtx<'_>) {
    fn is_empty(&self) -> bool {
        self.0.selection.is_empty()
    }

    fn select_all(&mut self) {
        self.0.select_all(self.1.rows());
    }

    fn clear(&mut self) {
        self.0.unselect();
    }

    fn paths(&self) -> Option<Vec<&str>> {
        Some(self.0.selection.iter().map(String::as_str).collect())
    }

    fn copy(&mut self, _: &Clipping) -> Option<ClipboardResult> {
        let on = self.0.selection.first()?.clone();
        Some(self.0.clip(&self.1.window.folders, &on, false))
    }

    fn cut(&mut self, _: &Clipping) -> Option<ClipboardResult> {
        let on = self.0.selection.first()?.clone();
        Some(self.0.clip(&self.1.window.folders, &on, true))
    }

    /// Handles a paste of files that the tree or Finder copied.
    ///
    /// Finder puts the names of the files that it copied on the clipboard as text.
    fn paste(&mut self, _: &Clipping, text: Option<&str>) -> Option<ClipboardResult> {
        let ((explorer, files), text) = (self, text?);
        let ours = explorer.clipboard.as_ref().is_some_and(|c| c.text == text);
        let clipboard = &files.window.shared.platform.clipboard;
        if !ours && clipboard.files().is_empty() {
            return None;
        }
        let on = explorer.selection.first()?.clone();
        if explorer.pastes(clipboard, &on) {
            explorer.paste(files, &on);
        }
        Some(ClipboardResult::Handled)
    }
}

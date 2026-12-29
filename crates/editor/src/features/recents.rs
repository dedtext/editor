//! The history of opened workspaces and files and of closed windows.
//!
//! The welcome page and File ▸ Open Recent reopen a workspace or a file, and File ▸ Reopen Closed Window brings back the
//! windows that closed last. The saved state keeps [`crate::system::state::HISTORY_LIMIT`] of each, and the newest [`RECENT_ROWS`] that
//! still exist are offered. A file counts only where the file is outside every folder of its window, since a folder's
//! own files are reached through the folder. A file that a definition led to does not count either.
//!
//! A recent place opens in this window where the window has no folder. Otherwise the window that has the place open
//! comes forward, or else a new window opens.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use ui::welcome::Pick;

use crate::features::browser;
use crate::features::terminal;
use crate::filetype::Kind;
use crate::focus::ViewId;
use crate::system::clipboard::Content;
use crate::system::instance::Sent;
use crate::system::state::{
    ClosedTerminal, Event, History, Layout, OpenWindow, Opened, RECENT_ROWS, Store, Tint,
    TintChoice,
};
use crate::system::work::{self, Work};
use crate::system::{Revision, Seen};
use crate::window::directory::{self, Arrival};
use crate::window::{Command, Extensions, On, Root, Window, WindowId};
use crate::workspace::FilePath;
use crate::workspace::{folders, paths};

/// What each window that reopens or restarts shows in place of the tabs of its workspace.
static ARRIVING: Mutex<Vec<(WindowId, Opened)>> = Mutex::new(Vec::new());

/// Has the window `id` open what `opened` lists once it draws, in place of the tabs of its workspace.
pub(crate) fn arrive(id: WindowId, opened: Opened) {
    work::lock(&ARRIVING).push((id, opened));
}

/// Whether the next window to draw recovers the windows of the runs that ended without closing them.
static RECOVERS: AtomicBool = AtomicBool::new(false);

/// Has the first window recover the windows of ended runs.
///
/// Only the editor that listens for runs of `ded` may call it, because no other editor then runs.
pub(crate) fn recover() {
    RECOVERS.store(true, Ordering::Release);
}

/// Names a batch of windows by the time now, in nanoseconds since the epoch.
pub(crate) fn batch_now() -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    u64::try_from(now.unwrap_or_default().as_nanos()).unwrap_or(u64::MAX)
}

/// Identifies this run of the editor as a batch.
fn run() -> u64 {
    static RUN: OnceLock<u64> = OnceLock::new();
    *RUN.get_or_init(batch_now)
}

/// A workspace or file that the history can open.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Recent {
    /// A workspace by its folders, its own first.
    Workspace(Vec<PathBuf>),
    File(PathBuf),
}

/// The recents that the welcome page and Open Recent offer.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Offered {
    pub(crate) workspaces: Vec<Recent>,
    pub(crate) files: Vec<Recent>,
}

impl Offered {
    /// Lists the workspaces and then the files.
    pub(crate) fn all(&self) -> impl Iterator<Item = &Recent> {
        self.workspaces.iter().chain(&self.files)
    }
}

/// The history of the window's places.
#[derive(Default)]
pub(crate) struct Recents {
    /// The workspaces and files that were opened and the windows that were closed.
    pub(crate) history: Store<History>,
    /// The places that are offered.
    offered: Arc<Offered>,
    /// The revision of the history that `offered` and the last look were of.
    looked: Seen<Revision>,
    /// The folders of the workspace when the history last heard of them.
    folders: Vec<PathBuf>,
    /// The folders of the window whose layout and tabs were restored.
    restored: Vec<PathBuf>,
    /// The folders and the layout that the history last had from the window.
    layout: (Vec<PathBuf>, Layout),
    /// The revision of the tabs when their files were last looked at.
    tabs_seen: Seen<Revision>,
    /// The files that this window has put in the history.
    files: HashSet<PathBuf>,
    /// The look off the frame for the places that no longer exist.
    looking: Option<Work<HashSet<PathBuf>>>,
    /// The places that the last look found missing.
    missing: HashSet<PathBuf>,
    /// The first folder of the recent workspace that the picker of colors changes in place of the window's own.
    pub(crate) tint_target: Option<PathBuf>,
    /// What the history last heard that this open window shows.
    open: Option<Opened>,
    /// The revision of the tabs, the folders and the tab shown that `open` was read at.
    open_seen: Seen<(Revision, Vec<PathBuf>, Option<ViewId>)>,
    /// Whether the window opened what [`arrive`] gave it.
    arrived: bool,
    /// Whether the new build of a restart records the window from now on.
    carried: bool,
}

impl Recents {
    pub(crate) fn new(history: Store<History>) -> Recents {
        Recents { history, ..Recents::default() }
    }

    /// Puts the workspace and the files outside its folders in the history.
    ///
    /// The history is read again where the window came `back` to the front. Once the history changes, a look off the
    /// frame finds the places that no longer exist, and the places offered are worked out again.
    pub(crate) fn record(&mut self, ctx: &egui::Context, window: &Window, back: bool) {
        if back {
            self.history.refresh();
        }
        self.history.poll();
        if RECOVERS.swap(false, Ordering::AcqRel) {
            self.history.change(Event::Recover(run()));
        }
        // The file of a run of `ded --wait`, such as a message of git, is no place that the person opened.
        if window.waiting {
            return;
        }
        // A window's own workspace keeps its entry and its tint as its folders are reordered, added or closed.
        if window.folders != self.folders {
            let was = std::mem::replace(&mut self.folders, window.folders.clone());
            match (was.is_empty(), self.folders.is_empty()) {
                (_, true) => {}
                (true, false) => self.history.change(Event::OpenedWorkspace(self.folders.clone())),
                (false, false) => {
                    self.history.change(Event::MovedWorkspace(was, self.folders.clone()));
                }
            }
        }
        if self.tabs_seen.changed(window.tabs.revision()) {
            // A file that a definition led to belongs to a library's project, and is no place that the person opened.
            let library =
                |path: &str| window.tabs.doc(path).is_some_and(|doc| doc.project().is_some());
            let outside = window.tabs.iter().map(|tab| tab.path()).filter(|path| {
                paths::on_disk(path)
                    && folders::innermost(&window.folders, path).is_none()
                    && !library(path)
            });
            let opened: Vec<PathBuf> = outside.map(PathBuf::from).collect();
            for file in opened {
                if self.files.insert(file.clone()) {
                    self.history.change(Event::OpenedFile(file));
                }
            }
        }
        if let Some(missing) = work::poll(&mut self.looking).0.pop() {
            self.offered = Arc::new(offer(self.history.state(), &missing));
            self.missing = missing;
        }
        if self.looking.is_none() && self.looked.changed(self.history.revision()) {
            let history = self.history.state();
            // The places offered follow the history at once. A place that the last look found missing stays hidden, and
            // a newly missing place drops once the look ends.
            self.offered = Arc::new(offer(history, &self.missing));
            let places: Vec<PathBuf> =
                (history.workspaces.iter().flatten()).chain(&history.files).cloned().collect();
            self.looking = Some(Work::start(ctx, None, move |job| {
                job.send(places.into_iter().filter(|place| !place.exists()).collect());
                Ok(())
            }));
        }
    }

    /// Moves the history to `to` where the folder `from` is a folder of the workspace or contains one.
    pub(crate) fn follow(&mut self, from: &FilePath, to: &FilePath) {
        let moved = |folder: &PathBuf| FilePath::from(folder).relocated(from, to);
        if !self.folders.iter().any(|folder| moved(folder).is_some()) {
            return;
        }
        for folder in self.folders.iter_mut().chain(&mut self.restored) {
            if let Some(moved) = moved(folder) {
                *folder = moved.into();
            }
        }
        self.history.change(Event::MovedFolder(from.into(), to.into()));
    }

    /// The hue that tints the window.
    ///
    /// A picked hue shows at all times, and a given one only while another window with folders is open too.
    /// A workspace in the history takes its given hue here, the first time that it needs one.
    pub(crate) fn tint(&mut self, window: &Window) -> Option<ui::Hue> {
        let first = Self::first(window)?;
        let history = self.history.state();
        match history.tints.get(first) {
            Some(Tint::Picked(hue)) => return *hue,
            _ if directory::with_folders() < 2 => return None,
            Some(Tint::Given(hue)) => return Some(*hue),
            None => {}
        }
        if !history.workspaces.iter().any(|w| w.first() == Some(first)) {
            return None;
        }
        self.history.change(Event::Tint(first.clone()));
        self.history.state().tints.get(first).copied().and_then(Tint::hue)
    }

    /// The hue that the window would show with `pick`.
    pub(crate) fn tint_with(&self, window: &Window, pick: TintChoice) -> Option<ui::Hue> {
        let first = Self::first(window)?;
        let history = self.history.state();
        match pick {
            TintChoice::Hue(hue) => Some(hue),
            TintChoice::Plain => None,
            TintChoice::Automatic if directory::with_folders() < 2 => None,
            TintChoice::Automatic => match history.tints.get(first) {
                Some(Tint::Given(hue)) => Some(*hue),
                _ => Some(history.free_hue(first)),
            },
        }
    }

    /// Reads which choice of Change Workspace Color the workspace of the picker has.
    ///
    /// The workspace is the recent one that the welcome page named, or else the window's own.
    pub(crate) fn pick(&self, window: &Window) -> Option<TintChoice> {
        let first = self.tint_target.as_ref().or(Self::first(window))?;
        Some(match self.history.state().tints.get(first) {
            Some(Tint::Picked(Some(hue))) => TintChoice::Hue(*hue),
            Some(Tint::Picked(None)) => TintChoice::Plain,
            Some(Tint::Given(_)) | None => TintChoice::Automatic,
        })
    }

    /// Keeps `pick` for the workspace of the picker.
    pub(crate) fn choose(&mut self, window: &Window, pick: TintChoice) {
        if let Some(first) = self.tint_target.as_ref().or(Self::first(window)) {
            self.history.change(Event::PickTint(first.clone(), pick));
        }
    }

    /// Reads the hue of the row of the recent workspace of the first folder `first` on the welcome page.
    ///
    /// The row of the workspace of the picker previews `preview`, where the automatic choice keeps a given hue.
    pub(crate) fn row_tint(&self, first: &Path, preview: Option<TintChoice>) -> Option<ui::Hue> {
        let saved = self.history.state().tints.get(first).copied();
        match preview.filter(|_| self.tint_target.as_deref() == Some(first)) {
            Some(TintChoice::Hue(hue)) => Some(hue),
            Some(TintChoice::Plain) => None,
            Some(TintChoice::Automatic) => match saved {
                Some(Tint::Given(hue)) => Some(hue),
                _ => None,
            },
            None => saved.and_then(Tint::hue),
        }
    }

    /// Takes what the window opens on this frame, and whether it opens the folders too.
    ///
    /// A window opens the tabs that [`arrive`] gave it, or else the tabs of each folder once.
    /// [`Recents::sync_layout`] then marks the folders as restored.
    pub(crate) fn take_tabs(&mut self, window: &Window) -> Option<(Opened, bool)> {
        let arriving = {
            let mut arriving = work::lock(&ARRIVING);
            let at = arriving.iter().position(|(id, _)| *id == window.id);
            at.map(|at| arriving.remove(at).1)
        };
        if let Some(opened) = arriving {
            self.arrived = true;
            return Some((opened, true));
        }
        if window.waiting || self.arrived || !self.history.loaded() {
            return None;
        }
        let added = self.added(window);
        let tabs = || self.history.state().tabs_of(&added, self.restored.is_empty());
        (!added.is_empty()).then(|| (tabs(), false))
    }

    /// Lists the folders of the window that have yet to restore their layout and tabs.
    fn added(&self, window: &Window) -> Vec<PathBuf> {
        let folders = window.folders.iter().filter(|folder| !self.restored.contains(folder));
        folders.cloned().collect()
    }

    /// Whether every folder has restored its tabs, so that a record of the window replaces them.
    fn restored(&self, window: &Window) -> bool {
        window.folders.iter().all(|folder| self.restored.contains(folder))
    }

    /// Restores `layout` from the history as each folder opens, and records its later changes there.
    ///
    /// The history is read first, so that the default layout of a new window never replaces the saved one.
    pub(crate) fn sync_layout(&mut self, window: &Window, layout: &mut Layout) {
        if window.waiting || !self.history.loaded() {
            return;
        }
        let added = self.added(window);
        if !added.is_empty()
            && let Some(saved) = self.history.state().layout_of(&added)
        {
            if self.restored.is_empty() {
                layout.clone_from(&saved);
            } else {
                // A folder that joins the others shows its rows, even where it was last folded.
                let inside = layout.within(&added).unfolded;
                layout.unfolded.retain(|path| !inside.contains(path));
                layout.unfolded.extend(saved.unfolded);
            }
        }
        self.arrived = false;
        if self.restored != window.folders {
            self.restored.clone_from(&window.folders);
        }
        if window.folders.is_empty()
            || (&self.layout.0, &self.layout.1) == (&window.folders, &*layout)
        {
            return;
        }
        self.layout = (window.folders.clone(), layout.clone());
        let saved = self.history.state().layout_of(&window.folders).unwrap_or_default();
        if saved != layout.within(&window.folders) {
            self.history.change(Event::Layout(window.folders.clone(), layout.clone()));
        }
    }

    /// Finds the folder that keys the tint of the window.
    ///
    /// It is the first folder, and the window of a run of `ded --wait` has none.
    fn first(window: &Window) -> Option<&PathBuf> {
        window.folders.first().filter(|_| !window.waiting)
    }

    /// The places that the welcome page and Open Recent offer.
    pub(crate) fn offered(&self) -> Arc<Offered> {
        Arc::clone(&self.offered)
    }

    pub(crate) fn flush(&mut self, deadline: std::time::Instant) {
        self.history.flush(deadline);
    }

    /// Removes the window `id` from the open windows of the history.
    pub(crate) fn end(&mut self, id: WindowId) {
        if self.open.take().is_some() {
            self.history.change(Event::Ended { run: run(), id: id.number() });
        }
    }

    /// Leaves the record of the window `id` to the new build of a restart.
    pub(crate) fn hand_over(&mut self, id: WindowId, deadline: std::time::Instant) {
        self.carried = true;
        self.end(id);
        self.history.flush(deadline);
    }

    /// Records the window again after its restart failed.
    pub(crate) fn take_back(&mut self) {
        (self.carried, self.open_seen) = (false, Seen::default());
    }
}

/// Keeps what the window shows in the history, so that the window can reopen after a crash.
///
/// It changes the history only after the tabs, the tab shown or the folders changed or the window came `back` to the front.
pub(crate) fn record_open(window: &Window, extensions: &mut Extensions, back: bool) {
    let now = (window.tabs.revision(), window.folders.clone(), window.tabs.active());
    let recents = &mut extensions.recents;
    if window.waiting || recents.carried || !recents.restored(window) {
        return;
    }
    if !(recents.open_seen.changed(now) || back) {
        return;
    }
    let (terminals, _) = extensions.terminals.keep(window, false);
    let opened = opened(window, extensions, terminals);
    let recents = &mut extensions.recents;
    match opened {
        None => recents.end(window.id),
        Some(opened) => {
            let opened = Opened { batch: Some(run()), ..opened };
            if recents.open.as_ref() != Some(&opened) {
                recents.open = Some(opened.clone());
                let open = OpenWindow { id: window.id.number(), window: opened };
                recents.history.change(Event::Open(open));
            }
        }
    }
}

/// Lists what the window shows, or gives none for a window that shows nothing.
fn opened(
    window: &Window,
    extensions: &Extensions,
    terminals: Vec<ClosedTerminal>,
) -> Option<Opened> {
    let mut files: Vec<PathBuf> = Vec::new();
    for tab in window.tabs.iter().filter(|tab| paths::on_disk(tab.path())) {
        let file = PathBuf::from(tab.path());
        if !files.contains(&file) {
            files.push(file);
        }
    }
    let (folders, pages) = (window.folders.clone(), extensions.browser.keep(window));
    let empty = folders.is_empty() && files.is_empty() && terminals.is_empty() && pages.is_empty();
    let popouts = window.popped_tabs();
    let active = window.tabs.active_path().filter(|path| paths::on_disk(path)).map(PathBuf::from);
    (!empty).then(|| Opened {
        folders,
        files,
        active,
        terminals,
        pages,
        popouts,
        ..Opened::default()
    })
}

/// Picks the newest workspaces and files of `history` that are not `missing`.
fn offer(history: &History, missing: &HashSet<PathBuf>) -> Offered {
    let there = |path: &PathBuf| !missing.contains(path);
    let workspaces = history.workspaces.iter().filter(|w| w.iter().all(there));
    let files = history.files.iter().filter(|f| there(f));
    Offered {
        workspaces: workspaces.take(RECENT_ROWS).cloned().map(Recent::Workspace).collect(),
        files: files.take(RECENT_ROWS).cloned().map(Recent::File).collect(),
    }
}

impl Recent {
    /// Names the recent in a row or a menu item.
    ///
    /// The name is a folder's name, the names of a workspace's folders joined by `+`, or a file's name.
    pub(crate) fn name(&self) -> String {
        match self {
            Recent::Workspace(folders) => {
                let names: Vec<String> = folders.iter().map(|f| folders::name(f)).collect();
                names.join(" + ")
            }
            Recent::File(file) => folders::name(file),
        }
    }

    /// Writes the folder that contains the recent.
    pub(crate) fn location(&self, home: Option<&Path>) -> String {
        let path = match self {
            Recent::Workspace(folders) => folders.first().map(PathBuf::as_path),
            Recent::File(file) => Some(file.as_path()),
        };
        let parent = path.and_then(Path::parent).unwrap_or(Path::new("/"));
        crate::workspace::paths::display_path(parent, home)
    }
}

/// An action of the menu of a recent on the welcome page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecentAction {
    ChangeColor,
    CopyPath,
    RevealInFinder,
    /// Opens the folder of a file as the workspace.
    OpenFolder,
}

/// Lists the groups of actions in the menu of a recent workspace or file.
fn groups(file: bool) -> [Vec<ui::menu::Action<'static, RecentAction>>; 2] {
    let mut actions = Vec::new();
    if file {
        actions.push(ui::menu::Action::new(RecentAction::OpenFolder, "Open Folder"));
    }
    actions.push(ui::menu::Action::new(RecentAction::CopyPath, "Copy Path"));
    if cfg!(target_os = "macos") {
        actions.push(ui::menu::Action::new(RecentAction::RevealInFinder, "Reveal in Finder"));
    }
    let mut color = Vec::new();
    if !file {
        let name = Command::ChangeWorkspaceColor.spec().name;
        color.push(ui::menu::Action::new(RecentAction::ChangeColor, name));
    }
    [actions, color]
}

/// Lays out the row of the welcome page for `recent` in the hue `tint`.
fn row<'a>(
    recent: &Recent,
    (name, path): &'a (String, String),
    tint: Option<ui::Hue>,
) -> ui::welcome::Recent<'a> {
    let kind = match recent {
        Recent::Workspace(folders) if folders.len() > 1 => ui::welcome::Kind::Folders,
        Recent::Workspace(_) => ui::welcome::Kind::Folder,
        Recent::File(file) => {
            let file = FilePath::from(file);
            ui::welcome::Kind::File(Kind::tag_for(&file, Kind::detect(&file, "")))
        }
    };
    ui::welcome::Recent { kind, name, path, tint }
}

impl Root {
    /// Draws the welcome page of `commands` and the recent places.
    ///
    /// Only a window of no folder shows the recent places, since a window with folders has its tree. The page takes the
    /// arrows and Enter while `keys` is set.
    pub(crate) fn welcome(
        &mut self,
        ui: &mut egui::Ui,
        lines: &[(&str, String)],
        commands: &[Command],
        keys: bool,
    ) {
        let offered = match self.window.folders.is_empty() {
            true => self.extensions.recents.offered(),
            false => Arc::default(),
        };
        let (workspaces, files) = (&offered.workspaces, &offered.files);
        let home = self.home.as_deref();
        let labels = |recents: &[Recent]| -> Vec<(String, String)> {
            recents.iter().map(|recent| (recent.name(), recent.location(home))).collect()
        };
        let (workspace_labels, file_labels) = (labels(workspaces), labels(files));
        let (recents, preview) = (&self.extensions.recents, self.extensions.palette.tint_preview());
        let tint = |recent: &Recent| match recent {
            Recent::Workspace(folders) => recents.row_tint(folders.first()?, preview),
            Recent::File(_) => None,
        };
        let workspace_rows: Vec<_> =
            workspaces.iter().zip(&workspace_labels).map(|(p, l)| row(p, l, tint(p))).collect();
        let file_rows: Vec<_> =
            files.iter().zip(&file_labels).map(|(p, l)| row(p, l, None)).collect();
        let (workspace_menu, file_menu) = (groups(false), groups(true));
        let workspace_menu = workspace_menu.each_ref().map(Vec::as_slice);
        let file_menu = file_menu.each_ref().map(Vec::as_slice);
        let sections = [
            ui::welcome::Section {
                heading: "Recent Folders",
                recents: &workspace_rows,
                menu: &workspace_menu,
            },
            ui::welcome::Section { heading: "Recent Files", recents: &file_rows, menu: &file_menu },
        ];
        // The row that the keys chose belongs to the folders, so opening one chooses afresh.
        let picked = ui
            .push_id(&self.window.folders, |ui| ui::welcome::welcome(ui, lines, &sections, keys))
            .inner;
        let lists = [workspaces, files];
        let ctx = ui.ctx().clone();
        match picked {
            Some(Pick::Command(at)) => self.run_command(&ctx, commands[at], On::Shown),
            Some(Pick::Open(at, k)) => self.open_recent(&ctx, &lists[at][k]),
            Some(Pick::Remove(at, k)) => self.forget_recent(&lists[at][k]),
            Some(Pick::Menu(at, k, action)) => self.act_on_recent(&ctx, &lists[at][k], action),
            None => {}
        }
    }

    /// Does `action` of the menu of `recent`.
    fn act_on_recent(&mut self, ctx: &egui::Context, recent: &Recent, action: RecentAction) {
        let paths: Vec<PathBuf> = match recent {
            Recent::Workspace(folders) => folders.clone(),
            Recent::File(file) => vec![file.clone()],
        };
        match action {
            RecentAction::CopyPath => {
                let lines: Vec<String> =
                    paths.iter().map(|p| crate::workspace::paths::native(p)).collect();
                let text = lines.join("\n");
                let what = format!("`{}`", lines.join("`, `"));
                self.window.shared.copy(ctx, Content::Text(text), what);
            }
            RecentAction::RevealInFinder => (self.window.shared.platform.reveal)(&paths),
            RecentAction::ChangeColor => {
                self.extensions.recents.tint_target = paths.first().cloned();
                self.extensions.palette.start("", Some(crate::features::palette::Picker::Tint));
            }
            RecentAction::OpenFolder => {
                let Recent::File(file) = recent else { return };
                let Some(folder) = file.parent() else { return };
                self.open_recent(ctx, &Recent::Workspace(vec![folder.to_path_buf()]));
            }
        }
    }

    /// Opens `recent` in the window that it was clicked in.
    ///
    /// - A file opens here whichever window's folder contains it, unlike a path that a run of `ded` sends.
    /// - A folder opens here where this window has no folder. A folder open in another window brings that window to the
    ///   front instead, and an empty window then closes.
    /// - A workspace other than this window's opens in a new window, or brings the window that has it to the front.
    /// - A recent that no longer exists leaves the history, and a toast says so.
    pub(crate) fn open_recent(&mut self, ctx: &egui::Context, recent: &Recent) {
        self.open_recent_with(ctx, recent, &[]);
    }

    /// Opens `recent` as `open_recent` does, and then `files` in the window that shows it.
    pub(crate) fn open_recent_with(
        &mut self,
        ctx: &egui::Context,
        recent: &Recent,
        files: &[PathBuf],
    ) {
        let folders = match recent {
            Recent::Workspace(folders) => folders,
            Recent::File(file) => {
                if !file.exists() {
                    return self.gone(recent, file);
                }
                return self.open_sent(ctx, file);
            }
        };
        if let Some(gone) = folders.iter().find(|path| !path.exists()) {
            return self.gone(recent, gone);
        }
        let Some(first) = folders.first() else { return };
        if self.window.folders.contains(first) {
            return folders.iter().chain(files).for_each(|path| self.open_sent(ctx, path));
        }
        let sent = Sent { path: first.clone(), marks: String::new() };
        let other = directory::having(first, self.window.id);
        if let Some(other) = other
            && directory::post(other, Arrival::Open(sent))
        {
            for path in folders.iter().skip(1).chain(files) {
                let sent = Sent { path: path.clone(), marks: String::new() };
                directory::post(other, Arrival::Open(sent));
            }
            if self.window.folders.is_empty() && self.window.tabs.iter().next().is_none() {
                self.close_window(ctx);
            }
            return;
        }
        if self.window.folders.is_empty() {
            return folders.iter().chain(files).for_each(|path| self.open_sent(ctx, path));
        }
        if let Err(why) = (self.window.shared.platform.new_window)(folders, files) {
            self.window.shared.toasts.push(Err(format!("Could not open a new window\n{why}")));
        }
    }

    /// Removes `recent` from the history after its path `missing` has gone.
    fn gone(&mut self, recent: &Recent, missing: &Path) {
        self.forget_recent(recent);
        let message = format!("`{}` no longer exists", FilePath::from(missing));
        self.window.shared.toasts.push_warning(message, Vec::new());
    }

    /// Removes `recent` from the history.
    pub(crate) fn forget_recent(&mut self, recent: &Recent) {
        self.extensions.recents.history.change(match recent {
            Recent::Workspace(folders) => Event::RemoveWorkspace(folders.clone()),
            Recent::File(file) => Event::RemoveFile(file.clone()),
        });
    }

    /// Clears the history of workspaces and files.
    pub(crate) fn clear_recents(&mut self) {
        self.extensions.recents.history.change(Event::Clear);
    }

    /// Whether a window that closed can be reopened.
    pub(crate) fn reopens(&self) -> bool {
        !self.extensions.recents.history.state().closed.is_empty()
    }

    /// Names Reopen Closed Window by how many windows it opens.
    pub(crate) fn reopen_title(&self) -> String {
        match self.extensions.recents.history.state().last_closed().len() {
            0 | 1 => Command::ReopenClosedWindow.spec().name.into(),
            count => format!("Reopen Closed Windows ({count})"),
        }
    }

    /// Opens the windows of [`History::last_closed`] again.
    pub(crate) fn reopen_closed(&mut self) {
        let windows = self.extensions.recents.history.state().last_closed().to_vec();
        windows.into_iter().for_each(|closed| self.reopen(closed));
    }

    fn reopen(&mut self, closed: Opened) {
        self.extensions.recents.history.change(Event::Reopened(closed.clone()));
        let folders: Vec<PathBuf> = closed.folders.into_iter().filter(|f| f.is_dir()).collect();
        let files: Vec<PathBuf> = closed.files.into_iter().filter(|f| f.is_file()).collect();
        let closed = Opened { folders: folders.clone(), files, ..closed };
        if let Some(first) = folders.first() {
            if self.window.folders.contains(first) {
                arrive(self.window.id, closed);
                return self.window.ctx.request_repaint();
            }
            let sent = Sent { path: first.clone(), marks: String::new() };
            let other = directory::having(first, self.window.id);
            if let Some(other) = other.filter(|&other| directory::post(other, Arrival::Open(sent)))
            {
                return arrive(other, closed);
            }
        }
        match (self.window.shared.platform.new_window)(&folders, &[]) {
            Ok(id) => arrive(id, closed),
            Err(why) => {
                self.window.shared.toasts.push(Err(format!("Could not reopen the window\n{why}")))
            }
        }
    }

    /// Opens the tabs of `opened` that the window does not show, and the folders that it lacks where `folders` is set.
    ///
    /// A tab that the window showed before keeps the focus. A file in a folder that the window lacks stays closed.
    pub(crate) fn restore_tabs(&mut self, ctx: &egui::Context, opened: Opened, folders: bool) {
        if folders {
            for folder in opened.folders.iter().filter(|folder| folder.is_dir()) {
                if !self.window.folders.contains(folder) {
                    self.add_folder(ctx, folder);
                }
            }
        }
        let shown = self.window.tabs.active();
        let inside = |folders: &[PathBuf], file: &Path| folders.iter().any(|f| file.starts_with(f));
        for file in opened.files.iter().filter(|file| file.is_file()) {
            let path = FilePath::from(&**file);
            let returns = inside(&self.window.folders, file) || !inside(&opened.folders, file);
            if returns && !self.window.tabs.contains(&path) {
                self.open(ctx, &path, true);
            }
        }
        match (shown, &opened.active) {
            (Some(view), _) => self.window.tabs.show_view(view),
            (None, Some(file)) => {
                let file = FilePath::from(&**file);
                if self.window.tabs.contains(&file) {
                    self.window.tabs.show(&file);
                }
            }
            (None, None) => {}
        }
        let id = self.window.id;
        let (mut pages, mut terminals) = (opened.pages, opened.terminals);
        if shown.is_some() {
            pages.iter_mut().for_each(|page| page.shown = false);
            terminals.iter_mut().for_each(|terminal| terminal.shown = false);
        }
        browser::arrive(id, pages);
        crate::window::popout::arrive(id, opened.popouts);
        // A terminal stays open as its folder closes, so it does not come back a second time with its folder.
        let (open, _) = self.extensions.terminals.keep(&self.window, false);
        terminals.retain(|closed| !open.iter().any(|open| open.folder == closed.folder));
        terminal::restore::queue(id, terminals);
    }

    /// Records this window among the windows that closed.
    pub(crate) fn record_closed(&mut self) {
        let window = &self.window;
        if window.waiting || !self.extensions.recents.restored(window) {
            return;
        }
        // The terminals come back as shells that are not running, with their output cleaned of secrets.
        let (terminals, outputs) = self.extensions.terminals.keep(window, true);
        let Some(opened) = opened(window, &self.extensions, terminals) else { return };
        let (saved, batch) = (batch_now(), self.quit_batch);
        let mut closed = Opened { batch, ..opened };
        let mut written = Vec::new();
        for ((name, terminal), text) in (saved..).zip(&mut closed.terminals).zip(outputs) {
            if !text.is_empty() {
                terminal.output = Some(name.to_string());
                let saved = std::time::Duration::from_nanos(saved).as_secs();
                written.push((name.to_string(), terminal::restore::Output { saved, text }));
            }
        }
        self.extensions.recents.history.change(Event::Closed(closed));
        // The output stays of each terminal that a closed window or a folder can bring back.
        let history = self.extensions.recents.history.state();
        let terminals =
            history.closed.iter().chain(history.tabs.values()).flat_map(|w| &w.terminals);
        let keep: Vec<String> = terminals.filter_map(|t| t.output.clone()).collect();
        if !written.is_empty() {
            terminal::restore::write(written, keep, batch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::state::{HISTORY_LIMIT, Saved};
    use crate::testing::{bare, folder, frames, opened_in, window};

    #[test]
    fn a_workspace_is_named_by_its_folders_and_a_place_by_its_folder_from_home() {
        let workspace =
            Recent::Workspace(vec!["/Users/a/src/api".into(), "/Users/a/src/web".into()]);
        assert_eq!(workspace.name(), "api + web");
        assert_eq!(workspace.location(Some(Path::new("/Users/a"))), "~/src");
        let file = Recent::File("/Users/a/notes.md".into());
        assert_eq!(
            (file.name(), file.location(Some(Path::new("/Users/a")))),
            ("notes.md".into(), "~".into())
        );
        assert_eq!(Recent::File("/tmp/a.log".into()).location(None), "/tmp");
    }

    #[test]
    fn the_history_shows_the_newest_that_exist_and_the_next_takes_the_place_of_one_missing() {
        let mut history = History::default();
        for at in (0..HISTORY_LIMIT).rev() {
            history.apply(&Event::OpenedFile(PathBuf::from(format!("/f{at}"))));
        }
        let offered = offer(&history, &HashSet::from([PathBuf::from("/f1")]));
        let names: Vec<String> = offered.files.iter().map(Recent::name).collect();
        assert_eq!(names, ["f0", "f2", "f3", "f4", "f5"]);
    }

    #[test]
    fn a_window_of_no_folder_lists_the_files_that_it_opened_and_opens_one_from_its_welcome_page() {
        let root = folder("recent-files", &[("a.md", "a\n")]);
        let (screen, mut app) = bare(&root);
        let file = dunce::canonicalize(&root).unwrap().join("a.md");
        app.open(&screen.ctx, &FilePath::from(&*file), true);
        frames(&screen, &mut app, vec![Vec::new()]);
        assert_eq!(app.extensions.recents.history.state().files, std::slice::from_ref(&file));
        let view = app.tabs.active().unwrap();
        app.run_command(&screen.ctx, Command::CloseTab, On::View(view));
        let shot = frames(&screen, &mut app, vec![Vec::new(), Vec::new(), Vec::new()]);
        assert!(
            shot.has("Recent Files") && shot.has("a.md") && !shot.has("Recent Folders"),
            "{shot:?}"
        );
        frames(&screen, &mut app, ui::testing::click_frames(shot.at("a.md")).to_vec());
        assert!(app.tabs.tab(&FilePath::from(&*file)).is_some());
    }

    #[test]
    fn enter_on_the_welcome_page_of_a_window_of_no_folder_opens_its_first_recent_file() {
        let root = folder("recent-enter", &[("a.md", "a\n")]);
        let (screen, mut app) = bare(&root);
        let file = dunce::canonicalize(&root).unwrap().join("a.md");
        app.open(&screen.ctx, &FilePath::from(&*file), true);
        frames(&screen, &mut app, vec![Vec::new()]);
        let view = app.tabs.active().unwrap();
        app.run_command(&screen.ctx, Command::CloseTab, On::View(view));
        frames(&screen, &mut app, vec![Vec::new(), Vec::new(), Vec::new()]);
        frames(&screen, &mut app, vec![vec![ui::testing::press(egui::Key::Enter)], Vec::new()]);
        assert!(app.tabs.tab(&FilePath::from(&*file)).is_some());
    }

    #[test]
    fn opening_a_folder_clears_the_row_that_the_keys_chose_on_the_welcome_page() {
        let root = folder("recent-cursor", &[]);
        let (screen, mut app) = bare(&root);
        let fill = screen.ctx.global_style().visuals.selection.bg_fill;
        let banded = |shot: &ui::testing::Screenshot| {
            let open = shot.find("Open…").rect.center();
            shot.rects().any(|band| band.fill == fill && band.rect.contains(open))
        };
        let down = vec![ui::testing::press(egui::Key::ArrowDown)];
        assert!(banded(&frames(&screen, &mut app, vec![Vec::new(), down])));
        app.add_folder(&screen.ctx, &root);
        let shot = frames(&screen, &mut app, vec![Vec::new(), Vec::new()]);
        assert!(shot.has("Go to File") && !banded(&shot), "{shot:?}");
    }

    #[test]
    fn a_window_of_no_folder_lists_an_image_that_it_opened() {
        let root = folder("recent-image", &[]);
        let image = image::RgbaImage::from_pixel(4, 2, image::Rgba([0, 0, 255, 255]));
        image.save(root.join("a.png")).unwrap();
        let (screen, mut app) = bare(&root);
        let file = dunce::canonicalize(&root).unwrap().join("a.png");
        frames(&screen, &mut app, vec![Vec::new()]);
        app.open(&screen.ctx, &FilePath::from(&*file), true);
        frames(&screen, &mut app, vec![Vec::new(), Vec::new()]);
        assert_eq!(app.extensions.recents.history.state().files, std::slice::from_ref(&file));
    }

    #[test]
    fn a_recent_files_menu_copies_its_path_and_opens_its_folder_as_the_workspace() {
        let root = folder("recent-menu", &[("a.md", "a\n")]);
        let (screen, mut app) = bare(&root);
        let file = dunce::canonicalize(&root).unwrap().join("a.md");
        app.open(&screen.ctx, &FilePath::from(&*file), true);
        frames(&screen, &mut app, vec![Vec::new()]);
        let view = app.tabs.active().unwrap();
        app.run_command(&screen.ctx, Command::CloseTab, On::View(view));
        let shot = frames(&screen, &mut app, vec![Vec::new(), Vec::new(), Vec::new()]);
        let menu = frames(&screen, &mut app, vec![ui::testing::right_click(shot.at("a.md"))]);
        let output = screen.output(menu.click_top("Copy Path"), |ui| app.draw(ui));
        let copy = egui::OutputCommand::CopyText(crate::workspace::paths::native(&file));
        assert!(output.commands.contains(&copy), "{:?}", output.commands);
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        let menu = frames(&screen, &mut app, vec![ui::testing::right_click(shot.at("a.md"))]);
        frames(&screen, &mut app, vec![menu.click_top("Open Folder")]);
        assert_eq!(app.window.folders, [file.parent().unwrap().to_path_buf()]);
    }

    #[test]
    fn a_window_with_a_folder_keeps_its_workspace_and_lists_no_history_of_its_own() {
        let (screen, mut app) = window("recent-folder", &[("a.txt", "a\n")]);
        let shot = frames(&screen, &mut app, vec![Vec::new()]);
        let root = app.root().to_path_buf();
        assert_eq!(app.extensions.recents.history.state().workspaces, [vec![root]]);
        assert!(!shot.has("Recent Folders") && shot.has("Open…"), "{shot:?}");
    }

    #[test]
    fn reordered_folders_keep_their_workspace_tint_and_layout_and_a_new_window_takes_the_layout() {
        let (screen, mut app) = window("recent-layout", &[("a.txt", "a\n")]);
        app.add_folder(&screen.ctx, &folder("recent-layout-b", &[("b.txt", "b\n")]));
        frames(&screen, &mut app, vec![Vec::new(); 2]);
        let (a, b) = (app.window.folders[0].clone(), app.window.folders[1].clone());
        let Root { window, extensions, .. } = &mut app;
        extensions.recents.choose(window, TintChoice::Hue(ui::Hue::Ruby));
        extensions.tree.layout.folded.insert(FilePath::from(&*b).to_string());
        frames(&screen, &mut app, vec![Vec::new()]);
        app.window.folders.reverse();
        frames(&screen, &mut app, vec![Vec::new(); 2]);
        let history = app.extensions.recents.history.state();
        assert_eq!(history.workspaces, [vec![b.clone(), a]]);
        assert_eq!(history.tints.get(&b), Some(&Tint::Picked(Some(ui::Hue::Ruby))));
        let saved = history.layout_of(&app.window.folders).unwrap_or_default();
        assert_eq!(saved, app.extensions.tree.layout);
        (app.extensions.recents.restored, app.extensions.tree.layout) =
            (Vec::new(), Layout::default());
        frames(&screen, &mut app, vec![Vec::new()]);
        assert!(app.extensions.tree.layout.folded.contains(FilePath::from(&*b).as_str()));
    }

    #[test]
    fn a_recent_folders_menu_changes_its_color_and_its_row_takes_the_tint() {
        let root = folder("recent-color", &[("a.md", "a\n")]);
        let canonical = dunce::canonicalize(&root).unwrap();
        let name = canonical.file_name().unwrap().to_string_lossy().to_string();
        let (screen, mut app) = bare(&root);
        app.extensions.recents.history.change(Event::OpenedWorkspace(vec![canonical.clone()]));
        let shot = frames(&screen, &mut app, vec![Vec::new(); 3]);
        let menu = frames(&screen, &mut app, vec![ui::testing::right_click(shot.at(&name))]);
        let item = menu.texts.iter().rev().find(|t| t.text == "Change Workspace Color…");
        let item = item.unwrap().rect;
        let above = if cfg!(target_os = "macos") { "Reveal in Finder" } else { "Copy Path" };
        let pitch = item.center().y - menu.find(above).rect.center().y;
        let row = ui::Theme::from_visuals(&screen.ctx.global_style().visuals).row;
        assert!(pitch > row + 1.0, "the color stands last in a group of its own: {pitch}");
        let clicks = ui::testing::click_frames(item.center());
        let shot = frames(&screen, &mut app, clicks.to_vec());
        assert!(shot.has("Select a color"), "{shot:?}");
        frames(&screen, &mut app, vec![vec![egui::Event::Text("orange".into())]]);
        frames(&screen, &mut app, vec![vec![ui::testing::press(egui::Key::Enter)]]);
        let shot = frames(&screen, &mut app, vec![vec![egui::Event::PointerGone]]);
        let tint = app.extensions.recents.history.state().tints.get(&canonical).copied();
        assert_eq!(tint, Some(Tint::Picked(Some(ui::Hue::Orange))));
        let theme = ui::Theme::from_visuals(&screen.ctx.global_style().visuals);
        let ground = theme.hue_band(ui::Hue::Orange, true);
        assert!(shot.rects().any(|rect| rect.fill == ground), "{shot:?}");
        assert!(app.extensions.recents.tint_target.is_none());
    }

    /// The folders and files of each window that opened.
    type Started = Arc<std::sync::Mutex<Vec<(Vec<PathBuf>, Vec<PathBuf>)>>>;

    /// Has `app` list the folders and files of each window that it opens.
    fn started(app: &mut Root) -> Started {
        let started = Arc::new(std::sync::Mutex::new(Vec::new()));
        let starting = Arc::clone(&started);
        app.shared.platform.new_window = Box::new(move |folders, files| {
            starting.lock().unwrap().push((folders.to_vec(), files.to_vec()));
            Ok(crate::window::WindowId::default())
        });
        started
    }

    #[test]
    fn reopen_closed_window_is_disabled_until_a_window_closed_and_brings_it_back() {
        let (screen, mut app) = opened_in("reopen", &[("a.txt", "a\n")], "a.txt");
        let started = started(&mut app);
        let command = Command::ReopenClosedWindow;
        assert!(app.offers(command, On::Shown) && !app.runs(command, On::Shown));
        assert_eq!(app.title(command).unwrap(), "Reopen Closed Window");
        let root = folder("reopen-other", &[("b.txt", "b\n")]);
        let file = root.join("b.txt");
        let (folders, files) = (vec![root.clone()], vec![file.clone()]);
        let closed = Opened { folders, files, active: Some(file.clone()), ..Opened::default() };
        app.extensions.recents.history.change(Event::Closed(closed));
        assert!(app.runs(command, On::Shown));
        assert_eq!(app.title(command).unwrap(), "Reopen Closed Window");
        app.run_command(&screen.ctx, command, On::Shown);
        assert_eq!(*started.lock().unwrap(), [(vec![root], vec![])]);
        let mut arriving = work::lock(&ARRIVING);
        let at = arriving.iter().position(|(_, opened)| opened.files == [file.clone()]).unwrap();
        assert_eq!(arriving.remove(at).1.active, Some(file));
        drop(arriving);
        assert!(!app.runs(command, On::Shown), "the next reopen is the window before");
    }

    #[test]
    fn reopen_closed_windows_counts_the_windows_of_a_quit_and_opens_them_all() {
        let root = folder("reopen-batch", &[("a/a.txt", ""), ("b/b.txt", ""), ("c/c.txt", "")]);
        let (screen, mut app) = bare(&root);
        let started = started(&mut app);
        let [a, b, c] = ["a", "b", "c"].map(|name| vec![root.join(name)]);
        for (folders, batch) in [(&a, None), (&b, Some(1)), (&c, Some(1))] {
            let closed = Opened { folders: folders.clone(), batch, ..Opened::default() };
            app.extensions.recents.history.change(Event::Closed(closed));
        }
        frames(&screen, &mut app, vec![Vec::new()]);
        let title = || crate::window::bar::queue(&screen.ctx, |q| q.reopen_title.clone());
        assert_eq!(title(), "Reopen Closed Windows (2)");
        app.run_command(&screen.ctx, Command::ReopenClosedWindow, On::Shown);
        assert_eq!(*started.lock().unwrap(), [(c, vec![]), (b, vec![])]);
        frames(&screen, &mut app, vec![Vec::new()]);
        assert_eq!(title(), "Reopen Closed Window");
        assert!(!app.runs(Command::ReopenClosedWindow, On::Shown));
    }

    /// Opens a window without a folder that has the history of `app`.
    fn next_window(app: &Root, root: &Path) -> (ui::testing::Screen, Root) {
        let (screen, mut next) = bare(root);
        let history = app.extensions.recents.history.state();
        for workspace in history.workspaces.iter().rev().cloned() {
            next.extensions.recents.history.change(Event::OpenedWorkspace(workspace));
        }
        for window in history.closed.iter().rev().cloned() {
            next.extensions.recents.history.change(Event::Closed(window));
        }
        (screen, next)
    }

    fn file_names(app: &Root) -> Vec<String> {
        app.tabs.iter().map(|tab| paths::name(tab.path()).to_string()).collect()
    }

    #[test]
    fn a_workspace_opened_by_hand_brings_back_its_tabs_and_the_one_shown() {
        let files = [("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")];
        let (screen, mut app) = opened_in("tabs-back", &files, "a.txt");
        for name in ["b.txt", "c.txt", "a.txt"] {
            let path = app.at(name);
            app.open(&screen.ctx, &path, true);
        }
        frames(&screen, &mut app, vec![Vec::new()]);
        app.close();
        let root = app.root().to_path_buf();
        std::fs::remove_file(root.join("c.txt")).unwrap();
        let (screen, mut next) = next_window(&app, &root);
        next.open_recent(&screen.ctx, &Recent::Workspace(vec![root]));
        frames(&screen, &mut next, vec![Vec::new(); 2]);
        assert_eq!(file_names(&next), ["a.txt", "b.txt"]);
        assert_eq!(next.tabs.active_path(), Some(&next.at("a.txt")));
        assert!(!next.runs(Command::ReopenClosedWindow, On::Shown));
    }

    #[test]
    fn a_workspace_brings_back_the_terminal_shown_unless_the_window_shows_a_tab() {
        let (screen, mut app) = opened_in("terminal-back", &[("a.txt", "a\n")], "a.txt");
        let root = app.root().to_path_buf();
        let shell = |title: &str, shown| ClosedTerminal {
            folder: root.clone(),
            title: title.into(),
            shown,
            ..ClosedTerminal::default()
        };
        let terminals = vec![shell("one", false), shell("two", true), shell("three", false)];
        let folders = vec![root.clone()];
        let closed = Opened { folders, terminals, ..Opened::default() };
        let focus_flags = |app: &Root| {
            let (terminals, _) = app.extensions.terminals.keep(&app.window, false);
            terminals.into_iter().map(|terminal| terminal.shown).collect::<Vec<_>>()
        };
        let view = app.tabs.active();
        app.restore_tabs(&screen.ctx, closed.clone(), false);
        frames(&screen, &mut app, vec![Vec::new()]);
        assert_eq!((app.tabs.active(), focus_flags(&app)), (view, vec![false; 3]));
        app.close();
        let (next_screen, mut next) = bare(&root);
        next.extensions.recents.history.change(Event::OpenedWorkspace(vec![root.clone()]));
        next.extensions.recents.history.change(Event::Closed(closed));
        next.open_recent(&next_screen.ctx, &Recent::Workspace(vec![root.clone()]));
        frames(&next_screen, &mut next, vec![Vec::new(); 2]);
        assert_eq!(focus_flags(&next), [false, true, false]);
        next.record_closed();
        let stored = &next.extensions.recents.history.state().tabs[&root];
        assert_eq!(stored.terminals.iter().filter(|t| t.shown).count(), 1);
    }

    #[test]
    fn a_folder_added_to_a_window_brings_back_its_tabs_and_its_rows_behind_the_tab_shown() {
        let (screen, mut app) = opened_in("folder-web", &[("src/w.txt", "w\n")], "src/w.txt");
        let web = app.root().to_path_buf();
        let src = app.at("src").to_string();
        app.extensions.tree.unfold(&src);
        frames(&screen, &mut app, vec![Vec::new()]);
        app.close();
        let (screen, mut next) = opened_in("folder-api", &[("a.txt", "a\n")], "a.txt");
        next.extensions.recents.history.change(Event::OpenedWorkspace(vec![web.clone()]));
        let history = app.extensions.recents.history.state();
        let layout = history.layouts[&web].clone();
        next.extensions.recents.history.change(Event::Layout(vec![web.clone()], layout));
        next.extensions.recents.history.change(Event::Closed(history.closed[0].clone()));
        next.add_folder(&screen.ctx, &web);
        frames(&screen, &mut next, vec![Vec::new(); 2]);
        assert_eq!(file_names(&next), ["a.txt", "w.txt"]);
        assert_eq!(next.tabs.active_path(), Some(&next.at("a.txt")));
        assert!(next.extensions.tree.layout.unfolded.contains(&src));
        next.close_folder(&screen.ctx, &FilePath::from(&*web));
        frames(&screen, &mut next, vec![Vec::new(); 2]);
        let stored = &next.extensions.recents.history.state().tabs[&web];
        assert_eq!(stored.files, [web.join("src/w.txt")], "the folder keeps its tabs as it leaves");
        next.add_folder(&screen.ctx, &web);
        frames(&screen, &mut next, vec![Vec::new(); 2]);
        assert_eq!(file_names(&next), ["a.txt", "w.txt"], "a tab still open does not double");
        assert!(next.extensions.tree.layout.unfolded.contains(&src));
    }

    #[test]
    fn a_file_opened_with_its_workspace_stays_shown_over_the_tabs_that_come_back() {
        let (_, mut app) = opened_in("tabs-file", &[("a.txt", "a\n"), ("b.txt", "b\n")], "a.txt");
        app.close();
        let root = app.root().to_path_buf();
        let (screen, mut next) = next_window(&app, &root);
        next.open_sent(&screen.ctx, &root);
        next.open_sent(&screen.ctx, &root.join("b.txt"));
        frames(&screen, &mut next, vec![Vec::new(); 2]);
        assert_eq!(file_names(&next), ["b.txt", "a.txt"]);
        assert_eq!(next.tabs.active_path(), Some(&next.at("b.txt")));
    }

    #[test]
    fn a_workspace_whose_tabs_were_all_closed_opens_without_tabs() {
        let (screen, mut app) = opened_in("tabs-none", &[("a.txt", "a\n")], "a.txt");
        let view = app.tabs.active().unwrap();
        app.window.close_tab(view);
        frames(&screen, &mut app, vec![Vec::new(); 2]);
        app.close();
        let root = app.root().to_path_buf();
        let (screen, mut next) = next_window(&app, &root);
        next.open_sent(&screen.ctx, &root);
        frames(&screen, &mut next, vec![Vec::new(); 2]);
        assert!(next.tabs.iter().next().is_none());
    }

    #[test]
    fn a_window_that_restarts_does_not_open_the_tabs_of_its_workspace_again() {
        let (_, mut app) = opened_in("tabs-restart", &[("a.txt", "a\n")], "a.txt");
        app.close();
        let root = app.root().to_path_buf();
        let (screen, mut next) = next_window(&app, &root);
        arrive(next.window.id, Opened::default());
        next.open_sent(&screen.ctx, &root);
        frames(&screen, &mut next, vec![Vec::new(); 3]);
        assert!(next.tabs.iter().next().is_none());
    }

    #[test]
    fn a_closed_window_reopens_its_files_in_the_window_that_has_its_folder() {
        let (screen, mut app) = opened_in("reopen-here", &[("a.txt", ""), ("b.txt", "")], "a.txt");
        let (root, file) = (app.root().to_path_buf(), PathBuf::from(app.at("b.txt")));
        let closed = Opened { folders: vec![root], files: vec![file], ..Opened::default() };
        app.extensions.recents.history.change(Event::Closed(closed));
        app.run_command(&screen.ctx, Command::ReopenClosedWindow, On::Shown);
        frames(&screen, &mut app, vec![Vec::new()]);
        assert_eq!(file_names(&app), ["a.txt", "b.txt"]);
    }

    #[test]
    fn an_open_window_is_recorded_until_it_closes_or_restarts() {
        let (screen, mut app) = opened_in("record-open", &[("a.txt", "a\n")], "a.txt");
        frames(&screen, &mut app, vec![Vec::new()]);
        let open = |app: &Root| app.extensions.recents.history.state().open.clone();
        let recorded = open(&app);
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].window.files, [PathBuf::from(app.at("a.txt"))]);
        app.hand_over().unwrap();
        frames(&screen, &mut app, vec![Vec::new()]);
        assert!(open(&app).is_empty(), "the new build records it");
        app.take_back_handover();
        frames(&screen, &mut app, vec![Vec::new()]);
        assert_eq!(open(&app), recorded);
        app.close();
        let history = app.extensions.recents.history.state();
        assert!(history.open.is_empty() && history.closed.len() == 1);
    }

    #[test]
    fn a_recent_file_clicked_in_a_window_opens_there_although_another_window_has_its_folder() {
        let root = folder("recent-elsewhere", &[("a.md", "a\n")]);
        let canonical = dunce::canonicalize(&root).unwrap();
        let other = crate::window::WindowId::next();
        let (screen, mut app) = bare(&root);
        directory::register(other);
        directory::update(
            other,
            std::slice::from_ref(&canonical),
            None,
            work::Waker::new(&screen.ctx),
        );
        let file = canonical.join("a.md");
        app.open_recent(&screen.ctx, &Recent::File(file.clone()));
        let arrivals = directory::take(other);
        directory::remove(other);
        assert!(arrivals.is_empty(), "the file did not go to the other window");
        frames(&screen, &mut app, vec![Vec::new()]);
        assert!(app.tabs.tab(&FilePath::from(&*file)).is_some());
    }

    #[test]
    fn a_recent_folder_open_in_another_window_brings_it_forward_and_closes_the_empty_window() {
        let root = folder("recent-folder-elsewhere", &[("a.md", "a\n")]);
        let canonical = dunce::canonicalize(&root).unwrap();
        let other = crate::window::WindowId::next();
        let (screen, mut app) = bare(&root);
        directory::register(other);
        directory::update(
            other,
            std::slice::from_ref(&canonical),
            None,
            work::Waker::new(&screen.ctx),
        );
        app.open_recent(&screen.ctx, &Recent::Workspace(vec![canonical.clone()]));
        let arrivals = directory::take(other);
        directory::remove(other);
        assert!(matches!(&arrivals[..], [Arrival::Open(sent)] if sent.path == canonical));
        assert!(app.window.folders.is_empty());
        assert!(app.quitting, "the empty window closes");
    }

    #[test]
    fn a_recent_workspace_without_folders_opens_nothing() {
        let root = folder("recent-without-folders", &[]);
        let (screen, mut app) = bare(&root);
        app.open_recent(&screen.ctx, &Recent::Workspace(Vec::new()));
        assert!(app.window.folders.is_empty());
    }
}

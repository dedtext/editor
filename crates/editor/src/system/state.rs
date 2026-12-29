//! The state that outlasts a window and that every window of `ded` shares.
//!
//!   - [`super::preferences::Preferences`] are the choices that a person makes, by hand or in the editor.
//!   - [`History`] records the places opened and the windows closed, which is written often and cheap to lose.
//!   - [`Usage`] records how long the editor has been used.
//!
//! A window reads a state when the window opens or comes to the front, and when a file of the state changes on disk.
//!
//! The reads are off the frame. A window that opens waits for them only briefly, and takes a late state once it comes.
//!
//! A change applies at once to the window's copy. A writer off the frame then locks the state, applies the change to
//! what other windows wrote, and writes only the keys that changed.
//!
//! A change applied twice gives the same state, so the window applies again each change that the file may not have yet.
//! A file that does not read counts as missing, and is set aside to a `.bad` file before a write replaces it.
//!
//! A test's store has no file, so the store reads and writes nothing.

use crate::system::work::Work;
use crate::workspace::{FilePath, folders, paths};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Instant;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::Revision;
use super::jsonc;

/// The name of the file of [`History`] in [`super::storage::data`].
pub const HISTORY: &str = "history.json";

/// The name of the file of [`Usage`] in [`super::storage::data`].
pub const USAGE: &str = "usage.json";

/// The seconds after the first run before which the mascot never comes out, so that it never does on the first day.
pub const READY_AFTER: u64 = 24 * 60 * 60;

/// The seconds of use after which the mascot may come out.
pub const READY_USE: u64 = 2 * 60 * 60;

/// The folders and the files that the history keeps of each.
pub const HISTORY_LIMIT: usize = 20;

/// The recent folders and files that the welcome page and Open Recent offer of each.
pub const RECENT_ROWS: usize = 5;

/// The folders whose tabs and layouts the history keeps, besides those of its workspaces.
const FOLDER_LIMIT: usize = 40;

/// The windows that closed alone that the history keeps.
const CLOSED_LIMIT: usize = 10;

/// A state in a file or a folder.
pub trait Saved: Default + Clone + PartialEq + Send + 'static {
    type Change: Clone + Send + 'static;

    /// Applies `change`.
    fn apply(&mut self, change: &Self::Change);

    /// Reads the state at `path`, or the default where nothing is there.
    fn read(path: &Path) -> Self;

    /// Applies `changes` to the state at `path` under its lock, and returns the result.
    fn write(path: &Path, changes: &[Self::Change]) -> Result<Self, String>;
}

/// The record of the places opened and the windows closed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    /// Each workspace by its folders.
    pub workspaces: Vec<Vec<PathBuf>>,
    /// The files that were opened outside every folder of their window.
    pub files: Vec<PathBuf>,
    /// The windows that closed.
    pub closed: Vec<Opened>,
    /// The windows that are open, or that were when their run of the editor ended without closing them.
    pub open: Vec<OpenWindow>,
    /// The hue of the windows of each workspace by its first folder.
    ///
    /// A folder stays only while its workspace is in `workspaces`.
    pub tints: BTreeMap<PathBuf, Tint>,
    /// The folders that were opened in any window.
    pub folders: Vec<PathBuf>,
    /// The part of the tree's layout inside each folder.
    ///
    /// The place and fold of the Tabs section are those of the window that last had the folder first.
    pub layouts: BTreeMap<PathBuf, Layout>,
    /// The tabs and terminals inside each folder.
    ///
    /// The tabs outside every folder are those of the window that last had the folder first.
    pub tabs: BTreeMap<PathBuf, Opened>,
}

/// The layout of the sidebar of a window or a folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// The folders that a person opened in the tree.
    pub unfolded: BTreeSet<String>,
    /// The folders of the workspace whose sections are folded.
    pub folded: BTreeSet<String>,
    /// The place of the Tabs or Terminals section among the folders' sections, or none to put it first.
    ///
    /// A place past the last section puts it last.
    pub terminals_at: Option<usize>,
    pub terminals_folded: bool,
}

impl Layout {
    /// Keeps only the rows inside `folders`.
    pub fn within(&self, folders: &[PathBuf]) -> Layout {
        let folders: Vec<FilePath> = folders.iter().map(FilePath::from).collect();
        let inside = |path: &&String| folders.iter().any(|folder| paths::under(path, folder));
        Layout {
            unfolded: self.unfolded.iter().filter(inside).cloned().collect(),
            folded: self.folded.iter().filter(inside).cloned().collect(),
            ..*self
        }
    }
}

/// The color of the windows of a workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tint {
    /// A hue that the editor gave while the workspace shared the screen, and that shows only then.
    Given(ui::Hue),
    /// A hue that a person picked, or none, which shows whether or not other windows are open.
    Picked(Option<ui::Hue>),
}

impl Tint {
    pub fn hue(self) -> Option<ui::Hue> {
        match self {
            Tint::Given(hue) => Some(hue),
            Tint::Picked(hue) => hue,
        }
    }
}

/// A choice of Change Workspace Color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TintChoice {
    /// The hue that the editor gives while other windows are open.
    Automatic,
    /// No color at all.
    Plain,
    Hue(ui::Hue),
}

impl History {
    /// The hue that the workspace of the first folder `folder` would be given.
    ///
    /// It is the first of [`ui::Hue::TINTS`] that no other workspace has. Once each hue is taken, it is the hue whose
    /// latest workspace is the oldest, so that workspaces in use together differ.
    pub fn free_hue(&self, folder: &Path) -> ui::Hue {
        let others = self.workspaces.iter().filter_map(|w| w.first()).filter(|f| *f != folder);
        let hues: Vec<Option<ui::Hue>> =
            others.map(|other| self.tints.get(other).copied().and_then(Tint::hue)).collect();
        let age = |hue: &ui::Hue| hues.iter().position(|h| *h == Some(*hue)).unwrap_or(usize::MAX);
        ui::Hue::TINTS.into_iter().min_by_key(|hue| Reverse(age(hue))).unwrap_or(ui::Hue::Blue)
    }

    /// The windows that Reopen Closed Window brings back at once.
    ///
    /// They are the window that closed last and the windows of its batch.
    pub fn last_closed(&self) -> &[Opened] {
        let batch = self.closed.first().and_then(|window| window.batch);
        let count = match batch {
            Some(_) => self.closed.iter().take_while(|window| window.batch == batch).count(),
            None => self.closed.len().min(1),
        };
        &self.closed[..count]
    }

    /// Keeps the tabs of `window` by the folders that contain them.
    ///
    /// The first folder also takes the tabs outside every folder. Each other folder keeps its own from before.
    fn keep_tabs(&mut self, window: &Opened) {
        for (at, folder) in window.folders.iter().enumerate() {
            let old = self.tabs.remove(folder).unwrap_or_default();
            let owns = |path: &Path| match innermost(&window.folders, path) {
                Some(owner) => owner == folder,
                None => at == 0,
            };
            let mut stored = match at {
                0 => Opened { files: Vec::new(), terminals: Vec::new(), ..window.clone() },
                _ => Opened {
                    files: old.files.into_iter().filter(|f| !f.starts_with(folder)).collect(),
                    terminals: (old.terminals.into_iter())
                        .filter(|t| !t.folder.starts_with(folder))
                        .collect(),
                    active: window.active.clone().filter(|file| owns(file)).or(old.active),
                    ..old
                },
            };
            stored.files.extend(window.files.iter().filter(|file| owns(file)).cloned());
            let terminals: Vec<_> =
                window.terminals.iter().filter(|t| owns(&t.folder)).cloned().collect();
            // The tab shown last in the folder replaces the one from before, whichever kind each is.
            if terminals.iter().any(|t| t.shown) {
                stored.active = None;
            }
            if stored.active.is_some() || terminals.iter().any(|t| t.shown) {
                stored.terminals.iter_mut().for_each(|t| t.shown = false);
            }
            stored.terminals.extend(terminals);
            (stored.folders, stored.batch) = (vec![folder.clone()], None);
            self.tabs.insert(folder.clone(), stored);
        }
    }

    /// Lists the tabs that come back as `folders` open in a window.
    ///
    /// Where the folders open the `workspace`, the tabs outside every folder come back with the first. At most one tab
    /// is the one shown, which is that of the first folder that has one.
    pub fn tabs_of(&self, folders: &[PathBuf], workspace: bool) -> Opened {
        let mut opened = Opened { folders: folders.to_vec(), ..Opened::default() };
        // The file shown of each folder, whether a page of it was shown, and its terminals among those of `opened`.
        let mut shown = Vec::new();
        for (at, folder) in folders.iter().enumerate() {
            let Some(stored) = self.tabs.get(folder) else { continue };
            let leads = workspace && at == 0;
            let returns = |path: &Path| match innermost(folders, path) {
                Some(owner) => leads || owner == folder,
                None => leads && innermost(&stored.folders, path).is_none(),
            };
            opened.files.extend(stored.files.iter().filter(|file| returns(file)).cloned());
            let start = opened.terminals.len();
            opened
                .terminals
                .extend(stored.terminals.iter().filter(|t| returns(&t.folder)).cloned());
            if leads {
                (opened.pages, opened.popouts) = (stored.pages.clone(), stored.popouts.clone());
            }
            let page = leads && stored.pages.iter().any(|page| page.shown);
            shown.push((stored.active.clone(), page, start..opened.terminals.len()));
        }
        let first = shown.into_iter().find(|(active, page, terminals)| {
            active.as_ref().is_some_and(|file| opened.files.contains(file))
                || *page
                || opened.terminals[terminals.clone()].iter().any(|t| t.shown)
        });
        let (active, page, terminals) = first.unwrap_or_default();
        opened.active = active.filter(|file| opened.files.contains(file));
        opened.pages.iter_mut().for_each(|p| p.shown &= page);
        for (at, terminal) in opened.terminals.iter_mut().enumerate() {
            terminal.shown &= terminals.contains(&at);
        }
        opened
    }

    /// Joins the layouts of `folders`, or gives none where no folder has one.
    pub fn layout_of(&self, folders: &[PathBuf]) -> Option<Layout> {
        let stored: Vec<&Layout> = folders.iter().filter_map(|f| self.layouts.get(f)).collect();
        let first = folders.first().and_then(|first| self.layouts.get(first));
        let first = first.cloned().unwrap_or_default();
        let joined = Layout {
            unfolded: stored.iter().flat_map(|layout| &layout.unfolded).cloned().collect(),
            folded: stored.iter().flat_map(|layout| &layout.folded).cloned().collect(),
            ..first
        };
        (!stored.is_empty()).then(|| joined.within(folders))
    }

    /// Moves every path in the folder `from` to the same place in `to`.
    ///
    /// What the history had at a new path gives way, because the folder that was there is gone.
    fn relocate(&mut self, from: &Path, to: &Path) {
        let (from, to) = (FilePath::from(from), FilePath::from(to));
        let moved = |path: &Path| FilePath::from(path).relocated(&from, &to).map(PathBuf::from);
        let windows = self.closed.iter_mut().chain(self.open.iter_mut().map(|o| &mut o.window));
        for window in windows.chain(self.tabs.values_mut()) {
            let terminals = window.terminals.iter_mut().map(|terminal| &mut terminal.folder);
            let paths =
                window.folders.iter_mut().chain(&mut window.files).chain(&mut window.active);
            replace_moved(paths.chain(terminals), moved);
        }
        for layout in self.layouts.values_mut() {
            for folders in [&mut layout.unfolded, &mut layout.folded] {
                let relocated = |path: String| paths::relocated(&path, &from, &to).unwrap_or(path);
                *folders = std::mem::take(folders).into_iter().map(relocated).collect();
            }
        }
        rekey_all(&mut self.tints, moved);
        rekey_all(&mut self.layouts, moved);
        rekey_all(&mut self.tabs, moved);
        let workspaces = self.workspaces.iter_mut().flatten();
        replace_moved(workspaces.chain(&mut self.files).chain(&mut self.folders), moved);
        for workspace in std::mem::take(&mut self.workspaces) {
            if !self.workspaces.iter().any(|newer| same_folders(newer, &workspace)) {
                self.workspaces.push(workspace);
            }
        }
        for list in [&mut self.files, &mut self.folders] {
            let mut seen = BTreeSet::new();
            list.retain(|path| seen.insert(path.clone()));
        }
    }

    /// Notes that a window has `folders`, and removes the closed windows that had no other folder.
    fn enter(&mut self, folders: &[PathBuf]) {
        for folder in folders.iter().rev() {
            front(&mut self.folders, folder.clone(), FOLDER_LIMIT);
        }
        self.closed.retain(|window| {
            window.folders.is_empty() || !window.folders.iter().all(|f| folders.contains(f))
        });
    }

    /// Puts `window` first among the closed windows, in place of an entry that differs only in its batch.
    ///
    /// A window of a batch removes every closed window outside the batch.
    fn close(&mut self, window: Opened) {
        let batch = window.batch;
        self.closed.retain(|old| Opened { batch, ..old.clone() } != window);
        if batch.is_some() {
            self.closed.retain(|old| old.batch == batch);
        }
        self.closed.insert(0, window);
        let mut single_count = 0;
        self.closed.retain(|window| {
            single_count += usize::from(window.batch.is_none());
            window.batch.is_some() || single_count <= CLOSED_LIMIT
        });
    }
}

/// An open window of a run of the editor. The batch of `window` is the run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenWindow {
    /// The number of the window in its run.
    pub id: u64,
    pub window: Opened,
}

/// A window by its folders and the files of its tabs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Opened {
    pub folders: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
    /// The file of the tab that had the focus, or none where a terminal or a web page had it.
    pub active: Option<PathBuf>,
    pub terminals: Vec<ClosedTerminal>,
    pub pages: Vec<WebTab>,
    pub popouts: Vec<PoppedTab>,
    /// The Quit or the run of the editor that the window ended with, or none for a window that closed alone.
    pub batch: Option<u64>,
}

/// A web page in a tab.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebTab {
    /// The address of the page that the tab showed.
    pub url: String,
    /// The index of the tab's pane.
    pub pane: usize,
    /// Whether the tab had the focus.
    pub shown: bool,
}

/// A linked tab that shows in a window of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PoppedTab {
    pub view: LinkedView,
    /// The corner of the tab's window on the screen, in whole points.
    pub at: Option<[i32; 2]>,
    /// The inner size of the tab's window, in whole points.
    pub size: Option<[i32; 2]>,
}

/// The view of a linked tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkedView {
    /// The rendered view of a text, such as a Markdown file's document.
    #[default]
    Preview,
    /// The names of a notebook's kernel.
    Variables,
    /// The fields of a file's bytes.
    Structure,
}

/// A terminal of a closed window.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClosedTerminal {
    /// The folder that its shell was in.
    pub folder: PathBuf,
    pub title: String,
    /// The program of its shell.
    pub shell: PathBuf,
    /// Whether its tab had the focus.
    pub shown: bool,
    /// The name of the file in the cache that keeps its cleaned output.
    pub output: Option<String>,
}

/// A terminal that a restart carries to the same window of the new build.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResumeTerminal {
    /// The folder that its shell started in.
    pub folder: PathBuf,
    /// The program of its shell.
    pub shell: PathBuf,
    /// The name that Rename Terminal gave.
    pub name: Option<String>,
    /// The title that it shows while its shell is not running.
    pub title: Option<String>,
    /// The shell that the new build reads again while the shell still runs.
    pub live: Option<LiveShell>,
    /// The name of the private file of its screen.
    ///
    /// The new build reads the file once and removes it.
    pub screen: Option<String>,
    /// Whether its tab was the one that the window showed.
    pub shown: bool,
    /// Whether its tab showed the mark of a bell.
    pub bell: bool,
    /// The end of a command that marked its tab.
    pub outcome: Option<CommandExit>,
}

/// The end of a command that marks a terminal's tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandExit {
    /// The exit status, if the shell gave one.
    pub status: Option<i32>,
}

/// A running shell whose pty the new build inherits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveShell {
    /// The descriptor of the pty's own side.
    ///
    /// The descriptor keeps its number in the new build.
    pub pty: i32,
    /// The id of the shell, and of the shell's session and group.
    pub pid: u32,
}

/// A change to the [`History`].
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Puts the workspace first, in place of an older entry with the same folders in any order.
    ///
    /// The closed windows that had no other folder leave the history.
    OpenedWorkspace(Vec<PathBuf>),
    /// Puts the workspace of the second folders first in place of the workspace of the first folders.
    ///
    /// The tint of the first follows it.
    MovedWorkspace(Vec<PathBuf>, Vec<PathBuf>),
    /// Moves every path in the first folder to the same place in the second.
    MovedFolder(PathBuf, PathBuf),
    OpenedFile(PathBuf),
    RemoveWorkspace(Vec<PathBuf>),
    RemoveFile(PathBuf),
    /// Clears the workspaces and the files, and keeps the closed windows.
    Clear,
    Closed(Opened),
    Reopened(Opened),
    /// Keeps what an open window shows.
    Open(OpenWindow),
    /// Removes the open window `id` of the run `run`.
    Ended {
        run: u64,
        id: u64,
    },
    /// Closes the open windows of every run except this one.
    Recover(u64),
    /// Gives the [`History::free_hue`] to the workspace of this first folder where it has no tint.
    Tint(PathBuf),
    /// Sets the tint of the workspace of this first folder.
    PickTint(PathBuf, TintChoice),
    /// Keeps the layout of a window of these folders.
    Layout(Vec<PathBuf>, Layout),
}

impl Saved for History {
    type Change = Event;

    fn read(path: &Path) -> History {
        read(path)
    }

    fn write(path: &Path, changes: &[Event]) -> Result<History, String> {
        locked(path, || {
            update(path, |state: &mut History| changes.iter().for_each(|c| state.apply(c)))
        })
    }

    fn apply(&mut self, change: &Event) {
        match change {
            Event::OpenedWorkspace(folders) => {
                self.workspaces.retain(|old| !same_folders(old, folders));
                front(&mut self.workspaces, folders.clone(), HISTORY_LIMIT);
                self.enter(folders);
            }
            Event::MovedWorkspace(from, to) => {
                self.workspaces.retain(|old| old != from && !same_folders(old, to));
                front(&mut self.workspaces, to.clone(), HISTORY_LIMIT);
                self.enter(to);
                if let (Some(from), Some(to)) = (from.first(), to.first())
                    && from != to
                {
                    rekey(&mut self.tints, from, to);
                }
            }
            Event::MovedFolder(from, to) => self.relocate(from, to),
            Event::OpenedFile(file) => front(&mut self.files, file.clone(), HISTORY_LIMIT),
            Event::RemoveWorkspace(folders) => {
                self.workspaces.retain(|w| w != folders);
                self.folders.retain(|folder| !folders.contains(folder));
            }
            Event::RemoveFile(file) => self.files.retain(|f| f != file),
            Event::Clear => {
                self.workspaces.clear();
                self.files.clear();
                self.folders.clear();
            }
            Event::Closed(window) => {
                self.keep_tabs(window);
                self.close(window.clone());
            }
            Event::Reopened(window) => self.closed.retain(|w| w != window),
            Event::Open(open) => {
                self.keep_tabs(&open.window);
                let same =
                    |o: &&mut OpenWindow| o.id == open.id && o.window.batch == open.window.batch;
                match self.open.iter_mut().find(same) {
                    Some(old) => old.clone_from(open),
                    None => self.open.push(open.clone()),
                }
            }
            Event::Ended { run, id } => {
                self.open.retain(|o| o.id != *id || o.window.batch != Some(*run));
            }
            Event::Recover(run) => {
                let open = std::mem::take(&mut self.open).into_iter();
                let (open, ended): (_, Vec<OpenWindow>) =
                    open.partition(|o| o.window.batch == Some(*run));
                self.open = open;
                let Some(ended_run) = ended.iter().filter_map(|o| o.window.batch).max() else {
                    return;
                };
                // A run that ended in the middle of a Quit adds the rest of its windows to the batch of the Quit.
                let quit = self.closed.first().and_then(|window| window.batch);
                let batch = Some(quit.map_or(ended_run, |quit| quit.max(ended_run)));
                // The window that opened first comes first, as it does after a Quit.
                for OpenWindow { window, .. } in ended.into_iter().rev() {
                    self.close(Opened { batch, ..window });
                }
            }
            Event::Tint(folder) => {
                if !self.tints.contains_key(folder) {
                    self.tints.insert(folder.clone(), Tint::Given(self.free_hue(folder)));
                }
            }
            Event::PickTint(folder, pick) => {
                let tint = match pick {
                    TintChoice::Automatic => None,
                    TintChoice::Plain => Some(Tint::Picked(None)),
                    TintChoice::Hue(hue) => Some(Tint::Picked(Some(*hue))),
                };
                match tint {
                    Some(tint) => _ = self.tints.insert(folder.clone(), tint),
                    None => _ = self.tints.remove(folder),
                }
            }
            Event::Layout(folders, layout) => {
                for (at, folder) in folders.iter().enumerate() {
                    let old = self.layouts.remove(folder).unwrap_or_default();
                    let inside = layout.within(std::slice::from_ref(folder));
                    let stored = match at {
                        0 => inside,
                        _ => Layout { unfolded: inside.unfolded, folded: inside.folded, ..old },
                    };
                    if stored != Layout::default() {
                        self.layouts.insert(folder.clone(), stored);
                    }
                }
            }
        }
        let workspaces = &self.workspaces;
        let recent = |folder: &PathBuf| workspaces.iter().any(|w| w.first() == Some(folder));
        self.tints.retain(|folder, _| recent(folder));
        let stored = |folder: &PathBuf| {
            self.folders.contains(folder) || workspaces.iter().any(|w| w.contains(folder))
        };
        self.layouts.retain(|folder, _| stored(folder));
        self.tabs.retain(|folder, _| stored(folder));
    }
}

/// The use of the editor.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    /// When the editor first ran.
    pub first: Option<u64>,
    /// The seconds of use of each run.
    pub runs: Vec<Run>,
    /// When the use first was enough.
    pub ready: Option<u64>,
    /// When the mascot comes out next.
    pub due: Option<u64>,
    /// When the mascot last came out.
    pub shown: Option<u64>,
}

/// The seconds of use of one run of the editor.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: u64,
    pub seconds: u64,
}

/// A change to the [`Usage`].
#[derive(Clone, Debug, PartialEq)]
pub enum Use {
    /// Notes when the editor first ran.
    Launched(u64),
    /// Notes that the run `run` has been used for `seconds` by the time `at`.
    ///
    /// The first time that the use is enough, at least [`READY_AFTER`] after the first run, the mascot is due `delay`
    /// seconds later.
    Used { run: u64, seconds: u64, at: u64, delay: u64 },
    /// Notes that the mascot came out at `at`, if the mascot was due by then, and makes the mascot due again at `next`.
    Shown { at: u64, next: u64 },
    /// Notes that the mascot came out at `at` on a day of Hallowtide.
    Haunted(u64),
}

impl Saved for Usage {
    type Change = Use;

    fn read(path: &Path) -> Usage {
        read(path)
    }

    fn write(path: &Path, changes: &[Use]) -> Result<Usage, String> {
        locked(path, || {
            update(path, |state: &mut Usage| changes.iter().for_each(|c| state.apply(c)))
        })
    }

    fn apply(&mut self, change: &Use) {
        match *change {
            Use::Launched(at) => _ = self.first.get_or_insert(at),
            Use::Used { run, seconds, at, delay } => {
                if self.ready.is_some() {
                    return;
                }
                let first = *self.first.get_or_insert(at);
                match self.runs.iter_mut().find(|r| r.id == run) {
                    Some(r) => r.seconds = r.seconds.max(seconds),
                    None => self.runs.push(Run { id: run, seconds }),
                }
                let total: u64 = self.runs.iter().map(|r| r.seconds).sum();
                if total >= READY_USE && at >= first + READY_AFTER {
                    (self.ready, self.due) = (Some(at), Some(at + delay));
                    self.runs.clear();
                }
            }
            Use::Shown { at, next } => {
                if self.due.is_some_and(|due| due <= at) {
                    (self.shown, self.due) = (Some(at), Some(next));
                }
            }
            Use::Haunted(at) => self.shown = self.shown.max(Some(at)),
        }
    }
}

/// Moves the entry of `from` in `map` to `to`, in place of the entry of `to`.
fn rekey<T>(map: &mut BTreeMap<PathBuf, T>, from: &Path, to: &Path) {
    if let Some(value) = map.remove(from) {
        map.insert(to.to_path_buf(), value);
    }
}

/// Moves each entry of `map` whose folder `moved` moves, in place of the entry at the new folder.
fn rekey_all<T>(map: &mut BTreeMap<PathBuf, T>, moved: impl Fn(&Path) -> Option<PathBuf>) {
    let folders: Vec<_> =
        map.keys().filter_map(|folder| Some((folder.clone(), moved(folder)?))).collect();
    folders.iter().for_each(|(from, to)| rekey(map, from, to));
}

/// Replaces each of `paths` that `moved` moves.
fn replace_moved<'p>(
    paths: impl Iterator<Item = &'p mut PathBuf>,
    moved: impl Fn(&Path) -> Option<PathBuf>,
) {
    for path in paths {
        if let Some(moved) = moved(path) {
            *path = moved;
        }
    }
}

/// Whether two workspaces have the same folders in any order.
fn same_folders(one: &[PathBuf], other: &[PathBuf]) -> bool {
    one.len() == other.len() && one.iter().all(|folder| other.contains(folder))
}

/// Finds the innermost folder in `folders` that contains `path`.
fn innermost<'f>(folders: &'f [PathBuf], path: &Path) -> Option<&'f Path> {
    folders::innermost(folders, &FilePath::from(path))
}

/// Moves `item` to the front of `list`, and cuts `list` to `max` items.
fn front<T: PartialEq>(list: &mut Vec<T>, item: T, max: usize) {
    list.retain(|old| *old != item);
    list.insert(0, item);
    list.truncate(max);
}

/// Reads the file `path`, or the default where it is missing or does not read.
pub fn read<T: DeserializeOwned + Default>(path: &Path) -> T {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    jsonc::parse(&text).unwrap_or_default()
}

/// Applies `change` to the file `path` and writes only the keys that changed.
///
/// A file that does not read is first moved aside to a `.bad` file.
pub fn update<T: Serialize + DeserializeOwned + Default>(
    path: &Path,
    change: impl FnOnce(&mut T),
) -> Result<T, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(why) => return Err(why.to_string()),
    };
    let (text, before) = match jsonc::parse::<T>(&text) {
        Ok(state) => (text, state),
        Err(_) if text.trim().is_empty() => (String::new(), T::default()),
        Err(_) => {
            std::fs::rename(path, bad_path(path)).map_err(|why| why.to_string())?;
            (String::new(), T::default())
        }
    };
    let old = serde_json::to_value(&before).map_err(|why| why.to_string())?;
    let mut state = before;
    change(&mut state);
    let new = serde_json::to_value(&state).map_err(|why| why.to_string())?;
    if old != new || text.is_empty() {
        let text = match text.is_empty() {
            true => jsonc::pretty(&new, "") + "\n",
            false => jsonc::patch(&text, &old, &new),
        };
        replace(path, &text)?;
    }
    Ok(state)
}

/// Replaces the file `path` by a rename, so that a read never sees half of `text`.
fn replace(path: &Path, text: &str) -> Result<(), String> {
    let folder = path.parent().ok_or("the file has no folder")?;
    std::fs::create_dir_all(folder).map_err(|why| why.to_string())?;
    let mut next = path.as_os_str().to_owned();
    next.push(".new");
    std::fs::write(&next, text).map_err(|why| why.to_string())?;
    std::fs::rename(&next, path).map_err(|why| why.to_string())
}

fn bad_path(path: &Path) -> PathBuf {
    let mut bad = path.as_os_str().to_owned();
    bad.push(".bad");
    PathBuf::from(bad)
}

/// Runs `write` under the lock of the state at `path`.
pub fn locked<R>(path: &Path, write: impl FnOnce() -> Result<R, String>) -> Result<R, String> {
    let folder = path.parent().ok_or("the state has no folder")?;
    std::fs::create_dir_all(folder).map_err(|why| why.to_string())?;
    let lock = std::fs::File::create(path.with_extension("lock")).map_err(|why| why.to_string())?;
    lock.lock().map_err(|why| why.to_string())?;
    write()
}

/// A request to the writer of a store.
enum Request<C> {
    Read,
    Write(C),
}

/// The writer of a store.
struct Writer<T: Saved> {
    requests: mpsc::Sender<Request<T::Change>>,
    answers: Work<(u64, T)>,
}

impl<T: Saved> Writer<T> {
    /// Starts the writer of the file `path`.
    fn start(ctx: &egui::Context, path: PathBuf) -> Writer<T> {
        let (requests, inbox) = mpsc::channel::<Request<T::Change>>();
        let answers = Work::start(ctx, None, move |job| {
            let mut applied = 0;
            while let Ok(first) = inbox.recv() {
                // The requests that wait together go to the file in one write.
                let batch: Vec<_> = std::iter::once(first).chain(inbox.try_iter()).collect();
                let changes: Vec<T::Change> = (batch.into_iter())
                    .filter_map(|request| match request {
                        Request::Write(change) => Some(change),
                        Request::Read => None,
                    })
                    .collect();
                let state = match changes.is_empty() {
                    true => T::read(&path),
                    // A write that failed loses nothing of the window's copy, and the next write tries again.
                    false => T::write(&path, &changes).unwrap_or_else(|_| T::read(&path)),
                };
                applied += changes.len() as u64;
                job.send((applied, state));
            }
            Ok(())
        });
        Writer { requests, answers }
    }
}

/// A window's copy of a [`Saved`] state.
pub struct Store<T: Saved> {
    /// The file, none in a test.
    path: Option<PathBuf>,
    state: T,
    loaded: bool,
    writer: Option<Writer<T>>,
    /// The changes sent to the writer that its answers have not counted.
    unwritten: VecDeque<T::Change>,
    /// The changes that the writer's answers have counted.
    written: u64,
    /// A count that rises at each change of the state, so that a reader skips a frame in which none changed.
    revision: Revision,
}

impl<T: Saved> Default for Store<T> {
    fn default() -> Store<T> {
        let (path, writer, unwritten) = (None, None, VecDeque::new());
        let (state, loaded) = (T::default(), true);
        Store { path, state, loaded, writer, unwritten, written: 0, revision: Revision::default() }
    }
}

impl<T: Saved> Store<T> {
    /// Opens the state at `path` and falls back to the default where the read runs past `deadline`.
    pub fn open(ctx: &egui::Context, path: PathBuf, deadline: Instant) -> Store<T> {
        let mut writer = Writer::start(ctx, path.clone());
        _ = writer.requests.send(Request::Read);
        let answer = writer.answers.wait(deadline.saturating_duration_since(Instant::now()));
        let loaded = answer.is_some();
        let state = answer.map(|(_, state)| state).unwrap_or_default();
        Store { path: Some(path), state, loaded, writer: Some(writer), ..Store::default() }
    }

    /// Whether the state was read, so that it is not merely the default.
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn state(&self) -> &T {
        &self.state
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Counts the changes to the state.
    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// Applies `change` to the window's copy now, and sends it to the file.
    pub fn change(&mut self, change: T::Change) {
        let before = self.state.clone();
        self.state.apply(&change);
        if self.state != before {
            self.revision.bump();
        }
        if let Some(writer) = &self.writer {
            _ = writer.requests.send(Request::Write(change.clone()));
            self.unwritten.push_back(change);
        }
    }

    /// Requests the file's state again.
    pub fn refresh(&self) {
        if let Some(writer) = &self.writer {
            _ = writer.requests.send(Request::Read);
        }
    }

    /// Adopts the writer's newest answer.
    pub fn poll(&mut self) {
        let Some(writer) = &mut self.writer else { return };
        let Some((applied, mut state)) = writer.answers.take().pop() else { return };
        self.loaded = true;
        let counted = (applied - self.written) as usize;
        self.unwritten.drain(..counted.min(self.unwritten.len()));
        self.written = applied;
        self.unwritten.iter().for_each(|change| state.apply(change));
        if state != self.state {
            self.state = state;
            self.revision.bump();
        }
    }

    /// Waits until `deadline` for the writer to write every change.
    pub fn flush(&mut self, deadline: Instant) {
        let Some(writer) = &mut self.writer else { return };
        let sent = self.written + self.unwritten.len() as u64;
        while self.written < sent {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some((applied, _)) = writer.answers.wait(left) else { return };
            self.written = applied;
        }
        self.unwritten.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const HOUR: u64 = 60 * 60;
    const DAY: u64 = 24 * HOUR;

    fn used(run: u64, seconds: u64, at: u64) -> Use {
        Use::Used { run, seconds, at, delay: 3 * DAY }
    }

    #[test]
    fn the_mascot_is_never_due_on_the_first_day_however_long_the_use() {
        let mut usage = Usage::default();
        usage.apply(&Use::Launched(1000));
        usage.apply(&used(1, 10 * HOUR, 1000 + DAY - 1));
        assert_eq!((usage.ready, usage.due), (None, None));
        usage.apply(&used(1, 10 * HOUR + 60, 1000 + DAY));
        assert_eq!((usage.ready, usage.due), (Some(1000 + DAY), Some(1000 + 4 * DAY)));
    }

    #[test]
    fn the_runs_add_up_to_the_use_and_a_repeated_change_counts_once() {
        let mut usage = Usage::default();
        usage.apply(&Use::Launched(0));
        usage.apply(&used(1, HOUR, 2 * DAY));
        usage.apply(&used(1, HOUR, 2 * DAY));
        usage.apply(&used(2, READY_USE - HOUR - 1, 2 * DAY));
        assert_eq!(usage.due, None);
        usage.apply(&used(2, READY_USE - HOUR, 2 * DAY));
        assert_eq!(usage.due, Some(5 * DAY));
        assert!(usage.runs.is_empty());
        usage.apply(&Use::Used { run: 3, seconds: READY_USE, at: 6 * DAY, delay: DAY });
        assert_eq!(usage.due, Some(5 * DAY));
    }

    #[test]
    fn the_mascot_comes_out_once_for_each_time_that_it_is_due() {
        let mut usage = Usage { due: Some(10 * DAY), ..Usage::default() };
        usage.apply(&Use::Shown { at: 10 * DAY - 1, next: 20 * DAY });
        assert_eq!((usage.shown, usage.due), (None, Some(10 * DAY)));
        usage.apply(&Use::Shown { at: 11 * DAY, next: 18 * DAY });
        usage.apply(&Use::Shown { at: 11 * DAY + 5, next: 19 * DAY });
        assert_eq!((usage.shown, usage.due), (Some(11 * DAY), Some(18 * DAY)));
    }

    fn on(folder: &str, batch: Option<u64>) -> Opened {
        Opened { folders: vec![folder.into()], batch, ..Opened::default() }
    }

    #[test]
    fn windows_of_one_batch_reopen_together_and_a_window_that_closed_alone_reopens_alone() {
        let mut history = History::default();
        assert!(history.last_closed().is_empty());
        for window in [on("/a", None), on("/b", None), on("/c", Some(1)), on("/d", Some(1))] {
            history.apply(&Event::Closed(window));
        }
        assert_eq!(history.last_closed(), [on("/d", Some(1)), on("/c", Some(1))]);
        for window in history.last_closed().to_vec() {
            history.apply(&Event::Reopened(window));
        }
        assert!(history.closed.is_empty(), "the windows from before the batch are forgotten");
    }

    #[test]
    fn windows_that_close_alone_after_a_batch_reopen_before_it_and_never_cut_it() {
        let mut history = History::default();
        for folder in ["/a", "/b"] {
            history.apply(&Event::Closed(on(folder, Some(1))));
        }
        for at in 0..CLOSED_LIMIT + 1 {
            history.apply(&Event::Closed(on(&format!("/{at}"), None)));
        }
        for at in (1..CLOSED_LIMIT + 1).rev() {
            let last = history.last_closed().to_vec();
            assert_eq!(last, [on(&format!("/{at}"), None)]);
            history.apply(&Event::Reopened(last[0].clone()));
        }
        assert_eq!(history.last_closed(), [on("/b", Some(1)), on("/a", Some(1))]);
    }

    #[test]
    fn a_run_that_ends_in_the_middle_of_a_quit_reopens_all_its_windows_together() {
        let mut history = History::default();
        let open = |id, window| Event::Open(OpenWindow { id, window });
        history.apply(&open(1, on("/a", Some(1))));
        history.apply(&Event::Closed(on("/b", Some(5))));
        history.apply(&Event::Recover(9));
        assert_eq!(history.last_closed(), [on("/a", Some(5)), on("/b", Some(5))]);
    }

    #[test]
    fn opening_a_workspace_takes_its_window_off_the_closed_windows_and_keeps_its_tabs() {
        let mut history = History::default();
        history.apply(&Event::OpenedWorkspace(vec!["/a".into()]));
        let window = Opened { files: vec!["/a/x".into()], ..on("/a", Some(1)) };
        history.apply(&Event::Closed(window.clone()));
        history.apply(&Event::Closed(on("/b", Some(1))));
        history.apply(&Event::OpenedWorkspace(vec!["/a".into()]));
        assert_eq!(history.last_closed(), [on("/b", Some(1))]);
        assert_eq!(history.tabs[Path::new("/a")], Opened { batch: None, ..window });
        history.apply(&Event::Clear);
        assert!(history.tabs.is_empty());
    }

    #[test]
    fn each_folder_keeps_its_tabs_and_terminals_apart_from_the_folders_beside_it() {
        let mut history = History::default();
        let [api, web] = ["/api", "/web"].map(PathBuf::from);
        let both = vec![api.clone(), web.clone()];
        let shell = |folder: &str| ClosedTerminal { folder: folder.into(), ..Default::default() };
        let window = Opened {
            folders: both.clone(),
            files: ["/api/a", "/web/w", "/notes"].map(PathBuf::from).to_vec(),
            active: Some("/web/w".into()),
            terminals: ["/web/src", "/tmp", "/api"].map(shell).to_vec(),
            ..Opened::default()
        };
        history.apply(&Event::OpenedWorkspace(both.clone()));
        history.apply(&Event::Closed(window.clone()));
        let reopened = history.tabs_of(std::slice::from_ref(&api), true);
        assert_eq!(reopened.files, ["/api/a", "/notes"].map(PathBuf::from));
        assert_eq!(reopened.terminals, ["/tmp", "/api"].map(shell));
        assert_eq!(reopened.active, None);
        history.apply(&Event::OpenedWorkspace(vec![api.clone()]));
        assert_eq!(history.closed.len(), 1, "the window of both folders can still reopen");
        history.apply(&Event::Closed(Opened { files: vec!["/api/b".into()], ..on("/api", None) }));
        let added = history.tabs_of(std::slice::from_ref(&web), false);
        assert_eq!((added.files, added.active), (vec!["/web/w".into()], window.active));
        assert_eq!(added.terminals, [shell("/web/src")]);
        assert_eq!(history.tabs_of(&both, true).files, ["/api/b", "/web/w"].map(PathBuf::from));
    }

    #[test]
    fn at_most_one_tab_of_the_folders_that_open_together_is_shown() {
        let mut history = History::default();
        let [api, web] = ["/api", "/web"].map(PathBuf::from);
        let both = vec![api.clone(), web.clone()];
        let shell = |folder: &str, shown| ClosedTerminal {
            folder: folder.into(),
            shown,
            ..Default::default()
        };
        let focus_flags =
            |opened: &Opened| opened.terminals.iter().map(|t| t.shown).collect::<Vec<_>>();
        history.apply(&Event::OpenedWorkspace(both.clone()));
        let file = Opened {
            folders: both.clone(),
            files: vec!["/web/w".into()],
            active: Some("/web/w".into()),
            terminals: vec![shell("/api", false), shell("/web", false)],
            ..Opened::default()
        };
        history.apply(&Event::Closed(file.clone()));
        let terminals = vec![shell("/api", false), shell("/web", true)];
        history.apply(&Event::Closed(Opened { active: None, terminals, ..file }));
        let opened = history.tabs_of(&both, true);
        assert_eq!((opened.active.clone(), focus_flags(&opened)), (None, vec![false, true]));
        let api_window = Opened { terminals: vec![shell("/api", true)], ..on("/api", None) };
        history.apply(&Event::Closed(api_window));
        assert_eq!(focus_flags(&history.tabs_of(&both, true)), [true, false]);
        assert_eq!(focus_flags(&history.tabs_of(&[web], false)), [true]);
    }

    #[test]
    fn a_folder_that_joins_a_window_keeps_the_loose_tabs_of_its_own_window() {
        let mut history = History::default();
        let files = |files: &[&str]| files.iter().map(PathBuf::from).collect::<Vec<_>>();
        history.apply(&Event::OpenedWorkspace(vec!["/web".into()]));
        history.apply(&Event::Closed(Opened {
            files: files(&["/web/w", "/notes"]),
            ..on("/web", None)
        }));
        let both = vec![PathBuf::from("/api"), "/web".into()];
        history.apply(&Event::OpenedWorkspace(both.clone()));
        let window = Opened { folders: both, files: files(&["/web/x"]), ..Opened::default() };
        history.apply(&Event::Closed(window));
        let web = history.tabs_of(&["/web".into()], true);
        assert_eq!(web.files, files(&["/notes", "/web/x"]));
        assert!(history.tabs_of(&["/web".into()], false).files == files(&["/web/x"]));
    }

    #[test]
    fn each_folder_keeps_its_layout_after_it_leaves_a_window() {
        let mut history = History::default();
        let [api, web] = ["/api", "/web"].map(PathBuf::from);
        let both = vec![api.clone(), web.clone()];
        let layout = Layout {
            unfolded: ["/api/src".to_string(), "/web/src".into()].into(),
            folded: ["/web".to_string()].into(),
            terminals_at: Some(1),
            terminals_folded: true,
        };
        history.apply(&Event::OpenedWorkspace(both.clone()));
        history.apply(&Event::Layout(both.clone(), layout.clone()));
        assert_eq!(history.layout_of(&both), Some(layout.clone()));
        history.apply(&Event::MovedWorkspace(both.clone(), vec![api.clone()]));
        history.apply(&Event::Layout(vec![api], Layout::default()));
        let left = history.layout_of(std::slice::from_ref(&web)).unwrap();
        let inside = layout.within(&[web]);
        assert_eq!(
            left,
            Layout { unfolded: inside.unfolded, folded: inside.folded, ..Layout::default() }
        );
        history.apply(&Event::RemoveWorkspace(both));
        assert!(history.layouts.is_empty());
    }

    #[test]
    fn a_renamed_folder_keeps_its_place_tint_layout_and_tabs_in_the_history() {
        let mut history = History::default();
        let [old, new, web] = ["/api", "/service", "/web"].map(PathBuf::from);
        let layout = Layout { unfolded: ["/api/src".to_string()].into(), ..Layout::default() };
        for workspace in [vec![new.clone()], vec![web.clone(), old.clone()], vec![old.clone()]] {
            history.apply(&Event::OpenedWorkspace(workspace));
        }
        history.apply(&Event::PickTint(old.clone(), TintChoice::Hue(ui::Hue::Blue)));
        history.apply(&Event::Layout(vec![old.clone()], layout));
        let file = PathBuf::from("/api/src/x");
        let window = Opened {
            folders: vec![old.clone()],
            files: vec![file.clone(), "/apiary/y".into()],
            active: Some(file),
            ..Opened::default()
        };
        history.apply(&Event::Closed(window));
        history.apply(&Event::MovedFolder(old, new.clone()));
        assert_eq!(history.workspaces, [vec![new.clone()], vec![web, new.clone()]]);
        assert_eq!(history.tints.get(&new), Some(&Tint::Picked(Some(ui::Hue::Blue))));
        let layout = history.layout_of(std::slice::from_ref(&new)).unwrap();
        assert_eq!(layout.unfolded, ["/service/src".to_string()].into());
        let tabs = history.tabs_of(std::slice::from_ref(&new), true);
        assert_eq!(tabs.files, ["/service/src/x", "/apiary/y"].map(PathBuf::from));
        assert_eq!(history.closed[0].folders, [new]);
    }

    #[test]
    fn a_batch_of_more_windows_than_the_limit_stays_whole() {
        let mut history = History::default();
        history.apply(&Event::Closed(on("/old", None)));
        for at in 0..CLOSED_LIMIT + 3 {
            history.apply(&Event::Closed(on(&format!("/{at}"), Some(1))));
        }
        assert_eq!(history.last_closed().len(), CLOSED_LIMIT + 3);
        assert_eq!(history.closed.len(), CLOSED_LIMIT + 3);
    }

    #[test]
    fn the_batch_of_a_window_reads_back_exactly_from_the_file() {
        let path = crate::testing::folder("history-batch", &[]).join(HISTORY);
        let run = 1_798_070_400_123_456_789;
        let open = OpenWindow { id: 1, window: on("/a", Some(run)) };
        History::write(&path, &[Event::Open(open)]).unwrap();
        History::write(&path, &[Event::Recover(run)]).unwrap();
        assert_eq!(History::read(&path).open.len(), 1, "its own run goes on");
        History::write(&path, &[Event::Recover(run + 1)]).unwrap();
        assert_eq!(History::read(&path).last_closed(), [on("/a", Some(run))]);
    }

    #[test]
    fn a_recovery_closes_the_windows_of_ended_runs_in_the_order_that_they_opened() {
        let mut history = History::default();
        let open = |id, window| Event::Open(OpenWindow { id, window });
        history.apply(&open(1, on("/a", Some(1))));
        history.apply(&open(2, on("/b", Some(1))));
        history.apply(&open(3, on("/closed", Some(1))));
        history.apply(&open(1, on("/moved", Some(1))));
        history.apply(&open(1, on("/new", Some(2))));
        history.apply(&Event::Ended { run: 1, id: 3 });
        history.apply(&Event::Recover(2));
        history.apply(&Event::Recover(2));
        assert_eq!(history.last_closed(), [on("/moved", Some(1)), on("/b", Some(1))]);
        assert_eq!(history.open, [OpenWindow { id: 1, window: on("/new", Some(2)) }]);
    }

    #[test]
    fn the_history_keeps_the_newest_first_once_each_and_a_workspace_by_its_set_of_folders() {
        let mut history = History::default();
        for at in 0..HISTORY_LIMIT + 3 {
            history.apply(&Event::OpenedFile(PathBuf::from(format!("/f{at}"))));
        }
        history.apply(&Event::OpenedFile("/f5".into()));
        assert_eq!(history.files.len(), HISTORY_LIMIT);
        assert_eq!(history.files[0], Path::new("/f5"));
        history.apply(&Event::OpenedWorkspace(vec!["/api".into()]));
        history.apply(&Event::OpenedWorkspace(vec!["/api".into(), "/web".into()]));
        history.apply(&Event::OpenedWorkspace(vec!["/web".into(), "/api".into()]));
        let both = vec![PathBuf::from("/web"), "/api".into()];
        assert_eq!(history.workspaces, [both, vec!["/api".into()]]);
        history.apply(&Event::Closed(Opened::default()));
        history.apply(&Event::Clear);
        assert!(
            history.workspaces.is_empty() && history.files.is_empty() && history.closed.len() == 1
        );
    }

    #[test]
    fn a_workspace_takes_the_first_free_hue_and_frees_it_when_its_row_goes() {
        let hue = |history: &History, folder: &str| {
            history.tints.get(Path::new(folder)).copied().and_then(Tint::hue)
        };
        let mut history = History::default();
        for folder in ["/api", "/web", "/notes"] {
            history.apply(&Event::OpenedWorkspace(vec![folder.into()]));
            history.apply(&Event::Tint(folder.into()));
        }
        history.apply(&Event::Tint("/api".into()));
        history.apply(&Event::Tint("/not-recent".into()));
        let hues = ["/api", "/web", "/notes", "/not-recent"].map(|folder| hue(&history, folder));
        assert_eq!(hues, [Some(ui::Hue::Blue), Some(ui::Hue::Green), Some(ui::Hue::Ruby), None]);
        let text = serde_json::to_string(&history).unwrap();
        assert_eq!(serde_json::from_str::<History>(&text).unwrap(), history);
        history.apply(&Event::RemoveWorkspace(vec!["/web".into()]));
        history.apply(&Event::OpenedWorkspace(vec!["/site".into()]));
        history.apply(&Event::Tint("/site".into()));
        assert_eq!((hue(&history, "/web"), hue(&history, "/site")), (None, Some(ui::Hue::Green)));
        history.apply(&Event::Clear);
        assert!(history.tints.is_empty());
    }

    #[test]
    fn a_workspace_takes_the_hue_of_the_oldest_one_once_each_hue_is_taken() {
        let mut history = History::default();
        let mut give = |folder: String| {
            history.apply(&Event::OpenedWorkspace(vec![folder.clone().into()]));
            history.apply(&Event::Tint(folder.clone().into()));
            history.tints[Path::new(&folder)].hue().unwrap()
        };
        let hues: Vec<ui::Hue> = (0..9).map(|at| give(format!("/w{at}"))).collect();
        assert_eq!(hues[..7], ui::Hue::TINTS);
        assert_eq!(hues[7..], ui::Hue::TINTS[..2]);
        give("/w2".into());
        assert_eq!(give("/new".into()), ui::Hue::TINTS[3]);
    }

    #[test]
    fn a_moved_workspace_takes_the_place_of_its_entry_with_its_tint() {
        let mut history = History::default();
        let (api, web) = (PathBuf::from("/api"), PathBuf::from("/web"));
        history.apply(&Event::OpenedWorkspace(vec![web.clone()]));
        history.apply(&Event::OpenedWorkspace(vec![api.clone(), web.clone()]));
        history.apply(&Event::PickTint(api.clone(), TintChoice::Hue(ui::Hue::Ruby)));
        history
            .apply(&Event::MovedWorkspace(vec![api.clone(), web.clone()], vec![web.clone(), api]));
        assert_eq!(history.workspaces, [vec![web.clone(), "/api".into()], vec![web.clone()]]);
        assert_eq!(history.tints.get(&web), Some(&Tint::Picked(Some(ui::Hue::Ruby))));
        assert_eq!(history.tints.len(), 1);
    }

    #[test]
    fn a_picked_hue_is_kept_and_passed_over_and_automatic_gives_it_back() {
        let mut history = History::default();
        for folder in ["/api", "/web"] {
            history.apply(&Event::OpenedWorkspace(vec![folder.into()]));
        }
        history.apply(&Event::PickTint("/api".into(), TintChoice::Hue(ui::Hue::Blue)));
        history.apply(&Event::Tint("/api".into()));
        history.apply(&Event::Tint("/web".into()));
        let tint = |history: &History, folder: &str| history.tints.get(Path::new(folder)).copied();
        assert_eq!(tint(&history, "/api"), Some(Tint::Picked(Some(ui::Hue::Blue))));
        assert_eq!(tint(&history, "/web"), Some(Tint::Given(ui::Hue::Green)));
        history.apply(&Event::PickTint("/api".into(), TintChoice::Plain));
        assert_eq!(history.free_hue(Path::new("/elsewhere")), ui::Hue::Blue);
        history.apply(&Event::PickTint("/api".into(), TintChoice::Automatic));
        history.apply(&Event::PickTint("/gone".into(), TintChoice::Plain));
        assert_eq!((tint(&history, "/api"), tint(&history, "/gone")), (None, None));
    }

    #[test]
    fn two_windows_keep_both_changes_and_a_file_that_does_not_read_is_set_aside_by_a_write() {
        let path = crate::testing::folder("state", &[]).join("data").join(HISTORY);
        History::write(&path, &[Event::OpenedFile("/a".into())]).unwrap();
        let state = History::write(&path, &[Event::OpenedFile("/b".into())]).unwrap();
        assert_eq!(state.files, [PathBuf::from("/b"), "/a".into()]);
        assert_eq!(History::read(&path), state);
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(History::read(&path), History::default());
        assert!(path.exists(), "a read leaves the file reopened");
        History::write(&path, &[Event::OpenedFile("/c".into())]).unwrap();
        assert!(bad_path(&path).exists());
        assert_eq!(History::read(&path).files, [PathBuf::from("/c")]);
        std::fs::write(&path, "{\n  // mine\n  \"files\": [],\n}").unwrap();
        History::write(&path, &[Event::OpenedFile("/d".into())]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// mine") && text.contains("/d"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn a_store_opens_without_a_file_that_stalls_and_takes_its_state_later() {
        let ctx = egui::Context::default();
        // A read of a pipe waits until something is written.
        let path = crate::testing::folder("store-stall", &[]).join(HISTORY);
        assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
        let mut store: Store<History> =
            Store::open(&ctx, path.clone(), Instant::now() + Duration::from_millis(20));
        assert!(!store.loaded() && store.state().files.is_empty());
        store.change(Event::OpenedFile("/b".into()));
        let before = Instant::now();
        store.flush(before + Duration::from_millis(20));
        assert!(before.elapsed() < Duration::from_secs(5), "a close does not wait for the file");
        std::fs::write(&path, r#"{"files": ["/a"]}"#).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !store.loaded() {
            assert!(Instant::now() < deadline, "no answer");
            std::thread::sleep(Duration::from_millis(5));
            store.poll();
        }
        assert_eq!(store.state().files, ["/b", "/a"].map(PathBuf::from));
    }

    #[test]
    fn a_store_takes_the_files_answer_with_its_own_unwritten_changes_applied_again() {
        let ctx = egui::Context::default();
        let path = crate::testing::folder("store", &[]).join("data").join(HISTORY);
        let mut store: Store<History> =
            Store::open(&ctx, path.clone(), Instant::now() + Duration::from_secs(10));
        store.change(Event::OpenedFile("/a".into()));
        // Another window writes to the same file.
        History::write(&path, &[Event::OpenedFile("/b".into())]).unwrap();
        store.refresh();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !store.state().files.contains(&PathBuf::from("/b")) {
            assert!(Instant::now() < deadline, "no answer: {:?}", store.state());
            std::thread::sleep(Duration::from_millis(5));
            store.poll();
        }
        assert!(store.state().files.contains(&PathBuf::from("/a")));
        assert!(History::read(&path).files.contains(&PathBuf::from("/a")));
    }
}

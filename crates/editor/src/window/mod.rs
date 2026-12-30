//! The window with the sidebar, the tabs and the status line.

mod background_cache;
pub(crate) mod bar;
mod commands;
pub(crate) mod directory;
mod drafts;
pub(crate) mod fit;
mod handoff;
pub(crate) mod modal;
mod panes;
pub(crate) mod popout;
mod sections;
mod settings;
mod settings_files;
mod shared;
mod tabs;

pub(crate) use bar::STANDARD;
pub(crate) use commands::{Area, Command, CommandSpec, On, Refusal, Run, resolve_keys};
pub(crate) use modal::{Choice, Choices, Confirmation, Modal, Reply, Subject, SubjectKey};
pub(crate) use settings::{Choice as ServerChoice, InContext, Scope, Settings, theme_label};
pub(crate) use settings_files::SettingsFile;
pub(crate) use shared::{Panel, Purpose, Shared};
pub(crate) use tabs::Tabs;

pub(crate) use dissect::numbers::{quantity, thousands, utc};

use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::{Key, KeyboardShortcut, Modifiers, Ui};
use ui::band::Over;
use ui::button::{Finding, TallyKind};
use ui::code::{Band, CodeEditor, HoverDoc, LongLines, Meaning, NameSpan};
use ui::menu::MenuItem;
use ui::tree::Entry;

use crate::document::diagnostics::Diagnostic;
use crate::document::workspace::{PathMoves, WorkspaceHistory};
use crate::document::{DiagnosticStore, Doc, DocId, Position, Text, doc, reload};
use crate::features::backup::{Backups, RestoredFile};
use crate::features::browser;
use crate::features::containers::Containers;
use crate::features::context::item_card;
use crate::features::files::explorer::{self, Explorer, ExplorerCtx};
use crate::features::files::sidebar;
use crate::features::files::skeleton::{self, Skeleton};
use crate::features::files::tree::{FileTree, RESCAN};
use crate::features::git::Git;
use crate::features::git::page::DIFF;
use crate::features::lsp::{self, Server};
use crate::features::notebook::NotebookSessions;
use crate::features::notebook::cells::{self, CellsCtx};
use crate::features::notebook::{table, variables};
use crate::features::palette::{BranchChoice, CommandRow, Palette, PaletteCtx};
use crate::features::runner::Runner;
use crate::features::search::workspace;
use crate::filetype::{Kind, Leads};
use crate::focus::{self, Focused, PendingFocus, PendingReveal, Selection, UndoTarget, ViewId};
use crate::media::math::{find_equations, image, unavailable};
use crate::system::clipboard::{ClipboardResult, Clipping, copied, not_pasted};
use crate::system::work::{self, Work};
use crate::system::{Revision, Seen};
use crate::views::file::{EditState, downcast, read};
use crate::views::hex::fields::Linked;
use crate::views::{
    FileCtx, FileView, Place, Preview, PreviewCtx, Spot, View, Views, image, output, preview,
};
use crate::workspace::FilePath;
use crate::workspace::{files, folders, paths};
use crate::{system::clipboard, views::font};

/// The path, version, marks version and hover that a view's regions and names were built from, and those built.
pub(crate) type LookCache =
    ((FilePath, i32, Revision, bool, Option<(Range<usize>, Arc<HoverDoc>)>), Regions, Names);

/// The colored and marked ranges of a file by char.
type Regions = Arc<Vec<(Range<usize>, Meaning)>>;

/// The names of a file by char.
type Names = Arc<Vec<NameSpan>>;

/// The sorted paths of the files and folders that the tree shows.
pub(crate) type Paths = Arc<Vec<Arc<str>>>;

/// Height of the status line.
pub(crate) const STATUS: f32 = 26.0;

pub(crate) const fn primary(modifiers: Modifiers, key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(Modifiers::COMMAND.plus(modifiers), key)
}

/// The commands that the welcome page lists while the workspace has a folder.
const LANDING: [Command; 5] = [
    Command::Open,
    Command::NewBuffer,
    Command::NewTerminal,
    Command::ShowCommandPalette,
    Command::GoToFile,
];
/// The commands that the welcome page lists while the workspace has no folder.
const LANDING_EMPTY: [Command; 4] =
    [Command::Open, Command::NewBuffer, Command::NewTerminal, Command::ShowCommandPalette];
/// The commands that a window for `ded --wait` neither offers nor runs, because they would open more in it.
const WAIT_BLOCKED: [Command; 8] = [
    Command::Open,
    Command::NewBuffer,
    Command::NewFile,
    Command::NewFolder,
    Command::CloseFolder,
    Command::ReopenClosedWindow,
    Command::ReopenClosedTab,
    Command::OpenSettings,
];
/// The commands that the palette does not list because they open it.
const OPENERS: [Command; 2] = [Command::GoToFile, Command::ShowCommandPalette];

/// The commands that the palette leaves to their keys and menus.
const OFF_PALETTE: [Command; 6] = [
    Command::FocusFileTree,
    Command::FocusLeftPane,
    Command::FocusRightPane,
    Command::NextTab,
    Command::PreviousTab,
    Command::MoveTabToOtherPane,
];

/// The commands of a right click in a file's view.
///
/// They open the file in the other pane or show the file in the hex view.
const FILE_MENU: [Command; 2] = [Command::SplitRight, Command::ShowHex];

/// The commands of a terminal that the menus of its tab and page offer.
const TERMINAL_ACTIONS: [Command; 2] = [Command::ClearTerminal, Command::RestartTerminal];

/// The commands that the menus of a terminal's tab and page offer in their last group.
///
/// A terminal moves to the other pane rather than split, because a split would start a new shell.
const TERMINAL_PLACES: [Command; 1] = [Command::MoveTabToOtherPane];

/// Opens `menu` on a right click in `area` and gives the command clicked.
///
/// The menu of a `view_state` that copies its selection starts with Copy, which the view does itself.
fn view_menu(
    ui: &Ui,
    (area, view): (egui::Rect, ViewId),
    menu: &[(Command, (&'static str, String))],
    view_state: &mut (impl View + ?Sized),
) -> Option<Command> {
    let actions: Vec<_> = (menu.iter())
        .map(|(command, (name, keys))| {
            let keys = Some(keys.as_str()).filter(|keys| !keys.is_empty());
            ui::menu::Action::new(Some(*command), name).shortcut(keys)
        })
        .collect();
    let id = ui.scope_id().with(("view menu", view));
    let keys = ui.ctx().format_shortcut(&primary(egui::Modifiers::NONE, Key::C));
    let copy = ui::menu::Action::edit(None, ui::icon::COPY, "Copy").shortcut(Some(&keys));
    let copy: &[_] = if view_state.copies() { &[copy] } else { &[] };
    let groups: Vec<_> = [copy, &actions].into_iter().filter(|g| !g.is_empty()).collect();
    if groups.is_empty() {
        return None;
    }
    let picked = ui::menu::context_in(ui, area, id, &groups)?;
    if picked.is_none() {
        view_state.copy_selection(ui.ctx());
    }
    picked
}

/// Names `command` and gives its first shortcut or an empty string.
pub(crate) fn about(ctx: &egui::Context, command: Command) -> (&'static str, String) {
    let (name, keys) = (command.spec().name, command.keys());
    (name, keys.first().map_or_else(String::new, |key| ctx.format_shortcut(key)))
}

/// Names `command` and its shortcut as the menu of a tab in the pane `pane` shows them.
///
/// A split or a move to the other pane says its direction.
/// A move shows the shortcut with that arrow where it has one.
fn about_in(ctx: &egui::Context, command: Command, pane: usize) -> (&'static str, String) {
    match command {
        Command::SplitRight if pane > 0 => return ("Split Left", about(ctx, command).1),
        Command::MoveTabToOtherPane => {}
        _ => return about(ctx, command),
    }
    let (name, arrow) = match pane {
        0 => ("Move Right", Key::ArrowRight),
        _ => ("Move Left", Key::ArrowLeft),
    };
    let keys = command.keys();
    let key = keys.iter().find(|key| key.logical_key == arrow).or(keys.first());
    (name, key.map_or_else(String::new, |key| ctx.format_shortcut(key)))
}

/// The prompts that the window asks about unsaved changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unsaved {
    /// Whether to close tabs and lose their unsaved changes.
    Discard,
    /// Whether to reload files that changed on disk over their unsaved changes.
    Reload,
    /// Whether to close the window while tabs have unsaved changes.
    Quit,
    /// Whether a Quit of many windows reviews the unsaved changes of each window or loses them all.
    QuitAll,
}

/// The prompt that asks before the save of a view's file encodes the file again with a loss.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reencode(ViewId);

/// The content of its file that an open tab shows.
pub(crate) enum TabContent {
    /// A text that the store of [`Tabs`] keeps by this id.
    Text(DocId),
    /// A file that is not a text, in the view that its opener picked.
    View(Box<dyn FileView>),
    /// Why the file could not be read.
    Unreadable(String),
    /// The file while being read off the frame since the time given on egui's clock, ending with the loaded file and the prior stamp.
    Loading(Work<(FileRead, doc::Stamp)>, f64),
    /// A page that the feature that opened the tab draws in place of a file.
    Page,
}

impl TabContent {
    /// Its view of a file that is not a text.
    pub(crate) fn view(&self) -> Option<&dyn FileView> {
        if let TabContent::View(view) = self { Some(view.as_ref()) } else { None }
    }

    /// Its view of a file that is not a text.
    pub(crate) fn view_mut(&mut self) -> Option<&mut dyn FileView> {
        if let TabContent::View(view) = self { Some(view.as_mut()) } else { None }
    }
}

/// The kind of tool that the form asks for and any tool that it edits.
pub(crate) enum Tool {
    Server(Option<crate::filetype::Server>),
    Formatter(Option<crate::filetype::Formatter>),
    /// The shell of each new terminal.
    Shell,
}

impl Tool {
    /// Names the tool to edit.
    pub(crate) fn name(&self) -> Option<&'static str> {
        match self {
            Tool::Server(server) => server.as_ref().map(|server| server.name),
            Tool::Formatter(formatter) => formatter.as_ref().map(|formatter| formatter.name),
            Tool::Shell => None,
        }
    }

    /// Reads the command of the tool to edit.
    pub(crate) fn command(&self) -> Vec<String> {
        let argv = match self {
            Tool::Server(Some(server)) => server.command.to_vec(),
            Tool::Formatter(Some(formatter)) => match &formatter.formatting {
                crate::filetype::Formatting::Command(argv) => argv.to_vec(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        argv.into_iter().map(str::to_string).collect()
    }
}

/// A request that a feature or a view hands the window.
///
/// Each asks something of the window or of the file whose view asked it, never of the feature that asks.
pub(crate) enum Effect {
    /// Opens the file and pins the tab where the file was double-clicked or picked in the palette.
    Open {
        path: FilePath,
        pinned: bool,
    },
    /// Opens the file pinned with its caret at `at` in the encoding of its server.
    OpenAt {
        path: FilePath,
        at: Position,
    },
    /// Opens the web page at the address in a tab in the pane across from the one that asked.
    Browse(String),
    /// Opens the file pinned in the pane across from the one that asked and gives that pane the keys.
    OpenOtherPane {
        path: FilePath,
        at: Option<Position>,
    },
    /// Opens a new untitled tab of the text, such as the whole of a cell's output.
    NewUntitled(String),
    /// Shows `path` with its caret at `at` in the encoding of its server.
    Reveal {
        path: FilePath,
        at: Position,
    },
    /// Opens the target of a link in the file.
    OpenLink(String),
    /// Runs the command on the file.
    Command(Command),
    /// Goes to the place in the file.
    Go(Place),
    /// Goes to the definition of the name at a char of the file's text.
    Definition(usize),
    /// Follows the list of completions to the item chosen, and applies the item picked.
    Completions {
        chosen: Option<usize>,
        picked: Option<usize>,
    },
    /// Asks for the completions at a char of the file's text.
    Complete(usize, ui::code::CompletionCause),
    /// Offers the menu of the row `row` of the path.
    Menu(egui::Response, String),
    /// Switches the repository of the file shown to a branch.
    Switch(String),
    EditSettings(SettingsFile),
    /// Opens the form to edit a language server or a formatter, or to add one or a shell from what was typed.
    Configure(Tool, String),
}

/// The result of reading a file.
pub(crate) enum FileRead {
    Text(Box<Doc>),
    View(TabContent),
}

/// Reads the file at `path` of `kind` whole into the view that its tab shows.
pub(crate) fn read_view(
    path: &str,
    kind: Option<Kind>,
    ctx: &OpenCtx,
) -> Option<Result<TabContent, String>> {
    let read = read(path, kind, ctx)?;
    Some(read.map(TabContent::View))
}

/// The file at `file` shown as its bytes, or why it cannot be.
pub(crate) fn binary(file: &std::path::Path, ctx: &OpenCtx) -> Result<TabContent, String> {
    crate::views::file::open(crate::filetype::BYTES, file, ctx).map(TabContent::View)
}

/// Whether the file at `file`, whose path is `path`, shows as its bytes, by its start or by bytes that are not text.
pub(crate) fn shows_bytes(file: &std::path::Path, path: &str) -> bool {
    let unread = |why: String| why.ends_with(doc::NOT_TEXT);
    doc::binary(file) || crate::document::file::decode(file, path).is_err_and(unread)
}

/// The opener's context for reading a file.
pub(crate) struct OpenCtx<'a> {
    /// The name of the file in the notice of why it cannot open.
    pub(crate) label: &'a str,
    /// The most pixels on a side of an image before it is scaled down.
    pub(crate) max_side: usize,
    /// The context that the work of a view off the frame wakes.
    pub(crate) ctx: &'a egui::Context,
}

pub(crate) struct Tab {
    /// The path of its file or of an untitled tab.
    ///
    /// Only [`Tabs`] changes it, so that the revision of the tabs counts each change.
    path: FilePath,

    /// Whether the next file opened replaces the tab.
    pub(crate) transient: bool,
    /// The preview of the text that the tab is set to.
    pub(crate) preview: Option<&'static Preview>,
    pub(crate) content: TabContent,
    /// The folder of a tab without a file, such as where saving a buffer starts or where a terminal's shell is.
    pub(crate) folder: String,
    /// Whether its file is no longer on disk.
    pub(crate) gone: bool,
    /// The state of the views of its text, such as a CSV's table or a Markdown file's document.
    pub(crate) views: Views,
    /// The stamp of its file before its view was read.
    pub(crate) stamp: doc::Stamp,
    /// Whether the tab renders the file that the other pane shows.
    ///
    /// A Preview tab only reads the text, so a Preview tab never has unsaved changes.
    pub(crate) preview_tab: bool,
    /// Whether it shows the bytes of its file in place of the view that the file type names.
    pub(crate) bytes: bool,
}

impl Tab {
    /// Reads the path of its file or of an untitled tab.
    pub(crate) fn path(&self) -> &FilePath {
        &self.path
    }

    /// Places the tab in the folder above its path, or in [`Tab::folder`] where the path is not a file.
    pub(crate) fn place(&self) -> &str {
        let parent = paths::parent(&self.path);
        match Path::new(parent).is_absolute() {
            true => parent,
            false => &self.folder,
        }
    }

    /// Creates a pinned tab of `content` at `path` with no folder and fresh views.
    pub(crate) fn new(
        path: impl Into<FilePath>,
        preview: Option<&'static Preview>,
        content: TabContent,
    ) -> Tab {
        let path = path.into();
        let (folder, views) = (String::new(), Views::default());
        let (gone, stamp, preview_tab, bytes) = (false, None, false, false);
        Tab {
            path,
            transient: false,
            preview,
            content,
            folder,
            gone,
            views,
            stamp,
            preview_tab,
            bytes,
        }
    }

    /// Creates a tab of `content` at `path` that the next file opened replaces.
    pub(crate) fn new_transient(path: impl Into<FilePath>, content: TabContent) -> Tab {
        Tab { transient: true, ..Tab::new(path, None, content) }
    }

    /// Creates a Preview tab of the text `doc` at `path`, set to its rendered view `preview`.
    pub(crate) fn new_preview(
        path: impl Into<FilePath>,
        preview: &'static Preview,
        doc: DocId,
    ) -> Tab {
        Tab { preview_tab: true, ..Tab::new(path, Some(preview), TabContent::Text(doc)) }
    }

    /// Makes a Structure tab of the file at `path` for the bytes that `link` links.
    pub(crate) fn new_fields(path: impl Into<FilePath>, link: Linked) -> Tab {
        let view = Box::new(crate::views::hex::fields::FieldsView::new(link));
        Tab { preview_tab: true, ..Tab::new(path, None, TabContent::View(view)) }
    }

    /// Whether the tab shows a file on disk.
    pub(crate) fn on_disk(&self) -> bool {
        !matches!(self.content, TabContent::Page) && paths::on_disk(&self.path)
    }

    /// Whether it lists the fields of a file's bytes.
    pub(crate) fn lists_fields(&self) -> bool {
        self.content.view().is_some_and(crate::views::hex::fields::is_fields)
    }

    /// Shares the tab's bytes with a Structure tab.
    ///
    /// It is none where the bytes have no fields.
    pub(crate) fn link(&self) -> Option<Linked> {
        let binary = downcast::<crate::views::hex::Binary>(self.content.view()?)?;
        binary.has_fields().then(|| binary.link.clone())
    }

    /// Whether it is a Structure tab of the bytes that `link` links.
    pub(crate) fn linked_to(&self, link: &Linked) -> bool {
        let view = self.content.view().and_then(downcast::<crate::views::hex::fields::FieldsView>);
        view.is_some_and(|view| view.link.same(link))
    }

    /// Identifies the tab's view.
    pub(crate) fn id(&self) -> ViewId {
        self.views.text.id
    }

    /// Whether it shows a view that [`read_view`] read.
    ///
    /// A view with edits that are unsaved or being saved is not read again.
    /// A file that could not be read is read again too, since its file may now be readable.
    pub(crate) fn rereads(&self) -> bool {
        match &self.content {
            // A Structure tab follows the bytes of another tab, which read the file again themselves.
            TabContent::View(_) if self.lists_fields() => false,
            TabContent::View(view) => view.changes().is_none_or(|c| c == EditState::default()),
            TabContent::Unreadable(_) => true,
            TabContent::Text(_) | TabContent::Loading(..) | TabContent::Page => false,
        }
    }

    /// Identifies the text document that the tab shows.
    pub(crate) fn doc_id(&self) -> Option<DocId> {
        if let TabContent::Text(id) = self.content { Some(id) } else { None }
    }

    /// The view besides its code that the tab shows of its text `doc`.
    pub(crate) fn shows(&self, doc: Option<&Doc>) -> Option<&'static Preview> {
        self.views.text.shows(doc?, self.preview)
    }

    /// The view that it shows of `doc`, its text, where a file's view or a preview of the text answers for itself.
    pub(crate) fn active_view(&self, doc: Option<&Doc>) -> Option<&dyn View> {
        match &self.content {
            TabContent::View(view) => Some(view.as_ref()),
            _ => self.shows(doc).and(Some(self.views.preview.state.as_deref()?)),
        }
    }

    /// Shows its text in the preview `view` or else as code.
    ///
    /// The view starts at the place in the text that the view before had at its top. Toggling back
    /// without a scroll in between restores the place exactly.
    pub(crate) fn show_in(&mut self, view: Option<&'static Preview>) {
        if !preview::same(self.preview, view) {
            self.views.scroll.toggle_view();
        }
        self.preview = view;
    }

    /// Borrows the view of `doc` on screen to change.
    pub(crate) fn active_view_mut(&mut self, doc: Option<&Doc>) -> Option<&mut dyn View> {
        let preview = self.shows(doc).is_some();
        match &mut self.content {
            TabContent::View(view) => Some(view.as_mut()),
            _ => Some(self.views.preview.state.as_deref_mut().filter(|_| preview)?),
        }
    }

    /// Borrows the selection from the view that it shows of `doc`.
    pub(crate) fn selection<'a>(
        &'a mut self,
        doc: Option<&'a mut Doc>,
    ) -> Option<Box<dyn Selection + 'a>> {
        let Tab { content, preview, views, .. } = self;
        match (content, doc) {
            (TabContent::View(file), _) => file.selection(),
            (TabContent::Text(_), Some(doc)) => {
                let shown = views.text.shows(doc, *preview);
                let text = Text::new(doc, &mut views.text);
                match views.preview.state.as_deref_mut().filter(|_| shown.is_some()) {
                    Some(state) => state.selection(text),
                    None => Some(Box::new(text)),
                }
            }
            _ => None,
        }
    }

    /// Names a tab after its file or a buffer after its title.
    ///
    /// A Preview tab's title starts with "Preview: ", as the tab of a search starts with "Find: ". A Variables tab's
    /// starts with "Variables: " and a Structure tab's with "Structure: ".
    fn title(&self, doc: Option<&Doc>) -> String {
        let heading = doc.filter(|_| paths::untitled(&self.path).is_some());
        let title = (heading.and_then(|doc| doc::heading(doc.text())))
            .unwrap_or_else(|| paths::title(&self.path).into());
        match self.preview_tab {
            _ if self.lists_fields() => format!("Structure: {title}"),
            true if variables::is(self.preview) => format!("Variables: {title}"),
            true => format!("Preview: {title}"),
            false => title,
        }
    }
}

/// The name that saving the buffer `doc` suggests from its first line and the extension of its kind.
pub(crate) fn suggested_name(doc: &Doc) -> String {
    let heading = doc::heading(doc.text()).unwrap_or_default();
    let words = heading.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'));
    let stem: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let stem = stem.join("-").chars().take(32).collect::<String>();
    let stem = if stem.is_empty() { "untitled" } else { stem.trim_end_matches('-') };
    doc.kind().map_or_else(|| format!("{stem}.txt"), |kind| kind.file_name(stem))
}

/// The size in points of a new window, and the largest size that fitting the window to a picture gives.
pub const WINDOW: [f32; 2] = [1280.0, 840.0];

/// The prompt that asks before closing the window stops the commands of its terminals.
#[derive(PartialEq)]
struct StopAll;

/// The prompt that asks before a restart stops the commands of the terminals of every window.
#[derive(PartialEq)]
struct StopForRestart;

/// Words the question whether to stop the commands `running`.
fn stop_title(running: &[String]) -> String {
    match running {
        [one] => format!("Terminate `{one}`?"),
        many => format!("Terminate {} commands?", many.len()),
    }
}

/// The tabs whose saves a window waits on before it closes them or itself.
#[derive(Default)]
struct Saves {
    views: Vec<ViewId>,
    /// The tabs whose save has started.
    started: HashSet<ViewId>,
}

/// The services that a plain window needs to open, edit and save a file.
#[derive(Default)]
pub struct Window {
    /// The folders of the workspace in the order that they were opened.
    pub(crate) folders: Vec<PathBuf>,
    pub(crate) tabs: Tabs,
    /// The diagnostics of every writer in each file.
    pub(crate) diagnostics: DiagnosticStore,
    /// The view that takes keyboard focus once it is drawn.
    pub(crate) focus: PendingFocus,
    /// The place that a view of a text selects and scrolls to once it is drawn.
    pub(crate) revealing: PendingReveal,
    /// The view that goes to the heading of this name once its text is drawn.
    pub(crate) seeking: Option<(ViewId, String)>,
    /// The confirmations that wait on a reply.
    pub(crate) modal: Modal,
    /// The history of what belongs to no one document, such as the tree's file operations.
    pub(crate) workspace: WorkspaceHistory,
    /// The services that a feature or a view needs along with the tab that it borrows.
    pub(crate) shared: Shared,
    /// The context that the window draws in.
    pub(crate) ctx: egui::Context,
    pub(crate) id: WindowId,
    /// Whether the window is for a run of `ded --wait`, and so shows that one file and closes with its tab.
    pub(crate) waiting: bool,
    /// The files that Reopen Closed Tab opens again, latest last.
    pub(crate) reopenable: Vec<FilePath>,
    /// The paths that moved on disk since the extensions last reconciled, and the destination of each.
    ///
    /// A path that went to the Trash has no destination.
    pub(crate) moves: Vec<(FilePath, Option<FilePath>)>,
    /// The folders whose files changed on disk since the extensions last reconciled.
    pub(crate) disk_changes: Vec<String>,
}

/// The most files that Reopen Closed Tab remembers.
const REOPENABLE: usize = 64;

/// The id of a window that salts each id of the window's state in the context that windows share.
///
/// The id stays with the window's state where the window moves to another viewport.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
pub(crate) struct WindowId(u64);

impl WindowId {
    /// An id that no other window of the process has.
    pub(crate) fn next() -> WindowId {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        WindowId(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }

    /// Numbers the window within its run of the editor.
    pub(crate) fn number(self) -> u64 {
        self.0
    }

    /// Salts `source` with this window.
    pub(crate) fn of(self, source: impl std::hash::Hash + std::fmt::Debug) -> egui::Id {
        egui::Id::unique((self.0, source))
    }
}

/// The features of a window.
#[derive(Default)]
pub(crate) struct Extensions {
    /// The file tree in the sidebar.
    pub(crate) tree: FileTree,
    /// The language servers.
    pub(crate) servers: lsp::LanguageServers,
    pub(crate) tool_form: crate::features::tool_form::ToolForm,
    /// Find in Workspace.
    pub(crate) search: workspace::WorkspaceSearch,
    /// The command palette with Go to File and Change Language Mode.
    pub(crate) palette: Palette,
    pub(crate) notebook: NotebookSessions,
    /// The folders whose changes detect a project's tools again, and those of them that the watcher saw a change in.
    pub(crate) projects: files::Interest,
    pub(crate) runner: Runner,
    /// The editor's own linters of the files whose kind has one.
    pub(crate) lints: crate::features::lint::Lints,
    /// The state of the services of each Compose file that has been shown.
    pub(crate) containers: Containers,
    pub(crate) backups: Backups,
    pub(crate) explorer: Explorer,
    /// The scrolls of a text's code and render that move together in the two panes.
    pub(crate) linked: crate::features::linked::LinkedScrolls,
    /// The repositories of the files shown, with their branches, changes and conflicts.
    pub(crate) git: Git,
    /// The history of the workspaces and files opened.
    pub(crate) recents: crate::features::recents::Recents,
    /// The season that turns the icon cute at Hallowtide.
    pub(crate) season: crate::features::season::Season,
    /// The shells in tabs.
    pub(crate) terminals: crate::features::terminal::Terminals,
    /// The web pages in tabs.
    pub(crate) browser: crate::features::browser::Browser,
}

/// Lists in order each extension that takes part in the steps of a frame.
///
/// The servers go first, so that a closed document is closed in its server before another of its path opens. Git goes
/// next, so that the branch comes first of the items of the status line that follow the server's.
macro_rules! each {
    ($extensions:expr, $($borrow:tt)+) => {{
        let e = $extensions;
        [
            $($borrow)+ e.servers,
            $($borrow)+ e.git,
            $($borrow)+ e.notebook,
            $($borrow)+ e.runner,
            $($borrow)+ e.lints,
            $($borrow)+ e.containers,
            $($borrow)+ e.tree,
            $($borrow)+ e.season,
            $($borrow)+ e.terminals,
            $($borrow)+ e.browser,
        ]
    }};
}

impl Extensions {
    pub(crate) fn each_mut(&mut self) -> [&mut dyn Extension; 10] {
        each!(self, &mut)
    }

    /// Each extension of [`Extensions::each_mut`] to read.
    pub(crate) fn each(&self) -> [&dyn Extension; 10] {
        each!(self, &)
    }

    /// Titles `tab`, a tab of `window`.
    pub(crate) fn tab_title(&self, window: &Window, tab: &Tab) -> String {
        match tab.content {
            TabContent::Page if crate::features::terminal::owns(&tab.path) => {
                self.terminals.title(&tab.path)
            }
            TabContent::Page if table::owns(&tab.path) => self.notebook.table_title(&tab.path),
            TabContent::Page if browser::owns(&tab.path) => self.browser.title(&tab.path),
            TabContent::Page if *tab.path == *DIFF => self.git.diff_title(),
            TabContent::Page => self.search.title(),
            _ => tab.title(window.tabs.doc_of(tab)),
        }
    }

    /// Picks the glyph of `tab` where the tab is not a file's, and the mark that a terminal's glyph may carry.
    pub(crate) fn tab_glyph(
        &self,
        window: &Window,
        tab: &Tab,
    ) -> (Option<Cow<'static, str>>, Option<ui::band::TerminalMark>) {
        let glyph = match tab.content {
            TabContent::Page if crate::features::terminal::owns(&tab.path) => {
                let (glyph, mark) = self.terminals.glyph(&tab.path, &window.shared.limits);
                return (Some(glyph), mark.map(ui::band::TerminalMark::from));
            }
            TabContent::Page if table::owns(&tab.path) => ui::icon::TABLE,
            TabContent::Page if browser::owns(&tab.path) => ui::icon::GLOBE,
            TabContent::Page if *tab.path == *DIFF => ui::icon::GIT_DIFF,
            TabContent::Page => ui::icon::MAGNIFYING_GLASS,
            _ if tab.preview_tab && variables::is(tab.preview) => ui::icon::BRACKETS_CURLY,
            _ if tab.lists_fields() => ui::icon::LIST,
            _ if tab.preview_tab => ui::icon::EYE,
            _ => return (None, None),
        };
        (Some(glyph.into()), None)
    }
}

/// What a view drawn as code pressed this frame.
pub(crate) type CodePress<'a> =
    Option<(&'a ui::code::CodeResponse, Option<(usize, output::RunOutputAction)>)>;

/// The steps of a frame that the window runs on every extension.
///
/// The steps borrow the window, and what only the root can do comes back as an [`Effect`].
pub(crate) trait Extension {
    /// Lets go of what it keeps of the documents and views that closed, and takes what its work sent.
    fn reconcile(&mut self, _window: &mut Window) {}

    /// Adds its keys and bands to `editor` for the code of `doc`.
    ///
    /// The gutter is laid out before the code is drawn, so an extension may take keys that the code would take.
    fn gutter(&mut self, _ui: &mut Ui, _drawn: (ViewId, &Doc, usize), _editor: &mut CodeEditor) {}

    /// What the block under the band `band` of `doc` shows.
    fn printed(&self, _doc: &Doc, _band: usize) -> Option<output::RunOutput<'_>> {
        None
    }

    /// Draws its keys in the tab band for `doc` and keeps what was pressed.
    fn band(&mut self, _ui: &mut Ui, _doc: &Doc, _caret: usize) {}

    /// Does what was pressed of its band, and of its keys and blocks where `code` says what the code of `view` pressed.
    fn pressed(&mut self, _window: &mut Window, _view: ViewId, _code: CodePress) -> Option<Effect> {
        None
    }

    /// Draws its part of the status line for the file `path`, and gives what a click on it asks.
    fn status(&mut self, _ui: &mut Ui, _window: &mut Window, _path: &str) -> Option<Effect> {
        None
    }

    /// Ends its processes as the editor quits.
    fn exit(&mut self) {}
}

/// A window of the editor.
///
/// Only [`Root::new`] makes a working window. [`Root::default`] starts no watcher, installs no fonts or style and
/// restores no backups, so it is only the base that `new` fills in.
#[derive(Default)]
pub struct Root {
    pub(crate) window: Window,
    pub(crate) extensions: Extensions,
    /// Whether the window is closing for a restart.
    pub(crate) restarting: bool,
    /// The home folder that the window's title shortens to `~`.
    pub(crate) home: Option<PathBuf>,
    /// The title that the window was last given, so that the title is sent to the system only when it changes.
    title: String,
    /// The folder or file that the title was last taken from.
    titled_by: Option<Option<PathBuf>>,
    /// The diagnostics that the status line's tally counts.
    tally: Tally,
    /// The view and the span of the finding that Next Problem or Previous Problem stepped to.
    problem: Option<(ViewId, Range<crate::document::Position>)>,
    /// Whether the window closes without asking again.
    pub(crate) quitting: bool,
    /// The batch of the Quit that closes the window with others.
    pub(crate) quit_batch: Option<u64>,
    /// Whether the person agreed to stop the commands that run in the window's terminals.
    pub(crate) stops_commands: bool,
    /// Whether the window closes once the commands of its terminals have ended.
    ends_commands: bool,
    /// The saves that the window waits on before it closes.
    quit_saves: Option<Saves>,
    /// The sweep of the caches that the first window of the process starts.
    pub(crate) caches: Option<Work<()>>,
    /// The tabs that close once their files are saved.
    close_saves: Option<Saves>,
    /// Whether the runner's actions stand in a row under the tab band.
    ///
    /// The row then shows the file's path in place of the notebook's own heading.
    band_row: bool,
    /// Where the line between two panes stands as a part of the page's width.
    split: Option<f32>,
    /// The x of the sidebar's right edge as last drawn.
    ///
    /// The panes are drawn after the sidebar, so a pane reads the edge of the same frame.
    ///
    /// The branch starts under the edge where the file has a server, and at the line's start otherwise.
    ///
    /// egui does not store a panel's size while a drag changes it.
    sidebar_edge: Option<f32>,
    /// Whether the sidebar is hidden.
    pub(crate) sidebar_hidden: bool,
    /// The id of each pane's tab band as last drawn.
    bands: [Option<egui::Id>; 2],
    /// The tabs moving to and from other windows.
    handoffs: handoff::Handoffs,
    /// The windows of the linked tabs that were popped out.
    popouts: popout::Popouts,
    /// Whether the person asked to restart the editor in the new build.
    pub(crate) restart_requested: bool,
    /// The commands of every window that this window asks about because a restart would stop them.
    pub(crate) restart_question: Option<Vec<String>>,
    /// Whether the person agreed that a restart stops the commands.
    pub(crate) restart_confirmed: bool,
    /// Whether the window closes on this frame.
    pub(crate) closes: bool,
    /// Whether a request to close the window arrived since the app last read it.
    pub(crate) close_seen: bool,
    /// The revision of the tabs whose files the directory has.
    pub(crate) directory_tabs: Seen<Revision>,
    /// The frames left that bring the new window to the front.
    pub(crate) focus_frames: u8,
    /// The value of the app's count of focused frames on the window's last focused frame.
    ///
    /// The windows of a restart keep their order from the back to the front by it.
    pub(crate) raised: u64,
    /// Whether the window for `ded --wait` has shown its file, so that the close of the file's tab closes the window.
    pub(crate) wait_shown: bool,
    /// The number of windows with unsaved changes that a Quit asks about once in this window.
    pub(crate) quit_all_question: Option<usize>,
    pub(crate) quit_all_answer: Option<Choice>,
    /// The process of the app to bring back to the front once the window for `ded --wait` closes.
    pub(crate) wait_from: Option<i32>,
    /// The jobs that write the clips of `data:` addresses to the cache, and their addresses.
    clips: Vec<(Work<Result<PathBuf, String>>, String)>,
}

/// Un-minimizes the window of `viewport` and brings it to the front.
pub(crate) fn raise(ctx: &egui::Context, viewport: egui::ViewportId) {
    ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
}

/// Requests a frame of the window of `viewport` even where the window is covered or minimized.
///
/// eframe otherwise draws no frame of a hidden window, and a request to the window waits until it shows.
pub(crate) fn paint_hidden(ctx: &egui::Context, viewport: egui::ViewportId) {
    ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::RequestPaintWhileHidden);
    ctx.request_repaint_of(viewport);
}

/// Offers Change Workspace Color… on a right click in `area`, and gives the command once it is picked.
pub(crate) fn tint_menu(ui: &Ui, area: egui::Rect, id: egui::Id) -> Option<Command> {
    let name = Command::ChangeWorkspaceColor.spec().name;
    let actions = [ui::menu::Action::new(Command::ChangeWorkspaceColor, name)];
    ui::menu::context_in(ui, area, id, &[actions])
}

/// Asserts that [`Root`] is `Send`, because each window draws from a deferred viewport.
const _: () = {
    fn send<T: Send>() {}
    let _ = send::<Root>;
};

impl Window {
    /// Picks the entry whose glyph leads the tab of a file.
    pub(crate) fn tab_entry(&self, tab: &Tab) -> Option<Entry> {
        if matches!(tab.content, TabContent::Page) || tab.preview_tab {
            return None;
        }
        let tag = match tab.content.view() {
            Some(view) => view.tag(&tab.path),
            None => Kind::tag_for(&tab.path, self.tabs.doc_of(tab).and_then(Doc::kind)),
        };
        Some(Entry::File { tag })
    }

    /// The rules for whole lines of `doc`, over the indent saved for its kind in its project.
    pub(crate) fn rules(&self, doc: &Doc) -> lex::lines::Rules {
        doc.rules(self.saved_indent(doc))
    }

    /// The indent saved for the kind of `doc` in its project.
    pub(crate) fn saved_indent(&self, doc: &Doc) -> Option<lex::lines::Indent> {
        self.shared.settings.indent(&Scope::from_doc(&self.folders, doc))
    }

    /// Counts the bytes of the images that the tabs keep.
    fn image_bytes(&self) -> usize {
        let decoded = self.tabs.iter().flat_map(|tab| tab.views.images.decoded());
        decoded.map(|(.., bytes)| bytes).sum()
    }

    /// Drops the oldest images of the tabs until `over` bytes are freed.
    ///
    /// An image that the last two frames drew stays. Returns the bytes that it freed.
    fn drop_images(&mut self, ctx: &egui::Context, over: usize) -> usize {
        let tabs = || self.tabs.iter();
        // A window that moved into ROOT counts frames from ROOT's number, so only the last two count as recent.
        let now = ctx.cumulative_frame_nr();
        let recent = |drawn: u64| drawn == now || drawn + 1 == now;
        let mut images: Vec<(u64, usize, ViewId, crate::media::images::Key)> = (tabs())
            .flat_map(|tab| {
                let decoded = tab.views.images.decoded().filter(|&(_, drawn, _)| !recent(drawn));
                decoded.map(|(key, drawn, bytes)| (drawn, bytes, tab.id(), key))
            })
            .collect();
        images.sort_by_key(|&(drawn, ..)| drawn);
        let mut freed = 0;
        for (_, bytes, view, key) in images {
            if freed >= over {
                break;
            }
            if let Some(tab) = self.tabs.tab_mut(view) {
                tab.views.images.drop_image(key);
                freed += bytes;
            }
        }
        freed
    }

    fn load(&mut self, ctx: &egui::Context, path: &str, pinned: bool) -> Tab {
        let (folder, owned, kind) =
            (self.folder_of(path), path.to_string(), Kind::detect(path, ""));
        // A file outside every folder finds its project as it is read, so that its server starts there.
        let loose = self.section_of(path).is_none() && paths::on_disk(path);
        let label = folders::label(&self.folders, path);
        let max_side = ctx.input(|i| i.max_texture_side);
        let later = ctx.clone();
        let read = Work::start(ctx, Some(self.shared.limits.background), move |job| {
            let stamp = doc::stamp(owned.as_ref());
            let open_ctx = OpenCtx { label: &label, max_side, ctx: &later };
            let viewed = read_view(&owned, kind, &open_ctx);
            let viewed = viewed.map(|viewed| viewed.map(FileRead::View));
            let loaded = viewed.unwrap_or_else(|| {
                let disk = folder.join(&owned);
                // A file whose start is text may still have bytes past it that are not, and it shows as bytes too.
                let binary = |why: String| match why.ends_with(doc::NOT_TEXT) {
                    true => binary(&disk, &open_ctx),
                    false => Err(why),
                };
                let doc =
                    Doc::read(&folder, &owned).map(|mut doc| (doc.find_project(loose), doc).1);
                doc.map(|doc| FileRead::Text(Box::new(doc)))
                    .or_else(|why| binary(why).map(FileRead::View))
            });
            let unreadable = |why| FileRead::View(TabContent::Unreadable(why));
            job.send((loaded.unwrap_or_else(unreadable), stamp));
            Ok(())
        });
        let view = preview::opening(kind, path);
        let content = TabContent::Loading(read, ctx.input(|i| i.time));
        Tab { transient: !pinned, ..Tab::new(path.to_string(), view, content) }
    }

    /// Settles the file reads and saves that ended.
    fn settle(&mut self, ui: &Ui) {
        let ctx = ui.ctx();
        for tab in self.tabs.iter_mut() {
            let Some(view) = tab.content.view_mut() else { continue };
            match view.settle(ctx, &mut self.shared) {
                Some(Ok(stamp)) => tab.stamp = stamp,
                Some(Err(why)) => {
                    self.shared.toasts.push(not_saved(&self.folders, &tab.path, &why))
                }
                None => {}
            }
        }
        let mut read = Vec::new();
        let views: Vec<(ViewId, FilePath)> =
            self.tabs.iter().map(|t| (t.id(), t.path.clone())).collect();
        for (view, path) in views {
            let Some(tab) = self.tabs.tab_mut(view) else { continue };
            if let TabContent::Loading(work, _) = &mut tab.content {
                let label = folders::label(&self.folders, &tab.path);
                let late =
                    format!("`{label}` took over {:?} to read", self.shared.limits.background);
                // The job sends what it read or why it could not, so an outcome without either is the deadline's.
                let late = || (FileRead::View(TabContent::Unreadable(late)), None);
                let ended = work.take().pop().or_else(|| work.outcome().map(|_| late()));
                let Some((loaded, stamp)) = ended else { continue };
                tab.stamp = stamp;
                let doc = match loaded {
                    FileRead::View(content) => {
                        tab.content = content;
                        continue;
                    }
                    FileRead::Text(doc) => *doc,
                };
                // A view picked while the file loads is saved, unless the text shows another kind of file.
                let preview = match doc.kind() == Kind::detect(&path, "") {
                    true => tab.preview,
                    false => preview::opening(doc.kind(), &path),
                };
                let content = self.tabs.add_doc(doc);
                if let Some(tab) = self.tabs.tab_mut(view) {
                    (tab.content, tab.preview) = (content, preview);
                }
                read.push(path.clone());
            }
            let Some(mut doc) = self.tabs.text_mut(view) else { continue };
            let written = doc.written();
            let Some(tab) = self.tabs.tab_mut(view) else { continue };
            match written {
                Some(Ok(())) => {
                    tab.gone = false;
                    // The watcher does not see the first file of a folder that did not exist.
                    if crate::system::preferences::file_at(&path).is_some() {
                        self.shared.settings.store.refresh();
                    }
                }
                Some(Err(why)) => self.shared.toasts.push(not_saved(&self.folders, &path, &why)),
                None => {}
            }
        }
        read.iter().for_each(|path| self.place_diagnostics(path));
    }

    /// Picks the path of the first untitled tab of "Untitled", "Untitled 2" and so on that no tab has.
    fn next_untitled(&self) -> FilePath {
        let taken = |path: &FilePath| self.tabs.contains(path);
        let mut paths = (1..).map(paths::untitled_nth);
        paths.find(|p| !taken(p)).unwrap_or_default()
    }

    /// Moves the keys to the pane at `at` and to the tab that it shows.
    pub(crate) fn focus_pane(&mut self, at: usize) {
        self.tabs.focus(at);
        self.focus.move_to(self.tabs.active());
    }

    /// Moves the keys to the other pane, and splits only when a tab is open.
    fn focus_other_pane(&mut self) {
        if self.tabs.iter().next().is_none() {
            return;
        }
        let other = self.tabs.other_pane(self.tabs.focused());
        self.tabs.focus(other);
    }

    /// Opens a new untitled tab of `text`.
    ///
    /// The text counts as saved, so that closing the tab asks nothing, as a tab that shows a whole output needs.
    pub(crate) fn new_untitled_with(&mut self, ctx: &egui::Context, text: &str) {
        let path = self.next_untitled();
        let content = self.tabs.add_doc(Doc::new(path.clone(), ropey::Rope::from(text), None));
        let active_tab = self.tabs.active_tab();
        let folder = active_tab.map_or_else(String::new, |tab| tab.place().to_string());
        self.tabs.pin_all();
        let tab = Tab { folder, ..Tab::new(path.clone(), None, content) };
        let id = tab.id();
        self.tabs.add(tab);
        ctx.memory_mut(|m| m.request_focus(focus::code_text(id)));
        self.tabs.show(&path);
    }

    /// Closes the tab of `view` and lets Reopen Closed Tab open its file again.
    ///
    /// The tab that the focused pane then shows in its place takes the keys, unless the sidebar has them.
    pub(crate) fn close_tab(&mut self, view: ViewId) {
        let path =
            self.tabs.tab_by_id(view).filter(|tab| !tab.preview_tab).map(|tab| tab.path.clone());
        let shown = self.tabs.active();
        self.tabs.close(view);
        self.tabs.forget();
        let next = self.tabs.active();
        if next != shown {
            self.focus.move_from_closed(next);
        }
        let Some(path) =
            path.filter(|path| !self.tabs.contains(path) && Path::new(path.as_str()).is_file())
        else {
            return;
        };
        self.reopenable.retain(|closed| *closed != path);
        self.reopenable.push(path);
        if self.reopenable.len() > REOPENABLE {
            self.reopenable.remove(0);
        }
    }

    /// Closes the tab of `view`, first asking where it has unsaved changes that no other tab shows.
    pub(crate) fn ask_close(&mut self, view: ViewId) {
        let Some(tab) = self.tabs.tab_by_id(view) else { return };
        let doc = tab.doc_id();
        // A Preview tab does not count, since its text cannot be saved from it.
        let shown = |t: &Tab| t.id() != view && t.doc_id() == doc && !t.preview_tab;
        let shown = doc.is_some() && self.tabs.iter().any(shown);
        if self.tabs.tab_dirty(tab) && !shown {
            let subject = self.tab_subject(tab, SubjectKey::View(view));
            let detail = "The changes that you have not saved are lost";
            let (title, choices) = ("Discard unsaved changes?", Choices::Confirm("Discard".into()));
            // Several merge into one list that asks to save the tabs.
            let list = Choices::Choose("Save".into(), "Don't Save".into());
            let confirmation = Confirmation::new(Unsaved::Discard, title, detail, choices)
                .with_list("Don't Save closes the tabs and loses the changes", list);
            self.modal.confirm(confirmation.about([subject]));
        } else {
            self.close_tab(view);
        }
    }

    /// The view that `on` names or shows and the path of the row or of the view's file.
    fn subject<'a>(&'a self, on: On<'a>) -> (Option<ViewId>, &'a str) {
        let view = match on {
            On::Shown => self.tabs.active_tab().map(Tab::id),
            On::View(view) => Some(view),
            On::Row(path) => return (None, path),
        };
        (view, view.and_then(|view| self.tabs.path(view)).map_or("", FilePath::as_str))
    }

    /// Checks whether the view that the tab of `view` shows runs `command`.
    pub(crate) fn view_runs(&self, command: Command, view: ViewId) -> Option<bool> {
        let tab = self.tabs.tab_by_id(view)?;
        // Only a tab with a preview's state needs its document, which takes longer to find.
        let doc = tab.views.preview.state.as_ref().and_then(|_| self.tabs.doc_of(tab));
        tab.active_view(doc)?.runs(command)
    }

    /// Whether the file of the tab of `view` is being saved.
    fn writing(&self, view: ViewId) -> bool {
        match self.tabs.tab_by_id(view).map(|t| &t.content) {
            Some(TabContent::View(shown)) => shown.changes().is_some_and(|c| c.saving),
            _ => self.tabs.doc_in(view).is_some_and(Doc::writing),
        }
    }

    /// Makes `tab` the subject of a list under `key`.
    fn tab_subject(&self, tab: &Tab, key: SubjectKey) -> Subject {
        let path = tab.path.as_str();
        let label = match paths::untitled(path) {
            Some(_) => tab.title(self.tabs.doc_of(tab)),
            None => self.label(path),
        };
        Subject { key, tag: Kind::tag_for(path, self.tabs.kind(path)), ..Subject::new(path, label) }
    }

    /// Converts the diagnostics of every writer in the open file `path` to the chars of its current text.
    pub(crate) fn place_diagnostics(&mut self, path: &str) {
        let Some(doc) = self.tabs.doc(path) else { return };
        let mut found = Vec::new();
        for (_, file) in self.diagnostics.of(path) {
            // A diagnostic of an older version than the text's stays in place, marked stale until its writer reports
            // again.
            let spans = |saved, version: i32| {
                let items = file.found.iter().filter(move |f| f.saved == saved);
                items.map(move |f| {
                    let mut meaning = f.meaning();
                    meaning
                        .finding_mut()
                        .into_iter()
                        .for_each(|why| why.stale = version < doc.version());
                    (f.start, f.end, meaning)
                })
            };
            found.extend(doc.regions(file.version, spans(false, file.version), file.utf16));
            // A version older than the edits that are saved describes nothing, so checks of a long-unsaved text go.
            let checked = (doc.saved_version())
                .map(|saved| doc.regions(saved, spans(true, saved), file.utf16));
            found.extend(checked.into_iter().flatten());
        }
        found.sort_by_key(|(range, _)| range.start);
        if let Some(doc) = self.tabs.doc_mut(path) {
            doc.set_diagnostics(found);
        }
    }
}

/// Installs the fonts, the styles and the typesetter in `ctx` once for every window that draws in it.
fn install(ctx: &egui::Context) {
    let installed = egui::Id::unique("the editor is installed");
    if ctx.data(|d| d.get_temp::<bool>(installed)).is_some() {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(installed, true));
    ui::install(ctx);
    crate::media::math::install(ctx);
    ui::code::install_fences(ctx, crate::filetype::FENCES);
    ctx.set_theme(egui::ThemePreference::System);
}

impl Root {
    /// Opens the window on the canonical `folders` with its backups in `backups`.
    ///
    /// A window of no folder restores the backups of the files outside every folder.
    #[cfg(any(test, feature = "play"))]
    pub fn new(ctx: &egui::Context, folders: Vec<PathBuf>, backups: PathBuf) -> Root {
        Root::new_as(ctx, WindowId::next(), folders, backups)
    }

    /// Opens the window `id` like [`Root::new`]. Requests may already wait for the window under its id.
    pub(crate) fn new_as(
        ctx: &egui::Context,
        id: WindowId,
        folders: Vec<PathBuf>,
        backups: PathBuf,
    ) -> Root {
        install(ctx);
        let shared = Shared::default();
        let mut tree = FileTree {
            watched: Arc::new(Mutex::new(BTreeSet::from([String::new()]))),
            walk_ended: f64::NEG_INFINITY,
            rescan: RESCAN,
            ..FileTree::default()
        };
        let (waking, notebook) = (work::Waker::new(ctx), NotebookSessions::default());
        let watched = (Arc::clone(&tree.watched), Arc::clone(&tree.touched));
        let cells = (Arc::clone(&notebook.watched), Arc::clone(&notebook.touched));
        let projects = files::Interest::default();
        let interests = vec![watched, cells, (Arc::clone(&projects.0), Arc::clone(&projects.1))];
        tree.watcher = files::watch(interests, move || waking.wake());
        directory::register(id);
        let mut app = Root {
            title: crate::NAME.to_string(),
            window: Window { shared, ctx: ctx.clone(), id, ..Window::default() },
            extensions: Extensions {
                tree,
                notebook,
                projects,
                backups: Backups::new(backups),
                ..Default::default()
            },
            ..Root::default()
        };
        if folders.is_empty() {
            app.extensions.backups.restore(ctx, std::path::Path::new(""));
        }
        for folder in folders {
            app.join(ctx, folder);
        }
        app.extensions.tree.rescan(&mut app.window);
        app
    }

    /// Whether the focused pane's tab shows the card that Describe Symbol or a step to a problem opened.
    fn describing(&self) -> bool {
        let Some(tab) = self.window.tabs.active_tab() else { return false };
        let selection = tab.views.text.selection;
        let problem = || {
            let doc = self.window.tabs.doc_of(tab)?;
            self.problem_span(tab.id(), doc, selection)
        };
        self.extensions.servers.described(tab.id(), selection).is_some() || problem().is_some()
    }

    /// Opens again the latest file whose tab closed, in a pinned tab that takes the keys.
    ///
    /// It passes over a file that a tab shows again or that is gone from the disk.
    pub(crate) fn reopen_closed_tab(&mut self, ctx: &egui::Context) {
        while let Some(path) = self.window.reopenable.pop() {
            if !self.window.tabs.contains(&path) && Path::new(path.as_str()).is_file() {
                self.open(ctx, &path, true);
                self.window.focus.move_to(self.window.tabs.active());
                return;
            }
        }
    }

    /// Opens `path` in a pinned tab or else the transient tab and shows it.
    pub(crate) fn open(&mut self, ctx: &egui::Context, path: &str, pinned: bool) {
        // A path that a link, a tool or a person typed may spell the file in another case, which Windows finds too.
        let canonical = paths::on_disk(path).then(|| FilePath::canonical(Path::new(path)));
        let path = canonical.as_deref().unwrap_or(path);
        let Root { window, extensions, .. } = self;
        let pane = window.tabs.focused_pane();
        let view = pane.index(path).map(|at| pane.tabs[at].id());
        match view.and_then(|view| window.tabs.tab_mut(view)) {
            Some(tab) => tab.transient &= !pinned,
            None => {
                // A text that the other pane shows shares its document, so that both tabs edit one text.
                let shared = window.tabs.documents.id(path).map(|id| {
                    let opening = preview::opening(window.tabs.kind(path), path);
                    let tab = Tab::new(path.to_string(), opening, TabContent::Text(id));
                    Tab { transient: !pinned, ..tab }
                });
                let tab = shared.unwrap_or_else(|| window.load(ctx, path, pinned));
                let fits = fit::fits(&tab);
                window.tabs.place(tab);
                window.tabs.forget();
                let only_tab = fits && window.folders.is_empty() && window.tabs.iter().count() == 1;
                window.shared.fitting = only_tab.then(|| path.to_string());
            }
        }
        window.tabs.show(path);
        extensions.tree.peek_at(path, &window.folders);
    }

    /// Opens the file that a link `target` in the document at `from` points to.
    ///
    /// A web address has already been opened by the document. A link in a rendered `view` opens a document or a notebook
    /// rendered too. A target that is not a file says so in a toast.
    fn open_link(
        &mut self,
        ctx: &egui::Context,
        (view, from): (Option<ViewId>, &str),
        target: &str,
    ) {
        if target.starts_with("data:") {
            return self.open_clip(ctx, from, target);
        }
        if ui::code::web(target) {
            return;
        }
        let (file, heading) = target.split_once('#').unwrap_or((target, ""));
        let mut shown = view;
        if !file.is_empty() {
            let path = paths::linked(from, file);
            if !path.is_file() {
                let why = format!("Could not open\n`{target}`, which is not a file");
                return self.window.shared.toasts.push(Err(why));
            }
            let path = FilePath::from(path);
            let tabs = &self.window.tabs;
            let rendered = |preview: &&Preview| {
                matches!(preview.command, Command::ShowDocument | Command::ShowNotebook)
            };
            let from_tab = view.and_then(|view| tabs.tab_by_id(view));
            let from_rendered = from_tab.and_then(|tab| tab.shows(tabs.doc_of(tab)));
            self.open(ctx, &path, false);
            let tabs = &mut self.window.tabs;
            shown = tabs.active();
            let preview = tabs.kind(&path).and_then(|kind| kind.filetype().preview);
            if from_rendered.as_ref().is_some_and(rendered)
                && let Some(preview) = preview.filter(rendered)
                && let Some(tab) = shown.and_then(|view| tabs.tab_mut(view))
            {
                tab.show_in(Some(preview));
            }
        }
        if !heading.is_empty() {
            self.window.seeking = shown.map(|view| (view, heading.to_string()));
            ctx.request_repaint();
        }
    }

    /// Brings `view` of `path` to the heading that a link named.
    ///
    /// The code puts its caret there, and a rendered view only scrolls.
    fn seek_heading(&mut self, view: ViewId, path: &str) {
        let Root { window, extensions, .. } = self;
        let Some((_, name)) = window.seeking.take_if(|(seeking, _)| *seeking == view) else {
            return;
        };
        let Some((tab, Some(doc))) = window.tabs.tab_doc_mut(view) else { return };
        let Some(headings) = doc.kind().and_then(|kind| kind.filetype().headings) else { return };
        let name = String::from_utf8(paths::unescaped(&name)).unwrap_or(name).to_lowercase();
        let found = headings(&String::from(doc.text())).into_iter().find(|(n, _)| *n == name);
        let Some((_, line)) = found else {
            let why = format!(
                "Could not find\n`#{name}`, which is not a heading of `{}`",
                paths::title(path)
            );
            return window.shared.toasts.push(Err(why));
        };
        match tab.shows(Some(doc)) {
            None => window.revealing.request(Some(view), (line, 0)..(line, 0), true),
            Some(preview) if preview.build.is_some() => {
                tab.views.scroll.target = Some(Spot::Line(line as f32).into());
            }
            Some(_) => {
                let at = doc.text().line_to_char(line);
                extensions.notebook.cells_views.entry(view).or_default().seeking = Some(at);
            }
        }
    }

    /// Writes the clip of the `data:` address `source` to the cache off the frame, and opens the written file.
    ///
    /// A click again while the clip is written waits on the same job.
    fn open_clip(&mut self, ctx: &egui::Context, from: &str, source: &str) {
        if self.clips.iter().any(|(_, written)| written == source) {
            return;
        }
        let (address, from) = (source.to_string(), from.to_string());
        let work = Work::start(ctx, None, move |job| {
            job.send(crate::media::clips::write(&address, &from));
            Ok(())
        });
        self.clips.push((work, source.to_string()));
    }

    /// Opens each clip that was written, or says why one could not be.
    fn open_clips(&mut self, ctx: &egui::Context) {
        let mut written = Vec::new();
        self.clips.retain_mut(|(work, _)| match work.take().pop() {
            Some(result) => (written.push(result), false).1,
            None => work.outcome().is_none(),
        });
        for result in written {
            match result {
                Ok(path) => self.open(ctx, &FilePath::from(path), true),
                Err(why) => {
                    self.window.shared.toasts.push(Err(format!("Could not play the clip\n{why}")))
                }
            }
        }
    }

    /// Opens the files restored from their backups once they are read, and backs up the dirty files.
    fn back_up(&mut self, ctx: &egui::Context) {
        match self.extensions.backups.restored() {
            Some(Err(why)) => {
                self.window.shared.toasts.push(Err(format!("Could not restore backups\n{why}")))
            }
            Some(Ok(restored)) => self.restore(restored),
            None => {}
        }
        let Root { window: Window { tabs, shared, .. }, extensions, .. } = self;
        for why in extensions.backups.pump(ctx, tabs.docs()) {
            shared.toasts.push(Err(why));
        }
    }

    /// Opens each file of `restored` in its own tab with the backed-up text.
    ///
    /// A backup is not opened again where a tab already shows its text, either at its path or, for an untitled file,
    /// in any untitled tab.
    fn restore(&mut self, restored: Vec<RestoredFile>) {
        let Root { window, extensions, .. } = self;
        let mut changed = Vec::new();
        for (mut path, doc, moved) in restored {
            let mut doc = match doc {
                Ok(doc) => doc,
                Err(why) => {
                    let label = window.label(&path);
                    window.shared.toasts.push(Err(format!("Could not restore\n`{label}`: {why}")));
                    continue;
                }
            };
            let (untitled, from, tabs) =
                (paths::untitled(&path).is_some(), path.clone(), &window.tabs);
            let same_file =
                |t: &Tab| t.path == path || (untitled && paths::untitled(&t.path).is_some());
            if tabs
                .iter()
                .any(|t| same_file(t) && tabs.doc_of(t).is_some_and(|d| d.text() == doc.text()))
            {
                extensions.backups.discard(&path);
                continue;
            }
            // An untitled tab opened before the backups were read keeps its title, and the restored one takes the next.
            if untitled && tabs.contains(&path) {
                path = window.next_untitled();
                doc.rename(&path);
            }
            extensions.backups.keep(&from, &path);
            let view = preview::opening(doc.kind(), &path);
            let tab = Tab::new(path.clone(), view, window.tabs.add_doc(doc));
            window.tabs.put(tab);
            window.tabs.forget();
            if moved {
                changed.push(format!("`{}`", window.label(&path)));
            }
            window.tabs.show(&path);
        }
        if !changed.is_empty() {
            let changed = format!("Changed on disk since its backup\n{}", changed.join(", "));
            window.shared.toasts.push(Ok(changed));
        }
    }

    /// Runs the command of each shortcut pressed.
    ///
    /// A row's command runs only while the tree has the keys, so that ⌘⌫ is the text's elsewhere. Escape there clears
    /// the selection, forgets what Cut took and gives the keys back to the tab shown. The arrows move the selection there as follows:
    ///
    ///   - Up and Down select the row above or below;
    ///   - Shift with Up or Down extends the selection a row;
    ///   - Left closes the folder selected, or selects the folder that contains the row;
    ///   - Right opens the folder selected, or selects its first row.
    ///
    /// ⌘A, which the Edit menu's Select All presses too, selects every row shown.
    ///
    /// ⌘Z and ⇧⌘Z undo and redo the workspace's newest action where [`Root::undo_goes_to_workspace`] says that they go to it.
    ///
    /// Space shows the file selected in the transient tab and keeps the keys in the tree. Enter opens it pinned and
    /// moves the focus to its text. Either key opens or closes a folder.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        // Every shortcut is a key's press, so a frame without one looks up none of them.
        let press = |e: &egui::Event| matches!(e, egui::Event::Key { pressed: true, .. });
        if ui::shortcut::listening(ctx) || !ctx.input(|i| i.events.iter().any(press)) {
            return;
        }
        // Escape closes the card that Describe Symbol or a step to a problem opened before anything else hears it.
        if self.describing() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.extensions.servers.let_go();
            self.problem = None;
        }
        let target = self.undo_target(ctx);
        if matches!(target, UndoTarget::Workspace | UndoTarget::Text) {
            let undo = primary(Modifiers::NONE, Key::Z);
            let redo = primary(Modifiers::SHIFT, Key::Z);
            for (key, redo) in [(redo, true), (undo, false)] {
                if !ctx.input_mut(|i| ui::shortcut::consume(i, &key)) {
                    continue;
                }
                // A tab that renders its text takes back the text's edits, as its code would.
                let rendered = self.window.tabs.active().filter(|_| target == UndoTarget::Text);
                let tab = rendered.and_then(|view| self.window.tabs.tab_by_id(view));
                let state = tab.and_then(|tab| tab.views.preview.state.as_ref());
                let saves = state.is_some_and(|state| state.saves());
                match rendered.and_then(|view| self.window.tabs.text_mut(view)) {
                    Some(mut text) => {
                        text.undo(redo);
                        if saves {
                            text.doc.ask_save();
                        }
                        ctx.request_repaint();
                    }
                    None => self.step_workspace(|history, undo| history.undo(undo, redo)),
                }
            }
        }
        // A path of the tree's selection, where the tree has the keys, which its rows' commands act on.
        let selection = if self.focused(ctx) == Focused::Tree { self.selection(ctx) } else { None };
        let tree = selection.and_then(|s| s.paths()?.first().map(|path| path.to_string()));
        // The keys of an image and of the tree come before the window's, since one key may run a command of each.
        let (wide, narrow): (Vec<Command>, Vec<Command>) =
            Command::ALL.iter().partition(|command| command.area() == Area::Window);
        // A terminal takes every key but a chord with ⌘. Off macOS, where ⌃ is the command key, the editor keeps only the
        // chords of ⌃⇧, as other terminals do.
        let terminal = self.extensions.terminals.has_keys(&self.window, ctx);
        // It leaves the keys of Next Tab and Previous Tab to the window, as Terminal does with ⌃Tab.
        let editor_keeps = |command: Command, key: &KeyboardShortcut| {
            matches!(command, Command::NextTab | Command::PreviousTab)
                || key.modifiers.command && (cfg!(target_os = "macos") || key.modifiers.shift)
        };
        for command in narrow.into_iter().chain(wide) {
            let keys = command.keys();
            let keys: Vec<KeyboardShortcut> = (keys.iter())
                .filter(|key| !terminal || editor_keeps(command, key))
                .copied()
                .collect();
            let on = match (command.area(), &tree) {
                (Area::Tree, Some(selected)) => On::Row(selected),
                (Area::Tree, None) => continue,
                (Area::Window | Area::Image, _) => On::Shown,
            };
            // A command that does not apply leaves its keys to another, as its hidden item in the bar does. So without an
            // image shown, egui zooms the whole window by the keys of zoom.
            if !self.offers(command, on) {
                continue;
            }
            if ctx.input_mut(|i| keys.iter().any(|key| ui::shortcut::consume(i, key))) {
                self.run_command(ctx, command, on);
            }
        }
        // ⌘A selects all of whatever has the keys, where a widget does not select itself, as a text does.
        let page = matches!(self.focused(ctx), Focused::Tree | Focused::Page);
        if page
            && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A))
            && let Some(mut selection) = self.selection(ctx)
        {
            selection.select_all();
        }
        if tree.is_none() {
            return;
        }
        let pressed = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let (explorer, mut files) = self.files();
        for (key, down) in [(Key::ArrowUp, false), (Key::ArrowDown, true)] {
            if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, key)) {
                explorer.extend(files.rows(), down);
            }
            if pressed(key) {
                explorer.step(files.rows(), down);
            }
        }
        if pressed(Key::ArrowLeft) {
            explorer.step_out(&mut files);
        }
        if pressed(Key::ArrowRight) {
            explorer.step_in(&mut files);
        }
        for (key, pinned) in [(Key::Space, false), (Key::Enter, true)] {
            let (explorer, mut files) = self.files();
            if pressed(key)
                && let Some(path) = explorer.show_selected(&mut files)
            {
                self.open(ctx, &path, pinned);
                self.window.focus.move_to(self.window.tabs.active().filter(|_| pinned));
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.files().clear();
            self.extensions.explorer.uncut();
            self.window.focus.move_to(self.window.tabs.active());
        }
    }

    /// Determines which part of the window has keyboard focus on this frame.
    pub(crate) fn focused(&self, ctx: &egui::Context) -> Focused {
        let Extensions { palette, explorer, .. } = &self.extensions;
        Focused::find(ctx, palette.open, !explorer.selection.is_empty())
    }

    /// Records whether the tree or the sidebar's filter has the keys.
    fn track_sidebar_focus(&mut self, ctx: &egui::Context) {
        let focused = self.focused(ctx);
        let Extensions { explorer, tree, .. } = &self.extensions;
        let widget = ctx.memory(|m| m.focused());
        let filter_focused = widget.is_some() && widget == tree.filter_id;
        let tree_has_selection = !explorer.selection.is_empty();
        self.window.focus.track_sidebar(focused, tree_has_selection, filter_focused);
    }

    /// Borrows the selection from the part of the window that has the keys.
    ///
    /// The page and a widget both give the selection of the view of the tab shown.
    pub(crate) fn selection(&mut self, ctx: &egui::Context) -> Option<Box<dyn Selection + '_>> {
        let active = self.window.tabs.active();
        match self.focused(ctx) {
            Focused::Tree => Some(Box::new(self.files())),
            Focused::Page | Focused::Widget => self.window.tabs.selection(active?),
            Focused::Modal | Focused::Menu | Focused::Palette => None,
        }
    }

    /// Whether the bar shows `command` for `on`, though perhaps disabled.
    pub(crate) fn offers(&self, command: Command, on: On) -> bool {
        if self.window.waiting && WAIT_BLOCKED.contains(&command) {
            return false;
        }
        if command.spec().applies.is_some_and(|applies| !applies(self)) {
            return false;
        }
        match command.spec().run {
            Run::View(Some(f), ..) => {
                self.window.subject(on).0.is_some_and(|v| f(self, command, v))
            }
            _ => true,
        }
    }

    /// Whether `command` can run on `on`.
    pub(crate) fn runs(&self, command: Command, on: On) -> bool {
        let window = &self.window;
        if window.waiting && WAIT_BLOCKED.contains(&command) {
            return false;
        }
        match command.spec().run {
            Run::Window(runs, _) => runs(self),
            Run::Row(_) => true,
            Run::View(_, runs, _) => window.subject(on).0.is_some_and(|view| {
                window.view_runs(command, view).unwrap_or_else(|| runs(self, command, view))
            }),
            Run::Path(runs, _) => runs(self, command, window.subject(on).1),
        }
    }

    /// Runs `command` on `on` where it can.
    ///
    /// A save that encodes an image again asks first, unless the person said not to.
    pub(crate) fn run_command(&mut self, ctx: &egui::Context, command: Command, on: On) {
        if !self.runs(command, on) {
            return;
        }
        if command == Command::Save && self.confirm_reencode(on) {
            return;
        }
        self.dispatch(ctx, command, on);
    }

    /// Whether the save of the file of `on` waits on a question first.
    ///
    /// A save that encodes the file again with a loss queues the question.
    fn confirm_reencode(&mut self, on: On) -> bool {
        let Some(view) = self.window.subject(on).0 else { return false };
        let Window { tabs, modal, .. } = &mut self.window;
        let doc = tabs.tab_by_id(view).and_then(|tab| tabs.doc_of(tab));
        let tab = tabs.tab_by_id(view);
        let reencodes = tab.and_then(|t| t.active_view(doc)).is_some_and(|v| v.reencodes());
        if !reencodes || crate::system::preferences::published().suppress.save_lossy {
            return false;
        }
        let name = paths::name(tabs.path(view).map_or("", FilePath::as_str));
        let title = format!("Save {name}?");
        let detail = "Saving lowers the photo’s quality a little.";
        let choices = Choices::WithCheck("Save".into(), "Don’t ask again".into());
        modal.confirm(Confirmation::new(Reencode(view), title, detail, choices));
        true
    }

    /// Saves the file of `view` once the person agrees that the save encodes it again.
    fn take_reencode_reply(&mut self, ctx: &egui::Context) {
        let Some((Reencode(view), reply)) = self.window.modal.take() else { return };
        if reply.choice != Choice::Action {
            return;
        }
        if reply.checked {
            self.window
                .shared
                .settings
                .store
                .change(crate::system::preferences::Preference::SuppressSaveLossy);
        }
        if self.runs(Command::Save, On::View(view)) {
            self.dispatch(ctx, Command::Save, On::View(view));
        }
    }

    /// Runs `command` on `on` without asking first.
    fn dispatch(&mut self, ctx: &egui::Context, command: Command, on: On) {
        let (view, path) = self.window.subject(on);
        let path = path.to_owned();
        match command.spec().run {
            Run::Window(_, run) => run(self, ctx),
            Run::Path(_, run) => run(self, ctx, command, &path),
            Run::Row(run) => run(self, ctx, matches!(on, On::Row(_)).then_some(path.as_str())),
            Run::View(_, _, run) => {
                let Some(view) = view else { return };
                let Window { tabs, shared, .. } = &mut self.window;
                let Some((tab, doc)) = tabs.tab_doc_mut(view) else { return };
                match tab.active_view_mut(doc.as_deref()).filter(|v| v.runs(command).is_some()) {
                    Some(shown) => shown.run(ctx, command, &path, shared),
                    None => run(self, ctx, command, view),
                }
            }
        }
    }

    /// Saves the file of `view`, or asks where to save it where the file is untitled.
    fn save_or_pick(&mut self, ctx: &egui::Context, view: ViewId) {
        let Window { tabs, folders, .. } = &mut self.window;
        let on = &tabs.path(view).cloned().unwrap_or_default();
        if paths::untitled(on).is_none() {
            return tabs.save(ctx, on);
        }
        if folders.is_empty() {
            return self.ask_save(ctx, view);
        }
        // The folder may have gone since the buffer was opened, when the save starts in the first folder.
        let folder = tabs.tab_by_id(view).map(|t| t.folder.clone());
        let folder = folder.filter(|f| std::path::Path::new(f).is_dir());
        let first = || folders.first().map(|f| FilePath::from(f).to_string());
        let folder = folder.or_else(first).unwrap_or_default();
        let name = tabs.doc(on).map(suggested_name).unwrap_or_default();
        self.extensions.explorer.picker = Some(explorer::Picker::save(view, &folder, name));
    }

    /// Runs `step` on the workspace's history and follows the paths that it moved.
    ///
    /// The history is taken out of the window while `step` runs, since `step` borrows the rest of the window.
    fn step_workspace(
        &mut self,
        step: impl FnOnce(&mut WorkspaceHistory, &mut Window) -> Option<PathMoves>,
    ) {
        let mut history = std::mem::take(&mut self.window.workspace);
        let moved = step(&mut history, &mut self.window);
        self.window.workspace = history;
        let Some(moved) = moved else { return };
        let (explorer, mut files) = self.files();
        moved.iter().for_each(|(from, to)| explorer.relocate(&mut files, from, to.as_deref()));
        if moved.is_empty() {
            files.refresh();
        }
    }

    pub(crate) fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.window.tabs.remember_active();
        self.track_sidebar_focus(&ctx);
        self.quit(ui);
        self.bar(&ctx);
        self.handle_clipboard_events(&ctx);
        self.sent(&ctx);
        self.picked(&ctx);
        self.shortcuts(&ctx);
        let Root { window, extensions, .. } = self;
        extensions.tree.rescan(window);
        _ = extensions.tree.relist(&ctx, &window.folders, &mut window.shared);
        window.settle(ui);
        self.step_workspace(|history, window| history.poll(window));
        if let Some((folders::CloseFolder, reply)) = self.window.modal.take() {
            let paths = reply.subjects.into_iter().filter_map(SubjectKey::into_path);
            paths.for_each(|path| self.close_folder(&ctx, &path));
        }
        let (explorer, mut files) = self.files();
        explorer.finish_ops(&mut files);
        explorer.follow_folders(&mut files);
        let reconciled = self.reconcile(&ctx);
        #[cfg(target_os = "macos")]
        title_bar(ui);
        // The status line draws its own hairline in the margin's extra point, so that a server's progress covers it.
        let mut status = egui::Frame::side_top_panel(ui.style());
        status.inner_margin.top += 1;
        // The outline of a macOS window that is not fullscreen covers the window's bottom point.
        if ui::band::lights(ui) {
            status.inner_margin.bottom += 1;
        }
        let tint = self.tint();
        if let Some(hue) = tint {
            status.fill = ui::theme(ui).tinted(hue, ui::Share::Half).bg;
        }
        egui::Panel::bottom(self.window.id.of("status"))
            .resizable(false)
            .exact_size(STATUS)
            .show_separator_line(false)
            .frame(status)
            .show(ui, |ui| {
                if let Some(hue) = tint {
                    ui::tint(ui, hue, ui::Share::Half);
                }
                self.status(ui);
            });
        let Root { window, extensions, .. } = self;
        reload::take_back_settled(&mut window.shared, &window.tabs);
        // A webview covers whatever egui draws over it, so the toasts float in a window of their own above a page.
        let pressed = match crate::views::web::any_visible(&ctx) {
            true => window.shared.toasts.show_above(ui, STATUS),
            false => window.shared.toasts.show(ui, STATUS),
        };
        if let Some(ui::ToastKey::Run(command)) = &pressed {
            extensions.servers.install_command(ui.ctx(), &mut window.shared, command);
        }
        if pressed == Some(ui::ToastKey::Action(RESTART.to_string())) {
            self.restart_requested = true;
        }
        let disk_pick = match &pressed {
            Some(ui::ToastKey::Action(id)) => reload::disk_pick(id),
            _ => None,
        };
        match &disk_pick {
            Some(reload::DiskPick::Keep(path)) => {
                if let Some(doc) = window.tabs.doc_mut(path) {
                    doc.keep();
                }
            }
            Some(reload::DiskPick::Reload(path)) => ask_reload(window, path),
            None => {}
        }
        if let Some(ui::ToastKey::Action(id)) = pressed.as_ref().filter(|_| disk_pick.is_none()) {
            match settings_files::linked_problem(id) {
                // A table cannot show where a problem is, so the file opens as code.
                Some(place) => {
                    self.reveal(place, true);
                    if let Some(view) = self.window.tabs.active() {
                        self.window.show_view(Command::ShowCode, view);
                    }
                }
                None => self.window.shared.trusted(id),
            }
        }
        let margin =
            egui::Margin { top: 0, bottom: 0, ..egui::Margin::same(ui::theme(ui).gap as i8) };
        // A window of no folder has no tree, until Open File/Folder… gives it one.
        let tree = !self.window.folders.is_empty() && !self.sidebar_hidden;
        self.sidebar_edge = tree.then(|| {
            egui::Panel::left(self.window.id.of("sidebar"))
                .resizable(true)
                .default_size(240.0)
                .size_range(160.0..=480.0)
                .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(margin))
                .show(ui, |ui| {
                    ui.take_available_space();
                    self.sidebar(ui);
                })
                .response
                .rect
                .right()
        });
        // The panel's separator is drawn after the tree, so the head's own rule goes over it here.
        if let (Some(edge), Some((head, hue))) =
            (self.sidebar_edge, self.extensions.tree.tinted_head)
        {
            let rule = egui::Stroke::new(1.0, ui::theme(ui).head_rule(hue));
            ui.painter().vline(edge - 0.5, head.top()..=head.bottom(), rule);
        }
        let page = egui::Frame::central_panel(ui.style()).inner_margin(egui::Margin::ZERO);
        egui::CentralPanel::default().frame(page).show(ui, |ui| self.page(ui));
        self.draw_popouts(&ctx);
        let (explorer, mut files) = self.files();
        // A folder dropped outside the tree joins the workspace, as Open File/Folder… adds it.
        for path in explorer.arrive(&mut files) {
            match path.is_dir() {
                true => self.add_folder(&ctx, &path),
                false => self.open(&ctx, &explorer::local(&path), true),
            }
        }
        explorer::leave(&ctx);
        self.drag_tab_out(&ctx);
        crate::system::desktop::update_overhang(&ctx);
        self.palette(ui);
        let (explorer, mut files) = self.files();
        let opened = explorer.picker(ui, &mut files);
        self.apply(None, opened);
        let Root { window, extensions, .. } = self;
        extensions.servers.rename_form(ui, window);
        let shell =
            extensions.tool_form.show(ui, &mut window.shared.settings, self.home.as_deref());
        // The terminal shown restarts in a new shell, which asks first while a command runs.
        let active = window.tabs.active_path().map_or("", FilePath::as_str);
        let running = extensions.terminals.shell_of(active);
        let restarts =
            running.is_some_and(|running| shell.as_deref().is_some_and(|shell| shell != running));
        window.modal.show(ui);
        if restarts {
            self.apply(self.window.tabs.active(), [Effect::Command(Command::RestartTerminal)]);
        }
        self.take_unsaved_reply(&ctx);
        self.take_reencode_reply(&ctx);
        self.enable(&ctx);
        // A document that opened, closed or moved while the frame was drawn is reconciled on the next.
        if self.window.tabs.revision() != reconciled {
            ctx.request_repaint();
        }
    }

    /// Brings each extension's state up to date with the window.
    ///
    /// The reads of the last walk go into the tabs first, which lets go of the tabs that they replaced. Then each
    /// extension lets go of what it keeps of a closed document, and later takes what its work off the frame sent.
    fn reconcile(&mut self, ctx: &egui::Context) -> Revision {
        let Root { window, extensions, .. } = self;
        for (from, to) in &window.moves {
            let Some(to) = to else { continue };
            extensions.recents.follow(from, to);
            extensions.backups.follow(from, to);
            extensions.servers.stop_under(from);
            window.shared.settings.follow(from, to);
        }
        // Another window may have changed the saved state while this one was away.
        let back = ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true)));
        let settings = &mut window.shared.settings;
        if back {
            settings.store.refresh();
        }
        settings.poll();
        // The scopes are listed only where the files or their projects changed, and else are those that a server waits on.
        let mut files = std::mem::take(&mut extensions.servers.waiting);
        let touched = std::mem::take(&mut *work::lock(&extensions.projects.1));
        if settings.lists_files(window.tabs.revision()) || back || !touched.is_empty() {
            let scope = |doc: &Doc| (Scope::from_doc(&window.folders, doc), doc.path().clone());
            files.extend(window.tabs.docs().map(scope));
        }
        let limit = window.shared.limits.background;
        settings.detect_tools(ctx, files.into_iter(), (back, limit), &touched);
        if let Some(folders) = settings.watched() {
            *work::lock(&extensions.projects.0) = folders;
        }
        settings.read_drafts(window.tabs.docs());
        window.publish_settings();
        if window.shared.settings.gets_stuck(ctx, window.shared.limits.background) {
            let why = "Your preferences are taking too long to read.\nUsing the defaults for now.";
            window.shared.toasts.push(Err(why.into()));
        }
        extensions.recents.record(ctx, window, back);
        // The files unfold the sections that they are in, so they open before the saved layout is restored.
        if let Some((opened, folders)) = extensions.recents.take_tabs(window) {
            self.restore_tabs(ctx, opened, folders);
        }
        let Root { window, extensions, .. } = self;
        extensions.recents.sync_layout(window, &mut extensions.tree.layout);
        crate::document::reload::reload(&mut window.tabs, &window.folders, &mut window.shared);
        window.tabs.forget();
        extensions.each_mut().into_iter().for_each(|extension| extension.reconcile(window));
        window.moves.clear();
        window.disk_changes.clear();
        crate::features::recents::record_open(window, extensions, back);
        let reconciled = window.tabs.revision();
        font::forget_closed(ctx);
        // Each server is told what changed and asked for the tokens owed, and what the servers said is carried out.
        let Root { window, extensions: Extensions { servers, .. }, .. } = self;
        let (docs, settings) =
            (window.tabs.docs_by_id_mut(), (window.shared.limits, &window.shared.settings));
        servers.sync(ctx, docs, &window.folders, settings, &mut window.diagnostics);
        servers.tell_written(window);
        servers.send_completion(window);
        servers.ask_hints(ctx, window);
        servers.finish_installs(window);
        // A missing program may have been installed while the window was away.
        let back = ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true)));
        for (id, event) in servers.events(back) {
            let effect = self.extensions.servers.handle(&mut self.window, id, event);
            self.window.tabs.forget();
            self.apply(None, effect);
        }
        self.trim_images(ctx);
        let Root { window, extensions, .. } = self;
        extensions.servers.formats(window);
        extensions.servers.renames(window);
        window.workspace.applies((&mut window.tabs, &window.folders), &mut window.shared.toasts);
        // Each text whose save waits on nothing else is written, with the outputs of a notebook that a codec writes.
        for (_, mut doc) in window.tabs.texts_by_id_mut().filter(|(_, doc)| doc.save_due()) {
            let root = folders::run_folder(&window.folders, doc.path(), doc.project());
            let encode = extensions.notebook.encoder(&root, &doc);
            doc.write(ctx, &root, encode);
        }
        let tree = &extensions.tree;
        extensions.search.poll(window, (&tree.filter, &tree.paths, &tree.ignored));
        self.back_up(ctx);
        self.open_clips(ctx);
        let Root { window, extensions, .. } = self;
        for path in window.diagnostics.take_changed() {
            window.place_diagnostics(&path);
        }
        extensions.explorer.foreign(ctx);
        self.retitle(ctx);
        reconciled
    }

    /// Defers the close while a file is dirty and asks which files to save.
    ///
    /// Once the saves that the reply requests end, the window closes. It stays open where one of them fails or its
    /// path is not given.
    fn quit(&mut self, ui: &mut Ui) {
        let tabs = &self.window.tabs;
        let ctx = ui.ctx().clone();
        if let Some(windows) = self.quit_all_question.take() {
            let title = format!("Quit with unsaved changes in {windows} windows?");
            let detail =
                "Review Changes asks in each window. Discard Changes quits and loses the changes.";
            let choices = Choices::Choose("Review Changes…".into(), "Discard Changes".into());
            self.window.modal.confirm(Confirmation::new(Unsaved::QuitAll, title, detail, choices));
            raise(&ctx, ctx.viewport_id());
        }
        if let Some(running) = self.restart_question.take() {
            let detail = "Restarting stops the commands.";
            let choices = Choices::Confirm("Terminate".into());
            let title = stop_title(&running);
            self.window.modal.confirm(Confirmation::new(StopForRestart, title, detail, choices));
            raise(&ctx, ctx.viewport_id());
        }
        if let Some((StopForRestart, reply)) = self.window.modal.take::<StopForRestart>() {
            self.restart_confirmed = reply.choice == Choice::Action;
        }
        let close_requested = ctx.input(|i| i.viewport().close_requested());
        self.close_seen |= close_requested;
        match self.window.modal.take::<StopAll>() {
            Some((StopAll, reply)) if reply.choice == Choice::Action => {
                (self.stops_commands, self.ends_commands) = (true, true);
            }
            // A cancel keeps the window open, even after its unsaved changes were answered, and so stops a Quit.
            Some(_) => self.quitting = false,
            None => {}
        }
        // Once its unsaved changes are answered, a window asks once before it stops the commands of its terminals.
        // A restart asks nothing, since the new build goes on reading each shell.
        let running = self.extensions.terminals.commands_running();
        let asks_stop = !self.restarting && !self.stops_commands && !running.is_empty();
        let unsaved = !self.quitting && tabs.any_dirty();
        if close_requested && !unsaved && asks_stop {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            raise(&ctx, ctx.viewport_id());
            let title = stop_title(&running);
            let detail = "Closing the window stops the commands.";
            let choices = Choices::Confirm("Terminate".into());
            self.window.modal.confirm(Confirmation::new(StopAll, title, detail, choices));
        }
        // Text typed while the commands end asks to be saved, as it does before any close.
        self.ends_commands &= !unsaved;
        self.closes = close_requested && !unsaved && !asks_stop;
        if !self.restarting && (self.closes || self.ends_commands) {
            let limits = self.window.shared.limits;
            if self.extensions.terminals.end_commands(&limits) {
                if close_requested {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
                (self.ends_commands, self.closes) = (true, false);
                paint_hidden(&ctx, ctx.viewport_id());
            } else if !close_requested {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        let tabs = &self.window.tabs;
        if close_requested && unsaved {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // A Quit closes windows behind the one in front, and each one that asks comes to the front to ask.
            raise(&ctx, ctx.viewport_id());
            // A text asks once, however many tabs show it.
            let mut subjects: Vec<Subject> = Vec::new();
            for tab in tabs.iter().filter(|t| tabs.tab_dirty(t)) {
                let key = tab.doc_id().map_or(SubjectKey::View(tab.id()), SubjectKey::Doc);
                if !subjects.iter().any(|s| s.key == key) {
                    subjects.push(self.window.tab_subject(tab, key));
                }
            }
            let detail = "Don't Save closes the window and loses the changes";
            let choices = Choices::Choose("Save".into(), "Don't Save".into());
            // The prompt words its title from the files.
            let confirmation = Confirmation::new(Unsaved::Quit, "", detail, choices.clone())
                .with_list(detail, choices);
            self.window.modal.confirm(confirmation.about(subjects));
        }
        let Window { tabs, modal, .. } = &mut self.window;
        let emptied = modal.retain(|key| match *key {
            SubjectKey::View(view) => tabs.dirty(view),
            SubjectKey::Doc(doc) => tabs.docs_by_id().any(|(id, d)| id == doc && d.dirty()),
            SubjectKey::Path(_) => false,
        });
        if emptied.contains(&Unsaved::Quit) {
            self.close_window(&ctx);
        }
        self.save_waiting(&ctx);
    }

    /// Whether the window still asks about unsaved files or running commands before the close, or saves files first.
    pub(crate) fn closing(&self) -> bool {
        self.quit_saves.is_some()
            || self.ends_commands
            || self.window.modal.asks(&Unsaved::Quit)
            || self.window.modal.asks(&StopAll)
            || self.window.modal.has_reply::<StopAll>()
    }

    /// Starts the saves that the window waits on and closes what they saved.
    ///
    /// A tab whose save fails or is cancelled stays open, and so does the window.
    fn save_waiting(&mut self, ctx: &egui::Context) {
        for quit in [true, false] {
            let slot = if quit { &mut self.quit_saves } else { &mut self.close_saves };
            let Some(mut saves) = slot.take() else { continue };
            let (saved, dirty): (Vec<ViewId>, Vec<ViewId>) = std::mem::take(&mut saves.views)
                .into_iter()
                .partition(|&v| !self.window.tabs.dirty(v));
            saves.views = dirty;
            match quit {
                true if saves.views.is_empty() => self.close_window(ctx),
                true => {}
                false => saved.into_iter().for_each(|view| self.window.close_tab(view)),
            }
            if !saves.views.is_empty() && self.save_in_turn(ctx, &mut saves) {
                *(if quit { &mut self.quit_saves } else { &mut self.close_saves }) = Some(saves);
            }
        }
    }

    /// Starts the saves of `saves` that have not started.
    ///
    /// The files with a path save at once, and then each untitled one asks for its path in turn. Two tabs of one image
    /// file save in turn, and the second writes its changes over the file that the first saved.
    fn save_in_turn(&mut self, ctx: &egui::Context, saves: &mut Saves) -> bool {
        let window = &self.window;
        let tabs = saves.views.iter().filter_map(|&view| window.tabs.tab_by_id(view));
        let tabs: Vec<(ViewId, FilePath)> = tabs.map(|tab| (tab.id(), tab.path.clone())).collect();
        let pending: Vec<&(ViewId, FilePath)> =
            tabs.iter().filter(|(view, _)| !saves.started.contains(view)).collect();
        let mut writing: HashSet<&str> = tabs
            .iter()
            .filter(|&&(view, _)| window.writing(view))
            .map(|(_, p)| p.as_str())
            .collect();
        // The person chose to save these files, so a save that encodes a photo again does not ask a second time.
        for (view, path) in pending.iter().filter(|(_, p)| paths::untitled(p).is_none()) {
            if writing.insert(path) && self.runs(Command::Save, On::View(*view)) {
                self.dispatch(ctx, Command::Save, On::View(*view));
                saves.started.insert(*view);
            }
        }
        let writing = tabs.iter().any(|&(view, _)| self.window.writing(view));
        if self.extensions.explorer.picker.is_some() || writing {
            return true;
        }
        let untitled = pending.into_iter().find(|(_, p)| paths::untitled(p).is_some());
        untitled.inspect(|(view, _)| {
            self.run_command(ctx, Command::Save, On::View(*view));
            saves.started.insert(*view);
        });
        untitled.is_some()
    }

    /// Closes the window without asking again.
    pub(crate) fn close_window(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Acts on the reply to the window's own prompt about unsaved changes.
    fn take_unsaved_reply(&mut self, ctx: &egui::Context) {
        let Window { tabs, modal, .. } = &mut self.window;
        let Some((prompt, reply)) = modal.take::<Unsaved>() else { return };
        let Reply { choice, subjects, unchecked, asks_to_save, .. } = reply;
        let views = |keys: Vec<SubjectKey>| -> Vec<ViewId> {
            let view = |key| match key {
                SubjectKey::View(view) => Some(view),
                SubjectKey::Doc(doc) => tabs.iter().find(|t| t.doc_id() == Some(doc)).map(Tab::id),
                SubjectKey::Path(_) => None,
            };
            keys.into_iter().filter_map(view).collect()
        };
        let (subjects, unchecked) = (views(subjects), views(unchecked));
        let window = &mut self.window;
        match prompt {
            // A list of tabs to discard saves the checked ones and closes them once saved, and closes the rest at once.
            Unsaved::Discard if asks_to_save && choice == Choice::Action => {
                unchecked.into_iter().for_each(|view| window.close_tab(view));
                self.close_saves.get_or_insert_default().views.extend(subjects);
                self.save_waiting(ctx);
            }
            Unsaved::Discard => {
                subjects.into_iter().chain(unchecked).for_each(|v| window.close_tab(v))
            }
            Unsaved::Reload => {
                for view in subjects {
                    if let Some(mut doc) = window.tabs.text_mut(view) {
                        doc.reload_disk();
                    }
                }
            }
            Unsaved::QuitAll => self.quit_all_answer = Some(choice),
            Unsaved::Quit if choice == Choice::Other => self.close_window(ctx),
            Unsaved::Quit => {
                self.quit_saves = Some(Saves { views: subjects, started: HashSet::new() });
                self.save_waiting(ctx);
            }
        }
    }

    /// Draws the file tree, and carries out what its rows asked.
    fn sidebar(&mut self, ui: &mut Ui) {
        let Root { window, extensions, home, .. } = self;
        let sections = window.sections();
        let search = extensions.search.tree_search(&window.tabs);
        let tabs = extensions.tab_rows(window, home.as_deref(), &extensions.tree.filter);
        let tint = match extensions.palette.tint_preview() {
            Some(pick) => extensions.recents.tint_with(window, pick),
            None => extensions.recents.tint(window),
        };
        let explorer = &mut extensions.explorer;
        let mut ctx = sidebar::SidebarCtx {
            explorer,
            window,
            tint,
            search,
            git: &mut extensions.git,
            tabs: &tabs,
            acted: None,
            renamed: None,
        };
        let effects = extensions.tree.sidebar(ui, &mut ctx);
        let (picked, renamed) = (ctx.acted, ctx.renamed);
        self.apply(None, effects);
        if let Some((view, name)) = renamed {
            let path = self.window.tabs.path(view).cloned().unwrap_or_default();
            self.extensions.terminals.rename(&path, &name);
        }
        if let Some(picked) = picked {
            self.act_on_tab(ui.ctx(), picked);
        }
        // The band shows its toggle from the next frame on, once the tree that hid itself is not drawn.
        if self.sidebar_hidden {
            ui.ctx().request_repaint();
        }
        // A row's menu may have added or removed a folder, whose tree is then laid out again on the next frame.
        if self.window.sections() != sections {
            self.extensions.tree.roots = None;
        }
    }

    /// Picks the hue that tints the head of the sidebar and the status line.
    ///
    /// The picker of colors previews its selection here.
    fn tint(&mut self) -> Option<ui::Hue> {
        let Root { window, extensions, .. } = self;
        match extensions.palette.tint_preview() {
            Some(pick) => extensions.recents.tint_with(window, pick),
            None => extensions.recents.tint(window),
        }
    }

    /// The explorer, and what its keys and operations on files borrow of the rest of the window.
    pub(crate) fn files(&mut self) -> (&mut Explorer, ExplorerCtx<'_>) {
        let Root { window, extensions, .. } = self;
        let found = extensions.search.tree_search(&window.tabs).map(|(rows, _)| rows);
        let files = ExplorerCtx { window, tree: &mut extensions.tree, found };
        (&mut extensions.explorer, files)
    }

    /// Draws the panes side by side, and gives the keys to a pane that a press lands in.
    fn page(&mut self, ui: &mut Ui) {
        if self.window.tabs.follow() {
            self.window.tabs.forget();
        }
        // The palette takes the keys as it opens, so a view that was to take them once it loads lets them go.
        if self.extensions.palette.open {
            self.window.focus.forget();
        }
        let area = ui.max_rect();
        if self.window.tabs.panes().len() == 1 {
            self.handoffs.panes = vec![area];
            self.extensions.linked.lead(ui, &self.window, &[area]);
            self.pane_page(ui, true);
            // A tab dropped on the right half of the page opens a pane there.
            let dropped = ui::band::tab_drop(ui, area.with_min_x(area.center().x));
            return self.drop_tab(dropped, 1);
        }
        let x = (area.left() + area.width() * self.split.unwrap_or(0.5)).round();
        let halves = [area.with_max_x(x), area.with_min_x(x + 1.0)];
        self.handoffs.panes = halves.to_vec();
        // The pane that leads the linked scrolls draws first, so that the other follows it in the same frame.
        let first = self.extensions.linked.lead(ui, &self.window, &halves).unwrap_or(0);
        let pressed = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()));
        if let Some(at) = pressed.flatten().and_then(|p| halves.iter().position(|h| h.contains(p)))
        {
            self.window.tabs.focus(at);
        }
        let focused = self.window.tabs.focused();
        self.window.tabs.take_keys_pane();
        // Each pane is drawn as the focused one, so that its band and its commands act on it.
        for at in [first, 1 - first.min(1)] {
            let Some(&half) = halves.get(at).filter(|_| at < self.window.tabs.panes().len()) else {
                continue;
            };
            self.window.tabs.draw_as(at);
            let builder = egui::UiBuilder::new().id_salt(("pane", at)).max_rect(half);
            let mut pane = ui.new_child(builder.layout(*ui.layout()));
            pane.set_clip_rect(half.intersect(ui.clip_rect()));
            self.pane_page(&mut pane, at == focused);
            if at == first {
                self.extensions.linked.send(&mut self.window);
            }
        }
        // A command of a pane, such as Split Right, may have handed the keys to the other pane.
        let keys_pane = self.window.tabs.take_keys_pane();
        self.window.tabs.draw_as(keys_pane.unwrap_or(focused));
        // The line is drawn last, so that a drag on it takes the pointer from the panes under it.
        if let Some(part) = ui::pane_line(ui, area, x) {
            self.split = Some(part);
        }
        // A tab dropped on the other pane moves there, after its tabs.
        for (at, half) in halves.into_iter().enumerate() {
            let dropped = ui::band::tab_drop(ui, half);
            self.drop_tab(dropped, at);
        }
    }

    /// Moves the tab `dropped` to the end of the pane at `to`.
    ///
    /// A tab dropped on its own pane stays, and so does the only tab of a window of one pane.
    fn drop_tab(&mut self, dropped: Option<(egui::Id, usize)>, to: usize) {
        let Some((band, k)) = dropped else { return };
        let Some(from) = self.bands.iter().position(|b| *b == Some(band)).filter(|&f| f != to)
        else {
            return;
        };
        let split = self.window.tabs.panes().len() > 1;
        let Some(pane) = self.window.tabs.panes().get(from).filter(|p| split || p.tabs.len() > 1)
        else {
            return;
        };
        let Some(view) = pane.tabs.get(k).map(Tab::id) else { return };
        let to = if to >= self.window.tabs.panes().len() {
            self.window.tabs.other_pane(from)
        } else {
            to
        };
        self.window.tabs.move_into(view, to, usize::MAX);
    }

    /// Draws the focused pane's band and the tab that it shows.
    fn pane_page(&mut self, ui: &mut Ui, keys: bool) {
        let mascot = self.tab_band(ui);
        self.tab_page(ui, keys);
        // The mascot's paws reach over the band's hairline into the page, so the mascot is drawn over the page.
        if let Some((middle, top)) = mascot {
            self.extensions.tree.skeleton.draw(ui, middle, top, false);
        }
    }

    /// Draws the tab that the focused pane shows.
    fn tab_page(&mut self, ui: &mut Ui, keys: bool) {
        let Some((view, path)) = self.window.tabs.active_tab().map(|t| (t.id(), t.path.clone()))
        else {
            let empty = self.window.folders.is_empty();
            let landing: &[Command] = if empty { &LANDING_EMPTY } else { &LANDING };
            let commands: Vec<Command> =
                landing.iter().copied().filter(|&c| self.offers(c, On::Shown)).collect();
            // The welcome page calls Open File/Folder… just Open….
            let line = |&command| match about(ui.ctx(), command) {
                (_, key) if command == Command::Open => ("Open…", key),
                line => line,
            };
            let lines: Vec<_> = commands.iter().map(line).collect();
            let keys = keys && self.focused(ui.ctx()) == crate::focus::Focused::Page;
            return self.welcome(ui, &lines, &commands, keys);
        };
        let focused = self.focused(ui.ctx());
        let undo_target = focused.undo_target(crate::focus::PageHistory::Image);
        // The page of the tab shown has the keys while every other part of the window leaves them, as an image's does.
        let page_keys = keys && focused == crate::focus::Focused::Page;
        // Every view of a file but its bytes, which draw a menu of their own, offers its tab's commands on a right click.
        // A terminal offers its own commands.
        let tab = self.window.tabs.tab_by_id(view);
        let file_menu = match tab.and_then(|t| t.content.view()) {
            Some(shown)
                if !crate::views::hex::is_hex(shown)
                    && !crate::views::hex::fields::is_fields(shown) =>
            {
                self.view_menu(ui.ctx(), view, &FILE_MENU)
            }
            _ => Vec::new(),
        };
        let terminal_menu = match tab.is_some_and(|t| crate::features::terminal::owns(&t.path)) {
            true => [&TERMINAL_ACTIONS[..], &TERMINAL_PLACES]
                .map(|menu| self.view_menu(ui.ctx(), view, menu))
                .to_vec(),
            false => Vec::new(),
        };
        let Root { window, extensions, .. } = self;
        // Only the text of the tab shown takes the focus that the tree hands over, so another tab drops it.
        if keys {
            window.focus.keep_for(Some(view));
        }
        // A Preview tab fades while the pane beside it shows a file that has no rendered view.
        if window.tabs.stale(view) {
            ui.multiply_opacity(0.4);
        }
        if let Some(mut text) = window.tabs.text_mut(view) {
            text.release();
        }
        let Some((tab, doc)) = window.tabs.tab_doc_mut(view) else { return };
        let views = &mut tab.views;
        let shown = match (&mut tab.content, tab.preview) {
            (TabContent::Unreadable(why), _) => {
                ui.centered_and_justified(|ui| ui::hint(ui, why));
                return;
            }
            (TabContent::View(file), _) => {
                let undo = undo_target == UndoTarget::Image;
                let (focus, shared) = (&mut window.focus, &mut window.shared);
                // The band is drawn above in the same ui, so the page's area starts below it.
                let area = ui.available_rect_before_wrap();
                let mut effects = file
                    .show(ui, FileCtx { path: &path, id: view, focus, undo, page_keys, shared });
                let pressed = view_menu(ui, (area, view), &file_menu, file.as_mut());
                effects.extend(pressed.map(Effect::Command));
                return self.apply(Some(view), effects);
            }
            (TabContent::Loading(_, since), _) if image::shows_image(&path) => {
                return image::opening(ui, *since, window.shared.limits.refresh);
            }
            (TabContent::Loading(..), _) => None,
            (TabContent::Page, _) if crate::features::terminal::owns(&path) => {
                let effects = extensions.terminals.page(ui, window, view, &terminal_menu);
                return self.apply(Some(view), effects);
            }
            (TabContent::Page, _) if table::owns(&path) => {
                let effects = extensions.notebook.table_page(ui, window, (view, page_keys));
                return self.apply(Some(view), effects);
            }
            (TabContent::Page, _) if browser::owns(&path) => {
                return extensions.browser.page(ui, window, (view, page_keys));
            }
            (TabContent::Page, _) if *path == *DIFF => {
                let opened = extensions.git.diff_page(ui, window, (view, page_keys));
                let Some((path, range)) = opened else { return };
                if self.window.tabs.popped() {
                    return self.reveal_found((path, range));
                }
                let at = Some(range.start);
                return self.apply(Some(view), [Effect::OpenOtherPane { path, at }]);
            }
            (TabContent::Page, _) => {
                let pressed =
                    extensions.search.page(ui, window, (view, extensions.tree.shown.take()));
                return pressed.map_or((), |pressed| self.reveal_found(pressed));
            }
            (TabContent::Text(_), view) if variables::is(view) => Some(view),
            (TabContent::Text(_), view) => {
                let Some(doc) = doc else { return };
                Some(views.text.shows(doc, view))
            }
        };
        match shown {
            None => ui::loading(ui, "Opening…", window.shared.limits.refresh),
            Some(None) => self.code(ui, (view, &path)),
            Some(Some(preview)) => self.show_preview(ui, (view, &path), preview, page_keys),
        }
    }

    /// Lists the commands of `menu` that a right click in `view` offers.
    fn view_menu(
        &self,
        ctx: &egui::Context,
        view: ViewId,
        menu: &[Command],
    ) -> Vec<(Command, (&'static str, String))> {
        let pane = self.window.tabs.pane_of(view).unwrap_or(0);
        (menu.iter().copied())
            .filter(|&command| self.runs(command, On::View(view)))
            .map(|command| (command, about_in(ctx, command, pane)))
            .collect()
    }

    /// Draws the text `path` as `preview`, and carries out what the view asks.
    ///
    /// The view has the keys where `page_keys`, which a rendered view takes as an image's page does.
    fn show_preview(
        &mut self,
        ui: &mut Ui,
        (id, path): (ViewId, &str),
        preview: &'static Preview,
        page_keys: bool,
    ) {
        if variables::is(Some(preview)) {
            let Root { window, extensions, .. } = self;
            let Some(doc) = window.tabs.doc(path) else { return };
            let doc_id = doc.id();
            let refresh = window.shared.limits.refresh;
            if let Some(name) = extensions.notebook.variables(ui, doc, refresh) {
                match window.tabs.popped() {
                    true => self.popouts.open_table(id, doc_id, name),
                    false => extensions.notebook.open_table(window, id, (doc_id, &name)),
                }
            }
            return;
        }
        self.seek_heading(id, path);
        let folder = self.window.folder_of(path);
        let context = self.window.context(path).and_then(|c| c.path().map(Path::to_path_buf));
        if preview.build.is_some() {
            let (area, menu) =
                (ui.available_rect_before_wrap(), self.view_menu(ui.ctx(), id, &FILE_MENU));
            let Window { tabs, shared, focus, .. } = &mut self.window;
            let focus = focus.takes(ui.ctx(), id);
            let Some((tab, Some(doc))) = tabs.tab_doc_mut(id) else { return };
            let Some(mut state) = tab.views.preview.take(doc, preview, ui.ctx()) else { return };
            let (views, version) = (&mut tab.views, doc.version());
            let doc = &mut *doc;
            let ctx = PreviewCtx { path, doc, views, shared, folder, context, page_keys, focus };
            let mut effects = state.show(ui, ctx);
            if doc.version() != version {
                tab.transient = false;
                if state.saves() {
                    doc.ask_save();
                }
            }
            if !state.has_menu() {
                let pressed = view_menu(ui, (area, id), &menu, state.as_mut());
                effects.extend(pressed.map(Effect::Command));
            }
            tab.views.preview.state = Some(state);
            return self.apply(Some(id), effects);
        }
        let reveal = self.revealed(id, path);
        let Some(doc) = self.window.tabs.doc(path) else { return };
        let heading = self.window.with_folder(path);
        let editor = self.code_editor(id, doc);
        let Root { window: Window { tabs, shared, focus, .. }, extensions, .. } = self;
        let Some((tab, Some(doc))) = tabs.tab_doc_mut(id) else { return };
        // A notebook's cells take the keys through their own widgets, as they are drawn.
        let text = PreviewCtx {
            path,
            doc,
            views: &mut tab.views,
            shared,
            folder,
            context,
            page_keys: false,
            focus: false,
        };
        let (sessions, transient) = (&mut extensions.notebook, &mut tab.transient);
        let mut cells_view = sessions.cells_views.remove(&id).unwrap_or_default();
        let cells = CellsCtx {
            text,
            sessions,
            cells_view: &mut cells_view,
            focus,
            editor,
            reveal,
            heading,
            heading_in_row: self.band_row,
            transient,
        };
        let effects = cells::show(ui, cells);
        // The palette covers the page, so the server is not asked for the hover of a word under it.
        let hovered_word =
            cells_view.hovered_word.clone().filter(|_| !self.extensions.palette.open);
        self.extensions.notebook.cells_views.insert(id, cells_view);
        let Root { window, extensions, .. } = self;
        extensions.servers.point(ui.ctx(), window, (id, path), hovered_word);
        self.apply(Some(id), effects);
    }

    /// Carries out `effects` in their order.
    fn apply(&mut self, view: Option<ViewId>, effects: impl IntoIterator<Item = Effect>) {
        let ctx = self.window.ctx.clone();
        let path = &view.and_then(|view| self.window.tabs.path(view)).cloned().unwrap_or_default();
        for effect in effects {
            let Root { window, extensions, .. } = self;
            match effect {
                // A folder is revealed in the tree, or else joins the workspace.
                Effect::Open { path, .. } if Path::new(&path).is_dir() => {
                    self.add_folder(&ctx, Path::new(&path));
                }
                // A file opened pinned takes the keys, and one opened in the transient tab leaves them where they are.
                Effect::Open { path, pinned } => {
                    self.open(&ctx, &path, pinned);
                    if pinned {
                        self.window.focus.move_to(self.window.tabs.active());
                    }
                }
                Effect::OpenAt { path, at } => {
                    self.open(&ctx, &path, true);
                    self.window.revealing.request(self.window.tabs.active(), at..at, false);
                    self.window.focus.move_to(self.window.tabs.active());
                }
                Effect::Browse(url) => {
                    let here = view.and_then(|view| window.tabs.pane_of(view));
                    let pane = window.tabs.other_pane(here.unwrap_or(window.tabs.focused()));
                    extensions.browser.open(&ctx, window, pane, &url);
                }
                Effect::OpenOtherPane { path, at } => {
                    if let Some(pane) = view.and_then(|view| window.tabs.pane_of(view)) {
                        window.tabs.focus(pane);
                    }
                    window.focus_other_pane();
                    self.open(&ctx, &path, true);
                    if let Some(at) = at {
                        self.window.revealing.request(self.window.tabs.active(), at..at, false);
                    }
                    self.window.focus.move_to(self.window.tabs.active());
                }
                Effect::EditSettings(file) => {
                    self.open_settings_file(&ctx, file);
                    self.window.focus.move_to(self.window.tabs.active());
                }
                Effect::Configure(tool, typed) => extensions.tool_form.open(window, tool, typed),
                Effect::NewUntitled(text) => window.new_untitled_with(&ctx, &text),
                Effect::Reveal { path, at } => self.reveal((path, at..at), false),
                Effect::OpenLink(target) => self.open_link(&ctx, (view, path), &target),
                Effect::Command(command) => {
                    self.run_command(&ctx, command, view.map_or(On::Shown, On::View))
                }
                Effect::Go(place) => window.go(&ctx, place),
                Effect::Switch(branch) => {
                    if let Some(folder) = Git::place(window) {
                        extensions.git.switch(&ctx, &folder, &branch)
                    }
                }
                Effect::Definition(at) => self.go_to(path, at),
                Effect::Completions { chosen, picked } => {
                    let Some(view) = view else { continue };
                    match (picked, chosen) {
                        (Some(k), _) => extensions.servers.apply_extra_edits(window, view, k),
                        (None, Some(k)) => extensions.servers.resolve_completion(window, view, k),
                        (None, None) => {}
                    }
                }
                Effect::Complete(at, cause) => {
                    extensions.servers.update_completion(window, path, at, cause)
                }
                Effect::Menu(row, path) => {
                    extensions.explorer.right_click(&row, &path);
                    let runs = |command| self.runs(command, On::Row(&path));
                    match self.extensions.explorer.menu(&row, &path, &self.window.folders, runs) {
                        Some(command @ (Command::NewFile | Command::NewFolder)) => {
                            let Root { window, extensions, .. } = self;
                            extensions.explorer.ask_new(window, command, &path, true)
                        }
                        Some(command) => self.run_command(&ctx, command, On::Row(&path)),
                        None => {}
                    }
                }
            }
        }
    }

    /// Finds how the editor shows the file `path`.
    ///
    /// Its regions and names are built again only where the text, the server's marks, the preview or the hover changed. Building
    /// them took 196 MB of copies a frame for a file with a semantic token for every word.
    ///
    /// Every view keeps its own, so that two views never build them again for one another.
    pub(crate) fn code_editor(&self, view: ViewId, doc: &Doc) -> CodeEditor {
        let Root { window, extensions, .. } = self;
        let hover = self.hover(view, doc);
        let hovered = hover.as_ref().map(|(range, _)| range.clone());
        let previewing = doc.previewed().is_some();
        let key = (doc.path().clone(), doc.version(), doc.marks_revision(), previewing, hover);
        let Some(tab) = window.tabs.tab_by_id(view) else { return CodeEditor::default() };
        let mut cached = tab.views.look_cache.borrow_mut();
        let current = |(was, ..): &&LookCache| {
            let same_hover = match (&was.4, &key.4) {
                (None, None) => true,
                (Some((a, x)), Some((b, y))) => a == b && Arc::ptr_eq(x, y),
                _ => false,
            };
            (&was.0, was.1, was.2, was.3) == (&key.0, key.1, key.2, key.3) && same_hover
        };
        let (regions, names) = match Some(&*cached).filter(current) {
            Some((_, regions, names)) => (Arc::clone(regions), Arc::clone(names)),
            None => {
                let (regions, names) = self.regions_and_names(doc, key.4.clone());
                *cached = (key, Arc::clone(&regions), Arc::clone(&names));
                (regions, names)
            }
        };
        let signed = extensions.servers.signature_ghost(doc, tab.views.text.selection);
        let peeking = window.ctx.input(|i| i.modifiers.matches_exact(egui::Modifiers::ALT));
        let mut inlays = match window.shared.settings.typehints() || peeking {
            true => extensions.servers.inlays(doc, peeking),
            false => Arc::default(),
        };
        if let Some((_, call)) = &signed
            && inlays.iter().any(|i| call.contains(&i.at))
        {
            inlays = Arc::new(inlays.iter().filter(|i| !call.contains(&i.at)).cloned().collect());
        }
        CodeEditor {
            rules: window.rules(doc),
            whitespace: window.shared.settings.whitespace(),
            long_lines: match window.shared.settings.wrap() {
                true => LongLines::Wrap,
                false => LongLines::Scroll,
            },
            regions,
            names,
            definitions: window.server_id(doc.path()).is_some(),
            waiting: extensions.servers.server_of(window, doc.path()).is_some_and(Server::indexing),
            completions: extensions.servers.completions(doc),
            completes_strings: doc
                .kind()
                .and_then(|k| k.filetype().complete)
                .is_some_and(|c| c.strings),
            inlays,
            ghost: signed.map(|(ghost, _)| ghost),
            hovering: extensions.servers.hovering(window, view),
            hovered,
            described: (extensions.servers.described(view, tab.views.text.selection))
                .or_else(|| self.problem_span(view, doc, tab.views.text.selection)),
            ..doc.kind().map_or_else(CodeEditor::default, Kind::code_editor)
        }
    }

    /// Adds a notebook kernel's value to the server's card under the pointer in `view`.
    ///
    /// Where no server documents the name, such as where no server runs, the kernel's value is the card.
    fn hover(&self, view: ViewId, doc: &Doc) -> Option<(Range<usize>, Arc<HoverDoc>)> {
        let Root { window, extensions, .. } = self;
        if let Some((range, documented)) = extensions.servers.hover_of(view, doc) {
            let valued = extensions.notebook.valued(doc, range, Some(documented));
            return Some((range.clone(), valued.unwrap_or_else(|| Arc::clone(documented))));
        }
        if extensions.servers.hovering(window, view).is_some() {
            return None;
        }
        let range = extensions.servers.rested(view)?;
        Some((range.clone(), extensions.notebook.valued(doc, range, None)?))
    }

    /// Gathers the regions and names of `doc` that [`Root::code_editor`] keeps.
    ///
    /// The span of `hover` is a name of its own.
    fn regions_and_names(
        &self,
        doc: &Doc,
        hover: Option<(Range<usize>, Arc<HoverDoc>)>,
    ) -> (Regions, Names) {
        let mut names: Vec<_> = (doc.tokens().iter())
            .map(|(range, s)| NameSpan {
                defines: s.defines,
                foreign: s.foreign,
                ..NameSpan::going(range.clone())
            })
            .collect();
        // The spans that lead somewhere for certain go to their places.
        names.extend(self.references(doc).into_iter().map(|(range, leads)| match leads {
            Leads::Link(_) => NameSpan::link(range),
            Leads::Line(_) | Leads::File(_) => NameSpan::going(range),
        }));
        names.sort_by_key(|name| name.range.start);
        // The span that the server's hover describes is a name of its own, in place of those it overlaps.
        if let Some((range, documented)) = hover {
            let overlaps = |n: &NameSpan| n.range.end > range.start && n.range.start < range.end;
            let defines = names.iter().any(|n| overlaps(n) && n.defines);
            let foreign = names.iter().any(|n| overlaps(n) && n.foreign);
            let link = names.iter().any(|n| overlaps(n) && n.link);
            names.retain(|n| !overlaps(n));
            let at = names.partition_point(|n| n.range.start < range.start);
            names.insert(
                at,
                NameSpan { range, doc: Some(documented), goes: true, defines, foreign, link },
            );
        }
        // Two runs sorted by start, which a sort merges in one pass. A preview of another kind drops the server's colors.
        let tokens = if doc.previewed().is_some() { &[][..] } else { doc.tokens() };
        let colored =
            (tokens.iter()).filter_map(|(range, s)| Some((range.clone(), s.meaning.clone()?)));
        let mut regions = Vec::with_capacity(tokens.len() + doc.diagnostics().len());
        regions.extend(colored.chain(doc.diagnostics().iter().cloned()));
        regions.sort_by_key(|(range, _)| range.start);
        (Arc::new(regions), Arc::new(names))
    }

    /// Consumes the place that a reveal requested of `view` of `path`.
    fn revealed(&mut self, view: ViewId, path: &str) -> Option<Range<usize>> {
        let Root { window, extensions, .. } = self;
        let (_, range, chars) = window.revealing.0.take_if(|(pending, ..)| *pending == view)?;
        let doc = window.tabs.doc(path)?;
        let char_at = |at| match chars {
            true => doc::char_at(doc.text(), at, false),
            false => extensions.servers.char_at(window, doc, at),
        };
        Some(char_at(range.start)..char_at(range.end))
    }

    /// Collects spans in `doc` that lead somewhere without a server.
    ///
    /// Only links count in a file that has a server.
    ///
    /// A file past [`Limits::frame_bytes`] is not read, since this reads every line on the frame.
    fn references(&self, doc: &Doc) -> Vec<(Range<usize>, Leads)> {
        let Some(leads) = doc.kind().and_then(|k| k.filetype().leads) else { return Vec::new() };
        if doc.text().len_bytes() > self.window.shared.limits.frame_bytes {
            return Vec::new();
        }
        let served = self.extensions.servers.server_of(&self.window, doc.path()).is_some();
        let text = String::from(doc.text());
        let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
        let mut spans = leads(&lines, &self.window.folder_of(doc.path()), doc.path());
        spans.retain(|(_, leads)| !served || matches!(leads, Leads::Link(_)));
        spans
    }

    /// Requests from the server of `path` where the name at char `at` of its text is defined, or goes where it leads without one.
    pub(crate) fn go_to(&mut self, path: &str, at: usize) {
        let local = self.window.tabs.doc(path).map(|doc| (doc, self.references(doc)));
        let leads = local.and_then(|(doc, spans)| {
            let (_, leads) = spans.into_iter().find(|(range, _)| range.contains(&at))?;
            Some((doc, leads))
        });
        if let Some((doc, leads)) = leads {
            // A column of 0 is the start of its line in every count of columns.
            let (file, at) = match leads {
                Leads::Line(line) => {
                    (FilePath::from(path), (line.min(doc.text().len_lines() - 1), 0))
                }
                Leads::File(file) => (file, (0, 0)),
                Leads::Link(target) => {
                    let ctx = self.window.ctx.clone();
                    if ui::code::web(&target) {
                        ctx.open_url(egui::OpenUrl::new_tab(target));
                        return;
                    }
                    return self.open_link(&ctx, (self.window.tabs.active(), path), &target);
                }
            };
            return self.reveal((file, at..at), false);
        }
        self.extensions.servers.definition(&self.window, path, at);
    }

    fn code(&mut self, ui: &mut Ui, (view, path): (ViewId, &str)) {
        self.seek_heading(view, path);
        let (revealed, folder) = (self.revealed(view, path), self.window.folder_of(path));
        let reveal = revealed.as_ref().map(|range| range.start);
        let Root { window, extensions, .. } = self;
        let focus = window.tabs.doc(path).is_some() && window.focus.takes(ui.ctx(), view);
        let frame_bytes = window.shared.limits.frame_bytes;
        let Some(doc) = window.tabs.doc_mut(path) else { return };
        doc.scan(ui.ctx(), frame_bytes);
        let effect = extensions.runner.drawer(ui, window, view);
        self.apply(Some(view), effect);
        let Root { window, extensions, .. } = self;
        let Some(doc) = window.tabs.doc(path) else { return };
        let running = extensions.runner.running(doc.id());
        let deadline = window.shared.limits.background;
        extensions.containers.watch(ui.ctx(), &folder, doc, running, deadline);
        // The images of a notebook's outputs are lent out of the tab while its text is drawn.
        let mut cache = window.tabs.tab_mut(view).map(|tab| std::mem::take(&mut tab.views.images));
        let find_results = window.tabs.tab_mut(view).map(|tab| tab.views.find.poll());
        let find_results = find_results.unwrap_or_default();
        let Some(tab) = self.window.tabs.tab_by_id(view) else { return };
        let Some(doc) = self.window.tabs.doc_of(tab) else { return };
        let prior = tab.views.text.selection;
        let mut selection = revealed.map_or(prior, |range| (range.start, range.end));
        let renames = self.extensions.servers.offers_rename(&self.window, path);
        // The right-click menu ends in the commands that open the file beside it.
        let side_commands = [Command::OpenDiff, Command::SplitRight, Command::OpenPreview];
        let side_commands: Vec<Command> = side_commands
            .into_iter()
            .filter(|&command| self.runs(command, On::View(view)))
            .collect();
        let last_actions: Vec<MenuItem> = (side_commands.iter())
            .map(|&command| {
                about_in(ui.ctx(), command, self.window.tabs.pane_of(view).unwrap_or(0))
            })
            .map(|(name, keys)| MenuItem {
                shortcut: Some(keys).filter(|keys| !keys.is_empty()),
                ..MenuItem::new(name, false)
            })
            .collect();
        // The diff is about the file, so it stands apart from what opens the file beside it.
        let diffs = side_commands.iter().filter(|&&c| c == Command::OpenDiff).count();
        let last_actions = vec![last_actions[..diffs].to_vec(), last_actions[diffs..].to_vec()];
        let lines = doc.text().len_lines() as f32;
        // The code places a spot by its line, between its start and the line at its top at its end.
        let end = match tab.views.scroll.span {
            Some((_, Spot::Line(end))) => end,
            _ => lines,
        };
        let line = |spot| match spot {
            Spot::Line(line) => Some(line),
            Spot::Part(part) => Some(part * lines),
        };
        // Past the last line, the code stops where the last line meets the bottom of the view.
        let scroll_to = match tab.views.text.to_end {
            true => Some(lines),
            false => tab.views.scroll.target.and_then(|aim| aim.place(line, (0.0, end))),
        };
        let editor =
            CodeEditor { reveal, renames, last_actions, scroll_to, ..self.code_editor(view, doc) };
        let mut editor = CodeEditor { find_results, ..editor };
        let id = focus::code_view(view);
        if reveal.is_some() || focus {
            ui.memory_mut(|m| m.request_focus(id.with("code")));
        }
        let Root { window, extensions, .. } = self;
        let Some(doc) = window.tabs.doc(path) else { return };
        for extension in extensions.each_mut() {
            extension.gutter(ui, (view, doc, selection.1), &mut editor);
        }
        // A large file's equations are not typeset, and an equation cannot end at the line where another band ends.
        let find = doc.kind().and_then(|kind| kind.filetype().math);
        let find = find.filter(|_| doc.text().len_bytes() <= window.shared.limits.frame_bytes);
        let math = find.map(|f| find_equations(ui.ctx(), doc.id(), doc.version(), doc.text(), f));
        let mut equations = Vec::new();
        for equation in math.into_iter().flatten() {
            let (lines, at) = (equation.lines.clone(), editor.bands.len());
            if !editor.bands.iter().any(|band| band.lines.end == lines.end) {
                editor.bands.push(Band { lines, current: false, status: None, faded: false });
                equations.push((at, equation));
            }
        }
        let printed = |band| extensions.each().into_iter().find_map(|e| e.printed(doc, band));
        let (mut closed, mut clip) = (None, None);
        let mut images =
            cache.as_mut().map(|c| window.shared.images.untrusted(c, path, window.shared.limits));
        let mut block = |ui: &mut Ui, band: usize| match equations.iter().find(|e| e.0 == band) {
            Some((_, equation)) => match equation.math.clone().and_then(|m| image(ui.ctx(), &m)) {
                Ok(image) => _ = ui::equation(ui, &image),
                Err(why) => _ = ui::unset(ui, &why),
            },
            None => {
                let printed = printed(band);
                let pressed =
                    printed.map(|p| p.show(ui, 0.0, images.as_mut(), &mut unavailable).inner);
                let pressed = pressed.unwrap_or_default();
                if pressed.close {
                    closed = Some(band);
                }
                clip = pressed.clip.or(clip.take());
            }
        };
        let coded = ui
            .scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
                editor.show_with_blocks(ui, doc.text(), &mut selection, doc.syntax(), &mut block)
            })
            .inner;
        let (picked, copied) = output::pick(ui, (path, &printed), &coded, closed);
        // Open All opens the whole of what a block printed in a tab of its own.
        let all = picked.filter(|(_, pick)| *pick == output::RunOutputAction::OpenAll);
        let all = all.and_then(|(band, _)| Some(Effect::NewUntitled(printed(band)?.text.into())));
        if let Some((tab, cache)) = window.tabs.tab_mut(view).zip(cache) {
            tab.views.images = cache;
            tab.views.find.run(ui.ctx(), coded.find_requests.clone());
        }
        if let Some(text) = copied {
            window.shared.copy(ui.ctx(), clipboard::Content::Text(text), clipboard::OUTPUT.into());
        }
        let code = Some((&coded, picked));
        let pressed = extensions.each_mut().map(|extension| extension.pressed(window, view, code));
        let go_to = coded.go_to.and_then(|at| editor.names.get(at)).map(|n| n.range.start);
        let go_to = go_to.or(coded.definition);
        // The palette covers the page, so the server is not asked for the hover of a word under it.
        let hovered_word = coded.hovered_word.filter(|_| !extensions.palette.open);
        extensions.servers.point(ui.ctx(), window, (view, path), hovered_word);
        window.shared.clicked_token = coded.clicked.or(window.shared.clicked_token);
        let read_only = paths::read_only(path);
        // A step that a change across files shares asks first whether to take back the whole change. A text with nothing
        // left to undo asks whether to undo the action that created the file or moved it there.
        let chosen = coded.undo && !coded.redo && !read_only && {
            let Window { workspace, tabs, modal, folders, shared, .. } = &mut *window;
            workspace.choose_undo((tabs, modal, folders), path)
                || workspace.offer_origin_undo((tabs, modal, folders, shared), path)
        };
        // The text has the keys again once the question closes, unless the undo closed its tab.
        if chosen {
            window.focus.move_to(Some(view));
        }
        if let Some(tab) = window.tabs.tab_mut(view) {
            let at = Spot::Line(coded.top_line);
            let scroll = &mut tab.views.scroll;
            scroll.target = None;
            scroll.record(at, coded.ends, (Spot::Line(0.0), Spot::Line(coded.end_line)));
        }
        let Some(mut doc) = window.tabs.text_mut(view) else { return };
        let edited = !coded.edits.is_empty() || coded.replaced.is_some();
        // An edit takes the new selection only after its splices, so that each step of the history keeps the old one.
        if !edited && !(read_only && (coded.undo || coded.redo)) {
            doc.set_selection(selection);
        }
        doc.set_lines_on_screen(coded.lines.clone());
        doc.view.to_end = false;
        if read_only {
            // A library class is read-only, so a key that would change it neither changes it nor moves the cursor.
        } else if chosen {
        } else if coded.undo || coded.redo {
            doc.undo(coded.redo);
        } else if let Some(text) = coded.replaced {
            doc.replace(text);
            coded.edits.iter().for_each(|(range, text)| doc.splice(range.clone(), text));
            doc.set_selection(selection);
            window.tabs.typed(view);
            ui.ctx().request_repaint();
        } else if !coded.edits.is_empty() {
            coded.edits.iter().for_each(|(range, text)| doc.splice(range.clone(), text));
            // The splices between may leave the text shorter than where the selection ends.
            doc.set_selection(selection);
            window.tabs.typed(view);
            // This frame colored the typed text by the runs of the text before it, which the next frame redraws.
            ui.ctx().request_repaint();
        }
        if let Some(at) = coded.rename {
            extensions.servers.rename_at(path, at);
        }
        let followed =
            Effect::Completions { chosen: coded.completing, picked: coded.picked_completion };
        let completion = coded.completion_cause.map(|(at, cause)| Effect::Complete(at, cause));
        let opened = coded.open.map(|(path, at)| Effect::Reveal { path: path.into(), at });
        let picked =
            coded.picked_last.and_then(|k| side_commands.get(k).copied()).map(Effect::Command);
        let outcome = [Some(followed), completion, go_to.map(Effect::Definition), opened, picked];
        let clip = clip.map(Effect::OpenLink);
        self.apply(Some(view), [all, clip].into_iter().chain(pressed).chain(outcome).flatten());
    }

    /// Draws the focused pane's band, and gives the middle and the top of the mascot's seat before the toggle.
    fn tab_band(&mut self, ui: &mut Ui) -> Option<(f32, f32)> {
        let tint = self.tint();
        // The keys of the view shown, each enabled while it runs, such as an image's zoom.
        let (active, tab) = (self.window.tabs.active(), self.window.tabs.active_tab());
        let doc = tab.and_then(|t| self.window.tabs.doc_of(t));
        let active_view = tab.and_then(|t| t.active_view(doc));
        let groups = active_view.map_or(&[][..], |v| v.band_actions());
        let enabled = |&(command, glyph): &(Command, &'static str)| {
            let state = active_view.map(|v| v.key_state(command)).unwrap_or_default();
            (command, glyph, active.is_some_and(|v| self.runs(command, On::View(v))), state)
        };
        let groups: Vec<Vec<_>> =
            groups.iter().map(|group| group.iter().map(enabled).collect()).collect();
        // The rows of each tab's own in its menu, as its actions and then its places. A file switches between its bytes
        // and its own view, and a file that is not a Preview tab opens beside. A linked tab, Find in Workspace
        // or a table pops out into a window of its own or docks back. A terminal clears or restarts, and moves to the other pane.
        let menus: Vec<[Vec<Command>; 2]> = (self.window.tabs.focused_pane().tabs.iter())
            .map(|tab| {
                let (actions, places): (&[Command], &[Command]) = match tab.content {
                    TabContent::Page if crate::features::terminal::owns(&tab.path) => {
                        (&TERMINAL_ACTIONS, &TERMINAL_PLACES)
                    }
                    TabContent::Page => (&[], &[Command::PopOutTab, Command::DockTab]),
                    _ if tab.preview_tab => (
                        &[Command::ShowHex, Command::HideHex],
                        &[Command::PopOutTab, Command::DockTab],
                    ),
                    _ => (&[Command::ShowHex, Command::HideHex], &[Command::SplitRight]),
                };
                let runs = |&&command: &&Command| match command {
                    Command::SplitRight => true,
                    _ => self.runs(command, On::View(tab.id())),
                };
                [actions, places].map(|menu| menu.iter().filter(runs).copied().collect())
            })
            .collect();
        let names: Vec<[Vec<&str>; 2]> = (menus.iter())
            .map(|menu| {
                let pane = self.window.tabs.focused();
                let name = |&command: &Command| about_in(ui.ctx(), command, pane).0;
                menu.each_ref().map(|menu| menu.iter().map(name).collect())
            })
            .collect();
        let Root { window, extensions, home, .. } = self;
        let title = |tab: &Tab| extensions.tab_title(window, tab);
        let pane_tabs = &window.tabs.focused_pane().tabs;
        let titles: Vec<String> = pane_tabs.iter().map(title).collect();
        // The menu of hidden tabs shows a terminal as its row in the sidebar does.
        let terminal_rows: Vec<[String; 2]> = (pane_tabs.iter())
            .map(|tab| match crate::features::terminal::owns(&tab.path) {
                true => {
                    let terminals = &extensions.terminals;
                    [terminals.row_title(&tab.path), terminals.row_folder(&tab.path)]
                }
                false => Default::default(),
            })
            .collect();
        // A file's tab shows only its name, so its note shows the whole path.
        let full_paths: Vec<String> = (pane_tabs.iter())
            .map(|tab| match tab.on_disk() {
                true => paths::display_path(Path::new(&tab.path), home.as_deref()),
                false => String::new(),
            })
            .collect();
        // A tab that is not a file's leads with the glyph of what it is, and a terminal's glyph may carry a mark.
        let glyphs: Vec<_> =
            pane_tabs.iter().map(|tab| extensions.tab_glyph(window, tab)).collect();
        let tabs: Vec<ui::band::Tab> = (pane_tabs.iter().zip(&titles))
            .zip(&names)
            .zip(&full_paths)
            .zip(&glyphs)
            .zip(&terminal_rows)
            .map(|(((((tab, title), names), path), (glyph, mark)), row)| ui::band::Tab {
                label: title,
                path,
                file: window.tab_entry(tab),
                transient: tab.transient,
                dirty: window.tabs.tab_dirty(tab),
                removed: tab.gone,
                glyph: glyph.as_deref(),
                mark: *mark,
                showing: extensions.terminals.showing(window, (tab.id(), &tab.path)),
                terminal: crate::features::terminal::owns(&tab.path),
                faded: crate::features::terminal::owns(&tab.path)
                    && extensions.terminals.exited(&tab.path),
                actions: &names[0],
                places: &names[1],
                row_title: &row[0],
                folder: &row[1],
            })
            .collect();
        let pane = window.tabs.focused_pane();
        let active_index = pane.active_index();
        let mut picked = active_index.unwrap_or(usize::MAX);
        let tab = active_index.map(|k| &pane.tabs[k]);
        // A Preview tab shows only its rendered view, so it has no toggle and no runner.
        let doc = tab.filter(|t| !t.preview_tab).and_then(|t| window.tabs.doc_of(t));
        let preview = doc.and_then(preview::offered);
        // The view is written back only once it is picked, so that a notebook set to its cells shows them again once
        // it has cells.
        let view = tab.and_then(|t| t.shows(doc));
        let mut picked_view = None;
        let caret = tab.map_or(0, |t| t.views.text.selection.1);
        // Without the tree, the band starts at the window's edge, under the window's buttons while they are drawn.
        // The band of the left pane then leads with the toggle that shows a hidden tree.
        //
        // The band goes by whether the tree was drawn this frame. A click on the tree's own toggle hides the tree only
        // once the tree is drawn, and the band would otherwise show a second toggle past the tree for that frame.
        // A popped-out tab's band starts at its own window's edge, and has no tree to show.
        let popped = window.tabs.popped();
        let edge = popped || (window.tabs.focused() == 0 && self.sidebar_edge.is_none());
        let lights = edge && ui::band::lights(ui);
        let toggle = edge && !popped && !window.folders.is_empty();
        let mut show_sidebar = false;
        let mut sidebar_pick = None;
        // The tree is hidden, so the mascot comes out in the band before the toggle in place of on the filter.
        let skeleton = &mut extensions.tree.skeleton;
        let mascot_room = match toggle {
            true => {
                skeleton.update(ui);
                skeleton.room(ui)
            }
            false => 0.0,
        };
        let mut toggle_at = None;
        // The source is on the left whichever of the two the file opens in.
        let mut other = match tab.is_some_and(|tab| *tab.path == *DIFF) {
            true => usize::from(extensions.git.diff.side_by_side),
            false => usize::from(view.is_some()),
        };
        let segments = preview.map(|p| [(ui::icon::CODE, "Code"), (p.glyph, p.name)]);
        // A diff sets its lines inline or side by side.
        let diffs = tab.is_some_and(|tab| *tab.path == *DIFF);
        let segments = match diffs {
            true => Some([(ui::icon::ROWS, "Inline"), (ui::icon::COLUMNS, "Side by side")]),
            false => segments,
        };
        // The controls of the band are measured where they do not show, so that the band can give its tabs room.
        let keys = |ui: &mut Ui| {
            let mut pressed = None;
            for group in &groups {
                // A key only_tab is square, and the keys of a group share one ground.
                if let [(command, glyph, on, state)] = group[..] {
                    let (name, shortcut) = about(ui.ctx(), command);
                    let key = |ui: &mut Ui| {
                        ui::button::square_key_with_state(ui, glyph, name, &shortcut, state)
                    };
                    if ui.add_enabled(on, key).clicked() {
                        pressed = Some(command);
                    }
                    continue;
                }
                let names: Vec<_> =
                    group.iter().map(|&(command, ..)| about(ui.ctx(), command)).collect();
                let keys: Vec<_> = (group.iter().zip(&names))
                    .map(|(&(_, glyph, enabled, state), (name, shortcut))| ui::button::GroupKey {
                        glyph,
                        note: name,
                        key: shortcut,
                        enabled,
                        state,
                    })
                    .collect();
                let salt = group.first().map_or("", |key| key.1);
                // The keys of tools that exclude each other are one switch.
                let clicked = match keys.iter().all(|key| key.state.segment) {
                    true => ui::button::tool_switch(ui, salt, &keys),
                    false => ui::button::key_group(ui, salt, &keys),
                };
                if let Some(k) = clicked {
                    pressed = Some(group[k].0);
                }
            }
            pressed
        };
        let picker = |ui: &mut Ui, other: &mut usize, with_names: bool| {
            let segments = segments.as_ref()?;
            ui::button::segmented_with_names(ui, "view", other, segments, with_names)
                .changed()
                .then_some(*other)
        };
        let (gap, room) = (ui::theme(ui).gap, ui.available_width());
        let keys_width = ui::band::measure(ui, "keys", |ui| _ = keys(ui));
        let runner_width = ui::band::measure(ui, "runner", |ui| {
            if let Some(doc) = doc {
                extensions.each_mut().into_iter().for_each(|e| e.band(ui, doc, caret));
            }
        });
        let names_width = ui::band::measure(ui, "named", |ui| _ = picker(ui, &mut 0, true));
        // The band's controls, each a gap apart and a gap in from each end.
        let controls = |widths: &[f32]| {
            let nonzero: Vec<f32> = widths.iter().copied().filter(|w| *w > 0.0).collect();
            nonzero.iter().sum::<f32>() + gap * (nonzero.len() + 1) as f32
        };
        // The toggle stands a gap from the first tab, and a gap from the window's edge where no buttons are drawn.
        let toggle_width = match toggle {
            true => ui::band::measure(ui, "sidebar", |ui| _ = ui::button::sidebar(ui, "", "")),
            false => 0.0,
        };
        let edge_gaps = if lights { 1.0 } else { 2.0 };
        let lead = if lights { ui::band::LIGHTS_WIDTH } else { 0.0 }
            + if toggle { mascot_room + toggle_width + gap * edge_gaps } else { 0.0 };
        let fit =
            |ui: &Ui, widths: &[f32]| ui::band::tabs_fit(ui, &tabs, room - lead - controls(widths));
        // The view's keys and the runner's actions drop into a row under the band once the tabs fill it, and then the
        // toggle gives up its names, both at once. A notebook's actions and a drawing's keys always stand in the row,
        // so that the page never moves as the band fills or as the toggle switches.
        let notebook = doc.is_some_and(|doc| !doc.cells().is_empty());
        let drawing =
            preview.is_some_and(|p| std::ptr::eq(p, &crate::views::image::vector::PREVIEW));
        let full = !fit(ui, &[keys_width, runner_width, names_width]);
        let dropped = keys_width + runner_width > 0.0 && (notebook || full);
        let row = tab.is_some() && (drawing || dropped);
        let with_names = match row {
            true => fit(ui, &[names_width]),
            false => fit(ui, &[keys_width, runner_width, names_width]),
        };
        let mut view_command = None;
        let mut picked_layout = None;
        let shortcut = about(ui.ctx(), Command::ToggleSidebar).1;
        let diff_menu = extensions.git.sidebar_menu(window, (true, &shortcut));
        // The band takes the window's hue at half its share, its tabs and track alike.
        let visuals = ui.visuals().clone();
        if let Some(hue) = tint {
            ui::tint(ui, hue, ui::Share::Half);
        }
        let events = ui::band::tabs_with_leading(
            ui,
            &mut picked,
            &tabs,
            Over::Code,
            |ui| {
                if lights {
                    ui.add_space(ui::band::LIGHTS_WIDTH);
                }
                // The toggle sits a gap from the window's edge and from the first tab, as the band's last control
                // does from the right.
                if toggle {
                    if !lights {
                        ui.add_space(gap);
                    }
                    ui.add_space(mascot_room);
                    let key = match &diff_menu {
                        Some(menu) => {
                            let (key, picked) = ui::button::sidebar_menu(ui, menu);
                            sidebar_pick = picked;
                            key
                        }
                        None => {
                            let key = ui::button::sidebar(ui, "Show Sidebar", &shortcut);
                            show_sidebar = key.clicked();
                            key
                        }
                    };
                    toggle_at = Some((key.rect.left(), ui.max_rect().top()));
                    ui.add_space(gap);
                }
            },
            |ui| {
                if !row {
                    view_command = keys(ui);
                    if let Some(doc) = doc {
                        extensions.each_mut().into_iter().for_each(|e| e.band(ui, doc, caret));
                    }
                }
                let picked = picker(ui, &mut other, with_names);
                if let Some(other) = picked.filter(|_| diffs) {
                    picked_layout = Some(other == 1);
                } else if let (Some(preview), Some(other)) = (preview, picked) {
                    picked_view = Some([None, Some(preview)][other]);
                }
            },
        );
        *ui.visuals_mut() = visuals;
        if let (true, Some(tab)) = (row, tab) {
            let path = window.with_folder(&tab.path).replace('/', " / ");
            // A notebook's cells are a page, which the row heads without a hairline.
            let cells = view.is_some_and(|view| view.command == Command::ShowNotebook);
            let over = if cells { Over::Page } else { Over::Code };
            // The path starts where a notebook's heading would, past the rail of keys.
            let indent = ui::code::rail(ui) + ui::code::inset(ui).x + ui::inset(ui).left as f32;
            ui::band::band_row(ui, &path, indent, over, |ui| {
                view_command = keys(ui);
                if let Some(doc) = doc {
                    extensions.each_mut().into_iter().for_each(|e| e.band(ui, doc, caret));
                }
            });
        }
        let mascot =
            toggle_at.map(|(left, top)| (left - gap * 2.0 - Skeleton::width(ui, false) / 2.0, top));
        self.band_row = row;
        if let Some(side_by_side) = picked_layout {
            extensions.git.diff.set_side_by_side(side_by_side);
            ui.ctx().request_repaint();
        }
        show_sidebar |= sidebar_pick.is_some_and(|pick| extensions.git.pick_sidebar(pick, true));
        // The tree is drawn from the next frame on.
        if show_sidebar {
            self.sidebar_hidden = false;
            ui.ctx().request_repaint();
        }
        if let Some((k, view)) = active_index.zip(picked_view) {
            let shown = window.tabs.focused_pane().tabs[k].id();
            if let Some(tab) = window.tabs.tab_mut(shown) {
                tab.show_in(view);
            }
            window.focus.move_to(Some(shown));
        }
        if let Some((command, view)) = view_command.zip(active) {
            self.run_command(ui.ctx(), command, On::View(view));
        }
        let ui::band::BandEvents { band, closed, moved, pin, acted, arrived, .. } = events;
        // The pane drawn now is the focused one, whose band a tab from the other pane's band may arrive at.
        let at = self.window.tabs.focused();
        let popped = self.window.tabs.popped();
        match self.bands.get_mut(at).filter(|_| !popped) {
            Some(slot) => *slot = Some(band),
            None => self.popouts.band = Some(band),
        }
        let source = arrived.filter(|_| !popped).and_then(|(from, k, to)| {
            let pane = self.bands.iter().position(|b| *b == Some(from)).filter(|&q| q != at)?;
            Some((self.window.tabs.panes().get(pane)?.tabs.get(k)?.id(), to))
        });
        if let Some((view, to)) = source {
            self.window.tabs.move_into(view, at, to);
        }
        let tabs = &self.window.tabs.focused_pane().tabs;
        let acted = acted.and_then(|(k, row)| {
            let [actions, places] = menus.get(k)?;
            Some((tabs.get(k)?.id(), *actions.iter().chain(places).nth(row)?))
        });
        if let Some((view, command)) = acted {
            self.run_command(ui.ctx(), command, On::View(view));
        }
        if let Some(view) = active {
            let Root { window, extensions, .. } = self;
            let pressed =
                extensions.each_mut().map(|extension| extension.pressed(window, view, None));
            self.apply(None, pressed.into_iter().flatten());
        }
        let Root { window, .. } = self;
        let count = window.tabs.focused_pane().tabs.len();
        if let Some((from, to)) = moved
            && from < count
            && to < count
        {
            window.tabs.shift(from, to);
        }
        let views: Vec<ViewId> = window.tabs.focused_pane().tabs.iter().map(Tab::id).collect();
        if let Some(tab) =
            pin.and_then(|k| views.get(k)).and_then(|&view| window.tabs.tab_mut(view))
        {
            tab.transient = false;
        }
        if picked < count && Some(picked) != active_index && !closed.contains(&picked) {
            window.tabs.show_view(views[picked]);
            window.focus.move_to(Some(views[picked]));
        }
        let closed: Vec<ViewId> = closed.iter().filter_map(|&k| views.get(k).copied()).collect();
        for view in closed {
            self.ask_close_tab(view);
        }
        mascot
    }

    fn status(&mut self, ui: &mut Ui) {
        let edge = self.sidebar_edge;
        let Root { window, extensions, tally, .. } = self;
        type State<'a> = (&'a mut Window, &'a mut Extensions, &'a mut Tally, Vec<Effect>);
        let mut state: State = (window, extensions, tally, Vec::new());
        let right = |ui: &mut Ui, (window, extensions, tally, effects): &mut State| {
            let theme = theme_label(window.shared.settings.theme_in_use(ui.ctx()));
            if ui::button::status_glyphed(ui, &theme, ui::icon::CIRCLE_HALF).clicked() {
                effects.push(Effect::Command(Command::ChangeTheme));
            }
            let dot = |ui: &mut Ui| ui::hint(ui, "·");
            let active = window.tabs.active();
            let summary = active.and_then(|view| window.tabs.selection(view));
            let summary = summary.and_then(|selection| selection.summary());
            let active_tab = window.tabs.active_tab();
            // The file's language or format comes first, and then the summary of its view's selection.
            if let Some(doc) = active_tab.and_then(|tab| window.tabs.doc_of(tab)) {
                dot(ui);
                let language = doc.kind().map_or("Plain Text", Kind::name);
                if ui::button::status(ui, language).clicked() {
                    effects.push(Effect::Command(Command::ChangeLanguageMode));
                }
            } else if let Some(format) = active_tab.and_then(|tab| tab.content.view()?.format()) {
                dot(ui);
                ui::hint(ui, format);
            }
            // A terminal shows its shell, which a click changes, and the whole path of its folder from home, which a
            // click shows in the tree.
            let terminal = active_tab.and_then(|tab| extensions.terminals.about(tab.path()));
            if let Some((folder, shell)) = terminal {
                let folder = folder.to_path_buf();
                dot(ui);
                if ui::button::status(ui, &shell).clicked() {
                    effects.push(Effect::Command(Command::ChangeShell));
                }
                dot(ui);
                if ui::button::status(ui, &crate::features::terminal::from_home(&folder)).clicked()
                {
                    let folder = FilePath::from(folder.as_path());
                    extensions.tree.revealing = Some(folder.clone());
                    extensions.explorer.select_alone(&folder);
                }
            }
            let text_path = active
                .filter(|&v| window.tabs.doc_in(v).is_some())
                .and_then(|v| window.tabs.path(v).cloned());
            // The context that the file's tools run in stands beside its language, whose tools they are.
            let context =
                text_path.as_deref().and_then(|path| Some((path, item_card(window, path)?)));
            if let Some((path, context)) = context {
                dot(ui);
                crate::features::context::item(ui, window, path, &context);
            }
            // The file's indent stands between its language and the caret, as the place where formatting is chosen.
            if let Some(path) = text_path {
                dot(ui);
                if extensions.servers.indent_item(ui, window, &path) {
                    let picker = crate::features::palette::Picker::Formatter;
                    extensions.palette.start("", Some(picker));
                }
            }
            if let Some((tab, doc)) = active.and_then(|view| window.tabs.tab_doc_mut(view))
                && let Some(view) = tab.active_view_mut(doc.as_deref())
            {
                view.status_mode(ui);
            }
            if let Some(summary) = summary {
                dot(ui);
                ui::hint(ui, &summary);
            }
            // The commit of the caret's line goes first when the line runs short.
            let side = edge.unwrap_or(ui::status::SERVER_ROOM);
            let note_room = ui.available_width() > side + ui::theme(ui).row * 12.0;
            let note_room = note_room.then_some(());
            let caret = active
                .and_then(|view| window.tabs.tab_by_id(view))
                .map(|t| t.views.text.selection.1);
            let shown = active.and_then(|view| window.tabs.doc_in(view)).zip(caret).zip(note_room);
            if let Some(((doc, caret), ())) = shown {
                let (ctx, path) = (ui.ctx().clone(), doc.path().clone());
                let line = doc.text().char_to_line(caret.min(doc.text().len_chars()));
                if let Some(note) = extensions.git.note(&ctx, doc, line) {
                    dot(ui);
                    let commit = extensions.git.commit(&ctx, &path, false);
                    let card = commit.as_ref().and_then(|(hash, detail, link)| {
                        let detail = detail.as_ref()?;
                        Some(ui::status::git::Commit {
                            subject: &detail.subject,
                            files: detail.files,
                            added: detail.added,
                            removed: detail.removed,
                            hash,
                            linked: link.is_some(),
                        })
                    });
                    let picked = ui::status::git::commit(ui, &note, card.as_ref());
                    use ui::status::git::CommitPick;
                    let copied = match (picked, commit) {
                        (Some(CommitPick::Opened), _) => {
                            extensions.git.commit(&ctx, &path, true);
                            None
                        }
                        (Some(CommitPick::CopyHash), Some((hash, ..))) => {
                            Some((hash, "the commit's hash"))
                        }
                        (Some(CommitPick::CopyLink), Some((_, _, Some(link)))) => {
                            Some((link, "the commit's link"))
                        }
                        _ => None,
                    };
                    if let Some((text, note)) = copied {
                        window.shared.copy(&ctx, clipboard::Content::Text(text), note.into());
                    }
                }
            }
            if let Some((tab, doc)) = active.and_then(|view| window.tabs.tab_doc_mut(view))
                && let Some(view) = tab.active_view_mut(doc.as_deref())
            {
                view.status(ui);
            }
            if let Some(view) =
                active.filter(|&view| window.tabs.path(view).is_some_and(|path| table::owns(path)))
            {
                extensions
                    .notebook
                    .table_status(ui, window.tabs.path(view).map_or("", FilePath::as_str));
            }
            tally.update(&window.diagnostics, &extensions.git);
            let Tally { errors, warnings, conflicts, .. } = &*tally;
            if !errors.is_empty() || !warnings.is_empty() || !conflicts.is_empty() {
                dot(ui);
            }
            let conflicted: Vec<Finding> = (conflicts.iter())
                .map(|(path, line)| Finding {
                    path: Some(path),
                    place: Some((*line, 0)),
                    message: "Conflict",
                })
                .collect();
            let conflicted = ui::button::tally(ui, "conflicts", &conflicted, TallyKind::Conflicts)
                .map(|k| (conflicts[k].0.clone(), (conflicts[k].1, 0)));
            effects.extend(conflicted.map(|(path, at)| Effect::Reveal { path, at }));
            let (warned, erred) = (tally_rows(warnings), tally_rows(errors));
            let warned = ui::button::tally(ui, "warnings", &warned, TallyKind::Warnings)
                .map(|k| &warnings[k]);
            let erred =
                ui::button::tally(ui, "errors", &erred, TallyKind::Errors).map(|k| &errors[k]);
            let found = erred.or(warned);
            effects.extend(
                found.map(|(path, d)| Effect::Reveal { path: FilePath::from(path), at: d.start }),
            );
        };
        // The shown file's server, which is the one that its commands stop and restart, and its notebook's Python.
        // Both show while they rest. While either is busy only the busy ones show, and the server's words come first.
        let server = |ui: &mut Ui, (window, extensions, _, effects): &mut State| {
            let path = window.tabs.active_path().cloned().unwrap_or_default();
            let busy =
                (extensions.servers.busy(window, &path), extensions.notebook.busy(window, &path));
            let rest = busy == (false, false);
            if rest || busy.0 {
                effects.extend(extensions.servers.item(ui, window, &path, false));
            }
            if rest || busy.1 {
                let mut room = ui.available_rect_before_wrap();
                if ui.min_rect().width() > 0.0 {
                    room.min.x += status_gap(ui);
                }
                let builder = egui::UiBuilder::new()
                    .max_rect(room)
                    .layout(egui::Layout::left_to_right(egui::Align::Center));
                let mut item = ui.new_child(builder);
                let collapsed = busy == (true, true);
                effects.extend(extensions.notebook.item(&mut item, window, &path, collapsed));
                ui.advance_cursor_after_rect(item.min_rect());
            }
        };
        let left = |ui: &mut Ui, (window, extensions, _, effects): &mut State| {
            let path = window.tabs.active_path().cloned().unwrap_or_default();
            let between = status_gap(ui);
            let mut drawn = false;
            // The server and the notebook's Python stand in the server's part of the line.
            let [_servers, git, _notebook, others @ ..] = extensions.each_mut();
            for extension in std::iter::once(git).chain(others) {
                let mut room = ui.available_rect_before_wrap();
                room.min.x += if drawn { between } else { 0.0 };
                let builder = egui::UiBuilder::new()
                    .max_rect(room)
                    .layout(egui::Layout::left_to_right(egui::Align::Center));
                let mut item = ui.new_child(builder);
                effects.extend(extension.status(&mut item, window, &path));
                // An extension that draws nothing leaves no gap.
                if item.min_rect().width() > 0.0 {
                    ui.advance_cursor_after_rect(item.min_rect());
                    drawn = true;
                }
            }
        };
        ui::status::line(ui, &mut state, edge, right, server, left);
        let mut effects = state.3;
        // A right click on an item of the line that takes clicks, such as a tally, does not offer the tint, and nor does
        // a window without a folder.
        let line = ui.clip_rect();
        let on_item =
            ui.ctx().viewport(|v| v.hits.click.is_some_and(|w| line.contains_rect(w.rect)));
        let offered = self.offers(Command::ChangeWorkspaceColor, On::Shown);
        let area = if on_item || !offered { egui::Rect::NOTHING } else { line };
        if let Some(command) = tint_menu(ui, area, self.window.id.of("status menu")) {
            effects.push(Effect::Command(command));
        }
        self.apply(None, effects);
    }

    /// Opens `path` with `range` selected and in view once it is drawn.
    ///
    /// The range counts chars where `chars`, and else places in the encoding of the file's server.
    pub(crate) fn reveal(&mut self, (path, range): (FilePath, Range<Position>), chars: bool) {
        self.open(&self.window.ctx.clone(), &path, false);
        self.window.revealing.request(self.window.tabs.active(), range, chars);
    }

    /// Draws the palette where it is open, and carries out what its pick asks.
    fn palette(&mut self, ui: &mut Ui) {
        let listing = self.extensions.palette.open && self.extensions.palette.picker.is_none();
        let palette = |command: &Command| {
            let off = OPENERS.contains(command) || OFF_PALETTE.contains(command);
            !off && !bar::rows_only().any(|a| a == *command)
        };
        // A command that does not apply to the file shown is left out, as the menu bar leaves it out.
        let applicable = (Command::ALL.iter().copied())
            .filter(|&a| listing && palette(&a) && self.offers(a, On::Shown));
        let commands = applicable
            .map(|command| {
                let CommandSpec { keywords, run, .. } = *command.spec();
                let (name, keys) = about(ui.ctx(), command);
                let name = self.title(command).unwrap_or_else(|| name.into());
                // An empty diff still opens from the menus, where it goes on to follow the file shown.
                let empty_diff = command == Command::OpenDiff && !self.has_diff();
                let muted = empty_diff || !self.runs(command, On::Shown);
                let choice = ui::input::Choice { name, keys, muted, ..Default::default() };
                let view_specific = matches!(run, Run::View(Some(_), ..));
                CommandRow { command, choice, keywords, view_specific }
            })
            .collect();
        let places = if listing { self.window.places() } else { None };
        let shown = self.window.tabs.active_tab();
        let tab_label = match shown.map(|tab| (tab.id(), &tab.content)) {
            Some((view, _)) if self.extensions.terminals.is_terminal(&self.window, view) => {
                "Terminal"
            }
            Some((_, TabContent::Page)) => "Tab",
            _ => "File",
        };
        let Root { window, extensions, .. } = self;
        let branches = extensions.git.branches.as_ref().map(|rows| {
            let choice = |row: &crate::features::git::parse::BranchRow| BranchChoice {
                name: row.name.clone(),
                remote: row.remote,
                current: row.current,
                behind: row.behind,
                ahead: row.ahead,
                worktree: row.worktree.clone(),
            };
            rows.iter().map(choice).collect()
        });
        let (listing, destinations) = (&extensions.tree.listing, &extensions.tree.destinations);
        let active = window.tabs.active_path().map_or("", FilePath::as_str);
        let shell = extensions.terminals.shell_of(active).map(Path::to_path_buf);
        let tint = extensions.recents.pick(window);
        let ctx = PaletteCtx {
            commands,
            tab_label,
            listing,
            destinations,
            window,
            places,
            branches,
            shell,
            tint,
        };
        let effect = extensions.palette.show(ui, ctx);
        let (palette, skeleton) = (&mut extensions.palette, &mut extensions.tree.skeleton);
        let called = palette.query.trim_start_matches('>').trim() == skeleton::CALL;
        // A window without a folder has no place for the mascot.
        let placed = !window.folders.is_empty() && !skeleton.suppressed();
        if palette.open && palette.picker.is_none() && called && placed {
            palette.open = false;
            palette.query.clear();
            skeleton.call(ui.input(|i| i.time));
            ui.ctx().request_repaint();
        }
        if let Some(pick) = extensions.palette.take_tint() {
            extensions.recents.choose(window, pick);
        }
        if !extensions.palette.open {
            extensions.recents.tint_target = None;
        }
        self.apply(self.window.tabs.active(), effect);
    }
}

/// Asks to replace the typed text of `path` with the text that changed on disk.
fn ask_reload(window: &mut Window, path: &FilePath) {
    let Some(doc) = window.tabs.doc(path).filter(|doc| doc.disk_text().is_some()) else { return };
    let detail = "The changes that you have not saved are lost";
    let choices = Choices::Confirm("Reload".into());
    let confirmation = Confirmation::new(Unsaved::Reload, "Reload from disk?", detail, choices);
    let subject = Subject::new(path.to_string(), path.to_string());
    let subject = Subject { key: SubjectKey::Doc(doc.id()), ..subject };
    window.modal.confirm(confirmation.about([subject]));
}

impl Root {
    /// Draws a frame of the window. Its webviews are children of `native`.
    pub(crate) fn frame(
        &mut self,
        ui: &mut Ui,
        native: Option<&impl raw_window_handle::HasWindowHandle>,
    ) {
        ui::set_window_salt(ui.ctx(), self.window.id.0);
        // Asked every frame, because a window in full screen has square corners.
        ui::set_window_radius(
            ui.ctx(),
            (self.window.shared.platform.corner_radius)(ui.ctx()).unwrap_or_default(),
        );
        self.draw(ui);
        if crate::views::web::any_visible(ui.ctx()) {
            crate::system::desktop::attach_overlays(ui.ctx());
        }
        // The webviews go over what was drawn, so they are placed once everything else is.
        crate::views::web::place(ui.ctx(), native, self.window.shared.limits.frame);
    }

    /// Sends the window's title again on the next frame, for a window that moved to another viewport.
    pub(crate) fn forget_title(&mut self) {
        (self.title, self.titled_by) = (String::new(), None);
    }

    /// Ends what the window runs.
    ///
    /// Unless the window closes for a restart, the close records the window in History and removes its backups.
    pub(crate) fn close(&mut self) {
        if !self.restarting {
            self.extensions.terminals.finish(&self.window);
            self.record_closed();
            self.extensions.backups.quit();
        }
        self.extensions.recents.end(self.window.id);
        self.extensions.each_mut().into_iter().for_each(|extension| extension.exit());
        // The runs of `ded --wait` end with the window, which their drop tells them.
        directory::remove(self.window.id);
    }

    /// Writes the window's stores, as the app quits.
    pub(crate) fn flush_stores(&mut self) {
        let deadline = std::time::Instant::now() + self.window.shared.limits.save;
        self.window.shared.settings.store.flush(deadline);
        self.extensions.recents.flush(deadline);
        self.extensions.tree.skeleton.flush(deadline);
    }
}

/// Makes the window's top band drag the window on macOS.
///
/// A double click on the band does what the system setting names, and zooms the window where it names nothing else.
#[cfg(target_os = "macos")]
fn title_bar(ui: &mut Ui) {
    let band = ui.max_rect().with_max_y(ui.max_rect().top() + ui::theme(ui).page_header());
    let bar = ui.interact(band, egui::Id::unique("title bar"), egui::Sense::click_and_drag());
    if bar.double_clicked() {
        let zoomed = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        match crate::system::menu::double_click().as_deref() {
            Some("Minimize") => ui.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            Some("None") => {}
            _ => ui.send_viewport_cmd(egui::ViewportCommand::Maximized(!zoomed)),
        }
    } else if bar.drag_started() {
        ui.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
}

/// Names the window after the first folder of `folders` or else `file`.
pub(crate) fn window_title(folders: &[PathBuf], file: Option<&str>, home: Option<&Path>) -> String {
    let Some(path) = folders.first().map(PathBuf::as_path).or(file.map(Path::new)) else {
        return crate::NAME.to_string();
    };
    format!("{} — {}", crate::NAME, crate::workspace::paths::display_path(path, home))
}

/// The toast that says the save of `path` failed for `why`, naming the file by its label in `folders`.
fn not_saved(folders: &[PathBuf], path: &str, why: &str) -> Result<String, String> {
    Err(format!("Could not save\n`{}`: {why}", folders::label(folders, path)))
}

/// The diagnostics and conflicts that the status line's tally counts.
#[derive(Default)]
struct Tally {
    /// The revisions of the store and of git that the tally was read at.
    read_at: Seen<(Revision, Revision)>,
    errors: Vec<(String, Diagnostic)>,
    warnings: Vec<(String, Diagnostic)>,
    /// The file and the line from 0 of each conflict that git says a merge left.
    conflicts: Vec<(FilePath, usize)>,
}

impl Tally {
    /// Reads the diagnostics and the git conflicts again where they changed.
    ///
    /// A file in conflict counts no diagnostics, since the conflict's markers break the server's reading of the file.
    fn update(&mut self, diagnostics: &DiagnosticStore, git: &Git) {
        if !self.read_at.changed((diagnostics.revision(), git.revision())) {
            return;
        }
        let mut conflicts: Vec<(FilePath, usize)> = (git.conflicted())
            .flat_map(|(path, lines)| lines.iter().map(move |&line| (path.clone(), line)))
            .collect();
        conflicts.sort();
        let conflicted: HashSet<&str> = conflicts.iter().map(|(path, _)| path.as_str()).collect();
        let mut found: Vec<(&String, &Diagnostic)> = (diagnostics.every_tallied())
            .filter(|(path, _)| !conflicted.contains(path.as_str()))
            .collect();
        found.sort_by(|a, b| (a.0, a.1.start).cmp(&(b.0, b.1.start)));
        let owned = found.into_iter().map(|(path, f)| (path.clone(), f.clone()));
        (self.errors, self.warnings) = owned.partition(|(_, f)| f.error());
        self.conflicts = conflicts;
    }
}

impl Root {
    /// Whether the tally counts a finding for Next Problem and Previous Problem to step to.
    pub(crate) fn has_problems(&self) -> bool {
        let marked = self.marked_table().is_some();
        marked || !self.tally.errors.is_empty() || !self.tally.warnings.is_empty()
    }

    /// Checks the table shown for marked slices and returns its path.
    fn marked_table(&self) -> Option<FilePath> {
        let path = self.window.tabs.active_path()?;
        self.extensions.notebook.marks_table(path).then(|| path.clone())
    }

    /// Selects the next finding that the tally counts after the caret, or the one before it unless `forward`.
    ///
    /// The findings go in order of their file and their place, and wrap at the ends. A finding in another file opens
    /// that file. The finding's card stays up until the selection changes.
    ///
    /// In a table with slices marked, it selects the next of their cells instead.
    pub(crate) fn step_problem(&mut self, forward: bool) {
        if let Some(path) = self.marked_table() {
            return self.extensions.notebook.step_table(&path, forward);
        }
        let Root { window, extensions, tally, .. } = self;
        tally.update(&window.diagnostics, &extensions.git);
        let mut found: Vec<&(String, Diagnostic)> =
            tally.errors.iter().chain(&tally.warnings).collect();
        found.sort_by(|a, b| (&a.0, a.1.start).cmp(&(&b.0, b.1.start)));
        let tab = window.tabs.active_tab();
        let here = tab.map_or("", |tab| tab.path().as_str());
        let doc = tab.and_then(|tab| window.tabs.doc_of(tab));
        let caret = tab.map_or(0, |tab| tab.views.text.selection.0.min(tab.views.text.selection.1));
        // The place of a finding against the caret, as a finding of an earlier file comes before it.
        let order = |(path, d): &&(String, Diagnostic)| match path.as_str().cmp(here) {
            std::cmp::Ordering::Equal => match doc {
                Some(doc) => extensions.servers.char_at(window, doc, d.start).cmp(&caret),
                None => std::cmp::Ordering::Equal,
            },
            other => other,
        };
        let next = match forward {
            true => found.iter().find(|f| order(f).is_gt()).or(found.first()),
            false => found.iter().rev().find(|f| order(f).is_lt()).or(found.last()),
        };
        let Some((path, d)) = next.map(|&f| f.clone()) else { return };
        let span = d.start..d.end;
        self.reveal((FilePath::from(path), span.clone()), false);
        let view = self.window.tabs.active();
        self.window.focus.move_to(view);
        self.problem = view.map(|view| (view, span));
    }

    /// Converts to chars the span of the problem stepped to in `view`, while `selection` still selects it.
    fn problem_span(
        &self,
        view: ViewId,
        doc: &Doc,
        selection: (usize, usize),
    ) -> Option<Range<usize>> {
        let (_, span) = self.problem.as_ref().filter(|(stepped, _)| *stepped == view)?;
        let char_at = |at| self.extensions.servers.char_at(&self.window, doc, at);
        let span = char_at(span.start)..char_at(span.end);
        let low = selection.0.min(selection.1)..selection.0.max(selection.1);
        (low == span).then_some(span)
    }
}

/// Measures the gap between two items of the status line that each lead with their own mark.
fn status_gap(ui: &Ui) -> f32 {
    (ui::theme(ui).gap * 7.0 / 3.0).round() - ui.spacing().item_spacing.x
}

/// Turns `found` into rows of the status line's tally.
fn tally_rows(found: &[(String, Diagnostic)]) -> Vec<Finding<'_>> {
    (found.iter())
        .map(|(path, f)| Finding {
            path: Some(path),
            place: Some(f.start),
            message: &f.why.headline,
        })
        .collect()
}

/// The id of the toast's link that restarts the window.
pub(crate) const RESTART: &str = "restart";

/// The toast of a window that waits for the new build of a restart to open.
pub(crate) const RESTARTING: &str = "Restarting…";

/// Returns whether `event` is a copy, a cut or a paste.
fn is_clipboard_event(event: &egui::Event) -> bool {
    matches!(event, egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_))
}

impl Root {
    /// Sets the window's title to [`window_title`] once it differs from the last one.
    ///
    /// The menu bar keeps the bundle's name, because macOS names the application there and not the window.
    ///
    /// The title is found again only once the folder or file that names the title changes.
    fn retitle(&mut self, ctx: &egui::Context) {
        let window = &self.window;
        let file =
            window.tabs.iter().map(|t| t.path.as_str()).find(|p| paths::untitled(p).is_none());
        let by = window.folders.first().map(PathBuf::as_path).or(file.map(Path::new));
        if self.titled_by.as_ref().is_some_and(|titled| titled.as_deref() == by) {
            return;
        }
        self.titled_by = Some(by.map(Path::to_path_buf));
        let title = window_title(&window.folders, file, self.home.as_deref());
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    /// Drops the window's oldest images while the images of every window exceed [`Limits::image_budget`].
    ///
    /// The images of the tabs go first, since they decode again from their files, and then the terminals' pictures.
    fn trim_images(&mut self, ctx: &egui::Context) {
        let Root { window, extensions, .. } = self;
        let terminals = &mut extensions.terminals;
        let image_bytes = window.image_bytes() + terminals.image_bytes();
        let (id, budget) = (window.id, window.shared.limits.image_budget);
        let over = directory::tally_images(id, image_bytes, budget);
        if over == 0 {
            return;
        }
        let tabs = window.drop_images(ctx, over);
        let freed = tabs + terminals.shed_images(over.saturating_sub(tabs));
        if freed > 0 {
            directory::tally_images(id, image_bytes.saturating_sub(freed), budget);
        }
    }

    /// Offers to restart in the new build, in a toast that stays until it is closed.
    pub(crate) fn offer_restart(&mut self) {
        let message = format!("{} was updated\nRestart to switch to the new build", crate::NAME);
        let restart = ui::Action { label: "Restart".into(), id: RESTART.into() };
        self.window.shared.toasts.push_actions(message, vec![restart]);
    }

    /// Writes the backups of the window's changes, and gives the window to open again after a restart.
    ///
    /// The active file comes last, so that the new build shows it. The terminals go to the new build with their shells
    /// still running.
    pub(crate) fn hand_over(&mut self) -> Result<crate::NewWindow, String> {
        let (docs, limit) = (self.window.tabs.docs(), self.window.shared.limits.save);
        self.extensions.backups.flush(docs, limit).map_err(|why| why.to_string())?;
        let saved = |path: &&str| paths::on_disk(path);
        let open =
            self.window.tabs.iter().filter(|t| !t.gone).map(|t| t.path.as_str()).filter(saved);
        let files: Vec<PathBuf> = open
            .chain(self.window.tabs.active_path().map(FilePath::as_str).filter(saved))
            .map(PathBuf::from)
            .collect();
        // The new build can take the locks on the backups of no folder only once this window lets go of them.
        self.extensions.backups.release();
        let terminals = self.extensions.terminals.carry(&self.window, limit);
        let here = self.extensions.terminals.here.clone();
        let pages = self.extensions.browser.keep(&self.window);
        let popouts = self.window.popped_tabs();
        let deadline = std::time::Instant::now() + limit;
        self.extensions.recents.hand_over(self.window.id, deadline);
        Ok(crate::NewWindow {
            terminals,
            pages,
            popouts,
            here,
            resumes: true,
            ..crate::NewWindow::new(&self.window.folders, &files)
        })
    }

    /// Reclaims the locks and the shells of [`Root::hand_over`].
    pub(crate) fn take_back_handover(&mut self) {
        self.extensions.backups.reclaim();
        self.extensions.recents.take_back();
        self.extensions.terminals.stay(&self.window.ctx);
    }

    /// What a copy, a cut or a paste reads of the window on this frame.
    fn clipping<'a>(&self, ctx: &'a egui::Context) -> Clipping<'a> {
        let path = self.window.tabs.active_path().cloned().unwrap_or_default();
        let clipboard = self.window.shared.platform.clipboard.clone();
        let copy_size = self.window.shared.limits.copy_size;
        Clipping { ctx, focused: self.focused(ctx), path, clipboard, copy_size }
    }

    /// Hands this frame's Copy, Cut and Paste events to the selection that has keyboard focus.
    pub(crate) fn handle_clipboard_events(&mut self, ctx: &egui::Context) {
        let taken = ctx.input_mut(|i| {
            let (taken, rest) =
                std::mem::take(&mut i.events).into_iter().partition(is_clipboard_event);
            i.events = rest;
            taken
        });
        let (mut left, mut results) = (Vec::new(), Vec::new());
        let clipping = self.clipping(ctx);
        match if taken.is_empty() { None } else { self.selection(ctx) } {
            Some(mut selection) => {
                for event in taken {
                    let result = match &event {
                        egui::Event::Copy => selection.copy(&clipping),
                        egui::Event::Cut => selection.cut(&clipping),
                        egui::Event::Paste(text) => selection.paste(&clipping, Some(text)),
                        _ => None,
                    };
                    match result {
                        Some(result) => {
                            results.push((result, matches!(event, egui::Event::Paste(_))))
                        }
                        None => left.push(event),
                    }
                }
            }
            None => left = taken,
        }
        ctx.input_mut(|i| i.events.extend(left));
        for (result, pasted) in results {
            self.apply_clipboard_result(ctx, result, pasted);
        }
    }

    /// Hands the menu's Paste to the selection that has keyboard focus.
    ///
    /// egui pastes only text, so a selection that pastes an image reads the clipboard itself.
    pub(crate) fn paste_from_menu(&mut self, ctx: &egui::Context) -> bool {
        let clipping = self.clipping(ctx);
        let result = self.selection(ctx).and_then(|mut selection| selection.paste(&clipping, None));
        result.map(|result| self.apply_clipboard_result(ctx, result, true)).is_some()
    }

    /// Puts what `result` gives on the clipboard and says how it went in a toast.
    pub(crate) fn apply_clipboard_result(
        &mut self,
        ctx: &egui::Context,
        result: ClipboardResult,
        pasted: bool,
    ) {
        match result {
            ClipboardResult::Copied { content, note: Some(note) } => {
                self.window.shared.copy(ctx, content, note)
            }
            ClipboardResult::Copied { content, note: None } => {
                if let Err(why) = self.window.shared.platform.clipboard.put(ctx, content) {
                    self.window.shared.toasts.push(copied(Err(why)));
                }
            }
            ClipboardResult::Handled => {}
            ClipboardResult::Failed(why) if pasted => {
                self.window.shared.toasts.push(not_pasted(&why))
            }
            ClipboardResult::Failed(why) => self.window.shared.toasts.push(copied(Err(why))),
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod two_windows;

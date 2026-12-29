//! The table of the window's commands.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{PoisonError, RwLock};

use egui::{Context, Key, KeyboardShortcut, Modifiers};

use super::{Root, STANDARD, SettingsFile, primary};
use crate::features::files::explorer;
use crate::features::lsp::Server;
use crate::features::palette::Picker;
use crate::features::runner::Runner;
use crate::features::search::workspace::SEARCH;
use crate::features::terminal::Terminals;
use crate::filetype::Spec;
use crate::focus::ViewId;
use crate::system::clipboard::Content;
use crate::system::preferences::{KEYBOARD, Keys, PREFERENCES};
use crate::views::RunOutputAction;
use crate::views::hex::Binary;
use crate::views::preview::Preview;
use crate::workspace::FilePath;
use crate::workspace::paths;

/// The target that a caller names when it raises a command.
#[derive(Clone, Copy)]
pub(crate) enum On<'a> {
    /// The tab that the focused pane shows, from the keys, the bar, the palette and the welcome page.
    Shown,
    /// A tab's view.
    View(ViewId),
    /// A row of the tree, from its menu, the clipboard or the keys while the tree has them.
    Row(&'a str),
}

/// The run of a row's command.
#[derive(Clone, Copy)]
pub(crate) enum Run {
    /// Whether the command runs on the window, and its run.
    Window(fn(&Root) -> bool, fn(&mut Root, &Context)),
    /// Whether the bar shows a view's command, whether it runs and its run.
    View(Option<ViewFn>, ViewFn, fn(&mut Root, &Context, Command, ViewId)),
    /// Whether the command runs on a path.
    Path(fn(&Root, Command, &str) -> bool, fn(&mut Root, &Context, Command, &str)),
    /// The run of a command of the window that a row's menu also raises on the row's path.
    Row(fn(&mut Root, &Context, Option<&str>)),
}

type ViewFn = fn(&Root, Command, ViewId) -> bool;

/// A row of [`COMMANDS`], with the name, keys and menu that the palette, the bar and the keys show, and the run.
pub(crate) struct CommandSpec {
    pub(crate) name: &'static str,
    /// Its shortcuts.
    pub(crate) keys: &'static [KeyboardShortcut],
    /// The words besides the name that find the command in the palette.
    pub(crate) keywords: &'static str,
    /// Whether it acts on an image.
    pub(crate) image: bool,
    /// The command's menu in the bar and its place there.
    pub(crate) menu: Option<(&'static str, u8)>,
    /// Whether the bar shows the command at all.
    pub(crate) applies: Option<fn(&Root) -> bool>,
    pub(crate) run: Run,
}

impl CommandSpec {
    const fn new(name: &'static str) -> CommandSpec {
        CommandSpec {
            name,
            keys: &[],
            keywords: "",
            image: false,
            menu: None,
            applies: None,
            run: Run::Window(|_| true, |_, _| {}),
        }
    }
    const fn keys(self, keys: &'static [KeyboardShortcut]) -> CommandSpec {
        CommandSpec { keys, ..self }
    }
    const fn keywords(self, keywords: &'static str) -> CommandSpec {
        CommandSpec { keywords, ..self }
    }
    const fn menu(self, title: &'static str, place: u8) -> CommandSpec {
        CommandSpec { menu: Some((title, place)), ..self }
    }
    /// Marks it as a command on an image.
    const fn image(self) -> CommandSpec {
        let offers: ViewFn = |w, command, view| w.window.view_runs(command, view).is_some();
        let run = Run::View(Some(offers), |_, _, _| false, |_, _, _, _| {});
        CommandSpec { image: true, run, ..self }
    }
    /// Marks it as a command that shows a text in one of its views.
    const fn preview(self) -> CommandSpec {
        let run = |w: &mut Root, _: &_, command, view| w.window.show_view(command, view);
        let offers = |w: &Root, command, view| w.window.offers_preview(command, view);
        CommandSpec { run: Run::View(Some(offers), offers, run), ..self }
    }
    /// Marks a command that switches a file between the hex view and the view of the file's type.
    const fn bytes(self) -> CommandSpec {
        let run =
            |w: &mut Root, ctx: &Context, command, view| w.window.switch_bytes(ctx, command, view);
        let offers = |w: &Root, command, view| w.window.switches_bytes(command, view);
        CommandSpec { run: Run::View(Some(offers), offers, run), ..self }
    }
    /// Makes the command run on the window at any time.
    const fn window(self, run: fn(&mut Root, &Context)) -> CommandSpec {
        CommandSpec { run: Run::Window(|_| true, run), ..self }
    }
    const fn applies(self, applies: fn(&Root) -> bool) -> CommandSpec {
        CommandSpec { applies: Some(applies), ..self }
    }
    const fn run(self, run: Run) -> CommandSpec {
        CommandSpec { run, ..self }
    }
}

impl Command {
    /// Returns its row of [`COMMANDS`].
    pub(crate) fn spec(self) -> &'static CommandSpec {
        &COMMANDS[self as usize]
    }

    /// Its shortcuts.
    pub(crate) fn keys(self) -> Spec<[KeyboardShortcut]> {
        let published = KEYS.read().unwrap_or_else(PoisonError::into_inner);
        published.get(self as usize).cloned().unwrap_or(Spec::Builtin(self.spec().keys))
    }

    pub(crate) fn area(self) -> Area {
        match () {
            () if self.spec().image => Area::Image,
            () if super::bar::rows_only().any(|command| command == self) => Area::Tree,
            () => Area::Window,
        }
    }

    /// Finds the command that `keyboard.json` calls `id`.
    pub(crate) fn parse(id: &str) -> Option<Command> {
        Command::ALL.iter().copied().find(|command| command.id() == id)
    }

    /// The name without its ellipsis.
    pub(crate) fn title(self) -> &'static str {
        self.spec().name.trim_end_matches('…')
    }

    /// Its name in `keyboard.json`, such as `go-to-line`.
    pub(crate) fn id(self) -> String {
        crate::system::preferences::stem(self.title())
    }
}

/// The shortcuts of each command after `keyboard.json`, in the order of [`COMMANDS`].
static KEYS: RwLock<Vec<Spec<[KeyboardShortcut]>>> = RwLock::new(Vec::new());

/// Publishes the keys of `keyboard` in place of the builtin ones.
///
/// A key that a person gives to a command no longer runs the command of the same [`Area`] that has the key builtin.
pub(crate) fn publish_keys(keyboard: &BTreeMap<String, Keys>) {
    let published = resolve_keys(keyboard);
    *KEYS.write().unwrap_or_else(PoisonError::into_inner) = published;
}

/// Resolves the shortcuts of each command over `keyboard`, in the order of [`COMMANDS`].
pub(crate) fn resolve_keys(keyboard: &BTreeMap<String, Keys>) -> Vec<Spec<[KeyboardShortcut]>> {
    let custom_keys = |command: &Command| -> Option<Vec<KeyboardShortcut>> {
        let keys = keyboard.get(&command.id())?.each().iter();
        let keys = keys.filter_map(|key| ui::shortcut::parse(key).ok());
        Some(keys.filter(|key| command.refusal(key).is_none()).collect())
    };
    let custom_keys: Vec<Option<Vec<_>>> = Command::ALL.iter().map(custom_keys).collect();
    let taken = |area: Area, key: &KeyboardShortcut| {
        let mut others = Command::ALL.iter().zip(&custom_keys);
        others.any(|(other, keys)| {
            other.area() == area && keys.as_ref().is_some_and(|keys| keys.contains(key))
        })
    };
    let keys = |(command, custom): (&Command, &Option<Vec<KeyboardShortcut>>)| {
        let builtin = command.spec().keys;
        match custom {
            Some(keys) => Spec::Custom(keys.as_slice().into()),
            None if builtin.iter().any(|key| taken(command.area(), key)) => {
                let left = builtin.iter().filter(|key| !taken(command.area(), key));
                Spec::Custom(left.copied().collect())
            }
            None => Spec::Builtin(builtin),
        }
    };
    Command::ALL.iter().zip(&custom_keys).map(keys).collect()
}

/// The keys that the text or the platform takes before any command.
const RESERVED: &[(KeyboardShortcut, &str)] = &[
    (primary(NONE, Key::F), "Find"),
    (
        if cfg!(target_os = "macos") {
            primary(NONE, Key::G)
        } else {
            KeyboardShortcut::new(NONE, Key::F3)
        },
        "Find Next",
    ),
    (primary(NONE, Key::Slash), "Toggle Comment"),
    (KeyboardShortcut::new(NONE, Key::F12), "Go to Definition"),
    (KeyboardShortcut::new(Modifiers::CTRL, Key::Space), "Show Completions"),
];

/// The reason that a key is invalid for a command.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Refusal {
    Unmodified,
    /// The text or the platform takes the key first, for the action named.
    Reserved(&'static str),
}

impl Command {
    pub(crate) fn refusal(self, key: &KeyboardShortcut) -> Option<Refusal> {
        if ui::shortcut::types(key) {
            return Some(Refusal::Unmodified);
        }
        reserved(key).filter(|_| self.area() == Area::Window).map(Refusal::Reserved)
    }
}

/// Names the action that takes `key` before any command.
fn reserved(key: &KeyboardShortcut) -> Option<&'static str> {
    let standard =
        STANDARD.iter().find(|(_, _, shortcut, ..)| shortcut == key).map(|(_, name, ..)| *name);
    standard
        .or_else(|| RESERVED.iter().find(|(shortcut, _)| shortcut == key).map(|(_, name)| *name))
}

/// The part of the window where a command's keys run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Area {
    Window,
    /// The view of an image.
    Image,
    /// The file tree while it has the keys.
    Tree,
}

macro_rules! commands {
    ($(Command::$command:ident = $spec:expr),* $(,)?) => {
        /// A command of the editor, from the palette, the welcome page, the menu bar or a shortcut.
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub(crate) enum Command { $($command,)* }

        impl Command {
            /// Every command, in the order of [`COMMANDS`].
            pub(crate) const ALL: &[Command] = &[$(Command::$command),*];
        }

        /// Each command's row in the order of [`Command`].
        pub(crate) const COMMANDS: &[CommandSpec] = &[$($spec),*];
    };
}

/// The keys of Go to Line….
const GO_TO: &[KeyboardShortcut] = if cfg!(target_os = "macos") {
    &[primary(Modifiers::NONE, Key::Colon), KeyboardShortcut::new(Modifiers::CTRL, Key::G)]
} else {
    &[primary(Modifiers::NONE, Key::G), primary(Modifiers::NONE, Key::Colon)]
};

/// The keys of Move Tab to Other Pane.
const MOVE_TAB: &[KeyboardShortcut] = if cfg!(target_os = "macos") {
    &[primary(Modifiers::CTRL, Key::ArrowRight), primary(Modifiers::CTRL, Key::ArrowLeft)]
} else {
    let keys = Modifiers::CTRL.plus(Modifiers::ALT);
    &[KeyboardShortcut::new(keys, Key::ArrowRight), KeyboardShortcut::new(keys, Key::ArrowLeft)]
};

/// The keys of Toggle Sidebar. macOS uses the key of Finder and Notes.
const TOGGLE_SIDEBAR: &[KeyboardShortcut] = if cfg!(target_os = "macos") {
    &[primary(Modifiers::CTRL, Key::S)]
} else {
    &[primary(NONE, Key::B)]
};

/// The keys of Next Tab. macOS reads ⇧⌘] as ⌘}.
const NEXT_TAB: &[KeyboardShortcut] = if cfg!(target_os = "macos") {
    &[
        KeyboardShortcut::new(Modifiers::CTRL, Key::Tab),
        primary(NONE, Key::CloseCurlyBracket),
        primary(Modifiers::ALT, Key::ArrowRight),
    ]
} else {
    &[
        KeyboardShortcut::new(Modifiers::CTRL, Key::Tab),
        KeyboardShortcut::new(Modifiers::CTRL, Key::PageDown),
    ]
};

/// The keys of Previous Tab.
const PREVIOUS_TAB: &[KeyboardShortcut] = if cfg!(target_os = "macos") {
    &[
        KeyboardShortcut::new(Modifiers::CTRL.plus(SHIFT), Key::Tab),
        primary(NONE, Key::OpenCurlyBracket),
        primary(Modifiers::ALT, Key::ArrowLeft),
    ]
} else {
    &[
        KeyboardShortcut::new(Modifiers::CTRL.plus(SHIFT), Key::Tab),
        KeyboardShortcut::new(Modifiers::CTRL, Key::PageUp),
    ]
};

const NONE: Modifiers = Modifiers::NONE;
const SHIFT: Modifiers = Modifiers::SHIFT;
const ZOOM: &str = "image scale magnify 100%";

/// Whether the tab of `view` is a terminal's.
fn terminal(w: &Root, _: Command, view: ViewId) -> bool {
    w.extensions.terminals.is_terminal(&w.window, view)
}

/// Whether the tab shows a text as code, or as a notebook with cells of code.
fn text_shown(w: &Root) -> bool {
    let tabs = &w.window.tabs;
    let Some(tab) = tabs.active_tab() else { return false };
    let doc = tabs.doc_of(tab);
    let notebook = |preview: &Preview| preview.command == Command::ShowNotebook;
    doc.is_some() && tab.shows(doc).is_none_or(notebook)
}

/// Whether the tab shown lists bytes or their fields.
fn bytes_shown(w: &Root) -> bool {
    let view = w.window.tabs.active_tab().and_then(|tab| tab.content.view());
    view.is_some_and(|view| {
        super::downcast::<Binary>(view).is_some() || crate::views::hex::fields::is_fields(view)
    })
}

/// Whether the window has a folder.
fn foldered(w: &Root) -> bool {
    !w.window.folders.is_empty()
}

/// Whether the window has a folder or an open file on disk, either of which Find in Workspace can search.
fn searchable(w: &Root) -> bool {
    foldered(w) || w.window.tabs.docs().any(|doc| paths::on_disk(doc.path()))
}

/// Opens Find in Workspace or the editor's find bar.
///
/// The find bar opens where there is one file and no folder, as a workspace search would repeat it.
fn find_everywhere(w: &mut Root, replacing: bool) {
    let files = w.window.tabs.docs().filter(|doc| paths::on_disk(doc.path())).count();
    match foldered(w) || files > 1 {
        true => w.extensions.search.find(&mut w.window.tabs, &w.window.ctx, replacing),
        false => ui::code::request_find(&w.window.ctx, replacing),
    }
}

/// Whether `on` is on disk and is not a folder of the workspace.
fn clippable(w: &Root, _: Command, on: &str) -> bool {
    explorer::clippable(&w.window.folders, on)
}

/// Cuts or copies by `command` the paths that a row's Cut or Copy on `on` acts on, and says so where it copies.
fn clip(w: &mut Root, ctx: &Context, command: Command, on: &str) {
    let result = w.extensions.explorer.clip(&w.window.folders, on, command == Command::Cut);
    w.apply_clipboard_result(ctx, result, false);
}

/// Copies the path of `on`.
fn copy_path(w: &mut Root, ctx: &Context, command: Command, on: &str) {
    let path = if command == Command::CopyPath { on } else { w.window.relative(on) };
    let path = crate::workspace::paths::native(std::path::Path::new(path));
    w.window.shared.copy(ctx, Content::Text(path.clone()), format!("`{path}`"));
}

/// Whether `on` names one file or folder on disk, other than a folder of the workspace.
fn one(w: &Root, command: Command, on: &str) -> bool {
    clippable(w, command, on) && !w.extensions.explorer.many(on)
}

/// Whether `on` is one file or folder on disk with a name to change.
///
/// The root of a disk has no name.
fn renamable(w: &Root, _: Command, on: &str) -> bool {
    !paths::name(on).is_empty() && paths::on_disk(on) && !w.extensions.explorer.many(on)
}

/// Opens a terminal in the folder of the row `row`, or else where [`Terminals::folder_for`] picks.
fn new_terminal(w: &mut Root, _: &Context, row: Option<&str>) {
    let folder = row.map(std::path::Path::new).and_then(|path| match path.is_dir() {
        true => Some(path),
        false => path.parent().filter(|parent| parent.is_dir()),
    });
    let folder = (folder.map(std::path::Path::to_path_buf))
        .unwrap_or_else(|| Terminals::folder_for(&w.window, &w.extensions.terminals));
    w.extensions.terminals.open(&mut w.window, folder);
}

/// Asks for the name of a new file or folder by `on`.
fn ask_new(w: &mut Root, _: &Context, command: Command, on: &str) {
    w.extensions.explorer.ask_new(&w.window, command, on, false);
}

/// Resolves the started server of the file of `view`.
fn server(w: &Root, view: ViewId) -> Option<&Server> {
    w.extensions.servers.server_of(&w.window, w.window.tabs.path(view)?)
}

/// Whether the file of `view` has a language.
fn has_language(w: &Root, view: ViewId) -> bool {
    w.window.tabs.doc_in(view).is_some_and(|doc| doc.kind().is_some())
}

/// Whether the file of `view` is of a kind with formatters.
fn formats(w: &Root, _: Command, view: ViewId) -> bool {
    let doc = w.window.tabs.doc_in(view).filter(|doc| !paths::read_only(doc.path()));
    doc.and_then(|doc| doc.kind()).is_some_and(|kind| kind.formats())
}

/// Whether the file of `view` has a server that is not missing.
fn served(w: &Root, _: Command, view: ViewId) -> bool {
    server(w, view).is_some_and(|s| s.missing().is_none())
}

/// Opens the folder of the settings with `preferences.json` in a window of its own, or brings the window that has the
/// folder to the front.
fn open_settings(w: &mut Root, ctx: &Context) {
    let folder = crate::system::storage::settings();
    match std::fs::create_dir_all(&folder) {
        Ok(()) => {
            let recent = crate::features::recents::Recent::Workspace(vec![folder.clone()]);
            w.open_recent_with(ctx, &recent, &[folder.join(PREFERENCES)]);
        }
        Err(why) => {
            w.window.shared.toasts.push(Err(format!("Could not open the settings\n{why}")));
        }
    }
}

/// Whether the window has two panes, between which the keys can move.
fn split(w: &Root) -> bool {
    w.window.tabs.panes().len() > 1
}

/// Whether the file of `view` has a server that answers a hover, or a notebook's kernel has the name at the caret.
fn describes(w: &Root, view: ViewId) -> bool {
    let Some(tab) = w.window.tabs.tab_by_id(view) else { return false };
    let Some(doc) = w.window.tabs.doc_of(tab) else { return false };
    let word = crate::features::lsp::hover::caret_word(doc, tab.views.text.selection.1);
    w.extensions.servers.offers_hover(&w.window, tab.path())
        || w.extensions.notebook.valued(doc, &word, None).is_some()
}

/// Whether the caret of `view` is in a block with a key, while the palette is closed.
fn keyed(w: &Root, _: Command, view: ViewId) -> bool {
    !w.extensions.palette.open && Runner::key_at_caret(&w.window, view).is_some()
}

/// Whether the focused pane has another tab to step to.
fn steps(w: &Root) -> bool {
    w.window.tabs.focused_pane().tabs.len() > 1
}

/// Moves the keys to the focused pane's next tab, or to its previous tab unless `forward`.
fn step_tab(w: &mut Root, forward: bool) {
    w.window.tabs.step(forward);
    w.window.focus.move_to(w.window.tabs.active());
}

/// Whether the file of `view` is trusted to fetch from the web.
fn trusted(w: &Root, _: Command, view: ViewId) -> bool {
    w.window.tabs.path(view).is_some_and(|path| w.window.shared.trust().trusts(path))
}

/// Whether the palette offers to trust the file of `view`.
///
/// The offer comes only after "Don't ask", while the file's document leaves out what the document asks for from the web.
fn trustable(w: &Root, _: Command, view: ViewId) -> bool {
    let (shared, path) = (&w.window.shared, w.window.tabs.path(view).map_or("", FilePath::as_str));
    let suppressed = shared.settings.store.state().suppress.trust_web;
    suppressed && shared.images.offers.blocks(path, shared.trust())
}

/// Trusts the file of `view`, or the folder that it is in.
fn trust(w: &mut Root, _: &Context, command: Command, view: ViewId) {
    let Some(path) = w.window.tabs.path(view).cloned() else { return };
    match command {
        Command::TrustFolder => {
            let folder = w.window.folder_of(&path);
            w.window.shared.trust_folder(&folder);
        }
        _ => w.window.shared.trust_file(&path),
    }
}

/// Stops or restarts the server of the file of `view` by `command`.
fn serve(w: &mut Root, _: &Context, command: Command, view: ViewId) {
    w.extensions.servers.serve(&mut w.window, command, view);
}

commands!(
    Command::ShowCommandPalette = CommandSpec::new("Show Command Palette")
        .keys(&[primary(SHIFT, Key::P)])
        .menu("View", 0)
        .window(|w, _| w.extensions.palette.start(">", None)),
    Command::GoToFile = CommandSpec::new("Go to File")
        .keys(&[primary(NONE, Key::P)])
        .menu("View", 1)
        .window(|w, _| w.extensions.palette.start("", None)),
    Command::GoTo = CommandSpec::new("Go to Line…")
        .keys(GO_TO)
        .keywords("jump line column row offset byte position")
        .menu("View", 2)
        .run(Run::View(
            None,
            |w, _, v| w.window.has_places(v),
            |w, _, _, _| w.extensions.palette.start(":", None)
        )),
    Command::Save =
        CommandSpec::new("Save").keys(&[primary(NONE, Key::S)]).menu("File", 20).run(Run::View(
            None,
            |w, _, view| {
                w.window
                    .tabs
                    .doc_in(view)
                    .is_some_and(|doc| paths::untitled(doc.path()).is_some() || doc.dirty())
            },
            |w, ctx, _, view| w.save_or_pick(ctx, view)
        )),
    Command::CloseTab = CommandSpec::new("Close Tab")
        .keys(&[primary(NONE, Key::W)])
        .menu("File", 21)
        .run(Run::View(None, |_, _, _| true, |w, _, _, view| w.ask_close_tab(view))),
    // It asks first while a file of the window has unsaved changes, as the window's close button does.
    Command::CloseWindow = CommandSpec::new("Close Window")
        .keys(&[primary(SHIFT, Key::W)])
        .menu("File", 21)
        .window(|_, ctx| ctx.send_viewport_cmd(egui::ViewportCommand::Close)),
    Command::NewTerminal = CommandSpec::new("New Terminal")
        .keys(&[primary(NONE, Key::T)])
        .keywords("shell console command line prompt zsh bash fish")
        .menu("File", 1)
        .applies(|w| w.window.shared.platform.terminals)
        .run(Run::Row(new_terminal)),
    Command::RestartTerminal = CommandSpec::new("Restart Terminal")
        .keywords("shell reset relaunch")
        .menu("File", 1)
        .run(Run::View(Some(terminal), terminal, |w, _, _, view| w.ask_restart_terminal(view))),
    Command::ChangeShell = CommandSpec::new("Change Shell…")
        .keywords("terminal zsh bash fish settings")
        .menu("File", 1)
        .run(Run::View(Some(terminal), terminal, |w, _, _, _| {
            w.extensions.palette.start("", Some(Picker::Shell))
        })),
    Command::RenameTerminal = CommandSpec::new("Rename Terminal…")
        .keywords("shell title name label")
        .menu("File", 1)
        .run(Run::View(Some(terminal), terminal, |w, ctx, _, view| {
            w.act_on_tab(ctx, crate::features::files::open_tabs::TabAction::Rename(view))
        })),
    Command::ClearTerminal = CommandSpec::new("Clear Terminal")
        .keys(&[primary(NONE, Key::K)])
        .keywords("shell scrollback reset erase")
        .menu("File", 2)
        .run(Run::View(Some(terminal), terminal, |w, _, _, view| {
            w.extensions.terminals.clear(&w.window, view)
        })),
    Command::NewBuffer = CommandSpec::new("New Buffer")
        .keys(&[primary(NONE, Key::N)])
        .menu("File", 0)
        .window(|w, ctx| w.window.new_untitled_with(ctx, "")),
    Command::NewWindow = CommandSpec::new("New Window")
        .keys(&[primary(SHIFT, Key::N)])
        .menu("File", 1)
        .window(|w, _| {
            if let Err(why) = (w.window.shared.platform.new_window)(&[], &[]) {
                w.window.shared.toasts.push(Err(format!("Could not open a new window\n{why}")));
            }
        }),
    // It opens the palette on the commands that change how the editor looks and behaves.
    Command::Settings = CommandSpec::new("Settings…")
        .keys(&[primary(NONE, Key::Comma)])
        .window(|w, _| w.extensions.palette.start(">settings", None)),
    Command::OpenSettings = CommandSpec::new("Open Settings")
        .keywords("preferences config folder files")
        .window(open_settings),
    Command::ChangeLanguageMode = CommandSpec::new("Change Language Mode…")
        .menu("View", 10)
        .keywords("settings")
        .run(Run::View(
            None,
            |w, _, v| w.window.tabs.doc_in(v).is_some(),
            |w, _, _, _| w.extensions.palette.start("", Some(Picker::Language))
        )),
    Command::ChangeLanguageServer = CommandSpec::new("Change Language Server…")
        .menu("View", 13)
        .keywords("lsp switch pick settings")
        .run(Run::View(
            None,
            |w, _, v| has_language(w, v),
            |w, _, _, _| { w.extensions.palette.start("", Some(Picker::Server)) }
        )),
    Command::ChangeFormatter = CommandSpec::new("Change Formatter…")
        .menu("View", 14)
        .keywords("format on save prettier settings")
        .run(Run::View(
            None,
            |w, _, v| has_language(w, v),
            |w, _, _, _| { w.extensions.palette.start("", Some(Picker::Formatter)) }
        )),
    Command::ChangeContext = CommandSpec::new("Change Context…")
        .menu("View", 15)
        .keywords("environment venv virtualenv python root module terraform solution sln")
        .run(Run::View(
            None,
            |w, _, v| crate::features::context::item_card(
                &w.window,
                w.window.tabs.path(v).map_or("", FilePath::as_str)
            )
            .is_some(),
            |w, _, _, _| w.extensions.palette.start("", Some(Picker::Context))
        )),
    Command::ChangeTheme = CommandSpec::new("Change Theme…")
        .menu("View", 11)
        .keywords("settings colors")
        .window(|w, _| w.extensions.palette.start("", Some(Picker::Theme))),
    Command::ChangeDecorations = CommandSpec::new("Change Decorations…")
        .menu("View", 11)
        .keywords(
            "settings typehints type hints inlay look style sunken raised colorful hex fields"
        )
        .window(|w, _| w.extensions.palette.start("", Some(Picker::Decorations))),
    Command::ChangeWorkspaceColor = CommandSpec::new("Change Workspace Color…")
        .menu("Window", 10)
        .keywords("tint hue colour window folder status sidebar settings")
        .applies(|w| !w.window.folders.is_empty() && !w.window.waiting)
        .window(|w, _| {
            w.extensions.recents.tint_target = None;
            w.extensions.palette.start("", Some(Picker::Tint));
        }),
    Command::ChangeShortcuts = CommandSpec::new("Change Shortcuts")
        .keywords("settings keyboard keys keybindings")
        .window(|w, ctx| w.open_settings_file(ctx, SettingsFile::new(KEYBOARD))),
    Command::ToggleWhitespace = CommandSpec::new("Toggle Whitespace")
        .keywords("show hide render invisibles spaces tabs dots arrows settings")
        .menu("View", 19)
        .applies(text_shown)
        .window(|w, _| w.window.shared.settings.toggle_whitespace()),
    Command::ToggleTypeHints = CommandSpec::new("Toggle Type Hints")
        .keywords("show hide inlay hints types parameters names pills settings")
        .menu("View", 20)
        .applies(text_shown)
        .window(|w, _| w.window.shared.settings.toggle_typehints()),
    Command::ToggleStructureMarks = CommandSpec::new("Toggle Structure Marks")
        .keywords("show hide hex fields boxes zebra lens spotlight settings")
        .menu("View", 21)
        .applies(bytes_shown)
        .window(|w, _| w.window.shared.settings.toggle_hex_structure()),
    Command::ToggleLineWrap = CommandSpec::new("Toggle Line Wrap")
        .keywords("word soft wrap long lines scroll sideways horizontally settings")
        .menu("View", 21)
        .applies(text_shown)
        .window(|w, _| w.window.shared.settings.toggle_wrap()),
    Command::ToggleSidebar = CommandSpec::new("Toggle Sidebar")
        .keys(TOGGLE_SIDEBAR)
        .keywords("show hide collapse expand file tree explorer panel")
        .menu("View", 3)
        .run(Run::Window(foldered, |w, _| w.sidebar_hidden = !w.sidebar_hidden)),
    Command::ToggleSidebarTabs = CommandSpec::new("Toggle Tabs in Sidebar")
        .keywords("show hide open files editors terminals list vertical settings")
        .menu("View", 21)
        .window(|w, _| w.window.shared.settings.toggle_sidebar_tabs()),
    Command::FocusFileTree = CommandSpec::new("Focus File Tree")
        .keys(&[primary(SHIFT, Key::E)])
        .run(Run::Window(foldered, |w, _| {
            w.sidebar_hidden = false;
            let (explorer, mut files) = w.files();
            explorer.focus_tree(&mut files)
        })),
    Command::NewFile = CommandSpec::new("New File…")
        .menu("File", 2)
        .run(Run::Path(|w, _, _| foldered(w), ask_new)),
    Command::NewFolder = CommandSpec::new("New Folder…")
        .menu("File", 3)
        .run(Run::Path(|w, _, _| foldered(w), ask_new)),
    Command::Open = CommandSpec::new("Open File/Folder…")
        .keys(&[primary(NONE, Key::O)])
        .menu("File", 10)
        .window(|w, ctx| w.ask_open(ctx)),
    Command::CloseFolder = CommandSpec::new("Close Folder…")
        .menu("File", 11)
        .run(Run::Path(|w, _, _| foldered(w), |w, ctx, _, on| w.close_folder_of(ctx, on))),
    // It has no key, since a window is not a browser's tab.
    Command::ReopenClosedWindow = CommandSpec::new("Reopen Closed Window")
        .menu("File", 13)
        .keywords("restore last window workspace session quit crash")
        .run(Run::Window(Root::reopens, |w, _| w.reopen_closed())),
    // The palette names the file or folder that each of the trust commands acts on.
    Command::ForgetTrust = CommandSpec::new("Forget Trust")
        .keywords("untrust web images scripts allow block")
        .run(Run::View(Some(trusted), trusted, |w, _, _, view| {
            let Some(path) = w.window.tabs.path(view).cloned() else { return };
            w.window.shared.forget_trust(&path);
        })),
    Command::TrustFile = CommandSpec::new("Trust File")
        .keywords("allow web images scripts")
        .run(Run::View(Some(trustable), trustable, trust)),
    Command::TrustFolder = CommandSpec::new("Trust Folder")
        .keywords("allow web images scripts")
        .run(Run::View(Some(trustable), trustable, trust)),
    Command::Cut =
        CommandSpec::new("Cut").keys(&[primary(NONE, Key::X)]).run(Run::Path(clippable, clip)),
    Command::Copy =
        CommandSpec::new("Copy").keys(&[primary(NONE, Key::C)]).run(Run::Path(clippable, clip)),
    Command::Paste = CommandSpec::new("Paste").keys(&[primary(NONE, Key::V)]).run(Run::Path(
        |w, _, on| w.extensions.explorer.pastes(&w.window.shared.platform.clipboard, on),
        |w, _, _, on| {
            let (explorer, mut files) = w.files();
            explorer.paste(&mut files, on);
        }
    )),
    Command::Rename = CommandSpec::new("Rename…").run(Run::Path(renamable, |w, _, _, on| w
        .extensions
        .explorer
        .naming =
        Some((on.into(), paths::name(on).into())))),
    Command::Delete = CommandSpec::new("Delete").keys(&[primary(NONE, Key::Backspace)]).run(
        Run::Path(clippable, |w, _, _, on| w
            .extensions
            .explorer
            .ask_delete((&w.window.tabs, &mut w.window.modal), on))
    ),
    Command::CopyPath = CommandSpec::new("Copy Path").run(Run::Path(
        |w, _, on| !w.extensions.explorer.many(on) && paths::on_disk(on),
        copy_path
    )),
    Command::CopyRelativePath =
        CommandSpec::new("Copy Relative Path").run(Run::Path(one, copy_path)),
    Command::RevealInFinder = CommandSpec::new("Reveal in Finder").run(Run::Path(
        |_, _, on| cfg!(target_os = "macos") && paths::on_disk(on),
        |w, _, _, on| {
            let paths: Vec<_> =
                w.extensions.explorer.targets(on).iter().map(PathBuf::from).collect();
            (w.window.shared.platform.reveal)(&paths)
        }
    )),
    Command::RenameSymbol = CommandSpec::new("Rename Symbol…")
        .keys(&[KeyboardShortcut::new(NONE, Key::F2)])
        .menu("Edit", 0)
        .run(Run::View(
            Some(|w, _, view| w.window.tabs.doc_in(view).is_some()),
            |w, _, view| {
                let on = w.window.tabs.path(view).map_or("", FilePath::as_str);
                w.extensions.servers.offers_rename(&w.window, on)
                    && !server(w, view).is_some_and(Server::indexing)
            },
            |w, _, _, view| w.extensions.servers.ask_rename(&mut w.window.tabs, view)
        )),
    Command::DescribeSymbol = CommandSpec::new("Describe Symbol")
        .keys(&[KeyboardShortcut::new(Modifiers::CTRL.plus(SHIFT), Key::Space)])
        .keywords("hover documentation type info")
        .menu("Edit", 1)
        .run(Run::View(
            Some(|w, _, view| w.window.tabs.doc_in(view).is_some()),
            |w, _, view| describes(w, view),
            |w, ctx, _, view| w.extensions.servers.describe(ctx, &w.window, view)
        )),
    Command::FormatCode = CommandSpec::new("Format Code")
        .keywords("formatter document file prettier rustfmt gofmt ruff black indent tidy")
        .menu("Edit", 2)
        .run(Run::View(Some(formats), formats, |w, _, _, view| {
            if w.extensions.servers.format_code(&mut w.window, view) {
                w.extensions.palette.start("", Some(Picker::Formatter));
            }
        })),
    Command::NextProblem = CommandSpec::new("Next Problem")
        .keys(&[KeyboardShortcut::new(NONE, Key::F8)])
        .keywords("error warning diagnostic finding lint")
        .menu("Edit", 16)
        .run(Run::Window(Root::has_problems, |w, _| w.step_problem(true))),
    Command::PreviousProblem = CommandSpec::new("Previous Problem")
        .keys(&[KeyboardShortcut::new(SHIFT, Key::F8)])
        .keywords("error warning diagnostic finding lint")
        .menu("Edit", 17)
        .run(Run::Window(Root::has_problems, |w, _| w.step_problem(false))),
    // The palette takes ⌘⏎ while it is open, and a notebook runs its cell by the key.
    Command::RunAtCaret = CommandSpec::new("Run at Caret")
        .keys(&[primary(NONE, Key::Enter)])
        .keywords("execute play test key gutter block")
        .menu("Edit", 20)
        .run(Run::View(Some(keyed), keyed, |w, _, _, view| {
            let Some(target) = Runner::key_at_caret(&w.window, view) else { return };
            let reveal =
                w.extensions.runner.pick(&mut w.window, view, target, RunOutputAction::Run);
            w.apply(Some(view), reveal);
        })),
    Command::RunFile = CommandSpec::new("Run File")
        .keywords("execute play build test tests unit whole")
        .menu("Edit", 21)
        .run(Run::View(
            Some(|w, _, view| Runner::file_action(&w.window, view).is_some()),
            |w, _, view| Runner::file_action(&w.window, view).is_some(),
            |w, _, _, view| {
                let Some(target) = Runner::file_action(&w.window, view) else { return };
                let reveal = w.extensions.runner.run_drawn(&mut w.window, view, target);
                w.apply(Some(view), reveal);
            }
        )),
    Command::FindInWorkspace = CommandSpec::new("Find in Workspace")
        .keys(&[primary(SHIFT, Key::F)])
        .menu("Edit", 10)
        .run(Run::Window(searchable, |w, _| find_everywhere(w, false))),
    Command::ReplaceInWorkspace = CommandSpec::new("Replace in Workspace")
        .keys(&[primary(SHIFT, Key::H)])
        .menu("Edit", 11)
        .run(Run::Window(searchable, |w, _| find_everywhere(w, true))),
    Command::PreviousMatch = CommandSpec::new("Previous Match in Workspace")
        .keys(&[KeyboardShortcut::new(SHIFT, Key::F4)])
        .menu("Edit", 13)
        .applies(|w| w.window.tabs.contains(SEARCH))
        .run(Run::Window(
            |w| w.extensions.search.steps(),
            |w, _| w.extensions.search.step(&mut w.window.tabs, false)
        )),
    Command::NextMatch = CommandSpec::new("Next Match in Workspace")
        .keys(&[KeyboardShortcut::new(NONE, Key::F4)])
        .menu("Edit", 12)
        .applies(|w| w.window.tabs.contains(SEARCH))
        .run(Run::Window(
            |w| w.extensions.search.steps(),
            |w, _| w.extensions.search.step(&mut w.window.tabs, true)
        )),
    Command::StopLanguageServer = CommandSpec::new("Stop Language Server")
        .menu("View", 16)
        .run(Run::View(Some(served), |w, _, v| server(w, v).is_some_and(Server::running), serve)),
    Command::RestartLanguageServer = CommandSpec::new("Restart Language Server")
        .menu("View", 17)
        .run(Run::View(Some(served), served, serve)),
    Command::InstallLanguageServer =
        CommandSpec::new("Install Language Server").menu("View", 18).run(Run::View(
            Some(|w, _, view| w
                .extensions
                .servers
                .offers_install(&w.window, w.window.tabs.path(view).map_or("", FilePath::as_str))),
            |w, _, view| w
                .extensions
                .servers
                .installable(&w.window, w.window.tabs.path(view).map_or("", FilePath::as_str)),
            |w, ctx, _, view| {
                let Some(on) = w.window.tabs.path(view).cloned() else { return };
                w.extensions.servers.install_of(ctx, &mut w.window, &on)
            }
        )),
    Command::ShowNotebook = CommandSpec::new("Show as Notebook")
        .keywords("render view cells jupyter")
        .menu("View", 22)
        .preview(),
    Command::ShowTable = CommandSpec::new("Show as Table")
        .keywords("render view grid spreadsheet")
        .menu("View", 23)
        .preview(),
    Command::ShowDocument = CommandSpec::new("Show as Document")
        .keywords("render view preview document markdown tex latex paper")
        .menu("View", 24)
        .preview(),
    Command::ShowImage = CommandSpec::new("Show as Image")
        .keywords("render view image svg")
        .menu("View", 25)
        .preview(),
    Command::ShowCode = CommandSpec::new("Show as Code")
        .keywords("view source raw text markdown csv python notebook svg")
        .menu("View", 26)
        .preview(),
    Command::ShowHex = CommandSpec::new("Show as Hex")
        .keywords("view bytes binary hexadecimal raw open editor")
        .menu("View", 27)
        .bytes(),
    Command::HideHex = CommandSpec::new("Hide Hex")
        .keywords("bytes binary default view image pdf font table render")
        .menu("View", 28)
        .bytes(),
    Command::ActualSize = CommandSpec::new("Actual Size")
        .keys(&[primary(NONE, Key::Num0)])
        .keywords(ZOOM)
        .menu("View", 40)
        .image(),
    Command::ZoomToFit = CommandSpec::new("Zoom to Fit")
        .keys(&[primary(NONE, Key::Num9)])
        .keywords(ZOOM)
        .menu("View", 41)
        .image(),
    // ⌘= is the key that ⌘+ is typed on without Shift.
    Command::ZoomIn = CommandSpec::new("Zoom In")
        .keys(&[primary(NONE, Key::Plus), primary(NONE, Key::Equals)])
        .keywords(ZOOM)
        .menu("View", 42)
        .image(),
    Command::ZoomOut = CommandSpec::new("Zoom Out")
        .keys(&[primary(NONE, Key::Minus)])
        .keywords(ZOOM)
        .menu("View", 43)
        .image(),
    Command::RotateLeft = CommandSpec::new("Rotate Left")
        .keys(&[primary(NONE, Key::L)])
        .menu("View", 50)
        .image()
        .keywords("image photo turn counterclockwise"),
    Command::RotateRight = CommandSpec::new("Rotate Right")
        .keys(&[primary(NONE, Key::R)])
        .menu("View", 51)
        .image()
        .keywords("image photo turn clockwise"),
    Command::FlipHorizontal = CommandSpec::new("Flip Horizontal")
        .keywords("image photo mirror left right")
        .menu("View", 52)
        .image(),
    Command::FlipVertical = CommandSpec::new("Flip Vertical")
        .keywords("image photo mirror upside down top bottom")
        .menu("View", 53)
        .image(),
    // ⌘K crops as in Preview. On text it does nothing.
    Command::CropToSelection = CommandSpec::new("Crop to Selection")
        .keys(&[primary(NONE, Key::K)])
        .keywords("image photo trim cut rectangle")
        .menu("View", 54)
        .image(),
    Command::Select = CommandSpec::new("Select")
        .keywords("image photo markup marquee rectangle pick mark")
        .menu("View", 55)
        .image(),
    Command::Sketch = CommandSpec::new("Sketch")
        .keywords("image photo markup annotate draw pen freehand scribble")
        .menu("View", 56)
        .image(),
    Command::Shape = CommandSpec::new("Shape")
        .keywords("image photo markup annotate draw line arrow rectangle oval")
        .menu("View", 57)
        .image(),
    Command::LineWidth =
        CommandSpec::new("Line Width").keywords("image markup draw thickness stroke").image(),
    Command::LineColor =
        CommandSpec::new("Line Color").keywords("image markup draw stroke colour").image(),
    Command::FillColor =
        CommandSpec::new("Fill Color").keywords("image markup draw shape fill colour").image(),
    Command::OpenPreview = CommandSpec::new("Open Preview")
        .keys(&[primary(SHIFT, Key::V)])
        .menu("View", 30)
        .keywords("render view side beside split markdown document tex paper csv table svg image")
        .run(Run::View(
            Some(|w, _, v| w.window.previews(v)),
            |w, _, v| w.window.previews(v),
            |w, _, _, view| { w.window.open_preview(view) }
        )),
    Command::ShowVariables = CommandSpec::new("Show Variables")
        .menu("View", 33)
        .keywords("notebook kernel names values inspect explorer python data frame")
        .run(Run::View(
            Some(|w, _, v| w.window.has_variables(v)),
            |w, _, v| w.window.has_variables(v),
            |w, _, _, view| { w.window.open_variables(view) }
        )),
    Command::OpenStructure = CommandSpec::new("Open Structure")
        .menu("View", 34)
        .keywords("hex bytes structure fields chunks tree png format parse inspect")
        .run(Run::View(
            Some(|w, _, v| w.window.has_fields(v)),
            |w, _, v| w.window.has_fields(v),
            |w, _, _, view| { w.window.open_fields(view) }
        )),
    Command::SplitRight = CommandSpec::new("Split Right")
        .keys(&[primary(NONE, Key::Backslash)])
        .keywords("pane side beside column")
        .menu("View", 31)
        .run(Run::View(
            None,
            |w, _, view| w.window.splits(view),
            |w, ctx, _, view| w.split_right(ctx, view)
        )),
    Command::FocusLeftPane = CommandSpec::new("Focus Left Pane")
        .keys(&[primary(NONE, Key::Num1)])
        .menu("Window", 0)
        .run(Run::Window(split, |w, _| w.window.focus_pane(0))),
    Command::FocusRightPane = CommandSpec::new("Focus Right Pane")
        .keys(&[primary(NONE, Key::Num2)])
        .menu("Window", 1)
        .run(Run::Window(split, |w, _| w.window.focus_pane(1))),
    Command::NextTab = CommandSpec::new("Next Tab")
        .keys(NEXT_TAB)
        .keywords("switch cycle forward right")
        .menu("Window", 3)
        .run(Run::Window(steps, |w, _| step_tab(w, true))),
    Command::PreviousTab = CommandSpec::new("Previous Tab")
        .keys(PREVIOUS_TAB)
        .keywords("switch cycle back left")
        .menu("Window", 3)
        .run(Run::Window(steps, |w, _| step_tab(w, false))),
    Command::ReopenClosedTab = CommandSpec::new("Reopen Closed Tab")
        .keys(&[primary(SHIFT, Key::T)])
        .keywords("restore undo close last file")
        .menu("File", 12)
        .applies(|w| !w.window.reopenable.is_empty())
        .run(Run::Window(|w| !w.window.reopenable.is_empty(), |w, ctx| w.reopen_closed_tab(ctx))),
    Command::MoveTabToOtherPane =
        CommandSpec::new("Move Tab to Other Pane").keys(MOVE_TAB).menu("Window", 2).run(Run::View(
            None,
            |w, _, view| w.window.moves(view),
            |w, _, _, view| { w.window.tabs.move_across(view) }
        )),
    Command::PopOutTab = CommandSpec::new("Pop Out Tab")
        .menu("Window", 2)
        .keywords("window detach float separate preview variables structure find search table")
        .run(Run::View(
            None,
            |w, _, view| w.window.pops_out(view),
            |w, ctx, _, view| w.pop_out(ctx, view, None, None)
        )),
    Command::DockTab = CommandSpec::new("Dock Tab")
        .keywords("window attach back return preview variables structure find search table")
        .run(Run::View(
            None,
            |w, _, view| w.window.docks(view),
            |w, ctx, _, view| w.dock(ctx, view, None)
        )),
    Command::SwitchBranch = CommandSpec::new("Switch Branch…")
        .menu("View", 12)
        .applies(Root::has_branch)
        .keywords("git checkout branches")
        .run(Run::Window(Root::has_branch, |w, ctx| w.pick_branch(ctx))),
    Command::OpenDiff = CommandSpec::new("Open Diff")
        .menu("View", 35)
        .applies(Root::in_repository)
        .keywords("git changes compare staged unstaged index side by side inline")
        .run(Run::Path(
            |w, _, on| w.extensions.git.diffs(on),
            |w, _, _, on| {
                let Root { window, extensions, .. } = w;
                extensions.git.open_diff(window, on);
            }
        )),
    Command::NextChange = CommandSpec::new("Next Change")
        .menu("Edit", 14)
        .applies(Root::in_repository)
        .keywords("git diff hunk")
        .keys(&[KeyboardShortcut::new(Modifiers::ALT, Key::F5)])
        .run(Run::Window(Root::has_changes, |w, _| w.step_change(true))),
    Command::PreviousChange = CommandSpec::new("Previous Change")
        .menu("Edit", 15)
        .applies(Root::in_repository)
        .keywords("git diff hunk")
        .keys(&[KeyboardShortcut::new(Modifiers::ALT.plus(Modifiers::SHIFT), Key::F5)])
        .run(Run::Window(Root::has_changes, |w, _| w.step_change(false))),
    Command::DiscardChanges = CommandSpec::new("Discard Changes in File")
        .menu("File", 22)
        .applies(Root::in_repository)
        .keywords("git revert reset restore")
        .run(Run::Window(Root::has_unstaged, |w, _| w.ask_discard())),
);

impl Root {
    /// The name that the palette gives `command` where the name says what it acts on.
    pub(crate) fn title(&self, command: Command) -> Option<String> {
        if command == Command::ReopenClosedWindow {
            return Some(self.reopen_title());
        }
        let path = self.window.tabs.active_path()?;
        match command {
            Command::ForgetTrust => match self.window.shared.trust().trusted_by(path)? {
                crate::system::preferences::Grant::File => {
                    Some(format!("Forget Trust in {}", paths::name(path)))
                }
                crate::system::preferences::Grant::Folder(folder) => Some(format!(
                    "Forget Trust in `{}/`",
                    crate::media::images::trust::folder_name(&folder)
                )),
            },
            Command::TrustFile => Some(format!("Trust {}", paths::name(path))),
            Command::TrustFolder => {
                let folder = self.window.folder_of(path);
                Some(format!("Trust `{}/`", crate::media::images::trust::folder_name(&folder)))
            }
            _ => None,
        }
    }

    /// Whether an undo goes to the workspace's history rather than to a document's.
    pub(crate) fn undo_goes_to_workspace(&self, ctx: &Context) -> bool {
        self.undo_target(ctx) == crate::focus::UndoTarget::Workspace
    }

    /// Finds the history that an undo takes back.
    ///
    /// A tab that renders its text takes back the text's edits, while a Preview tab only follows the other pane.
    pub(crate) fn undo_target(&self, ctx: &Context) -> crate::focus::UndoTarget {
        use crate::focus::PageHistory;
        let tab = self.window.tabs.active_tab();
        let edits = tab.and_then(|t| t.content.view()).is_some_and(|v| v.changes().is_some());
        let renders =
            tab.filter(|t| !t.preview_tab).and_then(|t| t.shows(self.window.tabs.doc_of(t)));
        let page = match (edits, renders.is_some()) {
            (true, _) => PageHistory::Image,
            (false, true) => PageHistory::Text,
            (false, false) => PageHistory::Nothing,
        };
        self.focused(ctx).undo_target(page)
    }

    /// Labels the Edit menu's Undo and Redo.
    ///
    /// The workspace's history names both. A step of an open file names only its undo, and only where a change across
    /// files shares it. A text with nothing left to undo names the action that created the file or moved it there.
    pub(crate) fn undo_titles(&self, ctx: &Context) -> [String; 2] {
        let workspace = self.undo_goes_to_workspace(ctx);
        let doc = self.window.tabs.active_path().and_then(|on| self.window.tabs.doc(on));
        [(false, "Undo"), (true, "Redo")].map(|(redo, verb)| {
            let name = match workspace {
                true => self.window.workspace.name(redo),
                false if redo => None,
                false => match doc {
                    Some(doc) if !doc.can_undo() => {
                        self.window.workspace.origin(doc.path()).map(|t| t.before.as_str())
                    }
                    doc => doc
                        .and_then(|d| d.next_id(false))
                        .and_then(|id| self.window.workspace.name_of(id)),
                },
            };
            name.map_or_else(|| verb.to_string(), |name| format!("{verb} {name}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_command_has_a_reserved_key_or_the_key_of_another_where_both_run() {
        let mut seen: Vec<(Area, KeyboardShortcut)> = Vec::new();
        for (command, spec) in Command::ALL.iter().zip(COMMANDS) {
            for key in spec.keys {
                let area = command.area();
                assert!(area != Area::Window || reserved(key).is_none(), "{command:?}");
                assert!(!seen.contains(&(area, *key)), "{command:?}");
                seen.push((area, *key));
            }
        }
    }

    #[test]
    fn no_two_commands_share_a_name() {
        assert_eq!(Command::GoTo.id(), "go-to-line");
        let mut ids: Vec<String> = Command::ALL.iter().map(|command| command.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), Command::ALL.len());
    }

    #[test]
    fn keyboard_json_replaces_a_commands_keys_and_takes_each_from_the_command_that_had_it() {
        let keyboard = BTreeMap::from([
            ("save".to_string(), Keys::One("cmd+alt+s".into())),
            ("go-to-line".to_string(), Keys::Many(vec![])),
            ("show-command-palette".to_string(), Keys::Many(vec!["cmd+p".into(), "nope+k".into()])),
            ("no-such-command".to_string(), Keys::One("cmd+j".into())),
            ("split-right".to_string(), Keys::One("cmd+l".into())),
        ]);
        publish_keys(&keyboard);
        assert_eq!(*Command::Save.keys(), [primary(Modifiers::ALT, Key::S)]);
        assert!(Command::GoTo.keys().is_empty());
        assert_eq!(*Command::ShowCommandPalette.keys(), [primary(NONE, Key::P)]);
        assert!(Command::GoToFile.keys().is_empty(), "its key runs the palette now");
        assert_eq!(
            *Command::RotateLeft.keys(),
            [primary(NONE, Key::L)],
            "an image has its own keys"
        );
        assert_eq!(*Command::NewBuffer.keys(), *Command::NewBuffer.spec().keys);
        publish_keys(&BTreeMap::new());
        assert_eq!(*Command::GoToFile.keys(), *Command::GoToFile.spec().keys);
    }
}

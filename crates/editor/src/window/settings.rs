//! The choices that a person makes in a window and a folder.
//!
//! The [`Store`] keeps them, so that they outlast the window:
//!
//!   - a folder has a server and formatting for every kind;
//!   - a folder without its own takes the one that the files of its project imply, or else the last pick.
//!
//! What a project implies is offered as the default and never saved.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::document::Doc;
use crate::document::diagnostics::Diagnostic;
use crate::filetype::context::{Context, Contexts};
use crate::filetype::{Formatter, FormatterSpec, Formatting, Kind, Server};
use crate::system::preferences::{
    self, Language, NO_SERVER, Preference, Preferences, Problem, SYSTEM_THEME,
};
use crate::system::state::Store;
use crate::system::work::{self, Work};
use crate::system::{Revision, Seen, search_path};
use crate::window::background_cache::BackgroundCache;
use crate::window::drafts::Drafts;
use crate::workspace::FilePath;
use crate::workspace::file_watch::FileWatcher;
use crate::workspace::folders::{self, ServerId};
use lex::lines::Indent;

/// The stem of the language file that keeps the choices for a text of no kind.
const PLAIN_TEXT: &str = "plain-text";

/// The files that a choice is kept for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Scope {
    /// None means plain text.
    pub(crate) kind: Option<Kind>,
    /// None means a file outside every project.
    pub(crate) folder: Option<PathBuf>,
}

impl Scope {
    pub(crate) fn new(kind: impl Into<Option<Kind>>, folder: Option<&Path>) -> Scope {
        Scope { kind: kind.into(), folder: folder.map(Path::to_path_buf) }
    }

    pub(crate) fn from_doc(folders: &[PathBuf], doc: &Doc) -> Scope {
        Scope::new(doc.kind(), folders::project_folder(folders, doc.path(), doc.project()))
    }
}

pub(crate) struct Settings {
    pub(crate) store: Store<Preferences>,
    watcher: FileWatcher,
    opened: Instant,
    /// Whether the first read of the store is stuck, so that servers start without the choices.
    stuck: bool,
    published: Option<Published>,
    /// The theme on screen, which a preview changes.
    theme: String,
    drafts: Drafts,
    /// A new theme that is in use but not saved.
    unsaved_theme: Option<String>,
    /// The choices that the files of each project imply.
    implied: BackgroundCache<(PathBuf, Kind), Language>,
    /// The contexts in each project, by the kind, the project's folder and the folder of a module where they differ by it.
    contexts: BackgroundCache<(Kind, PathBuf, PathBuf), Contexts>,
    /// The read of the system's folders of programs. Servers wait for it.
    system_path: Option<Work<()>>,
    /// The revision of the tabs whose files were last listed to detect their tools.
    tabs_seen: Seen<Revision>,
    /// Whether a context was picked since the tools were last detected.
    picked: bool,
    /// The revision of `implied` and `contexts` whose folders were last given to the workspace's watcher.
    watched: Seen<Revision>,
    /// The revision of the table of file types that the window's documents were last styled by.
    pub(crate) kinds_styled: Seen<Revision>,
}

/// Finds the contexts in `folder` for the files of `dir`.
fn find_contexts(
    context: &Context,
    (folder, dir): (&Path, &Path),
    picked: Option<&Path>,
) -> Contexts {
    let mut contexts = (context.find)(folder, dir);
    let missing = picked.filter(|picked| contexts.place(picked).is_none());
    let other = missing.zip(context.other.as_ref());
    if let Some(candidate) = other.and_then(|(picked, other)| (other.candidate)(folder, picked)) {
        contexts.candidates.push(candidate);
    }
    contexts
}

/// Resolves the folder whose contexts the file at `path` in `folder` has.
fn module(context: &Context, folder: &Path, path: &str) -> PathBuf {
    let dir = Path::new(path).parent().filter(|_| context.by_module);
    dir.unwrap_or(folder).to_path_buf()
}

/// The context of a file as the project's candidates and the person's pick decide it.
pub(crate) struct InContext<'a> {
    pub(crate) context: &'static Context,
    pub(crate) contexts: &'a Contexts,
    /// The place among the candidates of the one in use.
    pub(crate) current: Option<usize>,
    /// Whether the one in use was picked.
    pub(crate) chosen: bool,
    /// The context that was picked and is no longer among the candidates.
    pub(crate) gone: Option<PathBuf>,
}

impl InContext<'_> {
    /// Resolves the folder that the tools run in.
    pub(crate) fn path(&self) -> Option<&Path> {
        Some(self.contexts.candidates.get(self.current?)?.path.as_path())
    }
}

/// The result of the last publish.
/// The preferences with drafts and the theme that the tables of the process were last published from.
static PUBLISHED: std::sync::Mutex<Option<(Arc<Preferences>, String)>> =
    std::sync::Mutex::new(None);

struct Published {
    /// The [`Settings::revision`] published.
    revision: Revision,
    themes: BTreeMap<String, ui::Palette>,
    preference: egui::ThemePreference,
    problems: Vec<Problem>,
}

/// Converts the choice of a kind to the stem of its file.
fn stem(kind: Option<Kind>) -> String {
    kind.map_or_else(|| PLAIN_TEXT.into(), Kind::stem)
}

/// Resolves the theme `name` to egui's preference and its two themes.
///
/// A theme takes the place of the builtin theme of its mode. A missing theme counts as [`SYSTEM_THEME`].
fn look(
    name: &str,
    themes: &BTreeMap<String, ui::Palette>,
) -> (egui::ThemePreference, ui::Theme, ui::Theme) {
    let theme_by_name = |name: &str| themes.get(name).map(ui::Theme::build);
    let (dark, light) = (
        theme_by_name("dark").unwrap_or_else(ui::Theme::dark),
        theme_by_name("light").unwrap_or_else(ui::Theme::light),
    );
    match theme_by_name(name) {
        Some(theme) if theme.is_dark() => (egui::ThemePreference::Dark, theme, light),
        Some(theme) => (egui::ThemePreference::Light, dark, theme),
        None => (egui::ThemePreference::System, dark, light),
    }
}

/// Lints every file of `files` for its first error.
fn problems(files: &Preferences) -> Vec<Problem> {
    let linted = files.texts.iter().filter_map(|(file, text)| {
        let path = crate::system::storage::settings().join(file);
        let path = FilePath::from(path);
        let Some(linter) = Kind::detect(&path, "").and_then(|kind| kind.filetype().lint) else {
            return files.problems.iter().find(|problem| problem.file == *file).cloned();
        };
        let found = linter(&path, &text.lines().collect::<Vec<_>>());
        let error = found.into_iter().find(Diagnostic::error)?;
        Some(Problem { file: file.clone(), at: error.start, why: error.why.headline })
    });
    linted.collect()
}

/// The language server that a kind of file uses.
#[derive(Clone)]
pub(crate) enum Choice {
    Known(Server),
    /// No server, even where the kind knows one.
    Off,
}

impl Choice {
    pub(crate) fn server(self) -> Option<Server> {
        match self {
            Choice::Known(server) => Some(server),
            Choice::Off => None,
        }
    }
}

impl PartialEq for Choice {
    /// Compares servers by name, because no two share one.
    fn eq(&self, other: &Choice) -> bool {
        let name = |choice: &Choice| match choice {
            Choice::Known(server) => Some(server.name),
            Choice::Off => None,
        };
        name(self) == name(other)
    }
}

/// The choices of a store without a file.
impl Default for Settings {
    fn default() -> Settings {
        Settings::new(Store::default())
    }
}

impl Settings {
    /// The choices kept in `store`.
    pub(crate) fn new(store: Store<Preferences>) -> Settings {
        Settings {
            opened: Instant::now(),
            stuck: false,
            store,
            watcher: FileWatcher::default(),
            published: None,
            theme: SYSTEM_THEME.into(),
            drafts: Drafts::default(),
            unsaved_theme: None,
            implied: BackgroundCache::default(),
            contexts: BackgroundCache::default(),
            system_path: None,
            tabs_seen: Seen::default(),
            picked: false,
            watched: Seen::default(),
            kinds_styled: Seen::default(),
        }
    }

    /// Reads the choice that `field` picks for `scope`.
    fn choice_of<T>(&self, scope: &Scope, field: impl Fn(&Language) -> Option<T>) -> Option<T> {
        let (languages, kind) = (&self.store.state().languages, stem(scope.kind));
        languages.choice((&kind, scope.folder.as_deref()), self.implied(scope), field)
    }

    /// The choices that the files of the project of `scope` imply.
    pub(crate) fn implied(&self, scope: &Scope) -> Option<&Language> {
        self.implied.get(&(scope.folder.clone()?, scope.kind?))
    }

    /// Whether the tools of `path` wait until those of its project are detected.
    ///
    /// - A server that reads its context at launch also waits until the contexts are found.
    /// - Every server waits until the system's folders of programs are read.
    pub(crate) fn waits(&self, scope: &Scope, path: &str) -> bool {
        let Some(kind) = scope.kind else { return false };
        if !search_path::ready() && kind.has_tools() {
            return true;
        }
        if scope.folder.is_none() {
            return false;
        }
        let launches = kind.filetype().context.is_some_and(|context| context.launch.is_some());
        self.implied(scope).is_none() || (launches && self.contexts_for(scope, path).is_none())
    }

    /// Detects the tools and contexts of the project of each of `files` that has none yet.
    ///
    /// - With `again`, those of every project are detected, and the last ones are kept until the new ones arrive.
    /// - A kind without markers or programs of its own implies nothing, without a job.
    /// - The jobs that run are polled, and a frame without any does nothing more.
    pub(crate) fn detect_tools(
        &mut self,
        ctx: &egui::Context,
        files: impl Iterator<Item = (Scope, FilePath)>,
        (again, limit): (bool, Duration),
        touched: &BTreeSet<String>,
    ) {
        let again = again || std::mem::take(&mut self.picked) || touched.contains("");
        for (scope, path) in files {
            if !search_path::ready() && scope.kind.is_some_and(Kind::has_tools) {
                let read = search_path::read_once(ctx);
                self.system_path = read.or(self.system_path.take());
            }
            let picked = self.choice_of(&scope, |l| l.context.clone());
            let (Some(kind), Some(folder)) = (scope.kind, scope.folder) else { continue };
            // A change in the project's folder, below it or above it, as in a workspace's, detects them again.
            let related = |touched: &String| {
                let touched = Path::new(touched);
                touched.starts_with(&folder) || folder.starts_with(touched)
            };
            let again = again || touched.iter().any(related);
            let row = kind.filetype();
            if let Some(context) = row.context {
                let dir = module(context, &folder, &path);
                let key = (kind, folder.clone(), dir.clone());
                let picked = picked.map(|picked| folder.join(picked));
                let folder = folder.clone();
                let find = move || find_contexts(context, (&folder, &dir), picked.as_deref());
                self.contexts.start(ctx, key, (again, limit), find);
            }
            if row.markers.is_empty() && row.bins.is_empty() {
                self.implied.settle((folder, kind), Language::default());
            } else {
                let key = (folder.clone(), kind);
                self.implied.start(ctx, key, (again, limit), move || kind.implied(&folder));
            }
        }
        self.implied.poll();
        self.contexts.poll();
    }

    /// Lists the folders whose changes detect the tools of a project again.
    ///
    /// They are the folders of the projects with detected tools, and of the contexts found, as `.venv` is in a
    /// workspace's.
    /// An installed context is left out, since the folder of `/usr` is the whole disk.
    pub(crate) fn watched(&mut self) -> Option<BTreeSet<String>> {
        if !self.watched.changed(self.implied.revision() + self.contexts.revision()) {
            return None;
        }
        let projects = self.implied.iter().map(|((folder, _), _)| folder.as_path());
        let candidates = self.contexts.iter().flat_map(|(_, contexts)| &contexts.candidates);
        let candidates = candidates.filter(|candidate| !candidate.installed);
        let contexts = candidates.filter_map(|candidate| candidate.path.parent());
        Some(projects.chain(contexts).map(|folder| FilePath::from(folder).to_string()).collect())
    }

    /// The contexts last found for the file at `path` of `scope`.
    fn contexts_for(&self, scope: &Scope, path: &str) -> Option<&Contexts> {
        let (kind, folder) = (scope.kind?, scope.folder.clone()?);
        let dir = module(kind.filetype().context?, &folder, path);
        self.contexts.get(&(kind, folder, dir))
    }

    /// Resolves the context of the file at `path` of `scope`.
    ///
    /// - A context that was picked is in use where it is among the candidates.
    /// - Otherwise the one that the project implies is in use.
    /// - A pick that is not among them is gone, unless the candidates differ by module, as Terraform's do.
    pub(crate) fn context(&self, scope: &Scope, path: &str) -> Option<InContext<'_>> {
        let context = scope.kind?.filetype().context?;
        let contexts = self.contexts_for(scope, path)?;
        let picked = self.choice_of(scope, |l| l.context.clone());
        let picked =
            picked.zip(scope.folder.as_deref()).map(|(picked, folder)| folder.join(picked));
        let place = picked.as_deref().and_then(|picked| contexts.place(picked));
        let gone = picked.filter(|_| place.is_none() && !context.by_module);
        let current = place.or(contexts.implied);
        Some(InContext { context, contexts, current, chosen: place.is_some(), gone })
    }

    /// Picks `context` for the files of `scope`.
    pub(crate) fn choose_context(&mut self, scope: &Scope, context: Option<&Path>) {
        let Some(folder) = scope.folder.clone() else { return };
        let kind = stem(scope.kind);
        let change = match context {
            Some(context) => {
                let context = Some(context.strip_prefix(&folder).unwrap_or(context).to_path_buf());
                let choices = Language { context, ..Language::default() };
                Preference::Language { kind, folder: Some(folder), choices }
            }
            None => Preference::ForgetContext { kind, folder },
        };
        self.store.change(change);
        self.picked = true;
    }

    /// Moves the choices and the trust given to the files and folders under `from` to the same paths in `to`.
    pub(crate) fn follow(&mut self, from: &str, to: &str) {
        let moved = |path: &Path| FilePath::from(path).relocated(from, to);
        let state = self.store.state();
        let mut changes = Vec::new();
        for (kind, file) in &state.languages.0 {
            for folder in file.folders.keys() {
                let Some(to) = moved(folder).map(PathBuf::from) else { continue };
                changes.push(Preference::MoveFolder {
                    kind: kind.clone(),
                    from: folder.clone(),
                    to,
                });
            }
        }
        for folder in &state.trust.folders {
            let Some(to) = moved(folder) else { continue };
            changes.push(Preference::ForgetFolder(folder.clone()));
            changes.push(Preference::TrustFolder(to.into()));
        }
        for file in &state.trust.files {
            let Some(to) = moved(Path::new(file)) else { continue };
            changes.push(Preference::ForgetFile(file.clone()));
            changes.push(Preference::TrustFile(to.to_string()));
        }
        changes.into_iter().for_each(|change| self.store.change(change));
    }

    /// Keeps `revision` of the tabs and says whether to list their files.
    ///
    /// They are where the tabs changed since they were last listed, or where a context was picked since.
    pub(crate) fn lists_files(&mut self, revision: Revision) -> bool {
        self.tabs_seen.changed(revision) || self.picked
    }

    /// Sets `choices` for `scope`, and for every folder without its own.
    fn set(&mut self, scope: &Scope, choices: Language) {
        let (kind, folder) = (stem(scope.kind), scope.folder.clone());
        self.store.change(Preference::Language { kind, folder, choices });
    }

    /// Picks the server choice for `scope`.
    pub(crate) fn choice(&self, scope: &Scope) -> Choice {
        let servers = scope.kind.map_or_else(Vec::new, Kind::servers);
        let by_name = |name: String| match name.as_str() {
            NO_SERVER => Some(Choice::Off),
            name => servers.iter().find(|s| s.name == name).cloned().map(Choice::Known),
        };
        let picked = self.choice_of(scope, |l| l.server.clone());
        let default = || servers.first().cloned().map_or(Choice::Off, Choice::Known);
        picked.and_then(by_name).unwrap_or_else(default)
    }

    pub(crate) fn server(&self, scope: &Scope) -> Option<Server> {
        self.choice(scope).server()
    }

    /// Resolves the server of a file, and the id that the server runs under.
    pub(crate) fn serving(
        &self,
        folders: &[PathBuf],
        (path, kind, project): (&str, Option<Kind>, Option<&Path>),
    ) -> Option<(Server, ServerId)> {
        let scope = Scope::new(kind, folders::project_folder(folders, path, project));
        let server = self.server(&scope)?;
        let id = folders::server_id(folders, (path, kind?, server.name), project);
        Some((server, id))
    }

    /// Picks `choice` as the server of `scope`, and as the default of every folder without its own.
    pub(crate) fn choose(&mut self, scope: &Scope, choice: Choice) {
        if self.choice(scope) != choice {
            let server = choice.server().map_or(NO_SERVER, |server| server.name).to_string();
            self.set(scope, Language { server: Some(server), ..Language::default() });
        }
    }

    /// Picks the formatter of `scope`.
    ///
    /// A formatter whose name the kind does not know falls back to the first, and a kind without formatters has none.
    pub(crate) fn formatter(&self, scope: &Scope) -> Option<Formatter> {
        let formatters = scope.kind?.formatters();
        let picked = self.choice_of(scope, |l| l.formatter.clone());
        let by_name = picked.and_then(|name| formatters.iter().find(|f| f.name == name));
        by_name.or(formatters.first()).cloned()
    }

    /// Picks `formatter` for `scope`, and as the default of every folder without its own.
    pub(crate) fn choose_formatter(&mut self, scope: &Scope, formatter: &FormatterSpec) {
        if self.formatter(scope).map(|f| f.name) != Some(formatter.name) {
            let formatter = Some(formatter.name.into());
            self.set(scope, Language { formatter, ..Language::default() });
        }
    }

    /// The indent kept for `scope`, or else the last kept for its kind.
    pub(crate) fn indent(&self, scope: &Scope) -> Option<Indent> {
        self.choice_of(scope, |l| l.indent).map(Indent::from)
    }

    pub(crate) fn set_indent(&mut self, scope: &Scope, indent: Indent) {
        self.set(scope, Language { indent: Some(indent.into()), ..Language::default() });
    }

    /// Whether a save formats a file of `scope`.
    pub(crate) fn format_on_save(&self, scope: &Scope) -> bool {
        let off = self.formatter(scope).is_some_and(|f| matches!(f.formatting, Formatting::Off));
        let formats = scope.kind.is_some_and(Kind::formats) && !off;
        formats && self.loaded() && self.choice_of(scope, |l| l.format_on_save).unwrap_or(true)
    }

    pub(crate) fn set_format_on_save(&mut self, scope: &Scope, on: bool) {
        self.set(scope, Language { format_on_save: Some(on), ..Language::default() });
    }

    /// Whether the code views mark every space and tab.
    pub(crate) fn whitespace(&self) -> bool {
        self.store.state().view.whitespace
    }

    /// Whether the code views show a server's hints.
    pub(crate) fn typehints(&self) -> bool {
        self.store.state().view.typehints
    }

    /// Whether the code views wrap long lines.
    pub(crate) fn wrap(&self) -> bool {
        self.store.state().view.wrap
    }

    pub(crate) fn toggle_whitespace(&mut self) {
        self.store.change(Preference::Whitespace(!self.whitespace()));
    }

    pub(crate) fn toggle_typehints(&mut self) {
        self.store.change(Preference::Typehints(!self.typehints()));
    }

    /// Whether the hex view marks the fields of a file's structure.
    pub(crate) fn hex_structure(&self) -> bool {
        self.store.state().view.hex_structure
    }

    pub(crate) fn toggle_hex_structure(&mut self) {
        self.store.change(Preference::HexStructure(!self.hex_structure()));
    }

    /// Whether the sidebar lists every open tab rather than only the terminals.
    pub(crate) fn sidebar_tabs(&self) -> bool {
        self.store.state().view.sidebar_tabs
    }

    pub(crate) fn toggle_sidebar_tabs(&mut self) {
        self.store.change(Preference::SidebarTabs(!self.sidebar_tabs()));
    }

    pub(crate) fn toggle_wrap(&mut self) {
        self.store.change(Preference::Wrap(!self.wrap()));
    }

    /// Sets the command of the server `name`, or restores the builtin one.
    pub(crate) fn set_server(&mut self, name: &str, command: Option<Vec<String>>) {
        self.store.change(Preference::Server { name: name.into(), command });
    }

    /// Adds the server `name` to those of the kind of `scope`, and picks it.
    pub(crate) fn add_server(&mut self, scope: &Scope, name: &str) {
        let servers = scope.kind.map_or_else(Vec::new, Kind::servers);
        let mut servers: Vec<String> =
            servers.iter().map(|server| preferences::stem(server.name)).collect();
        if !servers.iter().any(|server| server == name) {
            servers.push(name.into());
            self.store.change(Preference::Servers { kind: stem(scope.kind), servers });
        }
        self.set(scope, Language { server: Some(name.into()), ..Language::default() });
    }

    /// Sets the command of the formatter `name`, or restores the builtin one where it is none.
    pub(crate) fn set_formatter(&mut self, name: &str, command: Option<Vec<String>>) {
        self.store.change(Preference::Formatter { name: name.into(), command });
    }

    /// Adds the formatter `name` to those of the kind of `scope`, and picks it.
    pub(crate) fn add_formatter(&mut self, scope: &Scope, name: &str) {
        let formatters = scope.kind.map_or_else(Vec::new, Kind::formatters);
        let mut formatters: Vec<String> =
            formatters.iter().map(|formatter| preferences::stem(formatter.name)).collect();
        if !formatters.iter().any(|formatter| formatter == name) {
            formatters.push(name.into());
            self.store.change(Preference::Formatters { kind: stem(scope.kind), formatters });
        }
        self.set(scope, Language { formatter: Some(name.into()), ..Language::default() });
    }

    pub(crate) fn read_drafts<'a>(&mut self, docs: impl Iterator<Item = &'a Doc>) {
        self.drafts.read(docs);
    }

    /// Names the theme that the window is drawn in.
    pub(crate) fn theme_in_use(&self, ctx: &egui::Context) -> &str {
        match self.theme.as_str() {
            SYSTEM_THEME if ctx.theme() == egui::Theme::Dark => "dark",
            SYSTEM_THEME => "light",
            theme => theme,
        }
    }

    /// Uses the new theme `name` before its file is saved.
    pub(crate) fn try_theme(&mut self, name: &str) {
        self.unsaved_theme = Some(name.into());
    }

    /// Keeps `name` as the theme of this window and of new ones.
    pub(crate) fn keep_theme(&mut self, name: &str) {
        if self.chosen_theme() != name {
            self.store.change(Preference::Theme(name.into()));
        }
    }

    /// Reads the decorations that the window keeps, apart from one that a picker previews.
    pub(crate) fn decorations(&self) -> ui::Decorations {
        self.store.state().decorations
    }

    /// Keeps `decorations` for this window and others.
    pub(crate) fn keep_decorations(&mut self, decorations: ui::Decorations) {
        if self.decorations() != decorations {
            self.store.change(Preference::Decorations(decorations));
        }
    }

    /// Reads the shell that a new terminal starts, or none for the login shell.
    pub(crate) fn shell(&self) -> Option<&str> {
        self.store.state().terminal.shell.as_deref().filter(|shell| !shell.trim().is_empty())
    }

    /// Keeps `shell` as the shell of each new terminal.
    pub(crate) fn choose_shell(&mut self, shell: Option<String>) {
        if self.shell() != shell.as_deref() {
            self.store.change(Preference::Shell(shell));
        }
    }

    /// The theme that the window shows while no other is previewed.
    pub(crate) fn chosen_theme(&self) -> &str {
        self.unsaved_theme.as_deref().unwrap_or(&self.store.state().view.theme)
    }

    /// Lists the choices of a theme, [`SYSTEM_THEME`] first.
    pub(crate) fn themes(&self) -> Vec<String> {
        let themes = self.published.iter().flat_map(|published| published.themes.keys());
        std::iter::once(SYSTEM_THEME.to_string()).chain(themes.cloned()).collect()
    }

    /// Shows the window in the theme `name` without keeping it.
    pub(crate) fn show_theme(&mut self, ctx: &egui::Context, name: &str) {
        let Some(published) = self.published.as_ref().filter(|_| self.theme != name) else {
            return;
        };
        let (preference, dark, light) = look(name, &published.themes);
        ui::install_themes(ctx, dark, light);
        ctx.set_theme(preference);
        self.theme = name.into();
    }

    /// The mode that a new window opens in.
    pub(crate) fn opening_mode(&self) -> egui::ThemePreference {
        look(self.chosen_theme(), &ui::resolve_themes(&self.store.state().themes)).0
    }

    /// Hands each table its files.
    pub(crate) fn publish(&mut self, ctx: &egui::Context) -> (Vec<Problem>, bool) {
        let saved = self.store.state();
        let files = Arc::new(saved.clone().with_drafts(self.drafts.rows()));
        // Closing the file without a save discards the theme.
        match &self.unsaved_theme {
            Some(name) if saved.themes.contains_key(name) => {
                let name = self.unsaved_theme.take().unwrap_or_default();
                self.keep_theme(&name);
            }
            Some(name) if !files.themes.contains_key(name) => self.unsaved_theme = None,
            _ => {}
        }
        let chosen = self.chosen_theme().to_string();
        *work::lock(&PUBLISHED) = Some((Arc::clone(&files), chosen.clone()));
        let mut themes = ui::resolve_themes(&files.themes);
        // The name is reserved for the choice that follows the system.
        themes.remove(SYSTEM_THEME);
        let (preference, dark, light) = look(&chosen, &themes);
        ui::install_themes(ctx, dark, light);
        ui::install_decorations(ctx, files.decorations);
        crate::window::commands::publish_keys(&files.keyboard);
        let kinds_changed = crate::filetype::overlay::publish(&files);
        preferences::publish(&files);
        let mut problems = problems(&files);
        if chosen != SYSTEM_THEME && !themes.contains_key(&chosen) {
            let why = format!("Unknown theme `{chosen}`");
            problems.push(Problem { file: preferences::PREFERENCES.into(), at: (0, 0), why });
        }

        if let Some(root) = self.store.path() {
            self.watcher.watch(self.store.state().files(root), ctx);
        }
        let previewed = self.theme != chosen;
        self.theme = chosen;
        let revision = self.revision();
        let published = Published { revision, themes, preference, problems: problems.clone() };
        if let Some(before) = self.published.replace(published) {
            if previewed || before.preference != preference {
                ctx.set_theme(preference);
            }
            problems.retain(|problem| !before.problems.contains(problem));
        }
        (problems, kinds_changed)
    }

    /// Whether the tables of the process already come from this window's preferences, drafts and theme.
    pub(crate) fn published_here(&self) -> bool {
        let published = work::lock(&PUBLISHED);
        let Some((files, theme)) = published.as_ref() else { return false };
        theme == self.chosen_theme()
            && **files == self.store.state().clone().with_drafts(self.drafts.rows())
    }

    /// Whether the preferences changed since the last publish.
    pub(crate) fn stale(&self) -> bool {
        self.published.as_ref().is_none_or(|published| published.revision != self.revision())
    }

    /// Adopts what the store has read, and has it read again when one of its files changes on disk.
    pub(crate) fn poll(&mut self) {
        if self.watcher.take_changed() {
            self.store.refresh();
        }
        self.store.poll();
    }

    /// Whether the first read went on past `limit`.
    pub(crate) fn gets_stuck(&mut self, ctx: &egui::Context, limit: Duration) -> bool {
        if self.serves() {
            return false;
        }
        let left = limit.saturating_sub(self.opened.elapsed());
        ctx.request_repaint_after(left);
        self.stuck = left.is_zero();
        self.stuck
    }

    /// Whether servers may start.
    pub(crate) fn serves(&self) -> bool {
        self.loaded() || self.stuck
    }

    /// Whether the choices were read.
    pub(crate) fn loaded(&self) -> bool {
        self.store.loaded()
    }

    /// Counts the changes to the choices, so that a feature skips a frame without one.
    pub(crate) fn revision(&self) -> Revision {
        // No count ever goes back, so their sum changes whenever one does.
        self.store.revision()
            + self.drafts.revision()
            + self.implied.revision()
            + self.contexts.revision()
    }
}

/// Converts the stem of a theme to a label, such as `Solarized Dark` for `solarized-dark`.
pub(crate) fn theme_label(name: &str) -> String {
    let word = |word: &str| {
        let mut letters = word.chars();
        letters
            .next()
            .map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
    };
    name.split('-').map(word).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::folder;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    /// Reads the files again, and waits for the change.
    fn refreshed(settings: &mut Settings) {
        let deadline = soon();
        let revision = settings.revision();
        settings.store.refresh();
        while settings.revision() == revision {
            assert!(Instant::now() < deadline, "the change on disk never arrived");
            std::thread::sleep(Duration::from_millis(5));
            settings.store.poll();
        }
    }

    #[test]
    fn a_publish_hands_the_files_to_their_tables_and_a_change_on_disk_reaches_them() {
        let theme =
            |accent: &str| format!("{{\n  // mine\n  \"colors\": {{\"accent\": \"{accent}\"}}\n}}");
        let keyboard = r#"{"save": "cmd+alt+s", "nope": []}"#;
        let files = [("themes/dark.json", &*theme("#112233")), ("keyboard.json", keyboard)];
        let root = folder("settings-publish", &files);
        let ctx = egui::Context::default();
        let mut settings = Settings::new(Store::open(&ctx, root.clone(), soon()));
        let (problems, _) = settings.publish(&ctx);
        assert_eq!(ui::Theme::dark().accent, egui::Color32::from_rgb(0x11, 0x22, 0x33));
        let save = crate::window::primary(egui::Modifiers::ALT, egui::Key::S);
        assert_eq!(*crate::window::Command::Save.keys(), [save]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(settings.publish(&ctx).0.is_empty(), "a problem is told once");
        std::fs::write(root.join("themes/dark.json"), theme("#445566")).unwrap();
        refreshed(&mut settings);
        settings.publish(&ctx);
        assert_eq!(ui::Theme::dark().accent, egui::Color32::from_rgb(0x44, 0x55, 0x66));
    }

    #[test]
    fn a_theme_that_changes_its_mode_on_disk_changes_the_window_and_none_is_called_system() {
        let nord = |mode| format!("{{\"mode\": \"{mode}\"}}");
        let files = [
            ("themes/nord.json", &*nord("dark")),
            ("themes/system.json", "{}"),
            ("preferences.json", r#"{"view": {"theme": "nord"}}"#),
        ];
        let root = folder("settings-mode", &files);
        let ctx = egui::Context::default();
        let mut settings = Settings::new(Store::open(&ctx, root.clone(), soon()));
        ctx.set_theme(settings.opening_mode());
        let (problems, _) = settings.publish(&ctx);
        assert_eq!(settings.themes(), ["system", "dark", "light", "nord"]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        std::fs::write(root.join("themes/nord.json"), nord("light")).unwrap();
        refreshed(&mut settings);
        settings.publish(&ctx);
        assert_eq!(ctx.options(|o| o.theme_preference), egui::ThemePreference::Light);
    }

    #[cfg(unix)]
    #[test]
    fn choices_that_are_read_late_reach_the_window() {
        let root = folder("settings-late", &[]);
        let path = root.join("preferences.json");
        assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
        let ctx = egui::Context::default();
        let now = Instant::now();
        let mut settings = Settings::new(Store::open(&ctx, root.clone(), now));
        settings.publish(&ctx);
        assert!(!settings.gets_stuck(&ctx, Duration::from_secs(60)) && !settings.serves());
        assert!(settings.gets_stuck(&ctx, Duration::ZERO) && settings.serves());
        assert!(!settings.gets_stuck(&ctx, Duration::ZERO));
        assert!(!settings.loaded() && !settings.format_on_save(&Scope::new(Kind::Rust, None)));
        let text = r#"{"view": {"theme": "light", "whitespace": true}}"#;
        std::fs::write(&path, text).unwrap();
        let deadline = soon();
        while !settings.loaded() {
            assert!(Instant::now() < deadline, "the choices never arrived");
            std::thread::sleep(Duration::from_millis(5));
            settings.store.poll();
        }
        settings.poll();
        assert!(settings.whitespace() && settings.stale());
        settings.publish(&ctx);
        assert_eq!(ctx.options(|o| o.theme_preference), egui::ThemePreference::Light);
        assert!(settings.format_on_save(&Scope::new(Kind::Rust, None)));
    }

    #[test]
    fn a_pick_leaves_the_publish_stale_until_the_next_one() {
        let ctx = egui::Context::default();
        let mut settings = Settings::default();
        settings.publish(&ctx);
        assert!(!settings.stale());
        settings.keep_theme("light");
        assert!(settings.stale());
        settings.publish(&ctx);
        assert_eq!(ctx.options(|o| o.theme_preference), egui::ThemePreference::Light);
    }

    #[test]
    fn swift_and_csharp_format_on_save_only_once_a_formatter_is_declared_or_picked() {
        let mut settings = Settings::default();
        for kind in [Kind::Swift, Kind::CSharp] {
            let scope = Scope::new(Some(kind), None);
            assert!(!settings.format_on_save(&scope), "{kind:?}");
            let server = kind.formatters().into_iter().find(|f| f.name == "Language server");
            settings.choose_formatter(&scope, &server.unwrap());
            assert!(settings.format_on_save(&scope), "{kind:?}");
        }
    }

    #[test]
    fn a_kind_uses_its_first_server_until_another_is_chosen() {
        let mut settings = Settings::default();
        assert_eq!(settings.server(&Scope::new(Kind::Python, None)).map(|s| s.name), Some("ty"));
        let pyright = Kind::Python.servers()[1].clone();
        settings.choose(&Scope::new(Kind::Python, None), Choice::Known(pyright));
        assert_eq!(
            settings.server(&Scope::new(Kind::Python, None)).map(|s| s.name),
            Some("pyright")
        );
        settings.choose(&Scope::new(Kind::Python, None), Choice::Off);
        assert!(settings.server(&Scope::new(Kind::Python, None)).is_none());
        assert_eq!(settings.revision().count(), 2);
    }

    #[test]
    fn choosing_the_server_in_use_changes_nothing() {
        let mut settings = Settings::default();
        settings.choose(
            &Scope::new(Kind::Python, None),
            Choice::Known(Kind::Python.servers()[0].clone()),
        );
        assert_eq!(settings.revision(), Revision::default());
        assert!(settings.server(&Scope::new(Kind::Css, None)).is_none());
    }

    #[test]
    fn a_folder_keeps_its_own_pick_and_a_folder_without_one_follows_the_last() {
        let mut settings = Settings::default();
        let (api, web) = (PathBuf::from("/api"), PathBuf::from("/web"));
        settings.choose(
            &Scope::new(Kind::Python, Some(&api)),
            Choice::Known(Kind::Python.servers()[1].clone()),
        );
        settings.choose(&Scope::new(Kind::Python, Some(&web)), Choice::Off);
        assert_eq!(
            settings.server(&Scope::new(Kind::Python, Some(&api))).map(|s| s.name),
            Some("pyright")
        );
        assert!(settings.server(&Scope::new(Kind::Python, Some(Path::new("/new")))).is_none());
        settings.set_format_on_save(&Scope::new(Kind::Python, Some(&api)), false);
        assert!(!settings.format_on_save(&Scope::new(Kind::Python, Some(&api))));
        assert!(
            !settings.format_on_save(&Scope::new(Kind::Python, Some(&web))),
            "web has no choice of its own"
        );
    }

    #[test]
    fn a_project_implies_a_server_over_the_last_pick_but_not_over_its_folders_own() {
        let marker = "[tool.pyrefly]\n";
        let files = [("api/pyproject.toml", marker), ("web/pyproject.toml", marker)];
        let root = folder("settings-implied", &files);
        let (api, web) = (root.join("api"), root.join("web"));
        let ctx = egui::Context::default();
        let mut settings = Settings::default();
        let (api, web) =
            (Scope::new(Kind::Python, Some(&api)), Scope::new(Kind::Python, Some(&web)));
        settings.choose(&web, Choice::Known(Kind::Python.servers()[1].clone()));
        let name = |settings: &Settings, scope| settings.server(scope).map(|s| s.name);
        assert_eq!(name(&settings, &api), Some("pyright"), "the last pick, before detection");
        let deadline = soon();
        let file = (api.clone(), FilePath::from(root.join("api/a.py")));
        while settings.waits(&file.0, &file.1) {
            assert!(Instant::now() < deadline, "the tools were never detected");
            settings.detect_tools(
                &ctx,
                [file.clone()].into_iter(),
                (false, Duration::from_secs(10)),
                &BTreeSet::new(),
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(name(&settings, &api), Some("pyrefly"));
        assert_eq!(name(&settings, &web), Some("pyright"), "web keeps its own pick");
        settings.choose(&api, Choice::Off);
        assert!(settings.server(&api).is_none());
    }

    /// Detects the tools for `file` after changes in `touched`, and waits for every job.
    fn detect_after(settings: &mut Settings, file: &(Scope, FilePath), touched: &[&Path]) {
        let (ctx, deadline) = (egui::Context::default(), soon());
        let limit = Duration::from_secs(10);
        let touched: BTreeSet<String> =
            touched.iter().map(|path| FilePath::from(*path).to_string()).collect();
        let again = touched.is_empty();
        settings.detect_tools(&ctx, [file.clone()].into_iter(), (again, limit), &touched);
        while settings.implied.busy() || settings.contexts.busy() {
            assert!(Instant::now() < deadline, "the tools were never detected");
            std::thread::sleep(Duration::from_millis(5));
            settings.detect_tools(&ctx, std::iter::empty(), (false, limit), &BTreeSet::new());
        }
    }

    fn detect(settings: &mut Settings, file: &(Scope, FilePath)) {
        detect_after(settings, file, &[]);
    }

    #[test]
    fn a_change_that_the_watcher_sees_in_a_project_detects_its_tools_again() {
        let root = folder("settings-watched", &[]);
        let venv = |name: &str| {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("pyvenv.cfg"), "version = 3.12.4\n").unwrap();
        };
        venv(".venv");
        let mut settings = Settings::default();
        let scope = Scope::new(Kind::Python, Some(&root));
        let file = (scope.clone(), FilePath::from(root.join("a.py")));
        let count = |settings: &Settings| {
            settings.context(&scope, &file.1).unwrap().contexts.candidates.len()
        };
        detect(&mut settings, &file);
        let watched = settings.watched().unwrap();
        assert!(watched.contains(&*FilePath::from(&*root)), "{watched:?}");
        venv("venv-ml");
        let sibling = root.with_file_name("sibling");
        detect_after(&mut settings, &file, &[&sibling]);
        assert_eq!(count(&settings), 1, "a change outside the project leaves it");
        detect_after(&mut settings, &file, &[&root]);
        assert_eq!(count(&settings), 2);
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_of_an_installed_python_is_not_watched() {
        let root = folder("settings-installed", &[("project/a.py", ""), ("usr/bin/python3", "")]);
        let project = root.join("project");
        let mut settings = Settings::default();
        let scope = Scope::new(Kind::Python, Some(&project));
        let file = (scope.clone(), FilePath::from(project.join("a.py")));
        settings.choose_context(&scope, Some(&root.join("usr")));
        detect(&mut settings, &file);
        let context = settings.context(&scope, &file.1).unwrap();
        assert_eq!(context.path(), Some(&*root.join("usr")));
        assert!(!settings.watched().unwrap().contains(&*FilePath::from(&*root)));
    }

    #[test]
    fn a_picked_environment_is_kept_in_its_folder_until_it_is_gone_or_reset() {
        let version = "version = 3.12.4\n";
        let files = [(".venv/pyvenv.cfg", version), ("venv-ml/pyvenv.cfg", version)];
        let root = folder("settings-context", &files);
        let mut settings = Settings::default();
        let scope = Scope::new(Kind::Python, Some(&root));
        let file = (scope.clone(), FilePath::from(root.join("a.py")));
        let in_use = |settings: &Settings| {
            let context = settings.context(&scope, &file.1).unwrap();
            let name = |path: &Path| FilePath::from(path.strip_prefix(&root).unwrap());
            (context.path().map(name), context.chosen, context.gone.as_deref().map(name))
        };
        detect(&mut settings, &file);
        assert_eq!(in_use(&settings), (Some(".venv".into()), false, None));
        settings.choose_context(&scope, Some(&root.join("venv-ml")));
        detect(&mut settings, &file);
        assert_eq!(in_use(&settings), (Some("venv-ml".into()), true, None));
        let picked = settings
            .store
            .state()
            .languages
            .choice(("python", Some(&root)), None, |l| l.context.clone());
        assert_eq!(picked, Some(PathBuf::from("venv-ml")), "a pick is kept relative to its folder");
        std::fs::remove_dir_all(root.join("venv-ml")).unwrap();
        detect(&mut settings, &file);
        assert_eq!(in_use(&settings), (Some(".venv".into()), false, Some("venv-ml".into())));
        settings.choose_context(&scope, None);
        detect(&mut settings, &file);
        assert_eq!(in_use(&settings), (Some(".venv".into()), false, None));
    }

    #[test]
    fn a_kept_indent_is_the_folders_own_or_else_the_last_kept_for_the_kind() {
        use lex::lines::Indent;
        let mut settings = Settings::default();
        let (api, web) = (PathBuf::from("/api"), PathBuf::from("/web"));
        assert_eq!(settings.indent(&Scope::new(Some(Kind::Python), Some(&api))), None);
        settings.set_indent(&Scope::new(Some(Kind::Python), Some(&api)), Indent::Spaces(2));
        assert_eq!(
            settings.indent(&Scope::new(Some(Kind::Python), Some(&web))),
            Some(Indent::Spaces(2))
        );
        settings.set_indent(&Scope::new(Some(Kind::Python), Some(&web)), Indent::Tabs);
        assert_eq!(
            settings.indent(&Scope::new(Some(Kind::Python), Some(&api))),
            Some(Indent::Spaces(2))
        );
        assert_eq!(
            settings.indent(&Scope::new(Some(Kind::Python), Some(&web))),
            Some(Indent::Tabs)
        );
        assert_eq!(
            settings.indent(&Scope::new(None, Some(&api))),
            None,
            "plain text keeps its own"
        );
    }
}

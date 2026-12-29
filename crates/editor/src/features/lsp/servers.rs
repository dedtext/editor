//! The state of a window's language servers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ui::code::Related;

use super::dialect::{Dialect, Plain};
use super::{Event, Position, Server, ServerDiagnostic, ServerId};
use crate::document::diagnostics::{Diagnostic, FileDiagnostics};
use crate::document::{DiagnosticStore, Doc, DocId, doc};
use crate::features::lsp::{
    PREPARE_RENAME, RENAME, completion, format, hover, inlay, install, rename, signature,
};
use crate::filetype::Kind;
use crate::focus::ViewId;
use crate::system::Limits;
use crate::system::{Revision, Seen};
use crate::window::{
    Command, Effect, Extension, InContext, Scope, Settings, Tab, Tabs, Tool, Window,
};
use crate::workspace::FilePath;
use crate::workspace::{folders, paths};

/// Seconds that typing pauses before a file's semantic tokens are requested again.
pub(super) const TOKENS_PAUSE: f64 = 0.150;

/// The key under which the language servers write their diagnostics.
pub(crate) const SERVER: &str = "server";

/// The language servers of a window.
#[derive(Default)]
pub(crate) struct LanguageServers {
    /// The servers that have started.
    pub(super) servers: HashMap<ServerId, Server>,
    /// The runs of the commands that install missing servers.
    pub(super) installs: install::Installs,
    /// The server whose definition led to each file outside every folder.
    pub(super) outside: HashMap<FilePath, ServerId>,
    /// Why the last save of each kind's files was not formatted, said once until a save of that kind is formatted.
    pub(super) unformatted: HashMap<Kind, String>,
    /// The `PATH` that the servers' programs were last looked for on.
    search_path: Seen<Option<std::ffi::OsString>>,
    /// The formatting of each text that is under way.
    pub(super) formatting: HashMap<DocId, format::FormatJob>,
    /// The rename of a name that is under way.
    pub(super) renaming: Option<rename::Renaming>,
    pub(super) hover: hover::Hover,
    /// The completions of the word at the caret.
    pub(super) completion: Option<completion::List>,
    /// The signature of the call at the caret.
    pub(super) signing: Option<signature::Signing>,
    /// The hints of each open document that are drawn between its chars.
    pub(super) hints: HashMap<DocId, inlay::Hints>,
    /// What the server of each open document knows of it.
    sync_states: HashMap<DocId, SyncState>,
    /// The revision of the tabs that `sync_states` was last reconciled with.
    reconciled: Seen<Revision>,
    /// The revision of the window's settings that decided which servers run and how each starts.
    settings: Seen<Revision>,
    /// The scopes whose servers wait until the tools of their projects are detected.
    pub(crate) waiting: Vec<(Scope, FilePath)>,
}

/// A document's state as last sent to its server.
#[derive(Default)]
struct SyncState {
    /// The path that the document had at the last sync.
    path: FilePath,
    /// The server that has the document open at `path`.
    server: Option<ServerId>,
    /// The last version that the server was sent.
    sent_version: Option<i32>,
    /// The version of the last request for tokens.
    tokens_version: Option<i32>,
    /// When on egui's clock a change was last sent.
    changed_at: Option<f64>,
    /// The stamp of the last write of the document that was reported to the server.
    saved: doc::Stamp,
}

impl SyncState {
    /// Whether the server has `doc` open at the path and the kind that `doc` has now.
    fn knows(&self, doc: &Doc) -> bool {
        self.path == doc.path() && self.server.as_ref().is_some_and(|id| doc.kind() == Some(id.1))
    }

    /// Closes the document in its server and drops what the servers found at its path.
    fn close(
        &mut self,
        servers: &mut HashMap<ServerId, Server>,
        diagnostics: &mut DiagnosticStore,
    ) {
        if let Some(server) = self.server.take().and_then(|id| servers.get_mut(&id)) {
            server.close(&self.path);
        }
        diagnostics.clear(SERVER, &self.path);
        (self.sent_version, self.tokens_version) = (None, None);
    }
}

impl LanguageServers {
    /// The server `id`, where it has started.
    pub(super) fn server(&self, id: &ServerId) -> Option<&Server> {
        self.servers.get(id)
    }

    pub(super) fn server_mut(&mut self, id: &ServerId) -> Option<&mut Server> {
        self.servers.get_mut(id)
    }

    /// Borrows the text of the open file `path` of `tabs` and its started server.
    pub(super) fn served_mut<'t>(
        &mut self,
        window: &'t Window,
        path: &str,
    ) -> Option<(&'t Doc, &mut Server)> {
        let doc = window.tabs.doc(path)?;
        let id = window.server_id(path)?;
        Some((doc, self.servers.get_mut(&id)?))
    }

    /// Requests the definition of the name at char `at` of `path` from its server.
    pub(crate) fn definition(&mut self, window: &Window, path: &str, at: usize) {
        if let Some((doc, server)) = self.served_mut(window, path) {
            server.definition(doc.path(), doc::position(doc.text(), at, server.utf16));
        }
    }

    #[cfg(test)]
    /// Serves the files of `id` from `server`.
    pub(crate) fn insert_server(&mut self, id: ServerId, server: Server) {
        self.servers.insert(id, server);
    }

    /// Resolves the started server of the file `path` of `tabs`.
    pub(crate) fn server_of(&self, window: &Window, path: &str) -> Option<&Server> {
        self.server(&window.server_id(path)?)
    }

    /// Whether the code of `on` offers Rename Symbol….
    pub(crate) fn offers_rename(&self, window: &Window, on: &str) -> bool {
        self.renaming.is_none()
            && window.workspace.applying.is_none()
            && window.tabs.doc(on).is_some()
            && !paths::library(on)
            && self.server_of(window, on).is_some_and(|s| s.renames().is_some())
    }

    /// Stops or restarts the server of the file of `view` by `command`, forgetting what it said of its files.
    pub(crate) fn serve(&mut self, ctx: &mut Window, command: Command, view: ViewId) {
        let Some(id) = ctx.tabs.path(view).and_then(|path| ctx.server_id(path)) else { return };
        let Some(server) = self.server_mut(&id) else { return };
        match command {
            Command::StopLanguageServer => server.stop(),
            _ => server.restart(),
        }
        self.forget_served(ctx, &id);
    }

    /// Whether the server of the file `path` of `tabs` counts columns in UTF-16 units.
    pub(super) fn utf16(&self, window: &Window, path: &str) -> bool {
        self.server_of(window, path).is_none_or(|s| s.utf16)
    }

    /// Converts `at` to a char of the text of `doc`, counting columns as the server of `doc` counts them.
    pub(crate) fn char_at(&self, window: &Window, doc: &Doc, at: Position) -> usize {
        doc::char_at(doc.text(), at, self.utf16(window, doc.path()))
    }

    /// When on egui's clock a change of the document `id` was last sent to its server.
    pub(super) fn changed(&self, id: DocId) -> Option<f64> {
        self.sync_states.get(&id).and_then(|state| state.changed_at)
    }

    /// Whether the server of the file `path` of `tabs` has been sent the file's current text.
    pub(super) fn synced(&self, tabs: &Tabs, path: &str) -> bool {
        let id = tabs.documents.id(path);
        let doc = id.zip(tabs.doc(path));
        doc.is_some_and(|(id, doc)| self.sent(id, doc) == Some(doc.version()))
    }

    /// Forgets what the editor sent the server `id` about its files.
    ///
    /// The files are opened again once the server starts, and its diagnostics stay until new ones come.
    pub(super) fn forget_served(&mut self, ctx: &mut Window, id: &ServerId) {
        self.forget_rename(&ctx.tabs, id.1);
        let served = |d: &Doc| ctx.server_id(d.path()).as_ref() == Some(id);
        let docs: Vec<_> =
            ctx.tabs.docs_by_id().filter(|(_, d)| served(d)).map(|(i, _)| i).collect();
        for doc_id in docs {
            if let Some(state) = self.sync_states.get_mut(&doc_id) {
                (state.sent_version, state.tokens_version) = (None, None);
            }
            self.hints.remove(&doc_id);
        }
    }

    /// Stores `items` as the server's findings in `version` of `path`.
    ///
    /// A diagnostic is dropped where `dialect`, the server's, says that the file does not keep it.
    pub(super) fn set_diagnostics(
        &self,
        ctx: &mut Window,
        dialect: &dyn Dialect,
        path: FilePath,
        version: i32,
        mut items: Vec<ServerDiagnostic>,
    ) {
        let utf16 = self.utf16(ctx, &path);
        let doc = ctx.tabs.doc(&path);
        for item in doc.is_some().then_some(&mut items).into_iter().flatten() {
            let span = (item.start, item.end, ());
            let code = || {
                let doc = doc?;
                let (range, ()) = doc.regions(version, [span], utf16).pop()?;
                Some(doc.text().get_slice(range)?.to_string())
            };
            dialect.spanned(item, &code);
        }
        let found = items.iter().filter(|i| doc.is_none_or(|doc| dialect.keeps(doc, i)));
        let found = found.map(|d| {
            // The message's first line is its headline, and each later line is a line of its detail.
            let mut lines = d.message.lines().filter(|line| !line.trim().is_empty());
            let headline = lines.next().unwrap_or_default().to_string();
            Diagnostic {
                start: d.start,
                end: d.end,
                severity: d.severity,
                saved: d.saved,
                why: ui::code::Explanation {
                    headline,
                    code_lines: d.code_lines.clone(),
                    detail: lines.map(|line| line.trim_end().to_string()).collect(),
                    related: related(&path, d),
                    code: d.code.clone(),
                    unused: d.unused,
                    deprecated: d.deprecated,
                    chip: true,
                    ..ui::code::Explanation::default()
                },
            }
        });
        let file = FileDiagnostics { version, utf16, tallied: true, found: found.collect() };
        ctx.diagnostics.set(SERVER, &path, file);
    }

    /// Stops the servers of the folder `folder`.
    pub(crate) fn stop_folder(&mut self, folder: &Path) {
        self.servers.retain(|id, _| id.0 != folder);
        self.outside.retain(|_, id| id.0 != folder);
        if self.renamed_path().is_some_and(|path| Path::new(path).starts_with(folder)) {
            self.renaming = None;
        }
    }

    /// Lists the folder of each server.
    #[cfg(test)]
    pub(crate) fn folders(&self) -> Vec<PathBuf> {
        self.servers.keys().map(|id| id.0.clone()).collect()
    }

    /// Stops the servers of the folder `moved` and of each folder inside `moved`.
    pub(crate) fn stop_under(&mut self, moved: &FilePath) {
        let inside = |id: &ServerId| id.0.starts_with(moved.as_path());
        let folders: Vec<PathBuf> =
            self.servers.keys().filter(|id| inside(id)).map(|id| id.0.clone()).collect();
        folders.iter().for_each(|folder| self.stop_folder(folder));
    }

    /// Sends each server what changed in `docs` and requests the tokens owed.
    ///
    /// A document whose path or server changed is closed in the old server, and the diagnostics at the old path are
    /// cleared from `diagnostics`. The document then opens at the new path in the new server.
    pub(crate) fn sync<'d>(
        &mut self,
        ctx: &egui::Context,
        docs: impl Iterator<Item = (DocId, &'d mut Doc)>,
        folders: &[PathBuf],
        (limits, settings): (Limits, &Settings),
        diagnostics: &mut DiagnosticStore,
    ) {
        if !settings.serves() {
            return;
        }
        let now = ctx.input(|i| i.time);
        let settings_changed = self.settings.changed(settings.revision());
        if settings_changed {
            self.respec();
        }
        for (doc_id, doc) in docs {
            let state = self.sync_states.entry(doc_id).or_default();
            // A definition that led to a file outside every folder chose its server before the file opened.
            if state.path.is_empty()
                && let Some(led) = self.outside.remove(doc.path())
            {
                doc.set_project(Some(led.0));
            }
            // A server knows a file by its path, which a buffer does not have. A file that a codec reads is served
            // whole at each change, as its codec serves it. A text past the limit is not served.
            let codec = Kind::codec(doc.path());
            // JSON writes each byte of a text in at most two, unless the text has control characters besides tabs and
            // line ends, so a served text and a reply that carries it whole fit in a message.
            let large = doc.text().len_bytes() > limits.message_size / 2;
            let serving = settings.serving(folders, (doc.path(), doc.kind(), doc.project()));
            let serving = serving.filter(|_| paths::untitled(doc.path()).is_none() && !large);
            let id = serving.as_ref().map(|(_, id)| id);
            if state.path != doc.path() || state.server.as_ref().is_some_and(|s| Some(s) != id) {
                if large && state.server.is_some() {
                    doc.set_tokens(Vec::new());
                }
                state.close(&mut self.servers, diagnostics);
                state.path = doc.path().clone();
                self.hints.remove(&doc_id);
            }
            let Some((spec, id)) = serving else { continue };
            // A server that started before the project's tools are detected would stop if they imply another.
            let scope = Scope::from_doc(folders, doc);
            if !self.servers.contains_key(&id) && settings.waits(&scope, doc.path()) {
                let file = (scope, doc.path().clone());
                if !self.waiting.contains(&file) {
                    self.waiting.push(file);
                    ctx.request_repaint();
                }
                continue;
            }
            // A server that reads its context at launch starts again in a new one.
            let context = settings.context(&scope, doc.path());
            let launched =
                |c: &InContext| c.context.launch.is_some() && (c.chosen || !c.context.own_search);
            let context = context.filter(launched);
            let context = context.as_ref().and_then(InContext::path);
            let start = || Server::start(spec, (id.1, &id.0, context), ctx, limits);
            let server = self.servers.entry(id.clone()).or_insert_with(start);
            server.relaunch(context);
            if !server.ready {
                continue;
            } else if let Some(sent) = state.sent_version.filter(|&sent| sent != doc.version()) {
                let changes = match codec {
                    Some(codec) => vec![(None, (codec.server_text)(&String::from(doc.text())))],
                    None => doc.changes(sent, server.incremental, server.utf16),
                };
                server.change(doc.path(), doc.version(), changes);
                state.changed_at = Some(now);
            } else if state.sent_version.is_none() {
                let text = String::from(doc.text());
                let text = if let Some(codec) = codec { (codec.server_text)(&text) } else { text };
                server.open(doc.path(), doc.version(), text);
                state.server = Some(id.clone());
            }
            state.sent_version = Some(doc.version());
            if std::mem::replace(&mut state.saved, doc.saved_stamp()) != doc.saved_stamp() {
                server.saved(doc.path());
            }
            // Tokens wait for typing to pause, but a text that has none yet asks for them at once.
            let changed = state.changed_at.filter(|_| state.tokens_version.is_some());
            let pause = changed.map_or(0.0, |at| at + TOKENS_PAUSE - now);
            if pause > 0.0 {
                ctx.request_repaint_after(Duration::from_secs_f64(pause));
            } else if state.tokens_version != Some(doc.version())
                && !server.tokens_pending(doc.path())
                && doc.text().len_bytes() <= limits.frame_bytes
            {
                state.tokens_version = Some(doc.version());
                server.tokens(doc.path(), doc.version(), doc.text().clone());
                server.runnables(doc.path(), doc.version());
            }
        }
        // A server that its kind no longer picks stops, once its files are closed there.
        if settings_changed {
            let picked = |id: &ServerId| settings.server(&Scope::new(id.1, Some(&id.0)));
            self.servers.retain(|id, _| picked(id).is_some_and(|server| server.name == id.2));
        }
    }

    /// Starts again each server whose row changed, such as by an edit of its command.
    ///
    /// A change of the folders that are searched starts each server again whose program was missing.
    fn respec(&mut self) {
        // The first frame has no server yet, and so does not build the path.
        if self.servers.is_empty() {
            return;
        }
        if self.search_path.changed(crate::system::search_path::path()) {
            self.servers.values_mut().for_each(Server::search_again);
        }
        for server in self.servers.values_mut() {
            let current = crate::filetype::overlay::server(server.program());
            if let Some(spec) = current.filter(|spec| !spec.same(server.spec())) {
                server.respec(spec);
            }
        }
    }

    /// Tells the server of each file that the editor wrote while the file was not open that the file changed on disk.
    pub(crate) fn tell_written(&mut self, window: &mut Window) {
        let mut served: HashMap<ServerId, Vec<FilePath>> = HashMap::new();
        for path in std::mem::take(&mut window.tabs.documents.written) {
            let kind = Kind::detect(&path, "");
            let serving = window.shared.settings.serving(&window.folders, (&path, kind, None));
            if let Some((_, id)) = serving {
                served.entry(id).or_default().push(path);
            }
        }
        for (id, paths) in served {
            if let Some(server) = self.server_mut(&id) {
                server.written(&paths);
            }
        }
    }

    /// Looks up which version of `doc` its server was last sent.
    pub(crate) fn sent(&self, id: DocId, doc: &Doc) -> Option<i32> {
        self.sync_states
            .get(&id)
            .filter(|state| state.knows(doc))
            .and_then(|state| state.sent_version)
    }

    /// Collects what every server said since the last frame.
    pub(crate) fn events(&mut self, back: bool) -> Vec<(ServerId, Event)> {
        let mut events = Vec::new();
        for (id, server) in self.servers.iter_mut() {
            if back {
                server.retry();
            }
            events.extend(server.events().into_iter().map(|event| (id.clone(), event)));
        }
        events
    }

    /// Applies `event` of the server `id` to the servers' state.
    ///
    /// Returns the effect that the window carries out where the event reaches past them, which is to reveal a place.
    pub(crate) fn handle(
        &mut self,
        ctx: &mut Window,
        id: ServerId,
        event: Event,
    ) -> Option<Effect> {
        match event {
            Event::Diagnostics { path, version, items } => {
                let dialect =
                    self.servers.get(&id).map_or(&Plain as &dyn Dialect, |s| s.spec().dialect);
                // Without a version, they describe the last text that the server was sent.
                let doc_id = ctx.tabs.documents.id(&path);
                let sent = doc_id.zip(ctx.tabs.doc(&path)).and_then(|(id, doc)| self.sent(id, doc));
                self.set_diagnostics(ctx, dialect, path, version.or(sent).unwrap_or(0), items);
            }
            Event::Tokens { path, version, tokens } => {
                let utf16 = self.utf16(ctx, &path);
                if let Some(doc) = ctx.tabs.doc_mut(&path) {
                    let tokens = doc.regions(version, tokens, utf16);
                    doc.set_tokens(tokens);
                }
            }
            Event::Runnables { path, version, items } => {
                let utf16 = self.utf16(ctx, &path);
                if let Some(doc) = ctx.tabs.doc_mut(&path) {
                    doc.set_served(version, items, utf16);
                }
            }
            Event::Settled => self.settled(ctx, &id),
            Event::Definition { path, at } => return self.show_definition(ctx, id, path, at),
            Event::Library { path, at, text } => {
                return Some(show_library(&mut ctx.tabs, (id, path, at, text)));
            }
            Event::NoDefinition => ctx.shared.toasts.push(Ok("No definition found".into())),
            Event::Formatted { path, version, edits } => self.formatted(ctx, &path, version, edits),
            Event::Prepared { path, version, name } => self.prepared(ctx, path, version, name),
            Event::Renamed { path, version, edits } => self.renamed(ctx, path, version, edits),
            Event::Hover { path, range, hover } => {
                self.hovered(ctx, &path, range, hover);
            }
            Event::Completions { path, version, items, incomplete } => {
                self.completed(ctx, &path, version, items, incomplete);
            }
            Event::Resolved { path, version, index, detail, doc } => {
                let doc = match ctx.tabs.doc(&path).and_then(|open| open.kind()) {
                    Some(kind) => kind.docs(&doc),
                    None => doc,
                };
                self.resolved(&path, version, index, detail, doc);
            }
            Event::Hints { path, version, hints } => {
                self.hinted(ctx, &path, version, hints);
            }
            Event::HintsChanged => self.forget_hints(),
            Event::Signature { path, version, help } => self.signed(&path, version, help),
            Event::Failed(why) => ctx.shared.toasts.push(Err(why)),
            Event::Restarted => self.forget_served(ctx, &id),
        }
        None
    }

    /// Requests what runs, the tokens and the hints of the files of the server `id` again.
    fn settled(&mut self, ctx: &Window, id: &ServerId) {
        self.forget_hints();
        let Some(server) = self.servers.get_mut(id) else { return };
        let served = |d: &&Doc| ctx.server_id(d.path()).as_ref() == Some(id);
        for (doc_id, doc) in ctx.tabs.docs_by_id().filter(|(_, d)| served(d)) {
            server.runnables(doc.path(), doc.version());
            let state = self.sync_states.get(&doc_id).filter(|s| s.knows(doc));
            let tokens_version = state.and_then(|s| s.tokens_version);
            if tokens_version.is_some() && !server.tokens_pending(doc.path()) {
                server.tokens(doc.path(), doc.version(), doc.text().clone());
            }
        }
    }

    /// Opens `path` at the definition `at` that the server `id` answered.
    ///
    /// A file that two servers lead to stays with the first. An open file stays with the server that it was opened in.
    fn show_definition(
        &mut self,
        ctx: &Window,
        id: ServerId,
        path: FilePath,
        at: Position,
    ) -> Option<Effect> {
        let open = ctx.tabs.contains(&path);
        if paths::library(&path) && !open {
            // A library class is not on disk, so its text is requested from the server that led to it.
            if let Some(server) = self.servers.get_mut(&id) {
                server.library(&path, at);
            }
            return None;
        }
        if folders::innermost(&ctx.folders, &path).is_none() && !open {
            self.outside.entry(path.clone()).or_insert(id);
        }
        Some(Effect::Reveal { path, at })
    }
}

/// Shows the library class at `path` that the server `id` gave.
///
/// The class's tab is transient, as a definition's tab is, and stays with the server that gave the text.
fn show_library(
    tabs: &mut Tabs,
    (id, path, at, text): (ServerId, FilePath, Position, String),
) -> Effect {
    if !tabs.contains(&path) {
        let mut doc = Doc::new(path.clone(), ropey::Rope::from(text), None);
        doc.choose(Some(id.1));
        doc.set_project(Some(id.0));
        let content = tabs.add_doc(doc);
        tabs.place(Tab::new_transient(path.clone(), content));
    }
    Effect::Reveal { path, at }
}

/// The places that `d` in the file `path` relates to.
///
/// - A place in another file reads `name:line`, with only the file's name, such as `typing.pyi:183`.
/// - A place on another line of the same file reads `line N`.
/// - A place on the line of `d` has no label.
pub(super) fn related(path: &str, d: &ServerDiagnostic) -> Vec<Related> {
    let related = d.related.iter().map(|r| {
        let line = r.at.0 + 1;
        let label = match (r.path == path, r.at.0 == d.start.0) {
            (false, _) => Some(format!("{}:{line}", file_name(&r.path))),
            (true, false) => Some(format!("line {line}")),
            (true, true) => None,
        };
        let at = label.map(|l| (l, r.path.clone(), r.at));
        Related {
            message: r.message.clone(),
            replacements: r.replacements.clone(),
            at: at.map(|(l, p, a)| (l, p.to_string(), a)),
        }
    });
    related.collect()
}

/// Strips the folders from `path`, leaving the name of its file.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

impl LanguageServers {
    /// Shows the log of the server `id` in a read-only tab, and gives the end of the log.
    pub(crate) fn open_log(&self, tabs: &mut Tabs, id: &ServerId) -> Option<Effect> {
        let server = self.server(id)?;
        let path = paths::log(server.program());
        let mut text: String = server.logged().flat_map(|line| [line, "\n"]).collect();
        if text.is_empty() {
            text = "The server has logged nothing.\n".to_string();
        }
        let lines = text.lines().count();
        match tabs.text(&path) {
            Some(mut doc) => doc.reload(text),
            None => {
                let content = tabs.add_doc(Doc::new(path.clone(), ropey::Rope::from(text), None));
                tabs.place(Tab::new_transient(path.clone(), content));
            }
        }
        Some(Effect::Reveal { path, at: (lines, 0) })
    }

    /// Whether the server of `path` starts, works at a task or installs.
    pub(crate) fn busy(&self, window: &Window, path: &str) -> bool {
        let Some(server) = window.server_id(path).and_then(|id| self.server(&id)) else {
            return false;
        };
        if server.missing().is_some() {
            let install = Some(server.spec().install).filter(|install| !install.text().is_empty());
            return self.installs.running(install);
        }
        server.stopped().is_none() && (server.starting() || !server.tasks().is_empty())
    }

    /// Shows the status line's item of the server of `path`, only its dot or ring where `collapsed`.
    ///
    /// It gives what was picked in its popover, and sends a Cancel of a task to the server at once.
    pub(crate) fn item(
        &mut self,
        ui: &mut egui::Ui,
        window: &mut Window,
        path: &str,
        collapsed: bool,
    ) -> Option<Effect> {
        use ui::status::{Pick, State};
        let id = window.server_id(path)?;
        let server = self.server(&id)?;
        let install = Some(server.spec().install).filter(|install| !install.text().is_empty());
        let tasks: Vec<_> = (server.tasks().into_iter())
            .map(|task| ui::status::Task {
                title: &task.title,
                message: task.message.as_deref(),
                percentage: task.percentage,
                cancellable: task.cancellable,
            })
            .collect();
        let line = self.installs.line(install);
        let offer = install.map(|install| (install.text(), self.installs.offer(install, ())));
        let state = match server.stopped() {
            _ if server.missing().is_some() => State::Missing {
                program: server.spec().command.first().unwrap_or(server.program()),
                installing: self.installs.running(install),
                line: line.as_deref(),
                install: offer,
            },
            Some(why) => State::Stopped { why },
            None if server.starting() => State::Starting,
            None if tasks.is_empty() => State::Ready,
            None => State::Working,
        };
        let name = server.program();
        let version = server.version();
        let item = ui::status::Server { name, version, state, tasks: &tasks, collapsed };
        let pick = ui::status::server(ui, name, &item)?;
        match pick {
            Pick::Cancel(at) => {
                let cancelled = self.server_mut(&id)?.cancel_task(at);
                if matches!(cancelled, Some(PREPARE_RENAME | RENAME)) {
                    self.renaming = None;
                }
            }
            Pick::Restart => return Some(Effect::Command(Command::RestartLanguageServer)),
            Pick::Stop => return Some(Effect::Command(Command::StopLanguageServer)),
            Pick::OpenLog => return self.open_log(&mut window.tabs, &id),
            Pick::Install => return Some(Effect::Command(Command::InstallLanguageServer)),
            Pick::Switch => return Some(Effect::Command(Command::ChangeLanguageServer)),
            Pick::Edit => {
                let server = Tool::Server(Some(server.spec().clone()));
                return Some(Effect::Configure(server, String::new()));
            }
        }
        None
    }
}

impl Extension for LanguageServers {
    /// Closes each document that `tabs` no longer has open in its server.
    ///
    /// The diagnostics at the document's path and the formatting of its text go too.
    fn reconcile(&mut self, window: &mut Window) {
        let (tabs, diagnostics) = (&window.tabs, &mut window.diagnostics);
        if !self.reconciled.changed(tabs.revision()) {
            return;
        }
        let open = |id: &DocId| tabs.documents.get(*id).is_some();
        for (_, mut state) in self.sync_states.extract_if(|id, _| !open(id)) {
            state.close(&mut self.servers, diagnostics);
        }
        self.hints.retain(|id, _| open(id));
        self.formatting.retain(|id, _| open(id));
    }

    /// Shows the status line's item of the server of `path`.
    fn status(&mut self, ui: &mut egui::Ui, window: &mut Window, path: &str) -> Option<Effect> {
        self.item(ui, window, path, false)
    }

    /// Stops every server.
    fn exit(&mut self) {
        self.servers.clear();
    }
}

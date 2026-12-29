//! A client of a language server over its stdio.
//!
//! A server is started for a language once a file of it opens. Its replies arrive on a thread of their own and are read
//! by the frame through [`Server::events`], positions left as the server wrote them for the caller to convert.

pub(crate) mod dialect;
pub(crate) mod format;
pub(crate) mod hover;
pub(crate) mod inlay;
pub(crate) mod install;
pub(crate) mod lambdas;
pub(crate) mod rename;
mod servers;
mod signature;

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::Context;
use ropey::Rope;
use serde_json::{Value, json};
use ui::code::{FootPart, Meaning, Severity};

use crate::document::marks::{Semantic, ServerRunnable};
use crate::document::{Config, doc};
use crate::filetype::{self, Kind};
use crate::system::work::{self, Job, Outcome, Stdin, Work};
use crate::system::{Limits, caches};
use crate::workspace::FilePath;
use crate::workspace::folders::ServerId;
use crate::workspace::paths::title;

pub(crate) use servers::LanguageServers;

pub mod completion;
#[cfg(test)]
mod tests;

/// The most lines that the log of a server keeps.
const LOG_LINES: usize = 2000;

/// The first wait before a stopped server starts again.
const RESTART_BACKOFF: Duration = Duration::from_secs(1);

/// The code of the error that a server answers to a method that it does not know.
const METHOD_NOT_FOUND: i64 = -32601;

pub use crate::document::doc::{ContentChange, Position, Replacement};

/// The edits that a workspace edit makes in one file.
pub struct FileEdit {
    /// The file's path from the root.
    pub path: FilePath,
    /// The version of the file that the edits apply to.
    pub version: Option<i32>,
    pub edits: Vec<Replacement>,
}

/// A report from a server that the editor shows.
pub enum Event {
    /// The diagnostics in a file and the version that they describe.
    Diagnostics {
        path: FilePath,
        version: Option<i32>,
        items: Vec<ServerDiagnostic>,
    },
    /// The spans of the semantic tokens that color or define a name, in the requested version of a file.
    Tokens {
        path: FilePath,
        version: i32,
        tokens: Vec<(Position, Position, Semantic)>,
    },
    Definition {
        path: FilePath,
        at: Position,
    },
    /// The server does not know a definition at the requested place.
    NoDefinition,
    /// The text of a library class that a definition led to.
    Library {
        path: FilePath,
        at: Position,
        text: String,
    },
    /// The edits that format the requested version of a file, or why the server would not.
    Formatted {
        path: FilePath,
        version: i32,
        edits: Result<Vec<Replacement>, String>,
    },
    /// The hover documentation of a name in a file.
    Hover {
        path: FilePath,
        range: Option<(Position, Position)>,
        hover: HoverParts,
    },
    /// The thing that can be renamed at a place in a file.
    ///
    /// It is the span of the name and the name that the server offers, or none where the word at the place is renamed.
    Prepared {
        path: FilePath,
        version: i32,
        name: Result<Option<(Position, Position, Option<String>)>, String>,
    },
    /// The edits of a rename that the editor requests in a version of a file, or why the server would not make it.
    Renamed {
        path: FilePath,
        version: i32,
        edits: Result<Vec<FileEdit>, String>,
    },
    /// The runnables in the requested version of a file.
    Runnables {
        path: FilePath,
        version: i32,
        items: Vec<ServerRunnable>,
    },
    /// The completions at a place in the requested version of a file, and whether the list is incomplete.
    Completions {
        path: FilePath,
        version: i32,
        items: Vec<completion::Item>,
        incomplete: bool,
    },
    /// The detail and documentation of the item at `index` of the completions of the requested version of a file.
    Resolved {
        path: FilePath,
        version: i32,
        index: usize,
        detail: String,
        doc: String,
    },
    /// The hints in the requested lines of a version of a file.
    Hints {
        path: FilePath,
        version: i32,
        hints: Vec<inlay::Hint>,
    },
    /// The server requests that the editor fetch every file's hints again.
    HintsChanged,
    /// The signature of the call at the caret in the requested version of a file.
    Signature {
        path: FilePath,
        version: i32,
        help: Option<signature::Signature>,
    },
    /// The server ended the last of the work that it reported, such as loading the project.
    Settled,
    /// The source of a library class that a definition led to could not be shown.
    Failed(String),
    /// The server started again, knowing none of the open files.
    Restarted,
}

pub struct ServerDiagnostic {
    pub start: Position,
    pub end: Position,
    pub severity: Severity,
    pub message: String,
    /// The lines of code that the message sets apart.
    pub code_lines: Vec<ui::code::CodeLine>,
    /// The places that the message relates to, in the order that the server gives them.
    pub related: Vec<Related>,
    /// Whether the diagnostic describes the file as last saved rather than the version that the server stamps.
    pub saved: bool,
    /// The name that the diagnostic reports as not defined anywhere.
    pub undefined_name: Option<String>,
    /// The rule that reported the diagnostic.
    pub code: Option<ui::code::DiagnosticCode>,
    /// Whether the server tags the span as unused code.
    pub unused: bool,
    /// Whether the server tags the span as deprecated code.
    pub deprecated: bool,
}

/// A place that a diagnostic relates to, such as an earlier definition of the name that it is about.
pub struct Related {
    /// The file's path from the root, or its whole path where the file is outside the root.
    pub path: FilePath,
    pub at: Position,
    pub message: String,
    /// The parts of the code that the message suggests putting in.
    pub replacements: Vec<String>,
}

/// The reader of the answer to a request.
type Reader = Box<dyn FnOnce(&mut Server, &Value, &[u32]) -> Option<Event> + Send>;

/// A request in flight.
struct Pending {
    method: &'static str,
    /// The file that the request is about.
    path: FilePath,
    /// When on egui's clock the request gives up, so that a window at rest sees its limit pass.
    due: f64,
    read: Reader,
    /// The event that stands for an answer that does not come in time.
    late: Option<Event>,
    /// The task to show in the status line, if a person requested this.
    task: Option<Task>,
}

/// The methods whose requests are not cancelled once they are late.
const UNCANCELLED: [&str; 4] = ["initialize", "textDocument/hover", RESOLVE, TOKENS];

const DEFINITION: &str = "textDocument/definition";
pub(super) const PREPARE_RENAME: &str = "textDocument/prepareRename";
pub(super) const RENAME: &str = "textDocument/rename";
const TOKENS: &str = "textDocument/semanticTokens/full";
const RESOLVE: &str = "completionItem/resolve";

/// Why a request that a person waits on ended without an answer.
const SILENT: &str = "The language server did not answer";

pub struct Server {
    kind: Kind,
    /// The spec that it was started from.
    spec: filetype::Server,
    root: PathBuf,
    ctx: Context,
    command: Vec<String>,
    /// The environment that its process gets besides the editor's own.
    env: Vec<(String, String)>,
    /// The context that it was launched in.
    context: Option<PathBuf>,
    work: Work<Incoming>,
    /// Each framed message for its stdin, written by a thread of the work.
    input: SyncSender<Vec<u8>>,
    /// Since when its stdin queue has been full.
    full: Option<Instant>,
    started: Instant,
    limits: Limits,
    next: i64,
    /// Each request in flight by id.
    pending: HashMap<i64, Pending>,
    /// Messages written once the server has answered `initialize`.
    queued: Vec<Value>,
    /// Whether the server has answered `initialize`.
    ready: bool,
    /// Whether the server counts columns in UTF-16 units.
    utf16: bool,
    /// Whether the server takes a change as ranges.
    incremental: bool,
    /// The capabilities that it answered `initialize` with.
    capabilities: Value,
    /// The work that the server reports as under way, in order of start.
    progress: Vec<Task>,
    /// The version that it gives of itself in its `serverInfo`.
    version: Option<String>,
    /// The lines of its stderr that the thread reading them has kept since the last frame.
    stderr: Arc<Mutex<Vec<String>>>,
    halt: Option<Halt>,
    /// When the server starts again on egui's clock.
    restart: Option<f64>,
    exits: u32,
    /// The methods that the server answered as unknown.
    unsupported: HashSet<&'static str>,
    /// The lines that the server logged and the requests that failed.
    log: VecDeque<String>,
    /// The lease of the folder of the cache that the server keeps for its project.
    _cache: Option<crate::system::caches::Lease>,
}

/// The id used to cancel a task.
#[derive(PartialEq)]
enum Token {
    /// The server's own `$/progress` token.
    Progress(Value),
    /// The id of a request that the editor sent.
    Request(i64),
}

/// A task in progress on a server.
pub(crate) struct Task {
    token: Token,
    pub(crate) title: String,
    pub(crate) message: Option<String>,
    pub(crate) percentage: Option<u8>,
    /// Whether the server takes a cancel of the task.
    pub(crate) cancellable: bool,
    began: Instant,
}

impl Task {
    /// Updates the message and the percentage of the task from `value`.
    ///
    /// A percentage below the last one is ignored, as the protocol lets a client do, so that progress never goes back.
    fn report(&mut self, value: &Value) {
        if let Some(message) = value["message"].as_str() {
            self.message = Some(message.trim()).filter(|m| !m.is_empty()).map(String::from);
        }
        if let Some(percentage) = value["percentage"].as_u64() {
            self.percentage = self.percentage.max(Some(percentage.min(100) as u8));
        }
    }
}

/// Why a server is not running.
enum Halt {
    /// Stop was chosen, and the server stays stopped until a restart.
    Stop,
    /// Its program is not installed, and the message says which program that is.
    Missing(String),
    /// The server exited or hung for the reason given, and starts again where a restart is due.
    Failed(String),
}

/// The protocol's client capabilities.
fn capabilities() -> Value {
    json!({
        "general": {"positionEncodings": ["utf-32", "utf-16"]},
        "textDocument": {
            "synchronization": {"didSave": true},
            "publishDiagnostics": {
                "relatedInformation": true,
                "tagSupport": {"valueSet": [1, 2]},
                "codeDescriptionSupport": true,
                "versionSupport": true,
            },
            "definition": {},
            "hover": {"contentFormat": ["markdown", "plaintext"]},
            "formatting": {},
            "rename": {"prepareSupport": true},
            "inlayHint": {},
            "signatureHelp": signature::capability(),
            "completion": {
                "completionItem": {
                    "snippetSupport": false,
                    "documentationFormat": ["markdown", "plaintext"],
                    "resolveSupport": {"properties": ["documentation", "detail"]},
                    "labelDetailsSupport": true,
                    "tagSupport": {"valueSet": [1]},
                    "deprecatedSupport": true,
                },
                "contextSupport": true,
            },
            "semanticTokens": {
                "requests": {"full": true},
                "tokenTypes": TOKEN_TYPES.split_whitespace().collect::<Vec<_>>(),
                "tokenModifiers": TOKEN_MODIFIERS.split_whitespace().collect::<Vec<_>>(),
                "formats": ["relative"],
            },
        },
        "workspace": {
            "configuration": true,
            "workspaceFolders": true,
            "workspaceEdit": {"documentChanges": true},
            "inlayHint": {"refreshSupport": true},
        },
        "window": {"workDoneProgress": true},
    })
}

/// Whether the answer `message` says that the server does not know the method asked.
fn unsupported(message: &Value) -> bool {
    message["error"]["code"].as_i64() == Some(METHOD_NOT_FOUND)
}

/// The severity that the protocol numbers `n`.
fn lsp_severity(n: u64) -> Severity {
    match n {
        2 => Severity::Warning,
        3 => Severity::Info,
        4 => Severity::Hint,
        _ => Severity::Error,
    }
}

/// Reads the rule code of the diagnostic `d` and the address of the rule's documentation.
fn diagnostic_code(d: &Value) -> Option<ui::code::DiagnosticCode> {
    let text = match &d["code"] {
        Value::String(text) if !text.is_empty() => text.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let href = d["codeDescription"]["href"].as_str().filter(|href| !href.is_empty());
    Some(ui::code::DiagnosticCode { text, href: href.map(str::to_string) })
}

/// Whether `why` a server or a formatter stopped means that its program is not installed.
///
/// Rustup's proxy of a component that is not installed starts and then exits with its own message.
fn missing(why: &str) -> bool {
    why.ends_with("is not installed")
        || why.contains("error: Unknown binary '")
        || why.contains("help: run `rustup component add ")
}

impl Server {
    /// Starts the server `spec` of `kind` over the folder `root` in `context`, waking `ctx` as it answers.
    pub fn start(
        spec: filetype::Server,
        (kind, root, context): (Kind, &Path, Option<&Path>),
        ctx: &Context,
        limits: Limits,
    ) -> Server {
        let (command, env) = Server::command(&spec, (kind, root, context));
        let command: Vec<&str> = command.iter().map(String::as_str).collect();
        let mut server = Server::run_in(spec, (kind, root, &env), ctx, limits, &command);
        server.context = context.map(Path::to_path_buf);
        server
    }

    /// Resolves the command that runs `spec` over the folder `root`.
    ///
    /// A test build runs a fake in place of a builtin server, unless the test run asks for the real servers.
    fn command(
        spec: &filetype::Server,
        (kind, root, context): (Kind, &Path, Option<&Path>),
    ) -> (Vec<String>, Vec<(String, String)>) {
        #[cfg(test)]
        if let Some(fake) = crate::testing::fake_server(spec) {
            return (fake, Vec::new());
        }
        let launch = kind.launch(context);
        let path = crate::system::search_path::path();
        let mut command = kind.resolve((root, context), &spec.command.to_vec(), path.as_deref());
        command.extend(spec.dialect.arguments(root));
        command.extend(launch.args);
        (command, launch.env)
    }

    /// Starts the program and arguments `command` as the server `spec` of `kind` over the folder `root`.
    #[cfg(test)]
    pub fn run(
        spec: filetype::Server,
        kind: Kind,
        root: &Path,
        ctx: &Context,
        limits: Limits,
        command: &[&str],
    ) -> Server {
        Server::run_in(spec, (kind, root, &[]), ctx, limits, command)
    }

    /// Starts `command` as [`Server::run`] does and adds `env` to the process's environment.
    fn run_in(
        spec: filetype::Server,
        (kind, root, env): (Kind, &Path, &[(String, String)]),
        ctx: &Context,
        limits: Limits,
        command: &[&str],
    ) -> Server {
        let (program, args) = command.split_first().unwrap_or((&"", &[]));
        let mut spawned = work::command(program, args, root);
        spawned.envs(env.iter().map(|(key, value)| (key, value)));
        // A queue of 64 frames fills soon after the server stops reading, whose text may be a whole file each.
        let (input, chunks) = sync_channel(64);
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let lines = stderr.clone();
        let message_size = limits.message_size;
        let work = Work::start(ctx, None, move |job| {
            let each = Box::new(move |line| work::lock(&lines).push(line));
            let mut process = job.spawn_logged(spawned, Stdin::Stream(chunks), Some(each))?;
            read(process.stdout()?, job, message_size)?;
            process.wait()
        });
        let cache =
            spec.dialect.cache(root).map(|unit| caches::lease(ctx, &unit, limits.disk_budget));
        let mut server = Server {
            kind,
            spec,
            root: root.to_path_buf(),
            ctx: ctx.clone(),
            command: command.iter().map(|c| c.to_string()).collect(),
            env: env.to_vec(),
            context: None,
            work,
            input,
            full: None,
            started: Instant::now(),
            limits,
            next: 0,
            pending: HashMap::new(),
            queued: Vec::new(),
            ready: false,
            utf16: true,
            incremental: false,
            capabilities: Value::Null,
            progress: Vec::new(),
            version: None,
            stderr,
            halt: None,
            restart: None,
            exits: 0,
            unsupported: HashSet::new(),
            log: VecDeque::new(),
            _cache: cache,
        };
        let root_uri = uri(root);
        let mut params = json!({
            "processId": std::process::id(),
            "rootUri": root_uri,
            "workspaceFolders": [{"uri": root_uri, "name": root.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()}],
            "capabilities": capabilities(),
        });
        if let Some(options) = server.spec.initialization_options() {
            params["initializationOptions"] = options;
        }
        let read: Reader = Box::new(|server, message, _| {
            let result = &message["result"];
            let capabilities = &result["capabilities"];
            server.utf16 = capabilities["positionEncoding"].as_str() != Some("utf-32");
            let sync = &capabilities["textDocumentSync"];
            server.incremental = sync.as_u64().or(sync["change"].as_u64()) == Some(2);
            server.version = result["serverInfo"]["version"].as_str().map(String::from);
            (server.capabilities, server.ready) = (capabilities.clone(), true);
            server.write(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
            for queued in std::mem::take(&mut server.queued) {
                server.write(&queued);
            }
            None
        });
        server.request("initialize", &FilePath::default(), limits.unresponsive, params, read, None);
        server
    }

    /// Reads what the server has said since the last frame.
    pub fn events(&mut self) -> Vec<Event> {
        if self.restart.is_some_and(|at| at <= self.ctx.input(|i| i.time)) {
            let command: Vec<&str> = self.command.iter().map(String::as_str).collect();
            let place = (self.kind, self.root.as_path(), self.env.as_slice());
            let run = Server::run_in(self.spec.clone(), place, &self.ctx, self.limits, &command);
            let (unsupported, log) =
                (std::mem::take(&mut self.unsupported), std::mem::take(&mut self.log));
            let context = self.context.take();
            *self = Server { exits: self.exits, unsupported, log, context, ..run };
            return vec![Event::Restarted];
        }
        let lines = std::mem::take(&mut *work::lock(&self.stderr));
        for line in lines {
            self.log(line);
        }
        let mut events = Vec::new();
        for (message, data) in self.work.take() {
            self.answer(message, data, &mut events);
        }
        let now = self.ctx.input(|i| i.time);
        let late: Vec<_> = self.pending.extract_if(|_, p| p.due <= now).collect();
        for (id, pending) in late {
            self.log(format!("{} was not answered in time", pending.method));
            // The save that waited on a format or runnables has gone ahead by its own deadline.
            if !UNCANCELLED.contains(&pending.method) {
                self.notify("$/cancelRequest", json!({"id": id}));
            }
            events.extend(pending.late);
        }
        if self.full.is_some() {
            // An empty chunk writes nothing and finds whether the queue has room again.
            self.send(Vec::new());
        }
        let Limits { background, unresponsive, .. } = self.limits;
        let why = match self.work.outcome() {
            Some(Outcome::Failed(why)) => why.clone(),
            Some(_) => "it exited".to_string(),
            None if self.full.is_some_and(|t| t.elapsed() > background) => {
                format!("it did not read its input for {background:?}")
            }
            None if !self.ready && self.started.elapsed() > unresponsive => {
                format!("it did not answer `initialize` within {unresponsive:?}")
            }
            None => return events,
        };
        if self.halt.is_none() && missing(&why) {
            self.work.cancel();
            // Where its program started, the proxy of another program is missing, the server's own.
            let name = self.program();
            let message = match why.ends_with("is not installed") {
                true => why,
                false => format!("`{name}` is not installed"),
            };
            self.log(message.clone());
            self.halt = Some(Halt::Missing(message));
        } else if self.halt.is_none() {
            self.work.cancel();
            self.exits = if self.started.elapsed().as_secs() > 120 { 1 } else { self.exits + 1 };
            let wait = RESTART_BACKOFF * (1 << (self.exits - 1));
            let again = self.exits < 4;
            self.log(format!("It stopped because {why}"));
            (self.halt, self.restart) = (
                Some(Halt::Failed(why)),
                again.then(|| self.ctx.input(|i| i.time) + wait.as_secs_f64()),
            );
            self.ctx.request_repaint_after(wait);
        }
        events
    }

    /// Opens `text` in the server, moving it into the message.
    pub fn open(&mut self, path: &str, version: i32, text: String) {
        let mut params = json!({"textDocument": {"uri": self.uri(path), "languageId": self.kind.language_id(path).unwrap_or_default(), "version": version}});
        params["textDocument"]["text"] = text.into();
        self.notify("textDocument/didOpen", params);
    }

    pub fn change(&mut self, path: &str, version: i32, changes: Vec<ContentChange>) {
        let at = |(line, character)| json!({"line": line, "character": character});
        let changes = changes.into_iter().map(|(range, text)| {
            let mut change = range.map_or(
                json!({}),
                |(from, to)| json!({"range": {"start": at(from), "end": at(to)}}),
            );
            change["text"] = text.into();
            change
        });
        let mut params = json!({"textDocument": {"uri": self.uri(path), "version": version}});
        params["contentChanges"] = changes.collect();
        self.notify("textDocument/didChange", params);
    }

    /// Notifies the server that the file at `path` was saved unless a codec reads it.
    pub fn saved(&mut self, path: &str) {
        if Kind::codec(path).is_some() {
            return;
        }
        self.notify("textDocument/didSave", json!({"textDocument": {"uri": self.uri(path)}}));
    }

    pub fn close(&mut self, path: &str) {
        self.notify("textDocument/didClose", json!({"textDocument": {"uri": self.uri(path)}}));
    }

    /// Requests the semantic tokens of the file at `version`.
    pub fn tokens(&mut self, path: &FilePath, version: i32, text: Rope) {
        let params = json!({"textDocument": {"uri": self.uri(path)}});
        let file = path.clone();
        let read: Reader = Box::new(move |server, _, data| {
            let tokens = server.decoded(data, &text);
            Some(Event::Tokens { path: file, version, tokens })
        });
        self.request(TOKENS, path, self.limits.background, params, read, None);
    }

    /// Whether the editor has requested the tokens of `path` and has no answer yet.
    pub(crate) fn tokens_pending(&self, path: &str) -> bool {
        self.pending.values().any(|p| p.method == TOKENS && p.path == path)
    }

    pub fn definition(&mut self, path: &FilePath, at: Position) {
        let read: Reader = Box::new(|server, message, _| {
            let result = &message["result"];
            let first = match result {
                Value::Array(locations) => locations.first(),
                Value::Object(_) => Some(result),
                _ => None,
            };
            let target = first.and_then(|l| {
                let uri = l.get("uri").or_else(|| l.get("targetUri"))?.as_str()?;
                let range = l.get("range").or_else(|| l.get("targetSelectionRange"))?;
                Some((server.path(uri)?, position(&range["start"])))
            });
            Some(match target {
                Some((path, at)) => Event::Definition { path, at },
                None => Event::NoDefinition,
            })
        });
        let (wait, params) = (self.limits.interactive, self.at(path, at));
        self.request(DEFINITION, path, wait, params, read, None);
    }

    /// Requests the text of the library class at `path`.
    pub fn library(&mut self, path: &FilePath, at: Position) {
        let Some(method) = self.spec.dialect.library() else { return };
        let params = json!({"uri": path});
        let file = path.clone();
        let read: Reader = Box::new(move |_, message, _| match message["result"].as_str() {
            Some(text) if !text.is_empty() => {
                Some(Event::Library { path: file, at, text: text.to_string() })
            }
            _ => Some(Event::Failed(format!("Could not show the source of `{}`", title(&file)))),
        });
        self.request(method, path, self.limits.interactive, params, read, None);
    }

    pub fn hover(&mut self, path: &FilePath, at: Position) {
        if !self.supports("textDocument/hover") {
            return;
        }
        let params = self.at(path, at);
        let file = path.clone();
        let read: Reader = Box::new(move |server, message, _| {
            let result = &message["result"];
            let range = result.get("range").filter(|r| r.is_object());
            let range = range.map(|r| (position(&r["start"]), position(&r["end"])));
            let hover = hovered(&result["contents"], server.spec.dialect)?;
            Some(Event::Hover { path: file, range, hover })
        });
        self.request("textDocument/hover", path, self.limits.interactive, params, read, None);
    }

    /// Replaces any hints request in flight with one between `from` and `to`.
    pub fn hints(&mut self, path: &FilePath, version: i32, (from, to): (Position, Position)) {
        const METHOD: &str = "textDocument/inlayHint";
        if !self.offers("inlayHintProvider") || !self.supports(METHOD) {
            return;
        }
        self.cancel(|p| p.method == METHOD && p.path == path);
        let at = |(line, character): Position| json!({"line": line, "character": character});
        let range = json!({"start": at(from), "end": at(to)});
        let params = json!({"textDocument": {"uri": self.uri(path)}, "range": range});
        let file = path.clone();
        // A failed request keeps the hints shown, such as while the server loads the project.
        let read: Reader = Box::new(move |_, message, _| {
            let hints = inlay::hints(&message["result"]);
            message.get("error").is_none().then_some(Event::Hints { path: file, version, hints })
        });
        self.request(METHOD, path, self.limits.background, params, read, None);
    }

    /// Replaces any signature request in flight with one for the call at `at`.
    pub fn signature(&mut self, path: &FilePath, version: i32, at: Position, context: Value) {
        const METHOD: &str = "textDocument/signatureHelp";
        if !self.offers("signatureHelpProvider") || !self.supports(METHOD) {
            return;
        }
        self.cancel(|p| p.method == METHOD);
        let mut params = self.at(path, at);
        params["context"] = context;
        let file = path.clone();
        let read: Reader = Box::new(move |server, message, _| {
            let help = signature::read(&message["result"], server.utf16);
            Some(Event::Signature { path: file, version, help })
        });
        self.request(METHOD, path, self.limits.interactive, params, read, None);
    }

    /// Replaces any completions request in flight with one at `at`.
    pub fn complete(
        &mut self,
        path: &FilePath,
        version: i32,
        at: Position,
        trigger: completion::Trigger,
    ) {
        const METHOD: &str = "textDocument/completion";
        let Some(options) =
            completion::Options::from_provider(&self.capabilities["completionProvider"])
        else {
            return;
        };
        self.cancel(|p| p.method == METHOD || p.method == RESOLVE);
        let mut params = self.at(path, at);
        params["context"] = trigger.context();
        let file = path.clone();
        let read: Reader = Box::new(move |_, message, _| {
            let (items, incomplete) = completion::items(&message["result"], options.resolves);
            Some(Event::Completions { path: file, version, items, incomplete })
        });
        self.request(METHOD, path, self.limits.interactive, params, read, None);
    }

    /// Replaces any resolve in flight with one for the documentation and detail of `item`.
    pub fn resolve(
        &mut self,
        path: &FilePath,
        version: i32,
        index: usize,
        item: serde_json::Value,
    ) {
        self.cancel(|p| p.method == RESOLVE);
        let file = path.clone();
        let (detail, doc) = (String::new(), String::new());
        let late = Event::Resolved { path: file.clone(), version, index, detail, doc };
        let read: Reader = Box::new(move |_, message, _| {
            let (detail, doc) = completion::resolved(&message["result"]);
            Some(Event::Resolved { path: file, version, index, detail, doc })
        });
        self.request(RESOLVE, path, self.limits.interactive, item, read, Some(late));
    }

    /// Cancels each request in flight that `which` picks.
    fn cancel(&mut self, which: impl Fn(&Pending) -> bool) {
        let cancelled: Vec<i64> =
            self.pending.extract_if(|_, pending| which(pending)).map(|(id, _)| id).collect();
        for id in cancelled {
            self.notify("$/cancelRequest", json!({"id": id}));
        }
    }

    /// Requests what runs in the file at `version`.
    pub fn runnables(&mut self, path: &FilePath, version: i32) {
        let Some(runnable) = self.spec.dialect.runnables() else { return };
        let params = json!({"textDocument": {"uri": self.uri(path)}});
        let file = path.clone();
        let read: Reader = Box::new(move |server, message, _| {
            let items = message["result"].as_array().into_iter().flatten();
            let items = items.filter_map(|item| runnable(item, &server.root)).collect();
            message.get("error").is_none().then_some(Event::Runnables {
                path: file,
                version,
                items,
            })
        });
        self.request("experimental/runnables", path, self.limits.background, params, read, None);
    }

    /// Whether the server offers the capability `key`.
    fn offers(&self, key: &str) -> bool {
        let provider = &self.capabilities[key];
        provider.is_object() || provider.as_bool() == Some(true)
    }

    /// Whether it runs and formats a whole file.
    pub fn formats(&self) -> bool {
        self.ready && self.halt.is_none() && self.offers("documentFormattingProvider")
    }

    /// Whether the server runs and answers a hover.
    pub fn hovers(&self) -> bool {
        self.offers("hoverProvider") && self.ready && self.halt.is_none()
    }

    /// Whether the server runs and renames, and if so whether to ask first what can be renamed at a place.
    pub fn renames(&self) -> Option<bool> {
        let prepares = self.capabilities["renameProvider"]["prepareProvider"].as_bool();
        (self.offers("renameProvider") && self.ready && self.halt.is_none())
            .then_some(prepares == Some(true))
    }

    /// Requests what can be renamed at `at` of the file at `version`.
    pub fn prepare_rename(&mut self, path: &FilePath, version: i32, at: Position) {
        let params = self.at(path, at);
        let file = path.clone();
        let late = Event::Prepared { path: file.clone(), version, name: Err(SILENT.into()) };
        let read: Reader = Box::new(move |_, message, _| {
            let name = match (&message["error"]["message"], &message["result"]) {
                (Value::String(why), _) => Err(why.clone()),
                (_, Value::Null) => Err("Put the cursor on a symbol to rename it".into()),
                (_, range) if range.get("defaultBehavior").is_some() => Ok(None),
                (_, range) => {
                    let span = range.get("range").unwrap_or(range);
                    let placeholder = range["placeholder"].as_str().map(String::from);
                    let (start, end) = (&span["start"], &span["end"]);
                    Ok(Some((position(start), position(end), placeholder)))
                }
            };
            Some(Event::Prepared { path: file, version, name })
        });
        self.request(PREPARE_RENAME, path, self.limits.interactive, params, read, Some(late));
    }

    /// Requests the edits that rename the name at `at` of the file at `version` to `name`.
    pub fn rename(&mut self, path: &FilePath, version: i32, at: Position, name: &str) {
        let mut params = self.at(path, at);
        params["newName"] = name.into();
        let file = path.clone();
        let late = Event::Renamed { path: file.clone(), version, edits: Err(SILENT.into()) };
        let read: Reader = Box::new(move |server, message, _| {
            let edits = match &message["error"]["message"] {
                Value::String(why) => Err(why.clone()),
                _ => server.workspace_edit(&message["result"]),
            };
            Some(Event::Renamed { path: file, version, edits })
        });
        // A rename across a large workspace takes longer than the other requests that a person waits on.
        self.request(RENAME, path, self.limits.background, params, read, Some(late));
    }

    /// Notifies the server that the editor wrote the files of `paths` on disk.
    pub fn written(&mut self, paths: &[FilePath]) {
        let changes: Vec<_> =
            paths.iter().map(|p| json!({"uri": self.uri(p), "type": 2})).collect();
        self.notify("workspace/didChangeWatchedFiles", json!({"changes": changes}));
    }

    /// Ends the server until a restart, dropping its requests and the work under way.
    pub fn stop(&mut self) {
        self.work.cancel();
        (self.halt, self.restart, self.ready) = (Some(Halt::Stop), None, false);
        self.pending.clear();
        self.queued.clear();
        self.progress.clear();
    }

    /// Starts the server again on the next frame and resets its count of quick exits.
    pub fn restart(&mut self) {
        self.stop();
        (self.exits, self.restart) = (0, Some(f64::NEG_INFINITY));
        self.ctx.request_repaint();
    }

    /// Restarts the server from a changed `spec`.
    pub fn respec(&mut self, spec: filetype::Server) {
        let place = (self.kind, self.root.as_path(), self.context.as_deref());
        (self.command, self.env) = Server::command(&spec, place);
        self.spec = spec;
        self.restart();
    }

    /// Restarts the server in `context`.
    pub fn relaunch(&mut self, context: Option<&Path>) {
        if self.context.as_deref() != context {
            self.context = context.map(Path::to_path_buf);
            self.respec(self.spec.clone());
        }
    }

    /// Looks for its missing program again and restarts the server.
    pub fn search_again(&mut self) {
        if self.missing().is_some() {
            self.respec(self.spec.clone());
        }
    }

    /// Starts a server whose program was missing again.
    pub fn retry(&mut self) {
        if self.missing().is_some() {
            self.restart();
        }
    }

    /// Cancels the open task at `at` of [`Server::tasks`] and gives the method of a request.
    pub fn cancel_task(&mut self, at: usize) -> Option<&'static str> {
        let tasks = self.tasks();
        match &tasks.get(at).filter(|task| task.cancellable)?.token {
            Token::Progress(token) => {
                let params = json!({"token": token});
                self.notify("window/workDoneProgress/cancel", params);
                None
            }
            &Token::Request(id) => {
                let pending = self.pending.remove(&id)?;
                self.notify("$/cancelRequest", json!({"id": id}));
                Some(pending.method)
            }
        }
    }

    /// Whether the server runs or starts again soon.
    pub fn running(&self) -> bool {
        self.halt.is_none() || self.restart.is_some()
    }

    /// The message saying that its program is not installed.
    pub fn missing(&self) -> Option<&str> {
        match &self.halt {
            Some(Halt::Missing(message)) => Some(message),
            _ => None,
        }
    }

    /// Requests the edits that format the file at `version`, waiting at most `wait`.
    ///
    /// The file is indented by `rules`, and its `.editorconfig` settings `config` say how to treat its line ends.
    pub fn format(
        &mut self,
        path: &FilePath,
        version: i32,
        wait: Duration,
        rules: lex::lines::Rules,
        config: Config,
    ) {
        let mut options =
            json!({"tabSize": rules.width, "insertSpaces": !rules.tabs, "trimFinalNewlines": true});
        if let Some(trim) = config.trim {
            options["trimTrailingWhitespace"] = trim.into();
        }
        if let Some(newline) = config.final_newline {
            options["insertFinalNewline"] = newline.into();
        }
        let params = json!({"textDocument": {"uri": self.uri(path)}, "options": options});
        let file = path.clone();
        let read: Reader = Box::new(move |_, message, _| {
            let edits = match (&message["error"]["message"], &message["result"]) {
                (Value::String(why), _) => Err(why.clone()),
                (_, Value::Array(edits)) => Ok(edits.iter().map(edit).collect()),
                (_, Value::Null) => Ok(Vec::new()),
                _ => Err("it sent edits that are not a list".into()),
            };
            Some(Event::Formatted { path: file, version, edits })
        });
        self.request("textDocument/formatting", path, wait, params, read, None);
    }

    /// Returns the parameters that name the place `at` in the file at `path`.
    fn at(&self, path: &str, (line, character): Position) -> Value {
        json!({"textDocument": {"uri": self.uri(path)}, "position": {"line": line, "character": character}})
    }

    /// Converts `path` to a URI.
    ///
    /// A file that a codec reads is served as its Python text, at the address of a file that is not on disk, such as
    /// `a.ipynb.py` for `a.ipynb`.
    fn uri(&self, path: &str) -> String {
        if crate::workspace::paths::library(path) {
            return path.to_string();
        }
        match Kind::codec(path) {
            Some(_) => uri(&self.root.join(format!("{path}.py"))),
            None => uri(&self.root.join(path)),
        }
    }

    /// Converts `uri` to the absolute path of its file, or the address of a library class whose text the server gives.
    fn path(&self, uri: &str) -> Option<FilePath> {
        if crate::workspace::paths::library(uri) && self.spec.dialect.library().is_some() {
            return Some(FilePath::from(uri));
        }
        let file = FilePath::from(url::Url::parse(uri).ok()?.to_file_path().ok()?);
        // The address of the Python text of a file that a codec reads, unless a file of that name is on disk.
        match file.strip_suffix(".py").filter(|path| Kind::codec(path).is_some()) {
            Some(notebook) if !file.as_path().exists() => Some(FilePath::from(notebook)),
            _ => Some(file),
        }
    }

    /// Sends a request of `method` about the file `path`, or drops the request where the server is not running.
    fn request(
        &mut self,
        method: &'static str,
        path: &FilePath,
        wait: Duration,
        params: Value,
        read: Reader,
        late: Option<Event>,
    ) {
        if self.halt.is_some() {
            return;
        }
        self.next += 1;
        self.ctx.request_repaint_after(wait);
        let (path, due) = (path.clone(), self.ctx.input(|i| i.time) + wait.as_secs_f64());
        let task = self.waited(method, &params).map(|(title, message)| Task {
            token: Token::Request(self.next),
            title: title.into(),
            message,
            percentage: None,
            cancellable: true,
            began: Instant::now(),
        });
        if task.is_some() {
            self.ctx.request_repaint_after(self.limits.quiet);
        }
        self.pending.insert(self.next, Pending { method, path, due, read, late, task });
        let message =
            json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params});
        if self.ready || method == "initialize" {
            self.write(&message)
        } else {
            self.queued.push(message)
        }
    }

    /// Describes the request for the status line, if it is one that a person asks for.
    fn waited(&self, method: &str, params: &Value) -> Option<(&'static str, Option<String>)> {
        match method {
            DEFINITION => Some(("Finding the definition", None)),
            PREPARE_RENAME => Some(("Preparing the rename", None)),
            RENAME => Some(("Renaming to", params["newName"].as_str().map(String::from))),
            _ if self.spec.dialect.library() == Some(method) => Some(("Loading the source", None)),
            _ => None,
        }
    }

    /// Whether a hover request to the server is still unanswered.
    pub(crate) fn hover_pending(&self) -> bool {
        self.pending.values().any(|p| p.method == "textDocument/hover")
    }

    /// Whether the server may know `method`.
    pub fn supports(&self, method: &str) -> bool {
        !self.unsupported.contains(method)
    }

    /// Adds `line` to the server's log, dropping the oldest line where the log is full.
    fn log(&mut self, line: String) {
        if self.log.len() == LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }

    /// Lists the lines of the server's log from the oldest.
    pub fn logged(&self) -> impl Iterator<Item = &str> {
        self.log.iter().map(String::as_str)
    }

    fn notify(&mut self, method: &str, params: Value) {
        if self.halt.is_some() {
            return;
        }
        let mut message = json!({"jsonrpc": "2.0", "method": method});
        message["params"] = params;
        if self.ready { self.write(&message) } else { self.queued.push(message) }
    }

    /// Frames `message` in one buffer.
    fn write(&mut self, message: &Value) {
        let room = format!("Content-Length: {}\r\n\r\n", usize::MAX).len();
        let body = json_size(message);
        // Escapes such as `\n` lengthen a text, by about one byte in every few dozen of code.
        let mut frame = Vec::with_capacity(room + body + body / 8);
        frame.resize(room, 0);
        _ = serde_json::to_writer(&mut frame, message);
        let header = format!("Content-Length: {}\r\n\r\n", frame.len() - room);
        frame[room - header.len()..room].copy_from_slice(header.as_bytes());
        frame.drain(..room - header.len());
        self.send(frame);
    }

    /// Queues `chunk` for its stdin without waiting.
    fn send(&mut self, chunk: Vec<u8>) {
        match self.input.try_send(chunk) {
            Err(TrySendError::Full(_)) => self.full = self.full.or_else(|| Some(Instant::now())),
            _ => self.full = None,
        }
    }

    fn answer(&mut self, message: Value, data: Vec<u32>, events: &mut Vec<Event>) {
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").cloned();
        match (method, id) {
            // A request of the server's own, which only a request for configuration gets more than null for.
            (Some(method), Some(id)) => {
                let result = match method {
                    "workspace/configuration" => self.spec.configured(&message["params"]),
                    _ => Value::Null,
                };
                self.write(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
                if method == "workspace/inlayHint/refresh" {
                    events.push(Event::HintsChanged);
                }
            }
            (Some("textDocument/publishDiagnostics"), None) => {
                let params = &message["params"];
                let Some(path) = params["uri"].as_str().and_then(|u| self.path(u)) else { return };
                let items = params["diagnostics"].as_array().into_iter().flatten();
                let spec = self.spec.clone();
                let related = |d: &Value| -> Vec<Related> {
                    let items = d["relatedInformation"].as_array().into_iter().flatten();
                    (items.filter_map(|r| {
                        let location = &r["location"];
                        Some(Related {
                            path: self.path(location["uri"].as_str()?)?,
                            at: position(&location["range"]["start"]),
                            message: r["message"].as_str().unwrap_or_default().to_string(),
                            replacements: Vec::new(),
                        })
                    }))
                    .collect()
                };
                let items = items.map(|d| {
                    let severity = d["severity"].as_u64().unwrap_or(1);
                    let message = d["message"].as_str().unwrap_or_default();
                    let tagged = |tag: u64| {
                        d["tags"].as_array().is_some_and(|tags| tags.contains(&Value::from(tag)))
                    };
                    let mut diagnostic = ServerDiagnostic {
                        start: position(&d["range"]["start"]),
                        end: position(&d["range"]["end"]),
                        severity: lsp_severity(severity),
                        message: message.to_string(),
                        code_lines: Vec::new(),
                        related: related(d),
                        saved: false,
                        undefined_name: None,
                        code: diagnostic_code(d),
                        unused: tagged(1),
                        deprecated: tagged(2),
                    };
                    spec.dialect.diagnostic(&mut diagnostic, d);
                    diagnostic
                });
                let version = params["version"].as_i64().map(|v| v as i32);
                events.push(Event::Diagnostics { path, version, items: items.collect() });
            }
            (Some("$/progress"), None) => {
                let params = &message["params"];
                let token = Token::Progress(params["token"].clone());
                let value = &params["value"];
                let at = self.progress.iter().position(|task| task.token == token);
                match (value["kind"].as_str(), at) {
                    (Some("begin"), None) => {
                        let mut task = Task {
                            token,
                            title: value["title"].as_str().unwrap_or_default().trim().to_string(),
                            message: None,
                            percentage: None,
                            cancellable: value["cancellable"].as_bool() == Some(true),
                            began: Instant::now(),
                        };
                        task.report(value);
                        self.progress.push(task);
                        self.ctx.request_repaint_after(self.limits.quiet);
                    }
                    (Some("report"), Some(at)) => {
                        let task = &mut self.progress[at];
                        task.report(value);
                        if let Some(cancellable) = value["cancellable"].as_bool() {
                            task.cancellable = cancellable;
                        }
                    }
                    (Some("end"), Some(at)) => {
                        self.progress.remove(at);
                        if self.progress.is_empty() {
                            events.push(Event::Settled);
                        }
                    }
                    _ => {}
                }
            }
            (Some("window/logMessage" | "window/showMessage"), None) => {
                let text = message["params"]["message"].as_str().unwrap_or_default();
                for line in text.lines() {
                    self.log(line.to_string());
                }
            }
            (Some(_), None) => {}
            (None, Some(id)) => {
                let Some(pending) = id.as_i64().and_then(|id| self.pending.remove(&id)) else {
                    return;
                };
                if unsupported(&message) {
                    self.unsupported.insert(pending.method);
                } else if let Some(why) = message["error"]["message"].as_str() {
                    self.log(format!("{} failed: {why}", pending.method));
                }
                events.extend((pending.read)(self, &message, &data));
            }
            (None, None) => {}
        }
    }
}

impl Server {
    /// Converts the workspace edit `edit` to the edits of each file.
    ///
    /// The conversion fails where the edit creates, renames or deletes a file, or where the edit touches a file outside
    /// the server's folder.
    fn workspace_edit(&self, edit: &Value) -> Result<Vec<FileEdit>, String> {
        let mut files: Vec<FileEdit> = Vec::new();
        let mut add = |uri: &str, version: Option<i32>, edits: &Value| -> Result<(), String> {
            let path = self.path(uri).ok_or_else(|| format!("`{uri}` is not a file"))?;
            if !Path::new(&path).starts_with(&self.root) {
                return Err(format!("`{path}` is outside the folder"));
            }
            let edits = edits.as_array().into_iter().flatten().map(self::edit);
            match files.iter_mut().find(|f| f.path == path) {
                Some(file) => file.edits.extend(edits),
                None => files.push(FileEdit { path, version, edits: edits.collect() }),
            }
            Ok(())
        };
        if let Some(changes) = edit["documentChanges"].as_array() {
            for change in changes {
                let document = &change["textDocument"];
                let Some(uri) = document["uri"].as_str() else {
                    return Err("Creating, renaming or deleting files is not supported".into());
                };
                add(uri, document["version"].as_i64().map(|v| v as i32), &change["edits"])?;
            }
        } else {
            for (uri, edits) in edit["changes"].as_object().into_iter().flatten() {
                add(uri, None, edits)?;
            }
        }
        Ok(files)
    }
}

pub(crate) fn position(at: &Value) -> Position {
    (at["line"].as_u64().unwrap_or(0) as usize, at["character"].as_u64().unwrap_or(0) as usize)
}

fn edit(edit: &Value) -> Replacement {
    let range = &edit["range"];
    let text = edit["newText"].as_str().unwrap_or_default().to_string();
    (position(&range["start"]), position(&range["end"]), text)
}

/// About the bytes of `value` written as JSON, without the escapes in its strings.
fn json_size(value: &Value) -> usize {
    match value {
        Value::String(text) => text.len() + 2,
        Value::Array(items) => items.iter().map(json_size).sum::<usize>() + items.len() + 2,
        Value::Object(fields) => {
            let field = |(key, value): (&String, &Value)| key.len() + 4 + json_size(value);
            fields.iter().map(field).sum::<usize>() + 2
        }
        // A number is at most 20 digits and a sign, and `false` is the longest of the rest.
        _ => 21,
    }
}

/// The parts of a hover that a card draws, whatever form the server sent it in.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HoverParts {
    /// The code of a fence that opens the hover.
    pub(crate) head: Option<(String, String)>,
    /// The Markdown after the head.
    pub(crate) body: String,
    pub(crate) foot: Vec<FootPart>,
}

/// Splits hover `contents` into parts, or gives none where the hover says nothing.
///
/// - A fence that opens the hover is its head, and the rest is its body.
/// - A rule directly under the head is dropped, because the card already sets the head apart.
/// - A hover that is only the placeholder `Unknown` says nothing.
pub(crate) fn hovered(contents: &Value, dialect: &dyn dialect::Dialect) -> Option<HoverParts> {
    let (text, foot) = dialect.hover(markdown(contents));
    let text = text.trim();
    let (head, rest) = match fenced(text) {
        Some((info, code, rest)) => (Some((info.to_string(), code.to_string())), rest),
        None => (None, text),
    };
    let rule = |line: &str| {
        let marks: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
        marks.len() >= 3 && ['-', '*', '_'].iter().any(|m| marks.iter().all(|c| c == m))
    };
    let mut lines = rest.lines().peekable();
    while lines.next_if(|line| line.trim().is_empty() || head.is_some() && rule(line)).is_some() {}
    let body = lines.collect::<Vec<_>>().join("\n").trim_end().to_string();
    let head = head.filter(|(_, code)| !code.trim().is_empty());
    let placeholder = head.as_ref().is_some_and(|(_, code)| code.trim() == "Unknown");
    let head = head.map(|(info, code)| (code, info));
    match (head, body.is_empty()) {
        (None, true) => None,
        (Some(_), true) if placeholder => None,
        (head, _) => Some(HoverParts { head, body, foot }),
    }
}

/// The info string and the code of a fence of backticks that opens `text`, and the text after the fence.
fn fenced(text: &str) -> Option<(&str, &str, &str)> {
    let rest = text.strip_prefix("```")?;
    let (info, rest) = rest.split_once('\n')?;
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim() == "```" {
            let code = rest[..at].trim_end_matches(['\n', '\r']);
            return Some((info.trim(), code, &rest[at + line.len()..]));
        }
        at += line.len();
    }
    None
}

/// Hover `contents` as Markdown.
fn markdown(contents: &Value) -> String {
    match contents {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().map(markdown).collect::<Vec<_>>().join("\n\n"),
        _ => match (contents["language"].as_str(), contents["value"].as_str()) {
            (Some(lang), Some(code)) => format!("```{lang}\n{code}\n```"),
            (None, Some(text)) if contents["kind"] == "plaintext" => plain(text),
            (None, Some(text)) => text.to_string(),
            _ => String::new(),
        },
    }
}

/// Plain `text` as Markdown that reads as the same text.
///
/// Each mark that Markdown reads is escaped, and the spaces that indent a line are kept as no-break spaces.
fn plain(text: &str) -> String {
    let line = |line: &str| {
        let words = line.trim_start();
        let mut out = "\u{a0}".repeat(line.len() - words.len());
        for c in words.chars() {
            if c.is_ascii_punctuation() {
                out.push('\\');
            }
            out.push(c);
        }
        out
    };
    let lines: Vec<_> = text.lines().map(line).collect();
    // A backslash at the end of a line breaks it, and a blank line still parts two paragraphs.
    let mut out = String::new();
    for (k, l) in lines.iter().enumerate() {
        out.push_str(l);
        let next = lines.get(k + 1);
        match next {
            None => {}
            Some(n) if l.trim().is_empty() || n.trim().is_empty() => out.push('\n'),
            Some(_) => out.push_str("\\\n"),
        }
    }
    out
}

fn uri(path: &Path) -> String {
    url::Url::from_file_path(path).map(String::from).unwrap_or_default()
}

/// Sends each framed message from `stdout` until the server closes it, failing on a frame past `message_size` bytes.
fn read(stdout: impl Read, job: &Job<Incoming>, message_size: usize) -> Result<(), String> {
    let mut reader = BufReader::new(stdout);
    loop {
        let mut length = None;
        loop {
            let mut header = String::new();
            match reader.read_line(&mut header) {
                Ok(0) | Err(_) => return Ok(()),
                Ok(_) => {}
            }
            let header = header.trim();
            if header.is_empty() {
                break;
            }
            if let Some(n) = header.strip_prefix("Content-Length:") {
                length = n.trim().parse::<usize>().ok();
            }
        }
        let Some(length) = length.filter(|&n| n <= message_size) else {
            return Err("it sent a malformed message".into());
        };
        let mut body = vec![0; length];
        if reader.read_exact(&mut body).is_err() {
            return Ok(());
        }
        if let Ok(mut message) = serde_json::from_slice::<Value>(&body) {
            let data = numbers(&mut message);
            #[cfg(windows)]
            cased(&mut message);
            if !job.send((message, data)) {
                return Ok(());
            }
        }
    }
}

/// A message of a server and the numbers of the `data` array of its result.
type Incoming = (Value, Vec<u32>);

/// Writes each file's address in `message` with the case of the file's name on disk.
///
/// A server may change the case of a path that it sends, which Windows still finds. The reader writes the case off the
/// frame, since the disk tells it.
#[cfg(windows)]
fn cased(message: &mut Value) {
    let address = |uri: &str| -> Option<String> {
        let path = url::Url::parse(uri).ok()?.to_file_path().ok()?;
        url::Url::from_file_path(FilePath::canonical(&path).as_path()).ok().map(String::from)
    };
    match message {
        Value::Object(fields) => {
            let renamed: Vec<String> =
                fields.keys().filter(|key| key.starts_with("file:")).cloned().collect();
            for key in renamed {
                if let (Some(value), Some(cased)) = (fields.remove(&key), address(&key)) {
                    fields.insert(cased, value);
                }
            }
            for (key, value) in fields.iter_mut() {
                match value {
                    Value::String(uri) if key.ends_with("uri") || key.ends_with("Uri") => {
                        if let Some(cased) = address(uri) {
                            *uri = cased;
                        }
                    }
                    value => cased(value),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(cased),
        _ => {}
    }
}

/// Removes the array of numbers at `/result/data` from `message` and returns the numbers.
fn numbers(message: &mut Value) -> Vec<u32> {
    let numbers = message.pointer("/result/data").and_then(Value::as_array);
    if !numbers.is_some_and(|numbers| numbers.first().is_none_or(Value::is_u64)) {
        return Vec::new();
    }
    let taken = message.pointer_mut("/result/data").map(Value::take);
    let numbers = taken.as_ref().and_then(Value::as_array).into_iter().flatten();
    numbers.filter_map(|n| n.as_u64().map(|n| n as u32)).collect()
}

/// The token types that the editor knows, between spaces.
const TOKEN_TYPES: &str = "namespace type class enum interface struct typeParameter parameter variable property \
    enumMember event function method macro keyword modifier comment string number regexp operator decorator";

/// The editor's coloring of a token type of a server's legend.
#[derive(Clone, Copy)]
enum Class {
    Module,
    Type,
    Builtin,
    Function,
    Field,
    Variable,
    Constant,
    Other,
}

/// Maps the token type `name` to its class.
fn class(name: &str) -> Class {
    match name {
        "namespace" | "module" => Class::Module,
        "type" | "class" | "enum" | "interface" | "struct" | "typeParameter" | "typeAlias"
        | "union" | "trait" | "record" => Class::Type,
        "builtinType" | "selfKeyword" | "selfTypeKeyword" | "builtinConstant" => Class::Builtin,
        "function" | "method" | "macro" | "decorator" | "annotation" => Class::Function,
        "property" | "enumMember" | "field" | "recordComponent" => Class::Field,
        "variable" => Class::Variable,
        "const" | "constant" | "static" => Class::Constant,
        _ => Class::Other,
    }
}

/// The token modifiers that the editor knows, between spaces.
const TOKEN_MODIFIERS: &str = "declaration definition readonly static deprecated abstract async modification \
    documentation defaultLibrary library";

impl Server {
    /// Names the server's program.
    pub(crate) fn program(&self) -> &'static str {
        self.spec.name
    }

    /// The spec that the server was started from.
    pub(crate) fn spec(&self) -> &filetype::Server {
        &self.spec
    }

    /// The version that the server gives of itself.
    pub(crate) fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// Lists the open tasks that have run long enough to show and wakes the frame for the next.
    pub(crate) fn tasks(&self) -> Vec<&Task> {
        let waited = self.pending.values().filter_map(|pending| pending.task.as_ref());
        let (mut shown, young): (Vec<&Task>, Vec<&Task>) = (self.progress.iter().chain(waited))
            .partition(|task| task.began.elapsed() >= self.limits.quiet);
        let left = young.iter().map(|task| self.limits.quiet.saturating_sub(task.began.elapsed()));
        if let Some(wait) = left.min() {
            self.ctx.request_repaint_after(wait);
        }
        shown.sort_by_key(|task| task.began);
        shown
    }

    /// Whether the server is between launch and its answer to `initialize` or waits to restart.
    pub(crate) fn starting(&self) -> bool {
        match &self.halt {
            Some(_) => self.restart.is_some(),
            None => !self.ready,
        }
    }

    /// Why the server is stopped.
    pub(crate) fn stopped(&self) -> Option<Option<&str>> {
        match &self.halt {
            _ if self.restart.is_some() => None,
            Some(Halt::Stop) => Some(None),
            Some(Halt::Failed(why)) => Some(Some(why)),
            Some(Halt::Missing(_)) | None => None,
        }
    }

    /// Whether the server is starting or indexing anything but a check of the saved files.
    pub fn indexing(&self) -> bool {
        match &self.halt {
            Some(_) => self.restart.is_some(),
            None => {
                let indexes = |task: &Task| !self.spec.dialect.checking(&task.title);
                !self.ready || self.progress.iter().any(indexes)
            }
        }
    }

    /// Decodes the span and meaning of the semantic tokens of `data`.
    ///
    /// Each token is decoded by the legend, and `text` is the file that the tokens are of.
    fn decoded(&self, data: &[u32], text: &Rope) -> Vec<(Position, Position, Semantic)> {
        let (mut line, mut column) = (0usize, 0usize);
        let mut out = Vec::new();
        let legend = &self.capabilities["semanticTokensProvider"]["legend"];
        let names = |key: &str| -> Vec<&str> {
            let names = legend[key].as_array().into_iter().flatten();
            names.map(|name| name.as_str().unwrap_or_default()).collect()
        };
        let (types, flags) = (names("tokenTypes"), names("tokenModifiers"));
        let classes: Vec<Class> = types.iter().map(|name| class(name)).collect();
        let spec = self.spec.clone();
        let bit = |modifier: &str| {
            let at = flags.iter().position(|m| *m == modifier);
            at.and_then(|at| 1u32.checked_shl(at as u32)).unwrap_or(0)
        };
        let [default_library, library, readonly, constant, declaration, definition] =
            ["defaultLibrary", "library", "readonly", "constant", "declaration", "definition"]
                .map(bit);
        for token in data.as_chunks::<5>().0 {
            let [delta_line, delta_start, length, kind, modifiers] =
                [token[0], token[1], token[2], token[3], token[4]];
            if delta_line > 0 {
                line += delta_line as usize;
                column = 0;
            }
            column += delta_start as usize;
            let name = types.get(kind as usize).copied().unwrap_or_default();
            let has = |mask: u32| modifiers & mask != 0;
            let meaning = match classes.get(kind as usize).copied().unwrap_or(Class::Other) {
                Class::Module => Some(Meaning::Module),
                Class::Type if has(default_library) => Some(Meaning::Builtin),
                Class::Type => Some(Meaning::Kind),
                Class::Builtin => Some(Meaning::Builtin),
                Class::Function if has(default_library) => Some(Meaning::Builtin),
                Class::Function => Some(Meaning::Function),
                Class::Field => Some(Meaning::Field),
                Class::Variable if has(readonly | constant) => Some(Meaning::Constant),
                Class::Constant => Some(Meaning::Constant),
                Class::Variable | Class::Other => None,
            };
            let declares = has(declaration | definition);
            // The text after the token is read only where the server needs it.
            let after = || {
                let end = doc::char_at(text, (line, column + length as usize), self.utf16);
                text.chars_at(end)
            };
            let defines = declares && spec.dialect.defines(name, &after);
            let foreign = has(library | default_library);
            if meaning.is_some() || defines || foreign {
                let semantic = Semantic { meaning, defines, foreign };
                out.push(((line, column), (line, column + length as usize), semantic));
            }
        }
        out
    }
}

#[cfg(test)]
impl crate::window::Root {
    /// Stores `items` as what the server found in the version `version` of the file `path`.
    pub(crate) fn set_diagnostics(
        &mut self,
        path: FilePath,
        version: i32,
        items: Vec<ServerDiagnostic>,
    ) {
        let dialect = crate::filetype::Kind::Python.servers()[0].dialect;
        self.extensions.servers.set_diagnostics(&mut self.window, dialect, path, version, items);
    }
}

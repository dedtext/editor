//! The process of a notebook's kernel, and the messages that it sends.
//!
//! `kernel.py` is the script, after `magics.py`, which rewrites IPython's magics as calls. The same script answers
//! what cells bind and read in a process of its own, which runs no cell.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use crate::filetype::Kind;
use crate::system::storage;
use crate::system::work::{self, Outcome, Stdin, Work};
use ui::table::Sample;

use super::slices::Part;

/// The script of the kernel that [`BOOT`] runs from a file of the cache.
///
/// It is too long for an argument on Windows, which caps a command line at 32767 chars.
const SCRIPT: &str = concat!(include_str!("magics.py"), include_str!("kernel.py"));

/// The oldest Python that runs [`SCRIPT`].
///
/// The script needs `sys.addaudithook`. [`BOOT`] has the same version.
pub(crate) const OLDEST: &str = "3.8";

/// The code that `python -u -c` runs to run the file of [`SCRIPT`] that its argument names.
///
/// A Python older than [`OLDEST`] sends its version and exits, so this code has to compile in Python 2 too.
///
/// The script compiles as `<string>`, the name of the code of `-c`, so that a traceback leaves the kernel's frames out.
/// The folder of the notebook stays first in `sys.path`, as `-c` puts it there.
const BOOT: &str = "import sys; p = sys.argv.pop(1); \
                    sys.version_info < (3, 8) and sys.exit(sys.stdout.write(\
                    '{\"msg_type\": \"too_old\", \"python\": \"%d.%d.%d\"}\\n' % sys.version_info[:3])); \
                    exec(compile(open(p, encoding='utf-8').read(), '<string>', 'exec'))";

/// The names that a cell binds and reads.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Analysis {
    /// The names that it assigns, defines, or loops or catches into.
    pub(crate) binds: Vec<String>,
    /// The names that it changes through, such as `df` in `df["x"] = 1`.
    pub(crate) mutates: Vec<String>,
    pub(crate) imports: Vec<String>,
    /// The names that the cell reads before binding them, in the order of their first use.
    pub(crate) reads: Vec<String>,
    /// Whether the cell calls `exec`, `eval` or `globals()`, or imports with `*`, so that any name may be read.
    pub(crate) dynamic: bool,
    /// Whether the cell only binds names, so that loading the bound names stands in for running the cell.
    pub(crate) pure: bool,
    /// Whether its code does not parse.
    pub(crate) error: bool,
}

/// A name in the kernel's namespace, or a member of the value of one.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Variable {
    pub(crate) name: String,
    pub(crate) kind: String,
    /// The name of the one type of the items of a list, a set or a deque, if it is short.
    pub(crate) item: String,
    pub(crate) value: String,
    /// The size that its type does not say, such as `1,204 × 6` or `4 items`, or a module's version.
    pub(crate) size: String,
    /// The first members of a collection or an object.
    pub(crate) children: Vec<Variable>,
    /// The count of members that `children` leaves out.
    pub(crate) more: usize,
    /// The first rows of a table.
    pub(crate) sample: Option<Arc<Sample>>,
    /// Whether it is a table or has a member, though `children` may not list them yet.
    pub(crate) opens: bool,
    /// Whether an import or a definition bound it, such as a module, a function or a class.
    pub(crate) definition: bool,
}

/// The outcome of a cell's execution.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Status {
    Ok,
    Error,
    /// A `KeyboardInterrupt` stopped it.
    Aborted,
}

/// A message from the kernel.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Message {
    /// The kernel started on the version of Python that it names, such as `3.12.1`.
    Hello(String),
    /// What a kernel that failed by itself wrote on stderr, without the last line.
    ///
    /// The end of the process gives the last line.
    Crash(String),
    /// Text that the cell printed on stdout or stderr.
    Stream(u64, String),
    /// A value that the cell showed as `pprint` text, and whether the cell's last expression gave it.
    Display(u64, String, bool),
    /// A value that the cell showed with more than text, such as an image.
    Rich(u64, Value),
    /// The cell failed with this error.
    Error(u64, Failure),
    /// The cell ended.
    Reply(u64, ExecuteReply),
    /// The analyses that the editor requested.
    Analyzed(Vec<(u64, Analysis)>),
    Variable(Vec<Variable>),
    /// A member of a name and the place of a member at each step.
    ///
    /// The member is none where the kernel no longer has it.
    Members(String, Vec<usize>, Option<Variable>),
    /// Rows of a table for the request of this id, or none where the name is no longer a table.
    Rows(u64, Option<Sample>),
    /// Slices of an array for the request of this id, or none where the name is not such an array.
    Slices(u64, Option<Part>),
}

/// The end that a reply about a table is sent to.
pub(crate) enum Waiter {
    Rows(Sender<Option<Sample>>),
    Slices(Sender<Option<Part>>),
}

/// The last id of a request about a table, and the requests that wait on their replies.
pub(crate) type Waiting = Arc<Mutex<(u64, HashMap<u64, Waiter>)>>;

/// A way to request the rows of the kernel's tables from any thread.
#[derive(Clone)]
pub(crate) struct Fetcher {
    requests: Sender<Vec<u8>>,
    waiting: Waiting,
}

impl Fetcher {
    /// Requests `rows` of the table `name`. The reply arrives on the receiver.
    ///
    /// The receiver ends without a reply where the kernel ends first.
    pub(crate) fn rows(&self, name: &str, rows: Range<usize>) -> Receiver<Option<Sample>> {
        let (reply, receiver) = mpsc::channel();
        let request = json!({"msg_type": "rows_request", "name": name, "start": rows.start, "count": rows.len()});
        self.request(request, Waiter::Rows(reply));
        receiver
    }

    /// Requests the slices of the array `name` from the band `start`.
    ///
    /// The reply arrives like one to [`Fetcher::rows`].
    pub(crate) fn slices(&self, name: &str, start: usize) -> Receiver<Option<Part>> {
        let (reply, receiver) = mpsc::channel();
        let request = json!({"msg_type": "slices_request", "name": name, "start": start});
        self.request(request, Waiter::Slices(reply));
        receiver
    }

    fn request(&self, mut request: Value, waiter: Waiter) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.0 += 1;
        request["id"] = waiting.0.into();
        let id = waiting.0;
        waiting.1.insert(id, waiter);
        let mut line = request.to_string().into_bytes();
        line.push(b'\n');
        _ = self.requests.send(line);
    }
}

/// A file or a folder that a cell read.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct PathStamp {
    pub(crate) path: String,
    pub(crate) size: u64,
    pub(crate) modified: u64,
}

impl PathStamp {
    /// Stamps `path` now, and leaves out the size of a folder.
    pub(crate) fn now(path: &str) -> Option<PathStamp> {
        let found = std::fs::metadata(path).ok()?;
        let since = found.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        let size = if found.is_dir() { 0 } else { found.len() };
        Some(PathStamp { path: path.to_string(), size, modified: since.as_nanos() as u64 })
    }
}

/// The end of a cell's execution.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ExecuteReply {
    pub(crate) status: Status,
    pub(crate) elapsed: Duration,
    /// Whether its names were loaded from the cache rather than run.
    pub(crate) cached: bool,
    /// The files read and the folders listed.
    pub(crate) files: Vec<PathStamp>,
    /// Whether it wrote a file, or opened a socket or a database.
    pub(crate) effects: bool,
}

/// The failure of a cell.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Failure {
    /// The exception's type and its text.
    pub(crate) ename: String,
    pub(crate) evalue: String,
    /// The traceback, cut to the notebook's frames.
    pub(crate) traceback: String,
    /// The line of the file from 1 where it failed.
    pub(crate) line: Option<usize>,
    /// The message on a line of its own, such as `ValueError: boom`.
    pub(crate) message: String,
}

/// A kernel's process.
pub(crate) struct Process {
    work: Work<Message>,
    requests: Sender<Vec<u8>>,
}

/// The Python that a notebook runs.
pub(crate) struct Python {
    /// The program, such as `.venv/bin/python3` or `python3`.
    pub(crate) program: String,
    pub(crate) env: Vec<(String, String)>,
}

impl Python {
    /// Picks the Python of a notebook of `kind` in the project at `root`.
    pub(crate) fn new(kind: Option<Kind>, (root, context): (&Path, Option<&Path>)) -> Python {
        let Some(kind) = kind else {
            return Python { program: crate::system::PYTHON.into(), env: Vec::new() };
        };
        Python {
            program: kind.program((root, context), crate::system::PYTHON),
            env: kind.launch(context).env,
        }
    }
}

/// Writes [`SCRIPT`] to the file of the cache that its hash names.
///
/// A new file is written whole before it takes its name, so a kernel that starts at the same time never reads part.
fn script() -> std::io::Result<PathBuf> {
    let folder = storage::cache();
    let file = folder.join(format!("kernel-{:016x}.py", storage::hash(SCRIPT.as_bytes())));
    if !file.is_file() {
        storage::write_whole(&file, SCRIPT.as_bytes())?;
        // The script of an older build is no longer run, unless a kernel of that build still holds it open.
        let names = std::fs::read_dir(&folder)?.flatten().map(|entry| entry.path());
        let old = names.filter(|path| *path != file && is_script(path));
        old.for_each(|path| _ = std::fs::remove_file(path));
    }
    Ok(file)
}

/// Whether `path` is a file of the kernel's script that [`script`] wrote.
fn is_script(path: &Path) -> bool {
    let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    name.starts_with("kernel-") && name.ends_with(".py")
}

impl Process {
    /// Starts `python` on the script in the folder `dir`, waking `ctx` as it sends.
    pub(crate) fn start(ctx: &egui::Context, python: &Python, dir: &Path) -> Process {
        let (program, env, dir) = (python.program.clone(), python.env.clone(), dir.to_path_buf());
        let (requests, stream) = mpsc::channel();
        let work = Work::start(ctx, None, move |job| {
            let script = script().map_err(|why| format!("Could not write the kernel: {why}"))?;
            let args = [OsStr::new("-u"), OsStr::new("-c"), OsStr::new(BOOT), script.as_os_str()];
            let mut command = work::command(&program, args, &dir);
            command.envs(env.iter().map(|(key, value)| (key, value)));
            let errors = Arc::new(Mutex::new(Vec::new()));
            let lines = Arc::clone(&errors);
            let each = Box::new(move |line| work::lock(&lines).push(line));
            let mut python = (job.spawn_logged(command, Stdin::Stream(stream), Some(each)))
                .map_err(|why| match why.ends_with("is not installed") {
                    true => missing(),
                    false => format!("Could not start Python: {why}"),
                })?;
            let mut old = None;
            work::lines(python.stdout()?, |line| {
                old = old.take().or_else(|| too_old(&line));
                parse(&line).is_none_or(|m| job.send(m))
            })?;
            let end = python.wait();
            if let Some(version) = old {
                return Err(format!(
                    "Notebooks need Python {OLDEST} or later, but `{program}` is Python {version}"
                ));
            }
            let mut errors = std::mem::take(&mut *work::lock(&errors));
            if end.is_err() && errors.iter().any(|line| is_stub(line)) {
                return Err(missing());
            }
            errors.truncate(errors.iter().rposition(|line| !line.trim().is_empty()).unwrap_or(0));
            if end.is_err() && !errors.is_empty() {
                job.send(Message::Crash(errors.join("\n")));
            }
            end
        });
        Process { work, requests }
    }

    /// Sends `request` if the process still runs.
    pub(crate) fn send(&self, request: &Value) {
        let mut line = request.to_string().into_bytes();
        line.push(b'\n');
        _ = self.requests.send(line);
    }

    /// Requests that the kernel run `code` of the cell `id` as `count`.
    ///
    /// If `cache` names a cache file, the cell's names load from it, and the cell runs only where they do not.
    pub(crate) fn execute(
        &self,
        (id, path): (u64, &str),
        (line, code): (usize, &str),
        count: u32,
        cache: Option<&Path>,
    ) {
        let request = json!({"msg_type": "execute_request", "id": id, "path": path, "line": line,
            "code": code, "count": count, "cache": cache});
        self.send(&request);
    }

    /// Requests that the kernel pickle `names` into `file`.
    pub(crate) fn store(&self, id: u64, names: &[String], file: &Path) {
        self.send(&json!({"msg_type": "store_request", "id": id, "names": names, "file": file}));
    }

    /// Requests that the kernel import again each module of the workspace that a run needs.
    pub(crate) fn reload(&self, paths: &[String]) {
        self.send(&json!({"msg_type": "reload_request", "paths": paths}));
    }

    /// Queries what each of `cells` binds and reads.
    pub(crate) fn analyze(&self, cells: &[(u64, String)]) {
        let cells: serde_json::Map<String, Value> =
            cells.iter().map(|(key, code)| (key.to_string(), Value::from(code.as_str()))).collect();
        self.send(&json!({"msg_type": "analyze_request", "cells": cells}));
    }

    /// Requests each name in the namespace.
    pub(crate) fn inspect(&self) {
        self.send(&json!({"msg_type": "inspect_request"}));
    }

    /// Requests the member of the name `name` that the place of a member at each step of `path` finds.
    pub(crate) fn members(&self, name: &str, path: &[usize]) {
        self.send(&json!({"msg_type": "members_request", "name": name, "path": path}));
    }

    /// Makes a [`Fetcher`] whose replies go to `waiting`.
    pub(crate) fn fetcher(&self, waiting: &Waiting) -> Fetcher {
        Fetcher { requests: self.requests.clone(), waiting: Arc::clone(waiting) }
    }

    /// Deletes `names` from the namespace.
    pub(crate) fn forget(&self, names: &[String]) {
        self.send(&json!({"msg_type": "forget_request", "names": names}));
    }

    /// Takes what it sent since the last call.
    pub(crate) fn take(&mut self) -> Vec<Message> {
        self.work.take()
    }

    /// Returns how its process ended.
    pub(crate) fn outcome(&self) -> Option<&Outcome> {
        self.work.outcome()
    }

    /// Raises `KeyboardInterrupt` in the cell running, if any.
    ///
    /// A signal also reaches the subprocesses of the cell. Windows ends a process in place of a signal, so there the
    /// kernel reads the interrupt as a request.
    pub(crate) fn interrupt(&self) {
        match cfg!(windows) {
            true => self.send(&json!({"msg_type": "interrupt_request"})),
            false => self.work.interrupt(),
        }
    }

    /// Ends its process group.
    pub(crate) fn kill(&mut self) {
        self.work.cancel();
    }
}

/// Builds the message for a notebook that has no Python to run on.
fn missing() -> String {
    format!("Python was not found on the editor's `PATH`. Notebooks need Python {OLDEST} or later.")
}

/// Whether `line` of stderr is from a program that macOS or Windows puts in the place of a Python not yet installed.
fn is_stub(line: &str) -> bool {
    line.starts_with("xcode-select:") || line.starts_with("Python was not found")
}

/// Reads the version of a Python that [`BOOT`] found to be too old.
fn too_old(line: &str) -> Option<String> {
    let value: Value = serde_json::from_str(Some(line).filter(|l| l.contains("too_old"))?).ok()?;
    (value["msg_type"] == "too_old").then(|| value["python"].as_str().map(str::to_string))?
}

fn parse(line: &str) -> Option<Message> {
    let value: Value = serde_json::from_str(line).ok()?;
    let id = || value["id"].as_u64();
    let text = |key: &str| value[key].as_str().unwrap_or_default().to_string();
    Some(match value["msg_type"].as_str()? {
        "hello" => Message::Hello(text("python")),
        "stream" => Message::Stream(id()?, text("text")),
        kind @ ("execute_result" | "display_data") => {
            let data = &value["data"];
            if data.as_object().is_some_and(|data| data.keys().any(|kind| kind != "text/plain")) {
                let metadata = value.get("metadata").cloned().unwrap_or_else(|| json!({}));
                let output = json!({"output_type": kind, "data": data, "metadata": metadata});
                return Some(Message::Rich(id()?, output));
            }
            let plain = data["text/plain"].as_str().unwrap_or_default();
            Message::Display(id()?, plain.to_string(), kind == "execute_result")
        }
        "error" => Message::Error(
            id()?,
            Failure {
                ename: text("ename"),
                evalue: text("evalue"),
                traceback: text("traceback"),
                line: value["line"].as_u64().filter(|&n| n > 0).map(|n| n as usize),
                message: text("message"),
            },
        ),
        "execute_reply" => {
            let status = match value["status"].as_str() {
                Some("ok") => Status::Ok,
                Some("aborted") => Status::Aborted,
                _ => Status::Error,
            };
            let elapsed = value["elapsed"].as_f64().unwrap_or(0.0);
            let elapsed = Duration::try_from_secs_f64(elapsed).unwrap_or_default();
            // The kernel names each path in the platform's own form, such as `C:\data.csv`.
            let stamps = |key: &str| -> Vec<PathStamp> {
                let found = value[key].as_array().into_iter().flatten();
                let stamp = |found: &Value| {
                    let path = crate::workspace::FilePath::from(found[0].as_str()?).to_string();
                    Some(PathStamp { path, size: found[1].as_u64()?, modified: found[2].as_u64()? })
                };
                found.filter_map(stamp).collect()
            };
            let mut files = stamps("files");
            files.extend(stamps("folders"));
            let effects = value["effects"].as_bool().unwrap_or(true);
            let cached = value["cached"].as_bool().unwrap_or(false);
            Message::Reply(id()?, ExecuteReply { status, elapsed, cached, files, effects })
        }
        "analyze_reply" => {
            let cells = value["cells"].as_object()?;
            let names = |found: &Value, key: &str| -> Vec<String> {
                let names = found[key].as_array().into_iter().flatten();
                names.filter_map(|n| n.as_str().map(str::to_string)).collect()
            };
            let analysis = |found: &Value| Analysis {
                binds: names(found, "binds"),
                mutates: names(found, "mutates"),
                imports: names(found, "imports"),
                reads: names(found, "reads"),
                dynamic: found["dynamic"].as_bool().unwrap_or(false),
                pure: found["pure"].as_bool().unwrap_or(false),
                error: found["error"].as_bool().unwrap_or(false),
            };
            let each =
                cells.iter().filter_map(|(key, found)| Some((key.parse().ok()?, analysis(found))));
            Message::Analyzed(each.collect())
        }
        "inspect_reply" => {
            Message::Variable(value["names"].as_array()?.iter().map(variable).collect())
        }
        "members_reply" => {
            let path = value["path"].as_array()?.iter().filter_map(Value::as_u64);
            let found = Some(&value["found"]).filter(|found| found.is_object()).map(variable);
            Message::Members(text("name"), path.map(|at| at as usize).collect(), found)
        }
        "rows_reply" => {
            let found = Some(&value["found"]).filter(|found| found.is_object()).map(sample);
            Message::Rows(id()?, found)
        }
        "slices_reply" => Message::Slices(id()?, Part::read(&value["found"])),
        _ => return None,
    })
}

fn text(found: &Value, key: &str) -> String {
    found[key].as_str().unwrap_or_default().to_string()
}

/// Reads the columns, the rows and the count of the rows of a table.
fn sample(found: &Value) -> Sample {
    let texts = |found: &Value| -> Vec<String> {
        let each = found.as_array().into_iter().flatten();
        each.map(|cell| cell.as_str().unwrap_or_default().to_string()).collect()
    };
    let rows = found["rows"].as_array().into_iter().flatten();
    Sample {
        columns: texts(&found["columns"]),
        rows: rows.map(|row| (text(row, "label"), texts(&row["cells"]))).collect(),
        total: found["total"].as_u64().unwrap_or_default() as usize,
        widest: text(found, "widest"),
        items: found["items"].as_bool().unwrap_or(false),
        constants: crate::filetype::Kind::Python.constants(),
    }
}

impl Variable {
    /// Writes the type with the type of its items, such as `list[int]`.
    pub(crate) fn annotation(&self) -> std::borrow::Cow<'_, str> {
        match self.item.is_empty() {
            true => self.kind.as_str().into(),
            false => format!("{}[{}]", self.kind, self.item).into(),
        }
    }
}

/// Reads a variable of an `inspect_reply` and its members.
fn variable(found: &Value) -> Variable {
    let sample = found.get("sample").filter(|s| s.is_object()).map(|s| Arc::new(sample(s)));
    Variable {
        name: text(found, "name"),
        kind: text(found, "type"),
        item: text(found, "item"),
        value: text(found, "value"),
        size: text(found, "size"),
        children: found["children"].as_array().into_iter().flatten().map(variable).collect(),
        more: found["more"].as_u64().unwrap_or_default() as usize,
        opens: found["opens"].as_bool().unwrap_or(false),
        definition: found["definition"].as_bool().unwrap_or(false),
        sample,
    }
}

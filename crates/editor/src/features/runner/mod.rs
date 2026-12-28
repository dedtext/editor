//! The lines that a key in a file's gutter runs and their runs.
//!
//! Each is found by reading the text. A run saves the file, then runs the command with stderr joined to stdout, and
//! shows the output under the runnable.
//! The output of a test run is read into each test's outcome and the lines where tests failed.

pub(crate) mod gutter;

mod invoke;
mod read;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ropey::Rope;
use ui::RunState;

use crate::document::doc::{after_splice, line};
use crate::document::marks::{self, Layer, Reset};
use crate::document::{Doc, DocId, Splice};
use crate::filetype::Kind;
use crate::system::work::{self, Outcome, Stdin, Work};
use crate::system::{Revision, Seen};
use crate::workspace::FilePath;
use crate::workspace::paths;
pub(crate) use invoke::{Invocation, Origin, colored};
pub(crate) use read::{Failure, Reader, Results, located};

/// The most bytes of output that a run keeps, dropping its oldest lines past them.
const OUTPUT_BYTES: usize = 1 << 20;

/// The key under which the runner writes the uncounted failures of its runs.
pub(crate) const RUNNER: &str = "runner";

/// A program that a key runs.
///
/// A key of a tool runs the block of its name, and a key without a name runs the file's whole unit.
pub(crate) struct Tool {
    /// The label of the key that runs the whole unit.
    pub(crate) verb: &'static str,
    /// The label of the key of a block by its name.
    pub(crate) block_label: fn(&str) -> String,
    /// The label of the unit's button in the tab bar.
    pub(crate) button: Option<&'static str>,
    /// Whether its keys are tests.
    pub(crate) tests: bool,
    /// Whether a run of the whole unit says how each key went.
    pub(crate) covers: bool,
    /// The name that the tool prints for a key's name in a file.
    ///
    /// The editor reads the name only where a run of the unit covers the keys.
    pub(crate) printed: fn(&Path, &str, &str) -> String,
    pub(crate) command: fn(&Call) -> Result<Invocation, String>,
    /// The reader of its output when more than its outcome counts.
    pub(crate) reader: Option<Reader>,
    /// How many times the usual grace its process is given to stop.
    pub(crate) grace: u32,
    /// Whether a run covers every file of the file's folder.
    pub(crate) folder: bool,
    /// Says what the latest run found of the block of a key.
    pub(crate) marks: Option<Marker>,
    /// Whether a run only reads, so that a change of context runs the tool again rather than leaving the output stale.
    pub(crate) read_only: bool,
}

impl Tool {
    /// Builds a tool whose key of a name is labelled `Run` and the name, and whose unit is labelled `verb`.
    pub(crate) const fn new(
        verb: &'static str,
        command: fn(&Call) -> Result<Invocation, String>,
    ) -> Tool {
        Tool {
            verb,
            block_label: |name| format!("Run {name}"),
            button: None,
            tests: false,
            covers: false,
            printed: |_, _, name| name.to_string(),
            command,
            reader: None,
            grace: 1,
            folder: false,
            marks: None,
            read_only: false,
        }
    }

    /// Builds a tool of tests that reads its output with `reader`.
    pub(crate) const fn tests(
        reader: Reader,
        command: fn(&Call) -> Result<Invocation, String>,
    ) -> Tool {
        Tool {
            block_label: |_| "Run Test".to_string(),
            tests: true,
            covers: true,
            reader: Some(reader),
            ..Tool::new("Run Tests", command)
        }
    }

    /// A tool that runs a file's `main` or script.
    pub(crate) const fn main(
        verb: &'static str,
        command: fn(&Call) -> Result<Invocation, String>,
    ) -> Tool {
        Tool { button: Some("Run"), ..Tool::new(verb, command) }
    }
}

/// A function that returns the state and note that a run gives the key of a block.
pub(crate) type Marker = fn(&Ran, &Runnable) -> Option<(RunState, String)>;

// A tool is the same tool only by its address.
impl PartialEq for Tool {
    fn eq(&self, other: &Tool) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for Tool {}

impl std::hash::Hash for Tool {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::ptr::hash(self, state);
    }
}

impl std::fmt::Debug for Tool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.verb)
    }
}

/// The target that a key runs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Target {
    pub(crate) tool: &'static Tool,
    /// The block to run in place of the file's whole unit.
    pub(crate) name: Option<String>,
    /// The report of a language server on it.
    pub(crate) server_command: Option<Box<ServerCommand>>,
}

/// A runnable that a language server reports.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ServerCommand {
    pub(crate) label: String,
    pub(crate) command: Invocation,
}

/// Lines that a key runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Runnable {
    pub(crate) line: usize,
    pub(crate) end: usize,
    pub(crate) target: Target,
}

/// The parts that the command of a key is built from.
pub(crate) struct Call<'a> {
    pub(crate) root: &'a Path,
    /// The file's path within `root`.
    pub(crate) path: &'a str,
    /// The file at `path` in `root`.
    pub(crate) file: PathBuf,
    pub(crate) dir: PathBuf,
    pub(crate) file_name: String,
    /// The name of the key.
    pub(crate) name: Option<&'a str>,
    /// The keys that a run of the whole unit also runs, such as the file's tests.
    pub(crate) keys: &'a [Target],
    /// The name that the tool prints for each key that it runs.
    pub(crate) printed: Vec<String>,
    /// The context that was picked for the folder of the file, such as the root module that plans a child module.
    pub(crate) context: Option<&'a Path>,
}

impl Target {
    /// Makes a key for `tool` that runs the block `name`.
    pub(crate) fn block(tool: &'static Tool, name: impl Into<String>) -> Target {
        Target { tool, name: Some(name.into()), server_command: None }
    }

    /// Makes a key for `tool` that runs the file's whole unit.
    pub(crate) fn whole(tool: &'static Tool) -> Target {
        Target { tool, name: None, server_command: None }
    }

    /// Names this target when it is a key of `tool` that runs a block.
    pub(crate) fn name_of(&self, tool: &Tool) -> Option<&str> {
        self.name.as_deref().filter(|_| self.tool == tool)
    }

    /// Labels its key and the item in the gutter's menu.
    pub(crate) fn label(&self) -> String {
        match (&self.server_command, &self.name) {
            (Some(served), _) => served.label.clone(),
            (None, Some(name)) => (self.tool.block_label)(name),
            (None, None) => self.tool.verb.to_string(),
        }
    }

    /// Whether its output goes to the drawer.
    pub(crate) fn drawn(&self) -> bool {
        self.name.is_none()
    }

    /// Labels its button in the tab bar.
    pub(crate) fn unit_label(&self) -> String {
        self.tool.button.unwrap_or(self.tool.verb).to_string()
    }

    /// Builds the whole-unit target whose run also runs this key, such as Run Tests for a test.
    pub(crate) fn whole_unit(&self) -> Option<Target> {
        (self.tool.covers && self.name.is_some()).then(|| Target::whole(self.tool))
    }

    /// Whether it runs a test.
    pub(crate) fn tests(&self) -> bool {
        self.tool.tests && self.name.is_some()
    }

    /// Whether it runs every test of the file.
    pub(crate) fn every_test(&self) -> bool {
        self.tool.tests && self.name.is_none()
    }

    /// The name that the tool prints for each key that it runs in `path`.
    ///
    /// `keys` are the keys that it also runs, such as the file's tests for a run of every test.
    fn names(&self, root: &Path, path: &str, keys: &[Target]) -> Vec<(Target, String)> {
        let targets = if keys.is_empty() { std::slice::from_ref(self) } else { keys };
        // A server names a key as its tool prints it.
        let printed = |t: &Target| {
            let name = t.name.as_deref().filter(|_| t.tool.covers)?;
            Some(match t.server_command {
                Some(_) => name.to_string(),
                None => (t.tool.printed)(root, path, name),
            })
        };
        targets.iter().filter_map(|t| Some((t.clone(), printed(t)?))).collect()
    }

    /// The program with its arguments, working folder and environment.
    fn command(
        &self,
        root: &Path,
        path: &str,
        keys: &[Target],
        context: Option<&Path>,
    ) -> Result<Invocation, String> {
        if let Some(served) = &self.server_command {
            return Ok(served.command.clone());
        }
        if self.every_test() && keys.is_empty() {
            return Err("The file has no tests".to_string());
        }
        let file = root.join(path);
        let printed = self.names(root, path, keys).into_iter().map(|(_, name)| name).collect();
        (self.tool.command)(&Call {
            root,
            path,
            dir: file.parent().unwrap_or(root).to_path_buf(),
            file_name: file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            file,
            name: self.name.as_deref(),
            keys,
            printed,
            context,
        })
    }
}

/// Chooses the action that runs the whole unit of the file `path` of `kind`.
///
/// A kind's row may name the unit, such as the image of a Dockerfile or the module of a Terraform file. Otherwise it is
/// the key of the file that runs a whole unit and not tests, such as a `main`, a script's `__main__` or a TeX document.
pub(crate) fn unit(kind: Option<Kind>, path: &str, runnables: &[Runnable]) -> Option<Target> {
    match kind?.filetype().unit {
        Some(unit) => unit(path),
        None => runnables.iter().map(|r| &r.target).find(|t| t.drawn() && !t.tests()).cloned(),
    }
}

/// Finds what the keys of `text` run with the scanner of the kind.
pub(crate) fn runnables(kind: Option<Kind>, path: &str, text: &Rope) -> Vec<Runnable> {
    let Some(scan) = kind.and_then(|kind| kind.filetype().runnables) else { return Vec::new() };
    let crossing = crossing(text);
    scan(&Scan { path, lines: &split(text, &crossing) })
}

/// The lines of a file that a scanner finds keys in.
pub(crate) struct Scan<'a> {
    pub(crate) path: &'a str,
    pub(crate) lines: &'a [&'a str],
}

/// Collects the lines of `text` that cross from one chunk to the next.
fn crossing(text: &Rope) -> Vec<String> {
    let (mut crossing, mut begun) = (Vec::new(), String::new());
    for chunk in text.chunks() {
        let mut rest = chunk;
        while let Some(end) = rest.find('\n') {
            if !begun.is_empty() {
                crossing.push(std::mem::take(&mut begun) + &rest[..end]);
            }
            rest = &rest[end + 1..];
        }
        begun.push_str(rest);
    }
    if !begun.is_empty() {
        crossing.push(begun);
    }
    crossing
}

/// Splits `text` into lines without their line breaks.
///
/// A line borrows from its chunk, or from `crossing` where it crosses into the next, as [`crossing`] finds.
fn split<'t>(text: &'t Rope, crossing: &'t [String]) -> Vec<&'t str> {
    let mut lines = Vec::with_capacity(text.len_lines());
    let (mut crossing, mut open) = (crossing.iter(), false);
    let mut line = |in_chunk: &'t str, open: &mut bool| {
        let in_chunk = if std::mem::take(open) {
            crossing.next().map_or("", String::as_str)
        } else {
            in_chunk
        };
        lines.push(in_chunk.trim_end_matches('\r'));
    };
    for chunk in text.chunks() {
        let mut rest = chunk;
        while let Some(end) = rest.find('\n') {
            line(&rest[..end], &mut open);
            rest = &rest[end + 1..];
        }
        open |= !rest.is_empty();
    }
    line("", &mut open);
    lines
}

/// The runnables of a text.
#[derive(Default)]
pub(crate) struct Runnables {
    /// The lines that keys in the gutter run.
    found: Option<(i32, Vec<Runnable>)>,
    /// The job finding the runnables of a large text off the frame.
    scanning: Option<(i32, Work<Vec<Runnable>>)>,
    /// What its server says runs.
    served: Vec<Runnable>,
}

impl Layer for Runnables {
    fn moved(&mut self, splice: &Splice, context: &mut marks::Context<'_>) {
        if let Some((_, found)) = &mut self.found {
            moved_lines(splice, context.text, found);
        }
        moved_lines(splice, context.text, &mut self.served);
    }

    fn reset(&mut self, reset: Reset, _: &mut marks::Context<'_>) {
        match reset {
            Reset::Text => *self = Runnables::default(),
            Reset::Path => (self.found, self.scanning) = (None, None),
            Reset::Kind => {}
        }
    }
}

/// Moves `found` from the text before `splice` to its lines in `text`.
///
/// A runnable goes if the splice removed its first line. One ending in removed lines ends where the new text does.
fn moved_lines(splice: &Splice, text: &Rope, found: &mut Vec<Runnable>) {
    let line = text.byte_to_line(splice.at);
    let removed = splice.removed.matches('\n').count();
    let inserted = splice.inserted.matches('\n').count();
    found.retain(|r| r.line <= line || r.line > line + removed);
    let moved = |l: usize| after_splice(l, line, (removed, inserted), true);
    for runnable in found {
        let start = moved(runnable.line);
        (runnable.line, runnable.end) = (start, moved(runnable.end).max(start));
    }
}

/// The runnables of a text.
impl Doc {
    pub(crate) fn runnables(&self) -> Option<&(i32, Vec<Runnable>)> {
        self.layers().runnables.found.as_ref()
    }

    /// Takes what its server said runs since the last call.
    fn take_served(&mut self) {
        let answer = self.layers_mut().served.0.take();
        let Some((version, utf16, items)) = answer else { return };
        let spans = items.into_iter().map(|item| (item.start, item.end, item));
        let text = self.text();
        let mut served: Vec<Runnable> = (self.regions(version, spans, utf16).into_iter())
            .map(|(range, item)| Runnable {
                line: line(text, range.start),
                end: line(text, range.end.saturating_sub(1).max(range.start)),
                target: item.target,
            })
            .collect();
        served.sort_by_key(|r| r.line);
        served.dedup_by_key(|r| r.line);
        let layer = &mut self.layers_mut().runnables;
        (layer.served, layer.found) = (served, None);
    }

    /// Searches the file for runnables once its text changes.
    ///
    /// What its server says runs, moved through the edits since, is used over what the text reads as once the server
    /// says anything. A notebook has none, because its cells have the keys, and a buffer has none, because a run reads
    /// the file on disk. A text past `frame_bytes` is scanned off the frame, at most one scan at a time, and a scan of an
    /// older version is dropped once it ends.
    pub(crate) fn scan(&mut self, ctx: &egui::Context, frame_bytes: usize) {
        self.take_served();
        let version = self.version();
        if self.runnables().is_some_and(|(found, _)| *found == version) {
            return;
        }
        let scans = self.cells().is_empty() && paths::on_disk(self.path());
        let (kind, path, text) = (self.kind(), self.path().to_string(), self.text().clone());
        let layer = &mut self.layers_mut().runnables;
        if !scans || !layer.served.is_empty() {
            layer.found = Some((version, layer.served.iter().filter(|_| scans).cloned().collect()));
            return;
        }
        if let Some((scanned, work)) = &mut layer.scanning {
            let found = work.take().pop();
            if found.is_none() && work.outcome().is_none() {
                return;
            }
            let scanned = *scanned;
            layer.scanning = None;
            if let Some(found) = found.filter(|_| scanned == version) {
                layer.found = Some((version, found));
                return;
            }
        }
        if text.len_bytes() <= frame_bytes {
            layer.found = Some((version, runnables(kind, &path, &text)));
            return;
        }
        let work = Work::start(ctx, None, move |job| {
            job.send(runnables(kind, &path, &text));
            Ok(())
        });
        layer.scanning = Some((version, work));
    }
}

/// Measures the width of the indent of `line`.
pub(crate) fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Finds where the block that `line` heads ends, through later lines that are indented further.
pub(crate) fn indented_end(lines: &[&str], line: usize) -> usize {
    let at = indent(lines[line]);
    block_end(lines, line, |text| indent(text) > at)
}

/// Follows the block that `line` heads to its last line.
///
/// A blank line or a `#` comment does not end the block, and is in it only where more of the block follows.
pub(crate) fn block_end(lines: &[&str], line: usize, within: impl Fn(&str) -> bool) -> usize {
    let mut end = line;
    for (k, text) in lines.iter().enumerate().skip(line + 1) {
        let trimmed = text.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        if within(text) {
            end = k;
        } else if !trimmed.starts_with('#') {
            break;
        }
    }
    end
}

/// Yields the braces of `line` that open and close blocks, outside its strings, chars and `//` comments.
pub(crate) fn braces(line: &str) -> impl Iterator<Item = bool> + '_ {
    let bytes = line.as_bytes();
    let braced = bytes.iter().any(|b| matches!(b, b'{' | b'}'));
    let (mut at, mut quoted) = (if braced { 0 } else { bytes.len() }, None);
    std::iter::from_fn(move || {
        while at < bytes.len() {
            let b = bytes[at];
            at += 1;
            match (quoted, b) {
                (Some(_), b'\\') => at += 1,
                (Some(q), _) if b == q => quoted = None,
                (Some(_), _) => {}
                (None, b'/') if bytes.get(at) == Some(&b'/') => at = bytes.len(),
                (None, b'"' | b'`') => quoted = Some(b),
                // A char such as `'{'`, which a lifetime such as `'a` is not.
                (None, b'\'') if bytes.get(at + 1) == Some(&b'\'') => at += 2,
                (None, b'\'') if bytes.get(at) == Some(&b'\\') => {
                    at = bytes[at..]
                        .iter()
                        .position(|&c| c == b'\'')
                        .map_or(bytes.len(), |k| at + k + 1);
                }
                (None, b'{') => return Some(true),
                (None, b'}') => return Some(false),
                _ => {}
            }
        }
        None
    })
}

/// The line that closes the first brace opened at or after `line`.
pub(crate) fn braced_end(lines: &[&str], line: usize) -> usize {
    let mut depth = 0usize;
    let mut opened = false;
    for (k, text) in lines.iter().enumerate().skip(line) {
        for open in braces(text) {
            if open {
                (depth, opened) = (depth + 1, true);
            } else {
                depth = depth.saturating_sub(1);
            }
            if opened && depth == 0 {
                return k;
            }
        }
    }
    lines.len().saturating_sub(1).max(line)
}

/// A run of a key's command.
pub(crate) struct Ran {
    /// The document of its file.
    pub(crate) doc: DocId,
    pub(crate) path: FilePath,
    pub(crate) target: Target,
    /// The version of the file's text that was run.
    pub(crate) version: i32,
    /// Its process once the file is saved and the run starts.
    work: Option<Work<Message>>,
    /// The printed text, without the escape codes that colored it.
    pub(crate) output: String,
    /// The spans of `output` that the program colored.
    pub(crate) runs: Vec<lex::ansi::Run>,
    /// The numbers and constants of `output` on the lines that the program left uncolored.
    pub(crate) tokens: Vec<(std::ops::Range<usize>, lex::Token)>,
    /// The words that the language of the file prints for its constants.
    constants: &'static [&'static str],
    /// The style that its output leaves set.
    reader: lex::ansi::Reader,
    /// Each test of the run by the name that its tool prints.
    names: Option<Vec<(Target, String)>>,
    pub(crate) results: Results,
    /// The root module that a plan of a child module ran in.
    pub(crate) origin: Option<Box<Origin>>,
    /// The context of the file that it ran in, such as a Python environment.
    pub(crate) context: Option<PathBuf>,
    pub(crate) started: Instant,
    /// The count of the lines that it has read.
    read: u64,
    elapsed: Option<Duration>,
    /// Why it failed, such as the code that the command exited with.
    pub(crate) why: Option<String>,
}

impl Ran {
    pub(crate) fn state(&self) -> RunState {
        match self.work.as_ref().map(|w| (self.elapsed, w.outcome())) {
            Some((Some(_), Some(Outcome::Done))) => RunState::Passed,
            Some((Some(_), Some(Outcome::Cancelled))) => RunState::Stopped,
            Some((Some(_), Some(_))) => RunState::Failed,
            _ if self.why.is_some() => RunState::Failed,
            _ => RunState::Running,
        }
    }

    /// Returns how it went in words, such as `12s` or `Failed · 3.1s`.
    ///
    /// A run says `Running…` until it has run a second, and then counts its time.
    pub(crate) fn status(&self) -> String {
        let time = self.elapsed.map(crate::views::output::ended_label).unwrap_or_default();
        match self.state() {
            RunState::Running if self.work.is_none() => "Saving…".to_string(),
            RunState::Running => crate::views::output::running_label(self.started.elapsed())
                .unwrap_or_else(|| "Running…".to_string()),
            RunState::Stopped => "Stopped".to_string(),
            RunState::Failed if self.elapsed.is_some() => format!("Failed · {time}"),
            RunState::Failed => "Failed".to_string(),
            _ => time,
        }
    }

    /// Whether it has not ended.
    pub(crate) fn running(&self) -> bool {
        self.state() == RunState::Running
    }

    /// Returns how `target` went in this run.
    ///
    /// A key that the run started on and did not say failed went as the run did, or passed where the run failed
    /// on another key.
    pub(crate) fn outcome(&self, target: &Target) -> Option<RunState> {
        let (_, name) = self.names.iter().flatten().find(|(t, _)| t == target)?;
        match self.results.outcome(name)? {
            RunState::Running if !self.running() && self.state() == RunState::Stopped => {
                Some(RunState::Stopped)
            }
            RunState::Running if !self.running() => Some(RunState::Passed),
            state => Some(state),
        }
    }

    /// The lines where tests failed or the code did not compile.
    pub(crate) fn failures(&self) -> &[Failure] {
        &self.results.failures
    }

    /// Whether any test of its own ended.
    pub(crate) fn tested(&self) -> bool {
        !self.results.outcomes.is_empty()
    }

    /// Builds a failed run of `target` whose output is `output`.
    #[cfg(test)]
    pub(crate) fn failed(
        doc: DocId,
        path: &FilePath,
        target: Target,
        version: i32,
        output: &str,
    ) -> Ran {
        let mut results = Results::new(target.tool.reader);
        output.lines().for_each(|line| results.read(line));
        let mut runner = Runner::default();
        runner.request((doc, path, &[]), target);
        let mut ran = runner.runs.remove(0);
        (ran.version, ran.output, ran.results) = (version, output.to_string(), results);
        ran.why = Some("exit status: 1".to_string());
        ran
    }

    /// Collects what the process printed since the last frame, and notes how the process ended once it has.
    fn pump(&mut self) {
        let Some(work) = self.work.as_mut().filter(|_| self.elapsed.is_none()) else { return };
        for message in work.take() {
            let raw = match message {
                Message::Names(names, origin) => {
                    (self.names, self.origin) = (Some(names), origin);
                    continue;
                }
                Message::Line(raw) => raw,
            };
            let (line, runs) = self.reader.line(&raw);
            self.read += 1;
            self.results.read(&line);
            if !self.output.is_empty() {
                self.output.push('\n');
            }
            let at = self.output.len();
            self.output.push_str(&line);
            let moved = |run: lex::ansi::Run| lex::ansi::Run {
                start: run.start + at,
                end: run.end + at,
                ..run
            };
            if runs.is_empty() {
                let tokens = lex::literals(self.constants, &line).into_iter();
                self.tokens
                    .extend(tokens.map(|(range, token)| (range.start + at..range.end + at, token)));
            }
            self.runs.extend(runs.into_iter().map(moved));
        }
        if self.output.len() > OUTPUT_BYTES {
            let cut = self.output.ceil_char_boundary(self.output.len() - OUTPUT_BYTES);
            let cut = self.output[cut..].find('\n').map_or(cut, |k| cut + k + 1);
            self.output.drain(..cut);
            self.runs.retain(|run| run.start >= cut);
            self.runs
                .iter_mut()
                .for_each(|run| (run.start, run.end) = (run.start - cut, run.end - cut));
            self.tokens.retain(|(range, _)| range.start >= cut);
            self.tokens
                .iter_mut()
                .for_each(|(range, _)| *range = range.start - cut..range.end - cut);
        }
        if let Some(outcome) = work.outcome() {
            self.elapsed = Some(self.started.elapsed());
            if let Outcome::Failed(why) = outcome {
                self.why = Some(why.clone());
            }
            // A command that could not be built never ran, so the run has no time.
            if self.names.is_none() && self.why.is_some() {
                (self.work, self.elapsed) = (None, None);
            }
        }
    }
}

/// The runner's state.
#[derive(Default)]
pub(crate) struct Runner {
    pub(crate) runs: Vec<Ran>,
    /// The drawer of each view of a file.
    drawers: HashMap<crate::focus::ViewId, gutter::Drawer>,
    /// The revision of the tabs that the runs were last reconciled with.
    reconciled: Seen<Revision>,
    /// The stamp of the runs and the open files at which their failures were last written.
    failure_stamp: Seen<u64>,
    /// The target whose run each band of the code drawn shows.
    keys: Vec<(usize, Target)>,
    /// The target whose key in the tab band was pressed.
    pressed_target: Option<Target>,
}

impl Runner {
    /// Fetches the run of `target` in `path`.
    pub(crate) fn get(&self, path: &str, target: &Target) -> Option<&Ran> {
        self.runs.iter().find(|r| r.path == path && r.target == *target)
    }

    /// Searches `path` for the latest finished run covering `target`.
    ///
    /// The unit of a tool that covers the folder may be run from any file in the folder of `path`.
    pub(crate) fn covering(&self, path: &str, target: &Target) -> Option<&Ran> {
        let folder = Path::new(path).parent();
        let unit = |r: &Ran| match target.tool.folder {
            true => Path::new(&r.path).parent() == folder,
            false => r.path == path,
        };
        (self.runs.iter())
            .filter(|r| r.target.tool == target.tool && unit(r) && !r.running())
            .filter(|r| r.target.name.is_none() || r.target.name == target.name)
            .max_by_key(|r| r.started)
    }

    /// Stops the last run of `target` and requests another once the file is saved.
    ///
    /// A run of the file's tests stands for the run of each test, so it stops and forgets them too.
    pub(crate) fn request(
        &mut self,
        (doc, path, constants): (DocId, &FilePath, &'static [&'static str]),
        target: Target,
    ) {
        self.forget(path, &target);
        if target.every_test() {
            self.runs.retain(|r| r.path != path || !r.target.tests());
        }
        let ran = Ran {
            doc,
            path: path.clone(),
            target,
            version: 0,
            work: None,
            output: String::new(),
            runs: Vec::new(),
            tokens: Vec::new(),
            constants,
            reader: lex::ansi::Reader::default(),
            names: None,
            results: Results::default(),
            origin: None,
            context: None,
            started: Instant::now(),
            read: 0,
            elapsed: None,
            why: None,
        };
        self.runs.push(ran);
    }

    /// Starts each run of `path` that waited on the save of `version`.
    ///
    /// `keys` are the targets of the file's keys, which a run of a whole unit such as Run Tests also runs.
    pub(crate) fn start(
        &mut self,
        ctx: &egui::Context,
        root: &Path,
        (path, version, keys): (&str, i32, &[Target]),
        context: Option<PathBuf>,
    ) {
        for ran in
            self.runs.iter_mut().filter(|r| r.path == path && r.work.is_none() && r.why.is_none())
        {
            (ran.version, ran.context) = (version, context.clone());
            let covered: Vec<Target> = keys
                .iter()
                .filter(|k| k.whole_unit().as_ref() == Some(&ran.target))
                .cloned()
                .collect();
            let (target, root, path, context) =
                (ran.target.clone(), root.to_path_buf(), path.to_string(), context.clone());
            let grace = work::limits(ctx).stop_grace * target.tool.grace;
            let work = Work::start_graced(ctx, None, grace, move |job| {
                let command = target.command(&root, &path, &covered, context.as_deref())?;
                job.send(Message::Names(
                    target.names(&root, &path, &covered),
                    command.origin.clone(),
                ));
                let args: Vec<&str> = command.args.iter().map(String::as_str).collect();
                let mut process = work::command(&command.program, &args, &command.dir);
                process.envs(command.env.iter().map(|(k, v)| (k, v)));
                let (reader, writer) = std::io::pipe().map_err(|e| e.to_string())?;
                process.stdout(writer.try_clone().map_err(|e| e.to_string())?).stderr(writer);
                // The command, which holds the pipe's writer, is dropped by the spawn, so the reader ends with the
                // process.
                let process = job.spawn(process, Stdin::Closed)?;
                work::lines(reader, |line| job.send(Message::Line(line)))?;
                process.wait()
            });
            ran.results = Results::new(ran.target.tool.reader);
            (ran.work, ran.started) = (Some(work), Instant::now());
        }
    }

    /// Whether a run of `doc` has not ended.
    pub(crate) fn running(&self, doc: DocId) -> bool {
        self.runs.iter().any(|r| r.doc == doc && r.running())
    }

    /// Whether a run of `path` waits on its save.
    pub(crate) fn waiting(&self, path: &str) -> bool {
        self.runs.iter().any(|r| r.path == path && r.work.is_none() && r.why.is_none())
    }

    /// Collects what every run printed since the last frame.
    pub(crate) fn pump(&mut self) {
        self.runs.iter_mut().for_each(Ran::pump);
    }

    /// Stops the run of `target` in `path`.
    pub(crate) fn stop(&mut self, path: &str, target: &Target) {
        let Some(ran) = self.runs.iter_mut().find(|r| r.path == path && r.target == *target) else {
            return;
        };
        match &mut ran.work {
            Some(work) => work.cancel(),
            None => ran.why = Some("Stopped before the file was saved".to_string()),
        }
        ran.pump();
    }

    /// Stops and forgets the run of `target` in `path`.
    pub(crate) fn forget(&mut self, path: &str, target: &Target) {
        self.runs.retain(|r| r.path != path || r.target != *target);
    }
}

/// Whether the file that a tool printed as `printed` is the file `path`.
///
/// A tool prints a path from a folder of its own, such as Cargo's workspace or Go's package, or else a whole path.
pub(crate) fn same_file(printed: &str, path: &str) -> bool {
    let printed = Path::new(printed.strip_prefix("./").unwrap_or(printed));
    match printed.is_absolute() {
        true => printed.ends_with(path),
        false => Path::new(path).ends_with(printed),
    }
}

/// A message from the work of a run.
enum Message {
    Names(Vec<(Target, String)>, Option<Box<Origin>>),
    Line(String),
}

#[cfg(test)]
mod tests;

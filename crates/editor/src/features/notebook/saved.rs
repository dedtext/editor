//! A notebook's outputs as they are saved.
//!
//! Each execution is saved as nbformat writes a code cell, with its count and outputs. The editor's own keys are under
//! the cell's `metadata.ded`:
//!
//!   - `ran`, the hash of the code that ran;
//!   - `elapsed`, the seconds that it took;
//!   - `line`, the line from 0 of the cell where it failed;
//!   - `files`, each file read, with the size and the time of change in ns since 1970 then, by the path from
//!     the notebook's folder.
//!
//! The notebook's `metadata.ded` has these:
//!
//!   - `last_run`, the time in seconds since 1970 that a cell last ended;
//!   - `names`, the names in the kernel when it last answered, each with its type and a short value.
//!     A name that an import or a definition bound has `definition`.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value, json};
use ui::RunState;

use super::kernel::{Failure, PathStamp, Variable};
use super::session::{Execution, Part};
use crate::system::work;
use crate::workspace::FilePath;

/// An execution as a notebook saved it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Record {
    /// Its cell's place: among every cell of an `.ipynb`, and among the code cells of a `.py` notebook.
    pub(crate) index: usize,
    pub(crate) count: u32,
    /// The hash of the code that ran.
    pub(crate) ran: Option<u64>,
    pub(crate) elapsed: Option<Duration>,
    pub(crate) state: RunState,
    pub(crate) parts: Vec<Part>,
    /// The files that it read.
    pub(crate) files: Vec<PathStamp>,
}

/// The executions that a notebook saved, and when a cell of them last ended.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct SavedRuns {
    pub(crate) records: Vec<Record>,
    pub(crate) last_run: Option<SystemTime>,
    /// Whether each record's place is among every cell, as in an `.ipynb`, and not among the code cells.
    pub(crate) every_cell: bool,
    pub(crate) variables: Vec<Variable>,
}

/// Builds the notebook's `metadata.ded` from `last_run` and `variables`.
pub(crate) fn metadata(last_run: Option<SystemTime>, variables: &[Variable]) -> Value {
    let names = variables.iter().map(|v| {
        let mut name = json!({"name": v.name, "type": v.kind, "value": v.value});
        if v.definition {
            name["definition"] = json!(true);
        }
        if !v.item.is_empty() {
            name["item"] = json!(v.item);
        }
        name
    });
    json!({"last_run": last_run.map(seconds), "names": names.collect::<Vec<_>>()})
}

/// Splits `text` into lines as nbformat keeps a multiline string.
fn lines(text: &str) -> Value {
    json!(text.split_inclusive('\n').collect::<Vec<_>>())
}

/// The string that nbformat keeps as `value`.
pub(crate) fn joined(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(lines) => lines.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

/// Whether the output `output` has data beyond its text, such as an image or HTML.
fn rich(output: &Value) -> bool {
    let data = output["data"].as_object();
    data.is_some_and(|data| data.keys().any(|kind| kind != "text/plain"))
}

/// Counts the seconds from 1970 to `at`.
pub(crate) fn seconds(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// The time `seconds` since 1970.
fn time(seconds: f64) -> Option<SystemTime> {
    let since = Duration::try_from_secs_f64(seconds).ok()?;
    SystemTime::UNIX_EPOCH.checked_add(since)
}

/// The record of a code cell's execution.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CellRecord {
    /// The code cell JSON without its outputs.
    cell: Value,
    parts: Vec<Part>,
}

impl CellRecord {
    /// The code cell JSON with its outputs in nbformat's form.
    pub(crate) fn json(&self) -> Value {
        let mut cell = self.cell.clone();
        let count = &cell["execution_count"];
        let outputs = self.parts.iter().map(|part| output(part, count)).collect();
        cell["outputs"] = Value::Array(outputs);
        cell
    }
}

/// Encodes `part` of an execution counted `count` as output JSON.
fn output(part: &Part, count: &Value) -> Value {
    match part {
        Part::Stream(text) => {
            json!({"output_type": "stream", "name": "stdout", "text": lines(text)})
        }
        Part::Result(text) => json!({"output_type": "execute_result", "execution_count": count,
            "data": {"text/plain": lines(text)}, "metadata": {}}),
        Part::Display(text) => json!({"output_type": "display_data",
            "data": {"text/plain": lines(text)}, "metadata": {}}),
        Part::Error(failure, _) => {
            let traceback = failure.traceback.trim_end_matches('\n');
            let traceback: Vec<&str> =
                traceback.split('\n').filter(|_| !traceback.is_empty()).collect();
            json!({"output_type": "error", "ename": failure.ename, "evalue": failure.evalue,
                "traceback": traceback})
        }
        Part::Rich(output) => (**output).clone(),
    }
}

/// Records `execution` of a notebook in the folder `folder`.
pub(crate) fn record(execution: &Execution, source: &str, folder: &Path) -> CellRecord {
    let count = execution.count;
    let mut ded = Map::new();
    ded.insert("ran".into(), json!(format!("{:016x}", execution.ran)));
    if let Some(elapsed) = execution.elapsed {
        ded.insert("elapsed".into(), json!((elapsed.as_secs_f64() * 1000.0).round() / 1000.0));
    }
    let failed = execution.parts.iter().find_map(|part| match part {
        Part::Error(_, line) => Some(*line),
        _ => None,
    });
    if let Some(line) = failed.flatten() {
        ded.insert("line".into(), json!(line));
    }
    let relative = |path: &str| {
        let path = Path::new(path);
        FilePath::from(path.strip_prefix(folder).unwrap_or(path))
    };
    let files = execution.files.iter().map(|f| json!([relative(&f.path), f.size, f.modified]));
    if !execution.files.is_empty() && !execution.cached {
        ded.insert("files".into(), json!(files.collect::<Vec<_>>()));
    }
    let cell = json!({
        "cell_type": "code",
        "execution_count": count,
        "metadata": {"ded": ded},
        "source": lines(source),
    });
    CellRecord { cell, parts: execution.parts.clone() }
}

/// The execution that the code cell JSON `cell` saved.
///
/// Its files' paths are as they were saved, from the notebook's folder. Its outputs are taken out of `cell`.
fn read(index: usize, cell: &mut Value) -> Option<Record> {
    let count = u32::try_from(cell.get("execution_count")?.as_u64()?).ok()?;
    let ded = &cell["metadata"]["ded"];
    let ran = ded["ran"].as_str().and_then(|hex| u64::from_str_radix(hex, 16).ok());
    let elapsed = ded["elapsed"].as_f64().and_then(|s| Duration::try_from_secs_f64(s).ok());
    let line = ded["line"].as_u64().map(|n| n as usize);
    let mut state = RunState::Passed;
    let stamp = |found: &Value| {
        let path = found[0].as_str()?.to_string();
        Some(PathStamp { path, size: found[1].as_u64()?, modified: found[2].as_u64()? })
    };
    let files = ded["files"].as_array().into_iter().flatten().filter_map(stamp).collect();
    let part = |output: Value| {
        let plain = || joined(&output["data"]["text/plain"]);
        Some(match output["output_type"].as_str()? {
            "stream" => Part::Stream(joined(&output["text"])),
            "execute_result" | "display_data" if rich(&output) => {
                Part::Rich(std::sync::Arc::new(output))
            }
            "execute_result" => Part::Result(plain()),
            "display_data" => Part::Display(plain()),
            "error" => {
                let text = |key: &str| output[key].as_str().unwrap_or_default().to_string();
                let (ename, evalue) = (text("ename"), text("evalue"));
                state =
                    if ename == "KeyboardInterrupt" { RunState::Stopped } else { RunState::Failed };
                let traceback = output["traceback"].as_array().into_iter().flatten();
                let traceback: Vec<&str> = traceback.filter_map(Value::as_str).collect();
                let message = format!("{ename}: {evalue}");
                let failure =
                    Failure { ename, evalue, traceback: traceback.join("\n"), line: None, message };
                Part::Error(failure, line)
            }
            _ => return None,
        })
    };
    let outputs = cell.get_mut("outputs").and_then(Value::as_array_mut).map(std::mem::take);
    let parts = outputs.unwrap_or_default().into_iter().filter_map(part).collect();
    Some(Record { index, count, ran, elapsed, state, parts, files })
}

/// The executions that the notebook `json` saved in its cells.
pub(crate) fn read_notebook(json: &str) -> SavedRuns {
    serde_json::from_str(json).map_or_else(|_| SavedRuns::default(), from_notebook)
}

/// The executions that the parsed notebook `notebook` saved in its cells.
fn from_notebook(mut notebook: Value) -> SavedRuns {
    let cells = notebook.get_mut("cells").and_then(Value::as_array_mut).map(std::mem::take);
    let cells = cells.unwrap_or_default().into_iter().enumerate();
    let code = cells.filter(|(_, cell)| cell["cell_type"] == "code");
    SavedRuns {
        records: code.filter_map(|(k, mut cell)| read(k, &mut cell)).collect(),
        last_run: notebook["metadata"]["ded"]["last_run"].as_f64().and_then(time),
        every_cell: true,
        variables: (notebook["metadata"]["ded"]["names"].as_array().into_iter().flatten())
            .map(|variable| {
                let text = |key: &str| variable[key].as_str().unwrap_or_default().to_string();
                Variable {
                    name: text("name"),
                    kind: text("type"),
                    item: text("item"),
                    value: text("value"),
                    definition: variable["definition"].as_bool().unwrap_or(false),
                    ..Variable::default()
                }
            })
            .collect(),
    }
}

/// The file in the folder `outputs` where a `.py` notebook at `file` keeps its outputs.
pub(crate) fn file(outputs: &Path, file: &Path) -> PathBuf {
    let hash = crate::system::storage::hash(FilePath::from(file).as_bytes());
    outputs.join(format!("{hash:016x}.json"))
}

/// Names the file next to the outputs file `file` that contains the path of the outputs' notebook.
fn notebook_file(file: &Path) -> PathBuf {
    file.with_extension("path")
}

/// Lists each outputs file in `outputs` that has the path of a notebook next to it, and the path.
fn recorded(outputs: &Path) -> Vec<(PathBuf, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(outputs) else { return Vec::new() };
    let paths = entries.flatten().map(|entry| entry.path());
    let paths = paths.filter(|path| path.extension().is_some_and(|e| e == "path"));
    let read = |path: PathBuf| {
        Some((path.with_extension("json"), std::fs::read_to_string(&path).ok()?.into()))
    };
    paths.filter_map(read).collect()
}

/// Moves the outputs file `file` to the name of the notebook at `notebook`, and writes the path next to the file.
fn move_outputs(outputs: &Path, file: &Path, notebook: &Path) {
    let moved = self::file(outputs, notebook);
    if std::fs::rename(file, &moved).is_ok() {
        _ = std::fs::remove_file(notebook_file(file));
        _ = std::fs::write(notebook_file(&moved), FilePath::from(notebook).as_str());
    }
}

/// Moves the outputs of each notebook at or below `from` to the name of the notebook's new path below `to`.
///
/// An outputs file without the path of a notebook next to the file moves only where `from` is that notebook.
pub(crate) fn relocate(outputs: &Path, from: &Path, to: &Path) {
    let mut moved = false;
    for (file, notebook) in recorded(outputs) {
        let Ok(rest) = notebook.strip_prefix(from) else { continue };
        // A join of the empty rest would end the path in a slash, and so change the name of its outputs file.
        let landed = match rest.as_os_str().is_empty() {
            true => to.to_path_buf(),
            false => to.join(rest),
        };
        moved |= landed == to;
        move_outputs(outputs, &file, &landed);
    }
    let unrecorded = file(outputs, from);
    if !moved && unrecorded.exists() {
        move_outputs(outputs, &unrecorded, to);
    }
}

/// Removes the outputs of each notebook that is gone from a folder that is still there.
///
/// A notebook whose folder is gone too may be on a drive that is not mounted, so its outputs stay.
pub(crate) fn tidy(outputs: &Path) {
    for (file, notebook) in recorded(outputs) {
        let gone = !notebook.exists() && notebook.parent().is_some_and(Path::is_dir);
        if gone || !file.exists() {
            _ = std::fs::remove_file(&file);
            _ = std::fs::remove_file(notebook_file(&file));
        }
    }
}

/// The executions that the notebook JSON at `file` saved.
///
/// An `.ipynb` keeps its outputs in itself, and a `.py` notebook in a file of its own that counts only code cells.
pub(crate) fn read_file(file: &Path, every_cell: bool) -> SavedRuns {
    let Ok(json) = std::fs::read_to_string(file) else { return SavedRuns::default() };
    SavedRuns { every_cell, ..read_notebook(json.trim_start_matches(crate::document::BOM)) }
}

/// Writes the code cells of the `.py` notebook at `path` to `file`, and the notebook's path next to the file.
///
/// A newer write of the same file cancels this one, which then writes nothing unless it has started.
pub(crate) fn write_file(
    ctx: &egui::Context,
    (file, path): (PathBuf, PathBuf),
    cells: Vec<Option<CellRecord>>,
    metadata: Value,
) -> work::Work<()> {
    work::Work::start(ctx, None, move |job| {
        if job.cancelled() {
            return Ok(());
        }
        if cells.iter().all(Option::is_none) {
            _ = std::fs::remove_file(&file);
            _ = std::fs::remove_file(notebook_file(&file));
            return Ok(());
        }
        let empty = || json!({"cell_type": "code", "execution_count": null, "outputs": []});
        let cells: Vec<Value> =
            cells.iter().map(|cell| cell.as_ref().map_or_else(empty, CellRecord::json)).collect();
        let notebook = json!({"cells": cells, "metadata": {"ded": metadata},
            "nbformat": 4, "nbformat_minor": 5});
        let written = file.parent().map(std::fs::create_dir_all).transpose().and_then(|_| {
            // Two windows can show one notebook, so each write has a partial file of its own.
            static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let write = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let partial = file.with_extension(format!("{write}.partial"));
            std::fs::write(&partial, notebook.to_string())?;
            std::fs::rename(&partial, &file)
        });
        let written = written
            .and_then(|()| std::fs::write(notebook_file(&file), FilePath::from(&path).as_str()));
        if let Err(why) = written {
            eprintln!(
                "ded: could not save the outputs of a notebook to {}: {why}",
                FilePath::from(file)
            );
        }
        Ok(())
    })
}

/// When `at` was, in the words of the status line, such as `Tuesday 14:02`, `today 14:02` or `3 Mar 2025`.
pub(crate) fn when(at: SystemTime, now: SystemTime) -> String {
    let (then, today) = (local(at), local(now));
    let clock = format!("{:02}:{:02}", then.tm_hour, then.tm_min);
    let days = (now.duration_since(at).unwrap_or_default().as_secs() / 86_400) as i32;
    const WEEKDAYS: [&str; 7] =
        ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let same_day = then.tm_yday == today.tm_yday && then.tm_year == today.tm_year;
    let month = MONTHS[then.tm_mon.clamp(0, 11) as usize];
    match () {
        _ if same_day => format!("today {clock}"),
        _ if days < 6 => format!("{} {clock}", WEEKDAYS[then.tm_wday.clamp(0, 6) as usize]),
        _ if then.tm_year == today.tm_year => format!("{} {month} {clock}", then.tm_mday),
        _ => format!("{} {month} {}", then.tm_mday, then.tm_year + 1900),
    }
}

/// Converts `at` to local calendar time.
fn local(at: SystemTime) -> libc::tm {
    let secs = at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    crate::system::season::local_time(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outputs_file(outputs: &Path, notebook: &Path) -> PathBuf {
        let file = file(outputs, notebook);
        std::fs::write(&file, "{}").unwrap();
        std::fs::write(notebook_file(&file), FilePath::from(notebook).as_str()).unwrap();
        file
    }

    #[test]
    fn outputs_follow_a_renamed_notebook_and_each_notebook_of_a_moved_folder() {
        let (root, outputs) = (Path::new("/w"), crate::testing::folder("saved-relocate", &[]));
        let one = outputs_file(&outputs, &root.join("one.py"));
        let nested = outputs_file(&outputs, &root.join("a/b/two.py"));
        let sibling = outputs_file(&outputs, &root.join("ab/three.py"));
        relocate(&outputs, &root.join("one.py"), &root.join("uno.py"));
        relocate(&outputs, &root.join("a"), &root.join("z"));
        assert!(!one.exists() && !nested.exists());
        let moved = file(&outputs, &root.join("z/b/two.py"));
        assert_eq!(std::fs::read_to_string(notebook_file(&moved)).unwrap(), "/w/z/b/two.py");
        assert!(file(&outputs, &root.join("uno.py")).exists());
        assert!(sibling.exists(), "a folder whose name only starts the same stays");
    }

    #[test]
    fn outputs_without_their_notebooks_path_follow_only_a_move_of_the_notebook_itself() {
        let (root, outputs) = (Path::new("/w"), crate::testing::folder("saved-unrecorded", &[]));
        let (outputs_at, inner) = (|path: &str| file(&outputs, &root.join(path)), "a/two.py");
        std::fs::write(outputs_at("one.py"), "{}").unwrap();
        std::fs::write(outputs_at(inner), "{}").unwrap();
        relocate(&outputs, &root.join("one.py"), &root.join("uno.py"));
        relocate(&outputs, &root.join("a"), &root.join("z"));
        assert!(outputs_at("uno.py").exists() && outputs_at(inner).exists());
    }

    #[test]
    fn tidying_removes_the_outputs_of_a_deleted_notebook_and_keeps_those_whose_folder_is_gone() {
        let root = crate::testing::folder("saved-tidy", &[("here.py", "")]);
        let outputs = crate::testing::folder("saved-tidy-outputs", &[]);
        let here = outputs_file(&outputs, &root.join("here.py"));
        let deleted = outputs_file(&outputs, &root.join("deleted.py"));
        let unmounted = outputs_file(&outputs, &root.join("drive/away.py"));
        tidy(&outputs);
        assert!(here.exists() && unmounted.exists());
        assert!(!deleted.exists() && !notebook_file(&deleted).exists());
    }
}

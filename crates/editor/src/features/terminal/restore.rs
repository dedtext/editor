//! The output of a closed window's terminals for Reopen Closed Window.
//!
//! The output is cleaned of secrets. It keeps the escapes of the colors and of the prompts' marks.
//! A new screen reads the text back as the output of a shell.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use lex::ansi::{Color, Style};
use serde::{Deserialize, Serialize};

use super::clean;
use super::screen::{Point, Screen};
use crate::system::state::ClosedTerminal;
use crate::system::work;
use crate::window::WindowId;

/// The screens of output that a terminal keeps.
const SCREENS: usize = 2;

/// What a hidden value shows as.
const HIDDEN: &str = "••••";

/// The file of a terminal's kept output.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Output {
    /// When the window closed, in seconds since the epoch.
    pub(crate) saved: u64,
    pub(crate) text: String,
}

/// The window and the terminals that it brings back.
type Restoring = (WindowId, Vec<ClosedTerminal>);

/// The terminals that each reopened window brings back.
static RESTORING: Mutex<Vec<Restoring>> = Mutex::new(Vec::new());

/// Has the window `id` bring back `terminals` once it draws.
pub(crate) fn queue(id: WindowId, terminals: Vec<ClosedTerminal>) {
    if !terminals.is_empty() {
        work::lock(&RESTORING).push((id, terminals));
    }
}

/// Takes the terminals that the window `id` brings back.
pub(crate) fn take(id: WindowId) -> Option<Vec<ClosedTerminal>> {
    let mut restoring = work::lock(&RESTORING);
    let at = restoring.iter().position(|(window, _)| *window == id)?;
    Some(restoring.remove(at).1)
}

/// Finds the cache folder for the files of saved output.
pub(crate) fn folder() -> PathBuf {
    crate::system::storage::cache().join("terminals")
}

/// Writes each of `outputs` off the frame to the private file of its name.
///
/// It then removes the files of older output as [`prune`] does.
pub(crate) fn write(outputs: Vec<(String, Output)>, keep: Vec<String>, batch: Option<u64>) {
    std::thread::spawn(move || {
        let folder = folder();
        _ = std::fs::create_dir_all(&folder);
        for (name, output) in outputs {
            if let Ok(text) = serde_json::to_string(&output) {
                _ = private_write(&folder.join(format!("{name}.json")), text.as_bytes());
            }
        }
        prune(&folder, &keep, batch);
    });
}

/// Removes the files of kept output that are not named in `keep` and are older than the batch `batch`.
///
/// Both a file's name and a batch are a time in nanoseconds since the epoch.
fn prune(folder: &std::path::Path, keep: &[String], batch: Option<u64>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().trim_end_matches(".json").to_string();
        let in_batch =
            batch.is_some_and(|batch| name.parse::<u64>().is_ok_and(|written| written >= batch));
        if !keep.contains(&name) && !in_batch {
            _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(unix)]
pub(super) fn private_write(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)
}

#[cfg(not(unix))]
pub(super) fn private_write(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}

/// Reads the file of saved output `name` and removes it.
///
/// The terminal of the file is open again.
pub(crate) fn read(name: &str) -> Output {
    let path = folder().join(format!("{name}.json"));
    let output =
        std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok());
    _ = std::fs::remove_file(path);
    output.unwrap_or_default()
}

/// Hides the secrets in `text`, such as a title that shows a command line.
pub(crate) fn hidden(text: &str) -> String {
    let mut out = text.to_string();
    for range in clean::masks(text).into_iter().rev() {
        out.replace_range(range, HIDDEN);
    }
    out
}

/// The note at the top of a restored terminal.
///
/// The time `saved` is 0 where the editor ended before it could save the output.
pub(crate) fn marker(saved: u64) -> String {
    if saved == 0 {
        return "\x1b[2mRestored. Earlier output is gone.\x1b[0m\r\n".into();
    }
    format!("\x1b[2mRestored from {}. Earlier output is gone.\x1b[0m\r\n", clock(saved))
}

/// Formats the time of day of `seconds` since the epoch.
///
/// The form is `20:41`.
fn clock(seconds: u64) -> String {
    let tm = crate::system::season::local_time(seconds);
    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
}

/// Cleans the output of the main screen of `screen` for a closed window.
///
/// It keeps up to two screens of lines. Without the marks of shell integration nothing is kept, and neither is
/// anything while a full-screen app shows.
pub(crate) fn keep(screen: &Screen) -> Option<String> {
    if screen.alternate() || screen.commands().is_empty() {
        return None;
    }
    let (_, rows) = screen.size();
    let all = screen.history() + rows;
    let mut from = all.saturating_sub(rows * SCREENS);
    let grid = screen.rows(0, all);
    // The kept lines start where a line starts, so that no line is kept in part.
    while from > 0 && grid[from - 1].wraps {
        from += 1;
    }
    let marks = marks(screen);
    // The lines of the output of each command that prints secrets.
    let mut dropped: Vec<(usize, usize)> = Vec::new();
    for (index, command) in screen.commands().iter().enumerate() {
        let secret = command.text.as_deref().is_some_and(clean::drops_output);
        if let (true, Some(lines)) = (secret, screen.output_lines(index)) {
            dropped.push((lines.start, lines.end));
        }
    }
    let mut out = String::new();
    let mut line = from;
    while line < all {
        // A logical line runs over the rows that wrap into one another.
        let mut end = line;
        while end + 1 < all && grid[end].wraps {
            end += 1;
        }
        let rows = &grid[line..=end];
        if let Some(&(_, to)) = dropped.iter().find(|(start, to)| *start <= line && line < *to) {
            // The output of a command that printed secrets shows as one hidden value, and its marks stay.
            let within = marks.range(Point { line, col: 0 }..Point { line: to, col: 0 });
            within.flat_map(|(_, marks)| marks).for_each(|mark| out.push_str(mark));
            out.push_str(&format!("\x1b[2m{HIDDEN}\x1b[0m\r\n"));
            line = to.max(line + 1);
            continue;
        }
        out.push_str(&encode(rows, line, &marks, false));
        line = end + 1;
    }
    Some(out)
}

/// Lists the escapes of the prompts' marks by their cells.
pub(super) fn marks(screen: &Screen) -> BTreeMap<Point, Vec<String>> {
    let mut marks: BTreeMap<Point, Vec<String>> = BTreeMap::new();
    for (index, command) in screen.commands().iter().enumerate() {
        let at = |anchor: &Option<super::screen::Anchor>| {
            anchor.as_ref().and_then(|a| screen.resolve(a))
        };
        if let Some(prompt) = screen.resolve(&command.prompt) {
            marks.entry(prompt).or_default().push("\x1b]133;A\x07".into());
        }
        if let Some(input) = at(&command.input) {
            marks.entry(input).or_default().push("\x1b]133;B\x07".into());
        }
        if let Some(output) = at(&command.output) {
            marks.entry(output).or_default().push("\x1b]133;C\x07".into());
        }
        if let Some(end) = screen.output_end(index) {
            let status = command.status.map_or(String::new(), |status| format!(";{status}"));
            marks.entry(end).or_default().push(format!("\x1b]133;D{status}\x07"));
        }
    }
    marks
}

/// Encodes the logical line of `rows` with the escapes of the styles and the marks.
///
/// The first row is the line `first`. Secrets in the line are hidden, except in an `exact` line, which also keeps the
/// blank cells at its end that have a style.
pub(super) fn encode(
    rows: &[ui::terminal::Row],
    first: usize,
    marks: &BTreeMap<Point, Vec<String>>,
    exact: bool,
) -> String {
    // Each cell with its line and column.
    let mut cells = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        let mut col = 0;
        for cell in &row.cells {
            cells.push((first + at, col, *cell));
            col += if cell.wide { 2 } else { 1 };
        }
        // The cell after a line's last, where a mark at the end of the line sits.
        if at + 1 == rows.len() {
            let blank = ui::terminal::Cell { ch: ' ', style: Style::default(), wide: false };
            cells.push((first + at, col, blank));
        }
    }
    let plain: String = cells.iter().map(|(.., cell)| cell.ch).collect();
    let starts: Vec<usize> = plain.char_indices().map(|(at, _)| at).collect();
    let hidden = if exact { Vec::new() } else { clean::masks(&plain) };
    let in_mask = |byte: usize| hidden.iter().find(|range| range.contains(&byte));
    // The blank cells at the end of the line are left out, but not a mark among them.
    let last = (cells.iter().enumerate())
        .rfind(|(_, (line, col, cell))| {
            let styled = exact && cell.style != Style::default();
            cell.ch != ' ' || styled || marks.contains_key(&Point { line: *line, col: *col })
        })
        .map_or(0, |(at, _)| at + 1);
    let mut out = String::new();
    let mut style = Style::default();
    for (at, (line, col, cell)) in cells.iter().enumerate().take(last) {
        for mark in marks.get(&Point { line: *line, col: *col }).into_iter().flatten() {
            out.push_str(mark);
        }
        let byte = starts.get(at).copied().unwrap_or(plain.len());
        let text = match in_mask(byte) {
            Some(range) if range.start == byte => HIDDEN.to_string(),
            Some(_) => continue,
            None => cell.ch.to_string(),
        };
        if cell.style != style {
            style = cell.style;
            out.push_str(&sgr(&style));
        }
        out.push_str(&text);
    }
    if style != Style::default() {
        out.push_str("\x1b[0m");
    }
    out.push_str("\r\n");
    out
}

/// The escape that sets `style` from the plain style.
fn sgr(style: &Style) -> String {
    let mut codes = vec!["0".to_string()];
    let flags = [
        (style.bold, 1),
        (style.dim, 2),
        (style.italic, 3),
        (style.underline, 4),
        (style.inverse, 7),
        (style.strike, 9),
    ];
    codes.extend(flags.iter().filter(|(on, _)| *on).map(|(_, code)| code.to_string()));
    let color = |color: Color, base: u8| match color {
        Color::Ansi(index) if index < 8 => (base + index).to_string(),
        Color::Ansi(index) => (base + 60 + index - 8).to_string(),
        Color::Rgb(r, g, b) => format!("{};2;{r};{g};{b}", base + 8),
    };
    codes.extend(style.fg.map(|fg| color(fg, 30)));
    codes.extend(style.bg.map(|bg| color(bg, 40)));
    format!("\x1b[{}m", codes.join(";"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_prune_leaves_the_output_that_other_windows_of_the_batch_wrote() {
        let folder = crate::testing::folder(
            "prune-batch",
            &[("1.json", ""), ("2.json", ""), ("6.json", ""), ("7.json", "")],
        );
        let left = || {
            let names = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.file_name());
            let mut names: Vec<_> = names.map(|n| n.to_string_lossy().into_owned()).collect();
            names.sort();
            names
        };
        super::prune(&folder, &["1".into(), "7".into()], Some(5));
        assert_eq!(left(), ["1.json", "6.json", "7.json"]);
        super::prune(&folder, &["1".into(), "7".into()], None);
        assert_eq!(left(), ["1.json", "7.json"]);
    }
}

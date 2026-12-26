//! The terminals that a restart carries to the new build.
//!
//! A shell goes on running through the restart. The new build inherits the shell's pty, and reads the terminal's screen
//! back from a private file.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::restore;
use super::screen::{Screen, Shape};
use crate::system::state::ResumeTerminal;
use crate::system::work;
use crate::window::WindowId;

/// The screen of a terminal in its private file.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Snapshot {
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    /// The size of a cell in pixels, so that the pty keeps its size and the app is not asked to draw again.
    pub(crate) cell: (u16, u16),
    /// The escapes that draw the screen again on a new screen of the same size.
    pub(crate) text: String,
    /// Whether a full-screen app showed. Such an app draws the screen again for the new build.
    pub(crate) alternate: bool,
}

/// The terminals that each window of a restart resumes.
static ARRIVING: Mutex<Vec<(WindowId, Vec<ResumeTerminal>)>> = Mutex::new(Vec::new());

/// Maps each descriptor that this editor inherited at a restart to the pty that it opens.
#[cfg(unix)]
static INHERITED: Mutex<BTreeMap<i32, std::os::fd::OwnedFd>> = Mutex::new(BTreeMap::new());

/// Claims the ptys of the running shells of `terminals`.
///
/// The claim comes before this editor starts any program, which would inherit the ptys otherwise.
///
/// A shell whose pty is not open here resumes as a shell that is not running.
pub(crate) fn inherit<'a>(terminals: impl Iterator<Item = &'a mut ResumeTerminal>) {
    #[cfg(unix)]
    let mut inherited = work::lock(&INHERITED);
    for terminal in terminals {
        let Some(live) = terminal.live else { continue };
        #[cfg(unix)]
        if !inherited.contains_key(&live.pty)
            && let Some(pty) = crate::system::pty::claim(live.pty)
        {
            inherited.insert(live.pty, pty);
            continue;
        }
        _ = live;
        terminal.live = None;
    }
}

/// Removes the pty of `descriptor` from what [`inherit`] claimed, and gives the pty.
#[cfg(unix)]
pub(crate) fn pty(descriptor: i32) -> Option<std::os::fd::OwnedFd> {
    work::lock(&INHERITED).remove(&descriptor)
}

/// Has the window `id` resume `terminals` once it draws.
pub(crate) fn arrive(id: WindowId, terminals: Vec<ResumeTerminal>) {
    if !terminals.is_empty() {
        work::lock(&ARRIVING).push((id, terminals));
    }
}

/// Takes the terminals that the window `id` resumes.
pub(crate) fn take(id: WindowId) -> Option<Vec<ResumeTerminal>> {
    let mut arriving = work::lock(&ARRIVING);
    let at = arriving.iter().position(|(window, _)| *window == id)?;
    Some(arriving.remove(at).1)
}

fn folder() -> PathBuf {
    crate::system::storage::cache().join("resume")
}

/// Writes `snapshot` to a private file, and gives the file's name.
pub(crate) fn write(snapshot: &Snapshot) -> Option<String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let folder = folder();
    std::fs::create_dir_all(&folder).ok()?;
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("{}-{next}", std::process::id());
    let text = serde_json::to_string(snapshot).ok()?;
    restore::private_write(&folder.join(format!("{name}.json")), text.as_bytes()).ok()?;
    Some(name)
}

/// Reads the screen of the file `name` and removes the file.
pub(crate) fn read(name: &str) -> Snapshot {
    let path = folder().join(format!("{name}.json"));
    let snapshot =
        std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok());
    _ = std::fs::remove_file(path);
    snapshot.unwrap_or_default()
}

/// Removes the files of `names` after a failed restart.
pub(crate) fn discard(names: impl IntoIterator<Item = String>) {
    for name in names {
        _ = std::fs::remove_file(folder().join(format!("{name}.json")));
    }
}

/// Encodes `screen` as the escapes that draw it again on a new screen of the same size.
///
/// The main screen keeps the scrollback, the styles and the marks of the prompts. The alternate screen, the cursor,
/// the modes that the app set, the title and the folder come after.
pub(crate) fn escapes(screen: &Screen) -> String {
    let (_, rows) = screen.size();
    let alternate = screen.alternate();
    let primary = screen.primary_rows();
    // The marks resolve only on the screen that shows.
    let marks = if alternate { BTreeMap::new() } else { restore::marks(screen) };
    let mut out = String::new();
    let mut line = 0;
    while line < primary.len() {
        let mut end = line;
        while end + 1 < primary.len() && primary[end].wraps {
            end += 1;
        }
        out.push_str(&restore::encode(&primary[line..=end], line, &marks, true));
        line = end + 1;
    }
    // The last line ends without a line end, so that the screen does not scroll past it.
    if out.ends_with("\r\n") {
        out.truncate(out.len() - 2);
    }
    let (col, row) = match alternate {
        // The cursor of the main screen hides behind the app, and comes back under the last line of text.
        true => {
            let shown = &primary[primary.len().saturating_sub(rows)..];
            let blank = |row: &ui::terminal::Row| row.cells.iter().all(|cell| cell.ch == ' ');
            let last = shown.iter().rposition(|row| !blank(row));
            (0, last.map_or(0, |last| (last + 1).min(rows.saturating_sub(1))))
        }
        false => screen.cursor_at(),
    };
    out.push_str(&format!("\x1b[{};{}H", row + 1, col + 1));
    let [main, full] = screen.keyboard_stacks();
    main.iter().for_each(|flags| out.push_str(&format!("\x1b[>{}u", flags.bits())));
    if alternate {
        out.push_str("\x1b[?1049h");
        let history = screen.history();
        for (at, row) in screen.rows(history, history + rows).iter().enumerate() {
            out.push_str(&format!("\x1b[{};1H", at + 1));
            let text = restore::encode(std::slice::from_ref(row), 0, &BTreeMap::new(), true);
            out.push_str(text.trim_end_matches("\r\n"));
        }
        full.iter().for_each(|flags| out.push_str(&format!("\x1b[>{}u", flags.bits())));
        let (col, row) = screen.cursor_at();
        out.push_str(&format!("\x1b[{};{}H", row + 1, col + 1));
    }
    out.push_str(&modes(screen));
    out
}

/// Encodes the modes and the title that the app set, and the shell's folder.
fn modes(screen: &Screen) -> String {
    let mut out = String::new();
    if screen.cursor_keys() {
        out.push_str("\x1b[?1h");
    }
    if screen.bracketed_paste() {
        out.push_str("\x1b[?2004h");
    }
    if screen.modes().keypad {
        out.push_str("\x1b=");
    }
    let cursor = screen.cursor_style();
    let shape = match cursor.shape {
        Shape::Block => 2,
        Shape::Underline => 4,
        Shape::Bar => 6,
    };
    out.push_str(&format!("\x1b[{} q", shape - u8::from(cursor.blinks)));
    // A synchronized update ended with the old screen, so it does not start again.
    for (mode, on) in screen.private_modes().filter(|(mode, _)| *mode != 2026) {
        out.push_str(&format!("\x1b[?{mode}{}", if on { 'h' } else { 'l' }));
    }
    if let Some(title) = screen.title() {
        let title: String = title.chars().filter(|c| !c.is_control()).collect();
        out.push_str(&format!("\x1b]2;{title}\x07"));
    }
    if let Some(folder) = screen.folder() {
        let mut path = String::new();
        for byte in crate::workspace::FilePath::from(folder).as_str().bytes() {
            match byte {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' => {
                    path.push(char::from(byte));
                }
                _ => path.push_str(&format!("%{byte:02X}")),
            }
        }
        out.push_str(&format!("\x1b]7;file://{path}\x07"));
    }
    if screen.cursor().is_none() {
        out.push_str("\x1b[?25l");
    }
    out
}

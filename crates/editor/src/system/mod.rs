//! What the editor needs of the operating system, such as the clipboard, the storage folders and other instances.

pub(crate) mod caches;
pub(crate) mod clipboard;
pub(crate) mod desktop;
pub(crate) mod dock;
pub(crate) mod engine;
#[cfg(target_os = "macos")]
pub(crate) mod finder;
#[cfg(target_os = "macos")]
pub(crate) mod fsevents;
pub(crate) mod instance;
pub(crate) mod jsonc;
pub(crate) mod limits;
#[cfg(target_os = "macos")]
pub(crate) mod locale;
#[cfg(target_os = "macos")]
pub(crate) mod menu;
pub(crate) mod pasted;
pub(crate) mod preferences;
#[cfg(unix)]
pub(crate) mod pty;
#[cfg(not(unix))]
#[path = "pty_windows.rs"]
pub(crate) mod pty;
pub(crate) mod restart;
pub(crate) mod revision;
pub(crate) mod search_path;
pub(crate) mod season;
pub(crate) mod shells;
pub(crate) mod state;
pub(crate) mod storage;
pub(crate) mod trash;
pub(crate) mod work;

pub(crate) use clipboard::{Clipboard, ClipboardResult, Clipping, Pixels};
pub(crate) use limits::Limits;
pub(crate) use restart::Executable;
pub(crate) use revision::{Revision, Seen};

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The threads for a job of `items` files.
pub fn threads(items: usize) -> usize {
    let cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
    (cpus - 1).max(1).min(items.max(1))
}

/// The name of the Python program on this platform.
pub const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

/// Finds the program `name` in one of the folders `bins`, or else in `path`.
///
/// On Windows the name matches its `.exe`, `.cmd` or `.bat` first. The file of the bare name runs only where the name
/// has an extension, so npm's shell script is passed over for its `.cmd`.
pub fn program(name: &str, bins: &[PathBuf], path: Option<&OsStr>) -> Option<PathBuf> {
    let paths = path.into_iter().flat_map(std::env::split_paths);
    let mut folders = bins.iter().cloned().chain(paths);
    let bare = !cfg!(windows) || Path::new(name).extension().is_some();
    let windows: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat"] } else { &[] };
    let extensions: Vec<&str> = windows.iter().copied().chain(bare.then_some("")).collect();

    folders.find_map(|folder| {
        let mut files =
            extensions.iter().map(|extension| folder.join(format!("{name}{extension}")));
        files.find(|file| file.is_file())
    })
}

/// Filters `names` to those in the folders of `path`.
pub(crate) fn installed<'a>(names: &[&'a str], path: Option<&OsStr>) -> Vec<&'a str> {
    names.iter().copied().filter(|name| program(name, &[], path).is_some()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_with_a_cmd_runs_as_the_cmd_only_on_windows() {
        let bin = crate::testing::folder("program", &[("tool", ""), ("tool.cmd", "")]);
        let found = program("tool", std::slice::from_ref(&bin), None);
        let expected = bin.join(if cfg!(windows) { "tool.cmd" } else { "tool" });
        assert_eq!(found, Some(expected));
    }
}

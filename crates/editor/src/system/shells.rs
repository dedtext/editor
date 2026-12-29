//! The shells installed on this computer.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::workspace::FilePath;

/// The shells that are looked for in package managers' folders.
///
/// A package manager does not add its shells to `/etc/shells`.
const KNOWN: [&str; 7] = ["bash", "zsh", "fish", "nu", "xonsh", "elvish", "pwsh"];

/// Lists the shells of `/etc/shells` and the known shells in package managers' folders and `PATH`.
///
/// The list is sorted by the name of each file.
pub(crate) fn installed() -> Vec<String> {
    let etc_shells = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    let (folders, path) = search();
    found(&etc_shells, &folders, path.as_deref())
}

/// Looks up a shell by its path or by the name of its program.
pub(crate) fn find(name: &str) -> Option<PathBuf> {
    if name.contains(['/', '\\']) {
        return Some(PathBuf::from(name)).filter(|file| file.is_file());
    }
    let (folders, path) = search();
    super::program(name, &folders, path.as_deref())
}

/// The folders that package managers install into, and `PATH`.
///
/// An app opened from the Finder has a `PATH` that leaves out the folders of Homebrew and Nix. A test build searches
/// only `/etc/shells`.
fn search() -> (Vec<PathBuf>, Option<OsString>) {
    if cfg!(test) {
        return (Vec::new(), None);
    }
    let nix = std::env::var_os("HOME").map(|home| Path::new(&home).join(".nix-profile/bin"));
    let fixed = ["/opt/homebrew/bin", "/usr/local/bin", "/run/current-system/sw/bin"];
    let folders = fixed.into_iter().map(PathBuf::from).chain(nix).collect();
    (folders, crate::system::search_path::path())
}

/// Lists the files of `etc_shells` and the known shells in `folders` and `path` without duplicates.
fn found(etc_shells: &str, folders: &[PathBuf], path: Option<&OsStr>) -> Vec<String> {
    let lines = etc_shells.lines().map(str::trim).filter(|line| line.starts_with('/'));
    let system = lines.map(PathBuf::from).filter(|file| file.is_file());
    let path = path.into_iter().flat_map(std::env::split_paths);
    let folders: Vec<PathBuf> = folders.iter().cloned().chain(path).collect();
    let known = folders.iter().flat_map(|folder| {
        let folder = std::slice::from_ref(folder);
        KNOWN.iter().filter_map(|name| super::program(name, folder, None))
    });
    // A link such as Homebrew's `/opt/homebrew/bin/fish` and the file in its cellar are one shell.
    let mut files = HashSet::new();
    let mut shells: Vec<String> = system
        .chain(known)
        .filter(|file| files.insert(dunce::canonicalize(file).unwrap_or_else(|_| file.clone())))
        .map(|file| FilePath::from(file.as_path()).to_string())
        .collect();
    shells.sort_by(|a, b| Path::new(a).file_name().cmp(&Path::new(b).file_name()));
    shells
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_shell_of_a_package_manager_joins_the_system_shells_once_by_name() {
        let root = crate::testing::folder("shells", &[("bin/zsh", ""), ("cellar/fish", "")]);
        let brew = root.join("brew");
        std::fs::create_dir_all(&brew).unwrap();
        std::os::unix::fs::symlink(root.join("cellar/fish"), brew.join("fish")).unwrap();
        std::os::unix::fs::symlink(root.join("bin/zsh"), brew.join("zsh")).unwrap();
        let text = |path: PathBuf| FilePath::from(path.as_path()).to_string();
        let etc_shells =
            format!("# shells\n{}\n{}\n", text(root.join("bin/zsh")), text(root.join("gone")));
        let shells = found(&etc_shells, &[brew.clone(), brew.clone()], None);
        assert_eq!(shells, [text(brew.join("fish")), text(root.join("bin/zsh"))]);
    }

    #[test]
    fn a_shell_named_by_its_path_is_found_only_where_its_file_is() {
        let root = crate::testing::folder("shell-path", &[("elvish", "")]);
        let file = root.join("elvish");
        let text = |path: PathBuf| FilePath::from(path.as_path()).to_string();
        assert_eq!(find(&text(file.clone())), Some(file.clone()));
        assert_eq!(find(&text(root.join("gone"))), None);
    }
}

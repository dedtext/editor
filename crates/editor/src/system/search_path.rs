//! The folders that are searched for programs.
//!
//! Every process of the editor gets them as its `PATH`. An app opened from the Dock inherits only the system's own
//! folders, so these join the inherited ones:
//!
//!   - the folders of `/etc/paths` and `/etc/paths.d`, which a login shell of macOS starts from;
//!   - the folders of `tools.path` in `preferences.json`, before or after the inherited ones by the place of
//!     [`INHERITED`] among them.
//!
//! No shell runs, since a person's startup files may be slow. The files in `/etc` are read once off the frame, and only
//! when a file whose kind has tools is open.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use super::preferences::published;
use super::work::{self, Work};

/// The entry of `tools.path` that stands for every builtin folder.
pub const BUILTIN: &str = "...";

/// The entry of `tools.path` that stands for the inherited `PATH`.
///
/// A list without the entry follows the inherited `PATH`.
pub const INHERITED: &str = "$PATH";

/// The folders of the package managers whose programs replace those of the system, such as Homebrew's `git`.
const FIRST: &[&str] = if cfg!(target_os = "macos") {
    &[
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
        "/opt/local/bin",
        "~/.nix-profile/bin",
        "/run/current-system/sw/bin",
        "/nix/var/nix/profiles/default/bin",
    ]
} else {
    &[]
};

/// The folders in a person's home folder.
///
/// The shims of a version manager come first, since they pick a version by the project.
const HOME: &[&str] = if cfg!(windows) {
    &[
        "~/.local/bin",
        "~/AppData/Local/mise/shims",
        "~/.pyenv/pyenv-win/shims",
        "~/scoop/shims",
        "~/.cargo/bin",
        "~/go/bin",
        "~/.dotnet/tools",
        "~/.bun/bin",
        "~/.deno/bin",
        "~/AppData/Local/pnpm",
        "~/AppData/Roaming/npm",
        "~/.elan/bin",
    ]
} else {
    &[
        "~/bin",
        "~/.local/bin",
        "~/.local/share/mise/shims",
        "~/.asdf/shims",
        "~/.volta/bin",
        "~/.nvm/current/bin",
        "~/.pyenv/shims",
        "~/.rbenv/shims",
        "~/.sdkman/candidates/java/current/bin",
        "~/.swiftly/bin",
        "~/.tfenv/bin",
        "~/.zvm/bin",
        "~/.cargo/bin",
        "~/go/bin",
        "~/.dotnet/tools",
        "~/.dotnet",
        "~/.bun/bin",
        "~/.deno/bin",
        "~/.npm-global/bin",
        "~/.yarn/bin",
        "~/.pixi/bin",
        "~/.ghcup/bin",
        "~/.cabal/bin",
        "~/.opam/default/bin",
        "~/.elan/bin",
        "~/.luarocks/bin",
        "~/.docker/bin",
        "~/.orbstack/bin",
        "~/.rd/bin",
    ]
};

/// The folders of the platform, most of which its package managers install into.
const PLATFORM: &[&str] = if cfg!(target_os = "macos") {
    &[
        "~/Library/Application Support/fnm/aliases/default/bin",
        "~/Library/pnpm",
        "/usr/local/go/bin",
        "/Library/TeX/texbin",
    ]
} else if cfg!(windows) {
    &["C:/ProgramData/chocolatey/bin", "C:/Program Files/Go/bin", "C:/Program Files/nodejs"]
} else {
    &[
        "~/.local/share/fnm/aliases/default/bin",
        "~/.local/share/pnpm",
        "~/.local/share/swiftly/bin",
        "~/.nix-profile/bin",
        "/usr/local/bin",
        "/usr/local/go/bin",
        "/home/linuxbrew/.linuxbrew/bin",
        "/run/current-system/sw/bin",
        "/nix/var/nix/profiles/default/bin",
        "/snap/bin",
    ]
};

/// Lists the builtin entries of `tools.path`.
pub fn builtin() -> impl Iterator<Item = &'static str> {
    FIRST.iter().chain(&[INHERITED]).chain(HOME).chain(PLATFORM).copied()
}

/// Whether `entry` of `tools.path` is [`BUILTIN`], [`INHERITED`] or a folder that is searched.
///
/// A relative folder is not searched, because a project could then put its own program in place of a tool.
pub fn is_valid(entry: &str) -> bool {
    [BUILTIN, INHERITED].contains(&entry) || is_folder(entry)
}

/// Whether `entry` is in the home folder or absolute.
fn is_folder(entry: &str) -> bool {
    expand(entry, Some(Path::new(""))).is_some()
}

/// Counts the folders that `entries` add to the inherited `PATH`.
pub fn folder_count(entries: &[String]) -> usize {
    expanded(entries).into_iter().filter(|entry| is_folder(entry)).count()
}

/// Lists `entries` with the builtin ones in place of [`BUILTIN`].
fn expanded(entries: &[String]) -> Vec<&str> {
    let mut folders = Vec::new();
    for entry in entries {
        match entry.as_str() {
            BUILTIN => folders.extend(builtin().map(|folder| -> &str { folder })),
            folder => folders.push(folder),
        }
    }
    folders
}

fn expand(folder: &str, home: Option<&Path>) -> Option<PathBuf> {
    match folder.strip_prefix("~/") {
        Some(inside) => home.map(|home| home.join(inside)),
        None => Some(PathBuf::from(folder)).filter(|folder| folder.is_absolute()),
    }
}

/// The folders that [`read_once`] found in `/etc`.
static SYSTEM: OnceLock<Vec<PathBuf>> = OnceLock::new();

/// Whether the folders of the system are known, so that a tool which is not found is missing.
pub fn ready() -> bool {
    !cfg!(target_os = "macos") || cfg!(test) || SYSTEM.get().is_some()
}

/// Reads the folders of the system where no call in the process has yet.
pub fn read_once(ctx: &egui::Context) -> Option<Work<()>> {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if ready() || STARTED.swap(true, Ordering::Relaxed) {
        return None;
    }
    Some(Work::start(ctx, None, |_| {
        _ = SYSTEM.set(system(Path::new("/etc")));
        Ok(())
    }))
}

/// Reads `paths` and then each file of `paths.d` by name in the folder `etc`.
fn system(etc: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(etc.join("paths.d")).into_iter().flatten().flatten();
    let mut files: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
    files.sort();
    let files = std::iter::once(etc.join("paths")).chain(files).filter(|file| file.is_file());
    let texts: Vec<String> = files.filter_map(|file| std::fs::read_to_string(file).ok()).collect();
    let lines = texts.iter().flat_map(|text| text.lines()).map(str::trim);
    lines.filter_map(|line| expand(line, None)).collect()
}

/// The entries of `tools.path`, whether [`SYSTEM`] was read, and the `PATH` that they make.
type Built = (Vec<String>, bool, Option<OsString>);

/// Builds the `PATH` to search and to give to each process, without reading the disk.
pub fn path() -> Option<OsString> {
    static BUILT: Mutex<Option<Built>> = Mutex::new(None);
    let preferences = published();
    let (entries, is_read) = (&preferences.tools.path, SYSTEM.get().is_some());
    let mut built = work::lock(&BUILT);
    if let Some((_, _, path)) = built.as_ref().filter(|b| b.0 == *entries && b.1 == is_read) {
        return path.clone();
    }
    let inherited = std::env::var_os("PATH");
    // A test finds the same programs on every machine, so it searches only the folders that it lists.
    let is_builtin = cfg!(test) && *entries == super::preferences::Tools::default().path;
    let chosen = if is_builtin { Vec::new() } else { expanded(entries) };
    let system = SYSTEM.get().map_or(&[][..], Vec::as_slice);
    let path = joined(inherited.as_deref(), system, &chosen, std::env::home_dir().as_deref());
    *built = Some((entries.clone(), is_read, path.clone()));
    path
}

/// Joins the folders of `entries` around `inherited` and then `system`.
///
/// A folder of `inherited` keeps its place there, so that the order of a terminal's `PATH` stays.
fn joined(
    inherited: Option<&OsStr>,
    system: &[PathBuf],
    entries: &[&str],
    home: Option<&Path>,
) -> Option<OsString> {
    let inherited_folders: Vec<PathBuf> =
        inherited.into_iter().flat_map(std::env::split_paths).collect();
    let place = entries.iter().position(|entry| *entry == INHERITED).unwrap_or(0);
    let (before, after) = entries.split_at(place);
    let mut path: Vec<PathBuf> = Vec::new();
    let mut add = |folder: PathBuf| {
        // A folder whose name has the separator would read as two folders.
        if !path.contains(&folder) && std::env::join_paths([&folder]).is_ok() {
            path.push(folder);
        }
    };
    let folder = |entry: &&str| expand(entry, home);
    before.iter().filter_map(folder).filter(|f| !inherited_folders.contains(f)).for_each(&mut add);
    inherited_folders
        .iter()
        .chain(system)
        .cloned()
        .chain(after.iter().filter_map(folder))
        .for_each(add);
    let joined = std::env::join_paths(path).ok().filter(|path| !path.is_empty());
    joined.or_else(|| inherited.map(OsStr::to_os_string))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn text(inherited: &str, entries: &[&str]) -> String {
        let system = ["/usr/bin", "/etc/x"].map(PathBuf::from);
        let path = joined(Some(OsStr::new(inherited)), &system, entries, Some(Path::new("/me")));
        path.unwrap().into_string().unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn the_folders_join_the_inherited_path_at_its_entry_or_else_follow_it() {
        let dock = "/usr/bin:/bin";
        let path = text(dock, &["/brew", "$PATH", "~/.cargo/bin"]);
        assert_eq!(path, "/brew:/usr/bin:/bin:/etc/x:/me/.cargo/bin");
        assert_eq!(text(dock, &["/brew"]), "/usr/bin:/bin:/etc/x:/brew");
        assert_eq!(text(dock, &["$PATH", "/brew", "$PATH"]), "/usr/bin:/bin:/etc/x:/brew");
        assert_eq!(joined(None, &[], &[], None), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_of_the_inherited_path_keeps_its_place_and_a_relative_one_is_left_out() {
        let terminal = "/mine:/brew:/usr/bin";
        assert_eq!(text(terminal, &["/brew", "$PATH", "/mine"]), "/mine:/brew:/usr/bin:/etc/x");
        let path = text("/usr/bin", &["bin", "/x:y", "/a", "/a", "$PATH", "/a"]);
        assert_eq!(path, "/a:/usr/bin:/etc/x");
    }

    #[test]
    fn three_dots_stand_for_the_builtin_entries_and_each_of_those_is_valid() {
        let entries = ["~/mine", BUILTIN].map(String::from);
        let all = expanded(&entries);
        assert_eq!((all[0], all.len()), ("~/mine", 1 + builtin().count()));
        assert_eq!(folder_count(&entries), builtin().count(), "the inherited path is not counted");
        assert!(builtin().all(is_valid) && is_valid(BUILTIN));
        assert!(!is_valid("node_modules/.bin") && !is_valid("~other/bin") && !is_valid(""));
    }

    #[cfg(unix)]
    #[test]
    fn the_folders_of_paths_come_before_those_of_paths_d_by_the_name_of_their_file() {
        let files = [("paths", "/usr/bin\n\n/bin\n"), ("paths.d/2", "/b\n"), ("paths.d/1", "/a")];
        let etc = crate::testing::folder("etc-paths", &files);
        assert_eq!(system(&etc), ["/usr/bin", "/bin", "/a", "/b"].map(PathBuf::from));
        assert!(system(&etc.join("gone")).is_empty());
    }
}

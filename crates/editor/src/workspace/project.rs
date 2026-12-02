//! The project of a file outside every folder of the workspace.
//!
//! Its server and tools start in the project's folder rather than the file's.
//! The search walks up from the file's folder and stops before the home folder.

use std::path::{Path, PathBuf};

use crate::filetype::Kind;

/// The hook of a language's row that finds the folder of a file's project among the folders above the file.
pub type ProjectRoot = for<'a> fn(&Ancestors<'a>) -> Option<&'a Path>;

/// The folders above a file up to the home folder, nearest first.
pub struct Ancestors<'a>(Vec<&'a Path>);

/// Finds the project folder for `file` of the kind `kind`.
///
/// The search stops before `home`, and at the root of the file system where `file` is outside `home`.
pub fn root(kind: Kind, file: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let folders = (file.parent()?.ancestors())
        .take_while(|folder| home.is_none_or(|home| !home.starts_with(folder)));
    kind.filetype().project?(&Ancestors(folders.collect())).map(Path::to_path_buf)
}

impl<'a> Ancestors<'a> {
    /// The nearest folder that contains a file of one of `names`.
    pub fn nearest(&self, names: &[&str]) -> Option<&'a Path> {
        self.0.iter().copied().find(|folder| names.iter().any(|name| folder.join(name).exists()))
    }

    /// The nearest folder that contains a file whose extension is one of `extensions`, such as a solution's.
    pub fn nearest_by_extension(&self, extensions: &[&str]) -> Option<&'a Path> {
        self.0.iter().copied().find(|folder| contains_extension(folder, extensions))
    }

    /// The nearest folder at or above `from` whose `manifest` has `table` on a line of its own.
    pub fn declaring(&self, from: &Path, manifest: &str, table: &str) -> Option<&'a Path> {
        let mut above = self.0.iter().copied().skip_while(|folder| *folder != from);
        above.find(|folder| declares(&folder.join(manifest), table))
    }

    /// Finds the outermost folder in the nearest unbroken run of folders that contain `name`, such as Maven modules.
    pub fn outermost(&self, name: &str) -> Option<&'a Path> {
        let at = self.0.iter().position(|folder| folder.join(name).exists())?;
        self.0[at..].iter().take_while(|folder| folder.join(name).exists()).last().copied()
    }
}

/// Whether the folder `folder` contains a file whose extension is one of `extensions`.
fn contains_extension(folder: &Path, extensions: &[&str]) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else { return false };
    entries.flatten().any(|entry| {
        let path = entry.path();
        let extension = path.extension().and_then(|extension| extension.to_str());
        extension.is_some_and(|extension| extensions.contains(&extension)) && path.is_file()
    })
}

/// Whether the file `manifest` declares the TOML table `table`.
fn declares(manifest: &Path, table: &str) -> bool {
    let text = std::fs::read_to_string(manifest).unwrap_or_default();
    text.lines().any(|line| line.trim() == table)
}

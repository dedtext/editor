//! The folders of the workspace.
//!
//! - Every file and folder is named by its absolute path.
//! - The tree shows each folder under a header of its name.
//! - A folder inside one that the workspace already has is opened in the tree and scrolled to, rather than added.
//! - A file's server, runner and formatter work in the workspace folder that contains it, or else in its own folder.

use std::path::{Path, PathBuf};

use crate::filetype::Kind;
use crate::workspace::FilePath;
use crate::workspace::paths;

/// The folder, kind and name that identify a language server.
///
/// The name tells apart the servers that a kind may choose among, so a change of choice gives a file a new id.
pub(crate) type ServerId = (PathBuf, Kind, &'static str);

/// A folder of the workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    /// Its path in the tree.
    pub path: String,
    pub name: String,
}

/// The prompt that asks which folder of the workspace to close.
#[derive(PartialEq)]
pub(crate) struct CloseFolder;

/// Locates the folder `path` in `folders`, comparing by parts so that either separator matches on Windows.
pub(crate) fn position(folders: &[PathBuf], path: &str) -> Option<usize> {
    folders.iter().position(|folder| folder == Path::new(path))
}

/// Finds the innermost folder in `folders` that contains `path`.
pub(crate) fn innermost<'f>(folders: &'f [PathBuf], path: &str) -> Option<&'f Path> {
    let inside = folders.iter().filter(|folder| Path::new(path).starts_with(folder));
    inside.max_by_key(|folder| folder.as_os_str().len()).map(PathBuf::as_path)
}

/// Resolves which project's folder the file `path` is in, if any.
///
/// The folder is the folder of `folders` that contains the file, or else the file's project `project` outside them all.
pub(crate) fn project_folder<'f>(
    folders: &'f [PathBuf],
    path: &str,
    project: Option<&'f Path>,
) -> Option<&'f Path> {
    innermost(folders, path).or(project)
}

/// The folder that the tools of the file `path` run in.
///
/// - A file in a folder of `folders` runs them there.
/// - A file of the project `project` runs them in its folder.
/// - Another file runs them in its own folder.
/// - An untitled tab runs them in the first folder of `folders`, or in the home folder where there is none.
pub(crate) fn run_folder(folders: &[PathBuf], path: &str, project: Option<&Path>) -> PathBuf {
    if let Some(folder) = project_folder(folders, path, project) {
        return folder.to_path_buf();
    }
    let parent = Path::new(path).parent().filter(|_| paths::on_disk(path));
    let first = folders.first().cloned();
    parent.map(Path::to_path_buf).or(first).or_else(std::env::home_dir).unwrap_or_default()
}

/// Shortens `path` to its place inside its folder of `folders`.
///
/// The path starts with the name of its folder where there are several folders, and is whole outside them all.
pub(crate) fn label(folders: &[PathBuf], path: &str) -> String {
    let Some(folder) = innermost(folders, path) else { return path.to_string() };
    match folders.len() > 1 {
        true => paths::within(&name(folder), paths::relative(path, folders)),
        false => paths::relative(path, folders).to_string(),
    }
}

/// The server `server` that serves `path` of `kind`.
///
/// - A file in a folder of `folders` is served by the server of that folder.
/// - A file outside them all is served in the folder of its project `project`.
/// - Another file is served by a server in its own folder.
pub(crate) fn server_id(
    folders: &[PathBuf],
    (path, kind, server): (&str, Kind, &'static str),
    project: Option<&Path>,
) -> ServerId {
    let folder = project_folder(folders, path, project);
    let folder = folder.or(Path::new(path).parent()).unwrap_or(Path::new(path)).to_path_buf();
    (folder, kind, server)
}

/// Makes a tree section for each of `folders`, in the order that they were opened.
pub(crate) fn sections(folders: &[PathBuf]) -> Vec<Section> {
    let section =
        |folder: &PathBuf| Section { path: FilePath::from(folder).to_string(), name: name(folder) };
    folders.iter().map(section).collect()
}

/// Names `folder` by its last part or by the whole path at the root.
pub(crate) fn name(folder: &Path) -> String {
    folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned()
}

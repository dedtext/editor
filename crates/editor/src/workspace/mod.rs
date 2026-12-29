//! The folders of the workspace, and the project of a file outside them.

pub(crate) mod file_path;
pub(crate) mod file_watch;
pub(crate) mod files;
pub(crate) mod folders;
pub(crate) mod handle;
pub(crate) mod paths;
pub(crate) mod project;

pub(crate) use file_path::{FilePath, push_path};
pub(crate) use paths::untitled_nth;

#[cfg(test)]
mod tests;

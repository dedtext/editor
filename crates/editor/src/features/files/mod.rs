//! The file tree in the sidebar and the changes to its files and their undo.

pub(crate) mod explorer;
mod mark;
pub(crate) mod open_tabs;
pub(crate) mod peek;
pub(crate) mod sidebar;
pub(crate) mod skeleton;
pub(crate) mod tree;

#[cfg(test)]
mod tests;

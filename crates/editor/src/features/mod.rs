//! The things that a person can do in the editor.

pub(crate) mod backup;
#[cfg(feature = "webview")]
pub(crate) mod browser;
#[cfg(not(feature = "webview"))]
#[path = "browser_off.rs"]
pub(crate) mod browser;
pub(crate) mod containers;
pub(crate) mod context;
pub(crate) mod files;
pub(crate) mod git;
pub(crate) mod linked;
pub(crate) mod lint;
pub(crate) mod lsp;
pub(crate) mod notebook;
pub(crate) mod palette;
pub(crate) mod recents;
pub(crate) mod runner;
pub(crate) mod search;
pub(crate) mod season;
pub(crate) mod terminal;
pub(crate) mod tool_form;

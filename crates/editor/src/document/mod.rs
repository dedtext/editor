//! Documents and the history of their edits.

pub(crate) mod diagnostics;
pub(crate) mod doc;
pub(crate) mod editorconfig;
pub(crate) mod edits;
pub(crate) mod file;
pub mod history;
pub(crate) mod marks;
pub(crate) mod reload;
pub(crate) mod store;
pub(crate) mod syntax;
pub(crate) mod view;
pub mod workspace;

pub(crate) use diagnostics::DiagnosticStore;
pub(crate) use doc::{Doc, Position, Splice};
pub(crate) use editorconfig::{BOM, Config};
pub(crate) use history::{History, TransactionId};
pub(crate) use store::DocId;
pub(crate) use syntax::Syntax;
pub(crate) use view::{Text, TextView};

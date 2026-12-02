//! The ways in which a language server's messages differ from what the protocol means.
//!
//! The shared reader takes each message at its plain meaning. A server's dialect then refines what the reader built, so
//! that nothing else in the editor depends on the server. Each dialect lives in `drivers/` under the server's name,
//! because one server may serve several languages and one language may have several servers.

use std::path::{Path, PathBuf};

use ropey::Rope;
use ropey::iter::Chars;
use serde_json::Value;
use ui::code::{FootPart, Inlay};

use super::ServerDiagnostic;
use crate::document::Doc;
use crate::document::marks::ServerRunnable;

/// Reads one runnable of an answer to `experimental/runnables`, for a project at a folder.
pub(crate) type RunnableReader = fn(&Value, &Path) -> Option<ServerRunnable>;

/// When a hint shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Tier {
    /// The hint says nothing, or the code says the same thing near it.
    Never,
    /// The hint is true but seldom needed, so it shows only while Option is pressed.
    Peek,
    /// The hint shows wherever hints are shown.
    Always,
}

/// A server's refinements of the editor's model.
pub(crate) trait Dialect: Sync {
    /// The arguments after the server's command over the project's folder `root`.
    fn arguments(&self, _root: &Path) -> Vec<String> {
        Vec::new()
    }

    /// Names the shelf in [`crate::system::caches`] where the server keeps a folder for each project.
    fn caches(&self) -> Option<PathBuf> {
        None
    }

    /// Names the folder inside [`Dialect::caches`] that the server keeps for the project at `root`.
    fn cache(&self, _root: &Path) -> Option<PathBuf> {
        None
    }

    /// The options that the server is started with.
    fn initialization(&self) -> Option<Value> {
        None
    }

    /// The answers to the server's requests for configuration.
    fn configuration(&self) -> Option<Value> {
        None
    }

    /// The method that asks the server for the text of a library class by its address.
    fn library(&self) -> Option<&'static str> {
        None
    }

    /// Reads each runnable in an answer to `experimental/runnables`.
    fn runnables(&self) -> Option<RunnableReader> {
        None
    }

    /// Whether `doc` keeps `diagnostic`.
    fn keeps(&self, _doc: &Doc, _diagnostic: &ServerDiagnostic) -> bool {
        true
    }

    /// Refines a diagnostic that the shared reader has built from the server's item `raw`.
    fn diagnostic(&self, _diagnostic: &mut ServerDiagnostic, _raw: &Value) {}

    /// Refines a diagnostic by the code that it spans.
    ///
    /// `code` reads the span from the current text, or gives none where the edits since cannot be followed.
    fn spanned(&self, _diagnostic: &mut ServerDiagnostic, _code: &dyn Fn() -> Option<String>) {}

    /// Refines the hint `inlay` and says when it shows.
    ///
    /// `source` is the file where the server says that the hint's first named part is defined, such as a parameter.
    fn hint(&self, _inlay: &mut Inlay, _source: Option<&str>, _text: &Rope) -> Tier {
        Tier::Always
    }

    /// The label that a type hint has while Option is pressed, if [`Dialect::hint`] cuts more from `label` than that.
    fn full_label(&self, _label: &str) -> Option<String> {
        None
    }

    /// Rates the sorted hints `inlays` where one depends on others or on the text far around it.
    ///
    /// A hint takes the lower of this tier and that of [`Dialect::hint`].
    fn tiers(&self, inlays: &[Inlay], _text: &Rope) -> Vec<Tier> {
        vec![Tier::Always; inlays.len()]
    }

    /// Unwraps a collection type `ty` to the type of its items.
    fn element<'t>(&self, _ty: &'t str) -> Option<&'t str> {
        None
    }

    /// Refines the Markdown of a hover before the card splits it into a head and a body.
    ///
    /// The parts that move from the Markdown to the card's foot are given with it.
    fn hover(&self, markdown: String) -> (String, Vec<FootPart>) {
        (markdown, Vec::new())
    }

    /// Whether the work that the server reports under `title` is a check of the saved files, during which it answers.
    fn checking(&self, _title: &str) -> bool {
        false
    }

    /// Whether a declaration of `token_type` before `after` is where its name is defined.
    fn defines<'t>(&self, _token_type: &str, _after: &dyn Fn() -> Chars<'t>) -> bool {
        true
    }
}

/// The dialect of a server that means what the protocol says.
pub(crate) struct Plain;

impl Dialect for Plain {}

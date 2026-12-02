//! The ways in which the Python server ty differs from the protocol.

use ropey::Rope;
use serde_json::Value;
use ui::code::{Inlay, InlayKind};

use crate::document::Doc;
use crate::drivers::python::{hints, overloads};
use crate::features::lsp::ServerDiagnostic;
use crate::features::lsp::dialect::{Dialect, Tier};

/// The most chars after a hint that a rule reads.
pub(super) const AFTER: usize = 1024;

/// The dialect of ty.
pub(crate) struct Ty;

impl Dialect for Ty {
    /// A notebook's cells run in IPython.
    fn keeps(&self, doc: &Doc, diagnostic: &ServerDiagnostic) -> bool {
        doc.cells().is_empty() || diagnostic.undefined_name.as_deref() != Some("display")
    }

    fn diagnostic(&self, diagnostic: &mut ServerDiagnostic, raw: &Value) {
        diagnostic.undefined_name = undefined(raw["code"].as_str(), &diagnostic.message);
        diagnostic.message = message(&diagnostic.message);
        if let Some((message, code_lines)) = overloads::split_overloads(&diagnostic.message) {
            (diagnostic.message, diagnostic.code_lines) = (message, code_lines);
        }
        for related in &mut diagnostic.related {
            related.message = overloads::once(&related.message).to_string();
        }
    }

    /// Cuts the parameters that the call leaves at their defaults from the overloads that it does not match.
    fn spanned(&self, diagnostic: &mut ServerDiagnostic, code: &dyn Fn() -> Option<String>) {
        let unmatched = diagnostic.code.as_ref().is_some_and(|c| c.text == "no-matching-overload");
        if unmatched && let Some(call) = code() {
            overloads::narrow(&mut diagnostic.code_lines, &call);
        }
    }

    /// Shortens the type of a type hint and decides when a hint shows.
    ///
    /// - The name of the first argument of a numpy function says nothing, nor does a callback's before a lambda.
    /// - A type that the value already says, as `[]` says `list` and `float(n)` says `float`, says nothing.
    /// - A `Literal` type before a literal never shows, and one before a choice of literals only peeks.
    /// - The type of a copy of a parameter only peeks where the signature says it.
    /// - An `Unknown` type, a bare `NDArray` from a call into numpy and the type of simple arithmetic only peek.
    fn hint(&self, inlay: &mut Inlay, source: Option<&str>, text: &Rope) -> Tier {
        let at = inlay.at.min(text.len_chars());
        if inlay.kind == InlayKind::Parameter {
            let first = text.chars_at(at).reversed().find(|c| !c.is_whitespace()) == Some('(');
            return match first && source.is_some_and(hints::in_numpy) {
                true => Tier::Never,
                false => hints::LAMBDAS.hint(inlay, source, text),
            };
        }
        let Some(ty) = inlay.label.strip_prefix(':').filter(|_| inlay.kind == InlayKind::Type)
        else {
            return Tier::Always;
        };
        let ty = hints::shortened(ty);
        let after = text.slice(at..(at + AFTER).min(text.len_chars())).to_string();
        let tier = if hints::repeats(&after, &ty) {
            Tier::Never
        } else if ty == hints::UNKNOWN
            || hints::from_numpy(&after, &ty)
            || hints::computed(&after, &ty)
            || hints::copies_parameter(text, at, &after, &ty)
        {
            Tier::Peek
        } else {
            hints::constant(&after, &ty)
        };
        inlay.label = format!(": {ty}");
        tier
    }

    /// Keeps the types that a check such as `r != 0` excludes, and the `*` of a `float` that is never an `int`.
    fn full_label(&self, label: &str) -> Option<String> {
        let ty = label.strip_prefix(':')?;
        let full = hints::with_exclusions(ty);
        (full != hints::shortened(ty)).then(|| format!(": {full}"))
    }

    fn tiers(&self, inlays: &[Inlay], text: &Rope) -> Vec<Tier> {
        hints::reassigned(text, inlays)
    }
}

/// Formats a diagnostic as a headline and a line for each note.
pub(crate) fn message(message: &str) -> String {
    let lines = message.lines().map(|line| {
        line.strip_prefix("info: ").or_else(|| line.strip_prefix("info:")).unwrap_or(line)
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The name that a diagnostic with `code` and `message` says is not defined.
///
/// ty names the name between backticks, as in ``Name `display` used when not defined``.
pub(crate) fn undefined(code: Option<&str>, message: &str) -> Option<String> {
    if code != Some("unresolved-reference") {
        return None;
    }
    let (_, rest) = message.split_once('`')?;
    Some(rest.split_once('`')?.0.to_string())
}

/// The server of Python by Astral.
pub(crate) static TY: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "ty",
    &["ty", "server"],
    crate::filetype::Install::Guide("https://docs.astral.sh/uv/getting-started/installation/"),
    &Ty,
);

//! The ways in which pyright and basedpyright differ from the protocol.

use ropey::Rope;
use serde_json::Value;
use ui::code::{FootPart, Inlay, InlayKind};

use crate::drivers::c::quoted_by;
use crate::drivers::python::hints::{LAMBDAS, copies_parameter, reassigned};
use crate::drivers::python::ty::AFTER;
use crate::features::lsp::ServerDiagnostic;
use crate::features::lsp::dialect::{Dialect, Tier};

/// The dialect of pyright and of basedpyright.
pub(crate) struct Pyright;

impl Dialect for Pyright {
    fn diagnostic(&self, diagnostic: &mut ServerDiagnostic, _raw: &Value) {
        diagnostic.message = message(&diagnostic.message);
    }

    fn hint(&self, inlay: &mut Inlay, source: Option<&str>, text: &Rope) -> Tier {
        let at = inlay.at.min(text.len_chars());
        let after = text.slice(at..(at + AFTER).min(text.len_chars())).to_string();
        let ty = inlay.label.trim_start_matches(':').trim();
        match inlay.kind == InlayKind::Type && copies_parameter(text, at, &after, ty) {
            true => Tier::Peek,
            false => LAMBDAS.hint(inlay, source, text),
        }
    }

    fn tiers(&self, inlays: &[Inlay], text: &Rope) -> Vec<Tier> {
        reassigned(text, inlays)
    }

    fn hover(&self, markdown: String) -> (String, Vec<FootPart>) {
        (hover(&markdown).unwrap_or(markdown), Vec::new())
    }
}

/// Shapes a message of pyright for the editor.
///
/// - Code in pyright's double quotes, as in `"int"`, is set between backticks.
/// - The no-break spaces that indent a note are cut, so that the note reads as a line of its own.
pub(crate) fn message(raw: &str) -> String {
    let lines: Vec<String> =
        raw.lines().map(|line| quoted_by(line.trim_start_matches('\u{a0}'), '"')).collect();
    lines.join("\n")
}

/// Cuts the kind that pyright puts before the code of a hover.
///
/// A hover that only says that a name's type is `Unknown`, as pyright says of a name that is not defined, says
/// nothing, so it is emptied. A hover that opens with no kind stays as it is.
pub(crate) fn hover(markdown: &str) -> Option<String> {
    let rest = markdown.strip_prefix("```python\n(")?;
    let (kind, rest) = rest.split_once(") ")?;
    if !kind.chars().all(|c| c.is_ascii_lowercase() || c == ' ') {
        return None;
    }
    let (code, after) = rest.split_once("\n```").unwrap_or((rest, ""));
    let unknown =
        code.split_once(": ").is_some_and(|(name, ty)| !name.contains(' ') && ty == "Unknown");
    if unknown && after.trim().is_empty() {
        return Some(String::new());
    }
    Some(format!("```python\n{rest}"))
}

/// The server of Python by Microsoft.
pub(crate) static PYRIGHT: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "pyright",
    &["pyright-langserver", "--stdio"],
    crate::filetype::Install::Command("npm install -g pyright"),
    &Pyright,
);

/// A fork of Pyright, which speaks its dialect.
pub(crate) static BASEDPYRIGHT: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "basedpyright",
    &["basedpyright-langserver", "--stdio"],
    crate::filetype::Install::Command("uv tool install basedpyright"),
    &Pyright,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_in_double_quotes_is_set_between_backticks_and_a_note_loses_its_indent() {
        let raw = "Type \"int\" is not assignable to declared type \"str\"\n\u{a0}\u{a0}\"int\" is not assignable to \"str\"";
        let shaped =
            "Type `int` is not assignable to declared type `str`\n`int` is not assignable to `str`";
        assert_eq!(message(raw), shaped);
        assert_eq!(message("\"totl\" is not defined"), "`totl` is not defined");
    }

    #[test]
    fn the_kind_before_a_hovers_code_is_cut() {
        assert_eq!(
            hover("```python\n(variable) total: int\n```").unwrap(),
            "```python\ntotal: int\n```"
        );
        let raw = "```python\n(method) def total() -> int\n```\n---\nThe value.";
        assert_eq!(hover(raw).unwrap(), "```python\ndef total() -> int\n```\n---\nThe value.");
        assert_eq!(hover("```python\nx: int\n```"), None);
    }

    #[test]
    fn a_hover_that_only_says_unknown_is_emptied() {
        assert_eq!(hover("```python\n(function) totl: Unknown\n```").unwrap(), "");
    }
}

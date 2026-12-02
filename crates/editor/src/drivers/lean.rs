//! The ways in which the server of Lean differs from the protocol.

use serde_json::Value;

use ui::code::CodeLine;

use crate::features::lsp::ServerDiagnostic;
use crate::features::lsp::dialect::Dialect;

/// The dialect of Lean's server.
pub(crate) struct Lean;

impl Dialect for Lean {
    fn diagnostic(&self, diagnostic: &mut ServerDiagnostic, _raw: &Value) {
        if let Some((headline, code_lines)) = mismatch(&diagnostic.message) {
            (diagnostic.message, diagnostic.code_lines) = (headline, code_lines);
        }
        diagnostic.message = lone_case(&diagnostic.message);
    }
}

/// Shapes Lean's type mismatch as a headline.
///
/// Lean sets the expression and each type on an indented line under a label. The expression is cut, because the span
/// is marked in the text. A mismatch whose lines do not follow that shape stays as it is.
pub(crate) fn mismatch(raw: &str) -> Option<(String, Vec<CodeLine>)> {
    let lines: Vec<&str> = raw.lines().collect();
    let [headline, _expression, "has type", actual, "but is expected to have type", expected] =
        lines[..]
    else {
        return None;
    };
    let indented = |line: &str| line.starts_with("  ").then(|| line.trim().to_string());
    let code_lines = vec![
        CodeLine { label: "Expected".into(), code: indented(expected)?, ..CodeLine::default() },
        CodeLine { label: "Actual".into(), code: indented(actual)?, ..CodeLine::default() },
    ];
    Some((headline.to_string(), code_lines))
}

/// Joins a lone missing case onto its headline.
pub(crate) fn lone_case(raw: &str) -> String {
    match raw.split_once('\n') {
        Some((headline @ "Missing cases:", case))
            if !case.contains(['\n', '`']) && !case.trim().is_empty() =>
        {
            format!("{headline} `{}`", case.trim())
        }
        _ => raw.to_string(),
    }
}

/// The server of Lean.
pub(crate) static LAKE: crate::filetype::ServerSpec = crate::filetype::ServerSpec::new(
    "lake",
    &["lake", "serve"],
    crate::filetype::Install::Guide("https://lean-lang.org/install/"),
    &Lean,
);

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&LAKE];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_mismatch_sets_its_types_apart_without_its_expression() {
        let raw = "Type mismatch\n  (List.map Item.total items).sum\nhas type\n  Nat\nbut is expected to have type\n  String";
        let types = vec![
            CodeLine { label: "Expected".into(), code: "String".into(), ..CodeLine::default() },
            CodeLine { label: "Actual".into(), code: "Nat".into(), ..CodeLine::default() },
        ];
        assert_eq!(mismatch(raw), Some(("Type mismatch".into(), types)));
    }

    #[test]
    fn a_lone_missing_case_is_joined_onto_its_headline() {
        assert_eq!(lone_case("Missing cases:\n[]"), "Missing cases: `[]`");
        assert_eq!(lone_case("Missing cases:\n[]\n_ :: _"), "Missing cases:\n[]\n_ :: _");
    }

    #[test]
    fn another_message_is_left_alone() {
        assert_eq!(mismatch("Unknown identifier `totl`"), None);
        assert_eq!(mismatch("Missing cases:\n[]"), None);
    }
}

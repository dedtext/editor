//! The ways in which the server of Elm differs from the protocol.

use serde_json::Value;

use ui::code::CodeLine;

use crate::features::lsp::ServerDiagnostic;
use crate::features::lsp::dialect::Dialect;

/// The dialect of elm-language-server.
pub(crate) struct ElmLanguageServer;

impl Dialect for ElmLanguageServer {
    fn diagnostic(&self, diagnostic: &mut ServerDiagnostic, _raw: &Value) {
        (diagnostic.message, diagnostic.code_lines) = message(&diagnostic.message);
    }
}

/// The labels before a type that the compiler sets on a line of its own.
const TYPES: [(&str, &str); 2] = [("Expected: ", "Expected"), ("Found: ", "Found")];

/// Shapes a message of Elm's compiler for the editor.
///
/// - Each type after a label such as `Expected:` is set apart as a code line.
/// - A lone missing possibility is joined onto its label, as code, so that the chip shows it.
/// - The blank lines at the end of the message are cut.
pub(crate) fn message(raw: &str) -> (String, Vec<CodeLine>) {
    let (mut lines, mut code_lines) = (Vec::new(), Vec::new());
    let raw = raw.trim_end();
    let label = "\nMissing possibilities include:\n";
    let joined = raw.split_once(label).filter(|(_, case)| !case.contains(['\n', '`']));
    let raw = match joined {
        Some((headline, case)) => {
            format!("{headline}\nMissing possibilities include: `{}`", case.trim())
        }
        None => raw.to_string(),
    };
    for (at, line) in raw.lines().enumerate() {
        let typed = TYPES.iter().find_map(|&(lead, label)| {
            let code = line.strip_prefix(lead)?.strip_prefix('`')?.strip_suffix('`')?;
            (!code.contains('`')).then_some((label, code))
        });
        match typed.filter(|_| at > 0) {
            Some((label, code)) => code_lines.push(CodeLine {
                label: label.into(),
                code: code.into(),
                ..CodeLine::default()
            }),
            None => lines.push(line.to_string()),
        }
    }
    (lines.join("\n"), code_lines)
}

/// The server of Elm.
pub(crate) static ELM_LANGUAGE_SERVER: crate::filetype::ServerSpec =
    crate::filetype::ServerSpec::new(
        "elm-language-server",
        &["elm-language-server", "--stdio"],
        crate::filetype::Install::Command("npm install -g @elm-tooling/elm-language-server"),
        &ElmLanguageServer,
    );

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&ELM_LANGUAGE_SERVER];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_mismatch_sets_its_types_apart() {
        let types = vec![
            CodeLine { label: "Expected".into(), code: "String".into(), ..CodeLine::default() },
            CodeLine { label: "Found".into(), code: "Int".into(), ..CodeLine::default() },
        ];
        let raw = "Type mismatch error.\nExpected: `String`\nFound: `Int`";
        assert_eq!(message(raw), ("Type mismatch error.".into(), types));
    }

    #[test]
    fn a_lone_missing_possibility_is_joined_onto_its_label() {
        let raw = "This `case` does not have branches for all possibilities.\nMissing possibilities include:\n  []\n";
        let shaped = "This `case` does not have branches for all possibilities.\nMissing possibilities include: `[]`";
        assert_eq!(message(raw), (shaped.into(), Vec::new()));
    }
}

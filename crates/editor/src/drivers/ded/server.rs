//! The linter of a language server.

use super::FieldType::{Anything, List, Object, Text};
use super::lint_json;
use crate::document::diagnostics::Diagnostic;
use crate::filetype::overlay;
use crate::system::preferences::{self, NO_SERVER, SERVERS, ServerFile};

const FIELDS: &[(&str, super::FieldType)] =
    &[("command", List), ("install", Object), ("initialization", Anything)];

pub(crate) fn lint(path: &str, lines: &[&str]) -> Vec<Diagnostic> {
    let name = preferences::stem_in(path, SERVERS).unwrap_or_default().to_lowercase();
    lint_json::<ServerFile>(lines, |report, tree| {
        if name == NO_SERVER {
            report.error(0..0, format!("Reserved name `{NO_SERVER}`")).help =
                Some("The choice `none` starts no server".into());
        }
        report.fields(tree, FIELDS);
        match tree.get("command") {
            Some(command) => {
                // The first error is about a whole command written as text, which is split at its spaces here.
                if let Some(text) = command.text() {
                    let words: Vec<String> =
                        text.split_whitespace().map(|w| format!("{w:?}")).collect();
                    let at = report.position(command.start);
                    if let Some(found) = report.found.iter_mut().find(|found| found.start == at) {
                        found.why.help = Some(format!("Use `[{}]`", words.join(", ")));
                    }
                } else if command.items().is_some_and(<[_]>::is_empty) {
                    report.error(command.start..command.end, "Missing program in `command`".into());
                }
                report.texts(command, "command");
            }
            None if tree.members().is_some() && !overlay::is_builtin_server(&name) => {
                report.error(tree.start..tree.start + 1, "Missing field `command`".into()).help =
                    Some("A new server needs the command that starts it".into());
            }
            None => {}
        }
        if let Some(install) = tree.get("install") {
            report.fields(install, &[("command", Text), ("guide", Text)]);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::marked;
    use super::*;

    fn headlines(name: &str, text: &str) -> Vec<String> {
        let found = lint(&format!("/ded/servers/{name}.json"), &[text]);
        marked(text, &found).into_iter().map(|(_, _, headline)| headline).collect()
    }

    #[test]
    fn a_new_server_needs_a_command_that_is_a_list_with_a_program() {
        let missing = "Missing field `command`";
        assert_eq!(headlines("pylsp", "{}"), [missing]);
        assert_eq!(headlines("pyright", "{}"), [""; 0], "a builtin server has its own");
        assert_eq!(headlines("pylsp", r#"{"command": ["pylsp"]}"#), [""; 0]);
        assert_eq!(headlines("pylsp", r#"{"command": []}"#), ["Missing program in `command`"]);
        assert_eq!(headlines("pylsp", r#"{"comand": ["a"]}"#), [missing, "Unknown field `comand`"]);
        let text = r#"{"command": "pylsp --stdio"}"#;
        assert_eq!(headlines("pylsp", text), ["Expected a list after `command`"]);
        let found = lint("/ded/servers/pylsp.json", &[text]);
        assert_eq!(found[0].why.help.as_deref(), Some(r#"Use `["pylsp", "--stdio"]`"#));
        assert_eq!(
            headlines("pylsp", r#"{"command": ["a", 1]}"#),
            ["Expected a list of texts after `command`"]
        );
    }
}

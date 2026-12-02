//! The linter and the completions of the shortcuts.

use egui::KeyboardShortcut;
use ropey::Rope;
use ui::code::{Completion, CompletionKind};
use ui::shortcut::Unread;

use super::{
    FieldType, completion, key_range, lint_json, location_at, nearest, text_range, without_siblings,
};
use crate::document::diagnostics::Diagnostic;
use crate::system::jsonc::Node;
use crate::system::preferences::Keys;
use crate::window::{Area, Command, Refusal};

pub(crate) fn lint(path: &str, lines: &[&str]) -> Vec<Diagnostic> {
    lint_json::<std::collections::BTreeMap<String, Keys>>(lines, |report, tree| {
        let ids: Vec<String> = Command::ALL.iter().map(|command| command.id()).collect();
        let mut used: Vec<(Area, KeyboardShortcut, String, usize)> = Vec::new();
        for member in tree.members().unwrap_or_default() {
            let id = &member.key;
            let Some(command) = Command::parse(id) else {
                report.unknown(key_range(member), ("command", id), ids.iter().map(String::as_str));
                continue;
            };
            if !report.check_type(&member.value, id, FieldType::Texts) {
                continue;
            }
            let keys: Vec<(&Node, &str)> = match member.value.text() {
                Some(key) => vec![(&member.value, key)],
                None => report.texts(&member.value, id),
            };
            for (value, text) in keys {
                let key = match ui::shortcut::parse(text) {
                    Ok(key) => key,
                    Err(Unread::Modifier(name)) => {
                        let start = value.start + 1 + text.find(name).unwrap_or_default();
                        let headline = format!("Unknown modifier `{name}`");
                        report.error(start..start + name.len(), headline).help =
                            Some("Use `cmd`, `ctrl`, `alt` or `shift`".into());
                        continue;
                    }
                    Err(Unread::Key(name)) => {
                        let headline = match name {
                            "" => format!("Missing key in `{text}`"),
                            name => format!("Unknown key `{name}`"),
                        };
                        let known = egui::Key::ALL.iter().map(|key| key.name());
                        let help = nearest(name, known).filter(|_| !name.is_empty());
                        report.error(text_range(value), headline).help =
                            help.map(|known| format!("Did you mean `{}`?", known.to_lowercase()));
                        continue;
                    }
                };
                let same = |(area, other, ..): &&(Area, KeyboardShortcut, String, usize)| {
                    *area == command.area() && *other == key
                };
                match command.refusal(&key) {
                    Some(Refusal::Unmodified) => {
                        let headline = format!("Missing modifier before `{text}`");
                        report.error(value.start..value.end, headline);
                        continue;
                    }
                    Some(Refusal::Reserved(name)) => {
                        report.error(text_range(value), format!("Reserved key `{text}`")).help =
                            Some(format!("Used by `{name}`"));
                        continue;
                    }
                    None => {}
                }
                if let Some((_, _, other, at)) = used.iter().find(same) {
                    let related = report.relate(path, *at, format!("Used by `{other}`"));
                    report.warn(text_range(value), format!("Duplicate key `{text}`")).related =
                        vec![related];
                }
                used.push((command.area(), key, id.clone(), member.key_start + 1));
            }
        }
    })
}

/// Offers the names of the commands that the file does not set.
pub(crate) fn complete(_path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    let location = location_at(text, caret);
    let Some(location) = location.filter(|at| at.in_key && at.path.is_empty()) else {
        return Vec::new();
    };
    let offer = |command: &Command| {
        let keys = command.keys();
        let key = keys.first().map_or_else(String::new, ui::shortcut::label);
        completion(CompletionKind::Function, &command.id(), key, command.title())
    };
    without_siblings(Command::ALL.iter().map(offer).collect(), &location.siblings)
}

#[cfg(test)]
mod tests {
    use super::super::tests::marked;
    use super::*;

    const PATH: &str = "/ded/keyboard.json";

    #[test]
    fn a_key_that_does_not_read_or_that_another_command_has_is_marked() {
        let text = r#"{
  "split-rigt": "cmd+d",
  "save": "super+s",
  "new-window": "cmd+d",
  "new-buffer": "cmd+d",
  "split-right": ["cmd+f", "cmd+nope"],
  "go-to-line": "d",
  "rotate-left": "cmd+d",
  "go-to-file": true
}"#;
        let found = lint(PATH, &text.lines().collect::<Vec<_>>());
        let mark = |line, part: &str, why: &str| (line, part.to_string(), why.to_string());
        assert_eq!(
            marked(text, &found),
            [
                mark(2, "split-rigt", "Unknown command `split-rigt`"),
                mark(3, "super", "Unknown modifier `super`"),
                mark(5, "cmd+d", "Duplicate key `cmd+d`"),
                mark(6, "cmd+f", "Reserved key `cmd+f`"),
                mark(6, "cmd+nope", "Unknown key `nope`"),
                mark(7, "\"d\"", "Missing modifier before `d`"),
                mark(9, "true", "Expected text after `go-to-file`"),
            ]
        );
        assert_eq!(found[0].why.help.as_deref(), Some("Did you mean `split-right`?"));
        let related = &found[2].why.related[0];
        assert_eq!(related.message, "Used by `new-window`");
        assert_eq!(related.at, Some(("line 4".into(), PATH.into(), (3, 3))));
        assert_eq!(found[3].why.help.as_deref(), Some("Used by `Find`"));
    }

    #[test]
    fn the_commands_that_the_file_does_not_set_are_offered_with_their_keys() {
        let text = "{\n  \"split-right\": \"cmd+d\",\n  \"go\"\n}";
        let found = complete(PATH, &text.into(), text.find("go").unwrap() + 2);
        assert!(found.iter().all(|c| c.label != "split-right"));
        let file = found.iter().find(|c| c.label == "go-to-file").unwrap();
        assert_eq!((file.kind, &*file.doc), (Some(CompletionKind::Function), "Go to File"));
        assert!(!file.detail.is_empty());
        assert!(complete(PATH, &text.into(), text.find("cmd").unwrap()).is_empty());
    }
}

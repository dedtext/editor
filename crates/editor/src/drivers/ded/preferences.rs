//! The linter and the completions of `preferences.json`. Both read the builtin table of its keys.

use ropey::Rope;
use serde_json::Value;
use ui::code::{Completion, CompletionKind};

use super::{
    FieldType, completion, key_range, lint_json, location_at, text_range, value_completions,
    without_siblings,
};
use crate::document::diagnostics::Diagnostic;
use crate::system::jsonc::Shape;
use crate::system::preferences::Main;
use crate::system::preferences::keys::{self, Section, TRUST, Type};
use crate::system::search_path;

/// The fields of [`TRUST`].
const TRUST_FIELDS: &[(&str, FieldType)] =
    &[("files", FieldType::List), ("folders", FieldType::List)];

pub(crate) fn lint(_path: &str, lines: &[&str]) -> Vec<Diagnostic> {
    lint_json::<Main>(lines, |report, tree| {
        for member in tree.members().unwrap_or_default() {
            let name = member.key.as_str();
            if name == TRUST {
                if report.check_type(&member.value, name, FieldType::Object) {
                    report.fields(&member.value, TRUST_FIELDS);
                }
                continue;
            }
            let Some(section) = Section::parse(name) else {
                let known = Section::ALL.map(Section::key).into_iter().chain([TRUST]);
                report.unknown(key_range(member), ("section", name), known);
                continue;
            };
            if !report.check_type(&member.value, name, FieldType::Object) {
                continue;
            }
            for field in member.value.members().unwrap_or_default() {
                let Some(setting) = keys::find(section, &field.key) else {
                    let known = section.settings().map(|setting| setting.key);
                    report.unknown(key_range(field), ("setting", &field.key), known);
                    continue;
                };
                let range = field.value.start..field.value.end;
                let value: Option<Value> = serde_json::from_str(&report.text[range.clone()]).ok();
                let Some(value) = value.filter(|value| setting.kind.fits(value)) else {
                    let headline =
                        format!("Expected {} after `{}`", setting.kind.expected(), field.key);
                    report.error(range, headline);
                    continue;
                };
                if let (Type::Folders, Shape::List(folders)) = (setting.kind, &field.value.shape) {
                    for folder in folders {
                        let Shape::Text(text) = &folder.shape else { continue };
                        if !search_path::is_valid(text) {
                            let headline = format!("`{text}` is not searched");
                            let why = report.error(text_range(folder), headline);
                            why.help = Some("Start the folder with `/` or `~/`.".into());
                        }
                    }
                }
                if setting.kind == Type::Theme
                    && let Some(theme) = value.as_str()
                {
                    let themes = keys::themes();
                    if !themes.iter().any(|known| known == theme) {
                        let known = themes.iter().map(String::as_str);
                        report.unknown(text_range(&field.value), ("theme", theme), known);
                    }
                }
            }
        }
    })
}

/// Offers the sections, the keys of a section and the text choices of a key.
pub(crate) fn complete(_path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    let Some(location) = location_at(text, caret) else { return Vec::new() };
    let path: Vec<&str> = location.path.iter().map(String::as_str).collect();
    let offered = match (path.as_slice(), location.in_key) {
        ([], true) => {
            let offer = |section: Section| {
                completion(CompletionKind::Module, section.key(), String::new(), section.name())
            };
            Section::ALL.into_iter().map(offer).collect()
        }
        ([section], true) => {
            let Some(section) = Section::parse(section) else { return Vec::new() };
            let offer = |setting: &keys::Setting| {
                let default = match setting.kind {
                    Type::Folders => keys::folder_count(&setting.default()),
                    _ => setting.default().to_string(),
                };
                completion(CompletionKind::Field, setting.key, default, setting.applies.sentence())
            };
            section.settings().map(offer).collect()
        }
        ([section, key], false) => {
            let setting = Section::parse(section).and_then(|section| keys::find(section, key));
            let Some(setting) = setting else { return Vec::new() };
            if setting.kind == Type::Folders {
                let folders = std::iter::once(search_path::BUILTIN).chain(search_path::builtin());
                return without_siblings(value_completions(folders), &location.siblings);
            }
            let texts = setting.kind.choices().into_iter();
            let offer = |(label, value): (String, Value)| {
                let text = value.as_str()?;
                Some(completion(CompletionKind::Constant, text, String::new(), &label))
            };
            texts.filter_map(offer).collect()
        }
        _ => Vec::new(),
    };
    without_siblings(offered, &location.siblings)
}

#[cfg(test)]
mod tests {
    use super::super::tests::marked;
    use super::*;

    const PATH: &str = "/ded/preferences.json";

    #[test]
    fn an_unknown_key_or_a_value_of_the_wrong_type_is_marked() {
        let text = r#"{
  "view": {"whitespace": "yes", "theme": "nrod", "typehint": true},
  "terminal": {"scrollback": -4, "option_as_meta": "up", "shell": null},
  "trust": {"files": 1},
  "tools": {"path": ["~/bin", "...", "bin"]},
  "windows": {}
}"#;
        let found = lint(PATH, &text.lines().collect::<Vec<_>>());
        let mark = |line, part: &str, why: &str| (line, part.to_string(), why.to_string());
        assert_eq!(
            marked(text, &found),
            [
                mark(2, "\"yes\"", "Expected `true` or `false` after `whitespace`"),
                mark(2, "nrod", "Unknown theme `nrod`"),
                mark(2, "typehint", "Unknown setting `typehint`"),
                mark(3, "-4", "Expected a whole number after `scrollback`"),
                mark(
                    3,
                    "\"up\"",
                    "Expected `false`, `\"left\"`, `\"right\"` or `true` after `option_as_meta`"
                ),
                mark(4, "1", "Expected a list after `files`"),
                mark(5, "bin", "`bin` is not searched"),
                mark(6, "windows", "Unknown section `windows`"),
            ]
        );
        assert_eq!(found[2].why.help.as_deref(), Some("Did you mean `typehints`?"));
        let fine = r#"{"view": {"theme": "dark"}, "terminal": {"option_as_meta": "left"}}"#;
        assert!(lint(PATH, &[fine]).is_empty());
    }

    #[test]
    fn the_keys_of_a_section_and_the_choices_of_a_key_are_offered() {
        let labels = |text: &str, at: &str| -> Vec<String> {
            let caret = text.find(at).unwrap() + at.len();
            complete(PATH, &text.into(), caret).into_iter().map(|c| c.label).collect()
        };
        assert_eq!(labels("{\"\"}", "{\""), ["view", "terminal", "tools", "suppress"]);
        let keys = labels("{\"terminal\": {\"scrollback\": 9, \"sh\"}}", "\"sh");
        assert!(keys.contains(&"shell_integration".into()) && !keys.contains(&"scrollback".into()));
        let sides = labels("{\"terminal\": {\"option_as_meta\": \"l\"}}", "\"l");
        assert_eq!(sides, ["left", "right"]);
        let themes = labels("{\"view\": {\"theme\": \"d\"}}", "\"d");
        assert!(themes.contains(&"system".into()) && themes.contains(&"dark".into()));
        let folders = labels("{\"tools\": {\"path\": [\"~/.cargo/bin\", \"\"]}}", ", \"");
        assert!(folders.contains(&"...".into()) && !folders.contains(&"~/.cargo/bin".into()));
    }
}

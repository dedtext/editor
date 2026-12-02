//! The linter and the completions of a theme.

use std::collections::BTreeMap;

use ropey::Rope;
use ui::ThemeFile;
use ui::code::{Completion, CompletionKind};

use super::FieldType::{Object, Text};
use super::{
    Report, completion, field_names, key_range, lint_json, location_at, text_range,
    value_completions, without_siblings,
};
use crate::document::diagnostics::Diagnostic;
use crate::system::jsonc::Node;
use crate::system::preferences::{self, SYSTEM_THEME, THEMES};

const FIELDS: &[(&str, super::FieldType)] =
    &[("extends", Text), ("mode", Text), ("colors", Object)];

const MODES: [&str; 2] = ["dark", "light"];

/// Names the theme at `path` by its stem in lowercase.
pub(crate) fn name(path: &str) -> String {
    preferences::stem_in(path, THEMES).unwrap_or_default().to_lowercase()
}

pub(crate) fn lint(path: &str, lines: &[&str]) -> Vec<Diagnostic> {
    let name = name(path);
    lint_json::<ThemeFile>(lines, |report, tree| {
        if name == SYSTEM_THEME {
            report.error(0..0, format!("Reserved name `{SYSTEM_THEME}`")).help =
                Some("The theme `system` follows the system’s look".into());
        }
        report.fields(tree, FIELDS);
        if let Some((value, mode)) = tree.get("mode").and_then(|mode| Some((mode, mode.text()?)))
            && !MODES.contains(&mode)
        {
            report.error(text_range(value), format!("Unknown mode `{mode}`")).help =
                Some("Use `dark` or `light`".into());
        }
        if let Some((value, base)) = tree.get("extends").and_then(|base| Some((base, base.text()?)))
        {
            extends(report, &name, value, base);
        }
        let names = || ui::COLORS.iter().map(|(name, _)| *name);
        for member in tree.get("colors").and_then(Node::members).unwrap_or_default() {
            if !names().any(|name| name == member.key) {
                report.unknown(key_range(member), ("color", &member.key), names());
            } else if let Some(value) = member.value.text()
                && ui::parse_hex(value).is_none()
            {
                report.error(text_range(&member.value), format!("Invalid color `{value}`")).help =
                    Some("Use `#rrggbb` or `#rrggbbaa`".into());
            } else {
                report.check_type(&member.value, &member.key, Text);
            }
        }
    })
}

/// Marks `base` where the theme does not exist, or where it extends `name` in turn.
fn extends(report: &mut Report, name: &str, value: &Node, base: &str) {
    let published = preferences::published();
    let known: Vec<&str> = themes(&published.themes, name);
    // A builtin theme changes itself, whatever it extends.
    if MODES.contains(&name) {
        return;
    }
    let mut seen = vec![base];
    while let Some(next) =
        published.themes.get(seen[seen.len() - 1]).and_then(|file| file.extends.as_deref())
        && !seen.contains(&next)
    {
        seen.push(next);
    }
    if seen.contains(&name) {
        report.error(text_range(value), format!("Theme `{name}` extends itself"));
    } else if !known.contains(&base) {
        report.unknown(text_range(value), ("theme", base), known);
    }
}

/// Lists the themes that the theme `name` may extend.
fn themes<'a>(files: &'a BTreeMap<String, ThemeFile>, name: &str) -> Vec<&'a str> {
    let custom = files.keys().map(String::as_str).filter(|theme| !MODES.contains(theme));
    MODES.into_iter().chain(custom).filter(|theme| *theme != name).collect()
}

/// Offers the names that the file does not set.
pub(crate) fn complete(path: &str, text: &Rope, caret: usize) -> Vec<Completion> {
    let Some(location) = location_at(text, caret) else { return Vec::new() };
    let published = preferences::published();
    let name = name(path);
    let path: Vec<&str> = location.path.iter().map(String::as_str).collect();
    let offered = match (path.as_slice(), location.in_key) {
        ([], true) => field_names(FIELDS),
        (["mode"], false) => value_completions(MODES),
        (["extends"], false) => value_completions(themes(&published.themes, &name)),
        (["colors"], true) => {
            let palettes = ui::resolve_themes(&published.themes);
            let Some(palette) = palettes.get(&name).or_else(|| palettes.get("dark")) else {
                return Vec::new();
            };
            let color = |(name, what): &(&str, &str)| {
                let color = palette.color(name);
                completion(CompletionKind::Color(color), name, ui::hex_text(color), what)
            };
            ui::COLORS.iter().map(color).collect()
        }
        _ => Vec::new(),
    };
    without_siblings(offered, &location.siblings)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::tests::marked;
    use super::*;
    use crate::system::jsonc;
    use crate::system::preferences::Preferences;

    fn publish(files: &[(&str, &str)]) {
        let themes = files.iter().map(|(n, t)| (n.to_string(), jsonc::parse(t).unwrap()));
        let themes = themes.collect();
        preferences::publish(&Arc::new(Preferences { themes, ..Preferences::default() }));
    }

    fn marks(text: &str) -> Vec<(usize, String, String)> {
        marked(text, &lint("/ded/themes/nord.json", &text.lines().collect::<Vec<_>>()))
    }

    #[test]
    fn a_misspelled_color_and_one_that_does_not_read_are_marked() {
        let text = "{\n  \"extends\": \"drk\",\n  \"colors\": {\n    \"acent\": \"#88c0d0\",\n    \"line\": \"#434c5\",\n    \"bg\": 3\n  },\n  \"mod\": \"dark\"\n}";
        let mark = |line, part: &str, why: &str| (line, part.to_string(), why.to_string());
        assert_eq!(
            marks(text),
            [
                mark(2, "drk", "Unknown theme `drk`"),
                mark(4, "acent", "Unknown color `acent`"),
                mark(5, "#434c5", "Invalid color `#434c5`"),
                mark(6, "3", "Expected text after `bg`"),
                mark(8, "mod", "Unknown field `mod`"),
            ]
        );
        let found = lint("/ded/themes/nord.json", &["{\"colors\": {\"acent\": \"#88c0d0\"}}"]);
        assert_eq!(found[0].why.help.as_deref(), Some("Did you mean `accent`?"));
    }

    #[test]
    fn a_theme_that_extends_itself_through_another_is_marked() {
        publish(&[("dusk", r#"{"extends": "nord"}"#), ("night", r#"{"extends": "dark"}"#)]);
        assert_eq!(marks(r#"{"extends": "dusk"}"#)[0].2, "Theme `nord` extends itself");
        assert_eq!(marks(r#"{"extends": "night"}"#), []);
        assert_eq!(
            lint("/ded/themes/system.json", &["{}"])[0].why.headline,
            "Reserved name `system`"
        );
    }

    #[test]
    fn the_colors_that_the_file_does_not_set_are_offered_with_the_color_that_they_have() {
        publish(&[("nord", r##"{"colors": {"sunken": "#272c36"}}"##)]);
        let offer = |text: &str| {
            let caret = text.find('|').unwrap();
            complete("/ded/themes/nord.json", &text.replace('|', "").into(), caret)
        };
        let found = offer("{\n  \"colors\": {\n    \"bg\": \"#2e3440\",\n    \"su|\"\n  }\n}");
        assert!(found.iter().all(|c| c.label != "bg"), "bg is set already");
        let sunken = found.iter().find(|c| c.label == "sunken").unwrap();
        let color = egui::Color32::from_rgb(0x27, 0x2c, 0x36);
        assert_eq!((sunken.kind, &*sunken.detail), (Some(CompletionKind::Color(color)), "#272c36"));
        let labels = |text| offer(text).into_iter().map(|c| c.label).collect::<Vec<_>>();
        assert_eq!(labels("{\"extends\": \"|\"}"), ["dark", "light"]);
        assert_eq!(labels("{\"mode\": \"dark\", \"|\"}"), ["extends", "colors"]);
        assert!(labels("{\"colors\": {\"bg\": \"|\"}}").is_empty());
    }
}

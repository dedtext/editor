//! The builtin table of the keys of `preferences.json`, which the table view, the linter and the completions read.
//!
//! The section `trust` is left out because its lists of files and folders are not keys.

use serde_json::Value;

use super::{Main, SYSTEM_THEME};
use crate::system::search_path;

/// The section of the files and folders trusted to fetch from the web.
pub const TRUST: &str = "trust";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    View,
    Terminal,
    Tools,
    Suppress,
}

impl Section {
    pub const ALL: [Section; 4] =
        [Section::View, Section::Terminal, Section::Tools, Section::Suppress];

    pub fn parse(key: &str) -> Option<Section> {
        Section::ALL.into_iter().find(|section| section.key() == key)
    }

    /// Names the section in the file.
    pub fn key(self) -> &'static str {
        match self {
            Section::View => "view",
            Section::Terminal => "terminal",
            Section::Tools => "tools",
            Section::Suppress => "suppress",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Section::View => "View",
            Section::Terminal => "Terminal",
            Section::Tools => "Tools",
            Section::Suppress => "Suppressed",
        }
    }

    pub fn settings(self) -> impl Iterator<Item = &'static Setting> {
        SETTINGS.iter().filter(move |setting| setting.section == self)
    }
}

/// The type of a key's value.
///
/// The type decides the control that edits the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    /// `true` or `false`, for a switch.
    Switch,
    /// A whole number in a field.
    Count,
    /// A path in a field, or `null` for the default.
    Path,
    /// A list of folders. Only the code edits it.
    Folders,
    /// One of a few values.
    ///
    /// Each value is written as JSON after its label.
    Choice(&'static [(&'static str, &'static str)]),
    /// The stem of a theme, or [`SYSTEM_THEME`].
    Theme,
}

impl Type {
    /// Names what a value of the type is, for a problem.
    pub fn expected(self) -> String {
        match self {
            Type::Switch => "`true` or `false`".into(),
            Type::Count => "a whole number".into(),
            Type::Path => "a path or `null`".into(),
            Type::Folders => "a list of folders".into(),
            Type::Theme => "the name of a theme".into(),
            Type::Choice(choices) => {
                let values: Vec<String> =
                    choices.iter().map(|(_, json)| format!("`{json}`")).collect();
                match values.split_last() {
                    Some((last, [])) => last.clone(),
                    Some((last, others)) => format!("{} or {last}", others.join(", ")),
                    None => String::new(),
                }
            }
        }
    }

    /// Whether `value` reads as a value of the type.
    pub fn fits(self, value: &Value) -> bool {
        match self {
            Type::Switch => value.is_boolean(),
            Type::Count => value.is_u64(),
            Type::Path => value.is_string() || value.is_null(),
            Type::Folders => {
                value.as_array().is_some_and(|folders| folders.iter().all(Value::is_string))
            }
            Type::Theme => value.is_string(),
            Type::Choice(_) => self.choices().iter().any(|(_, choice)| choice == value),
        }
    }

    /// Lists the label and the value of each choice of a [`Type::Choice`] or a [`Type::Theme`].
    pub fn choices(self) -> Vec<(String, Value)> {
        match self {
            Type::Choice(choices) => choices
                .iter()
                .filter_map(|(label, json)| {
                    Some(((*label).into(), serde_json::from_str(json).ok()?))
                })
                .collect(),
            Type::Theme => themes().into_iter().map(|name| (name.clone(), name.into())).collect(),
            _ => Vec::new(),
        }
    }
}

/// When a change to a key takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applies {
    AtOnce,
    NextTerminal,
}

impl Applies {
    pub fn sentence(self) -> &'static str {
        match self {
            Applies::AtOnce => "Applies at once.",
            Applies::NextTerminal => "Applies to the next terminal.",
        }
    }
}

/// A key of a section of `preferences.json`.
#[derive(Debug)]
pub struct Setting {
    pub section: Section,
    /// The key in the section, in the case that serde writes.
    pub key: &'static str,
    pub name: &'static str,
    pub kind: Type,
    pub applies: Applies,
}

impl Setting {
    /// The section and the key joined by a dot, such as `terminal.scrollback`.
    pub fn path(&self) -> String {
        format!("{}.{}", self.section.key(), self.key)
    }

    /// Reads the value that a file without the key has.
    pub fn default(&self) -> Value {
        let defaults = serde_json::to_value(Main::default()).unwrap_or_default();
        defaults[self.section.key()][self.key].clone()
    }

    /// The value that the file `file` sets, if it does.
    pub fn value_in<'a>(&self, file: &'a serde_json::Map<String, Value>) -> Option<&'a Value> {
        file.get(self.section.key())?.get(self.key)
    }
}

/// Every key of the sections of `preferences.json` except [`TRUST`].
pub static SETTINGS: &[Setting] = &[
    Setting {
        section: Section::View,
        key: "theme",
        name: "Theme",
        kind: Type::Theme,
        applies: Applies::AtOnce,
    },
    Setting {
        section: Section::View,
        key: "whitespace",
        name: "Show Whitespace",
        kind: Type::Switch,
        applies: Applies::AtOnce,
    },
    Setting {
        section: Section::View,
        key: "typehints",
        name: "Type Hints",
        kind: Type::Switch,
        applies: Applies::AtOnce,
    },
    Setting {
        section: Section::View,
        key: "wrap",
        name: "Line Wrap",
        kind: Type::Switch,
        applies: Applies::AtOnce,
    },
    Setting {
        section: Section::View,
        key: "hex_structure",
        name: "Structure Marks",
        kind: Type::Switch,
        applies: Applies::AtOnce,
    },
    Setting {
        section: Section::View,
        key: "sidebar_tabs",
        name: "Tabs in Sidebar",
        kind: Type::Switch,
        applies: Applies::AtOnce,
    },
    Setting {
        section: Section::Terminal,
        key: "shell",
        name: "Shell",
        kind: Type::Path,
        applies: Applies::NextTerminal,
    },
    Setting {
        section: Section::Terminal,
        key: "scrollback",
        name: "Scrollback",
        kind: Type::Count,
        applies: Applies::NextTerminal,
    },
    Setting {
        section: Section::Terminal,
        key: "option_as_meta",
        name: "Option as Meta",
        kind: Type::Choice(&[
            ("Neither", "false"),
            ("Left", "\"left\""),
            ("Right", "\"right\""),
            ("Both", "true"),
        ]),
        applies: Applies::AtOnce,
    },
    Setting {
        section: Section::Terminal,
        key: "shell_integration",
        name: "Shell Integration",
        kind: Type::Switch,
        applies: Applies::NextTerminal,
    },
    Setting {
        section: Section::Terminal,
        key: "user_agent",
        name: "User Agent",
        kind: Type::Choice(&[
            ("Ghostty", "\"ghostty\""),
            ("kitty", "\"kitty\""),
            ("ded", "\"ded\""),
        ]),
        applies: Applies::NextTerminal,
    },
    Setting {
        section: Section::Tools,
        key: "path",
        name: "Search Path",
        kind: Type::Folders,
        applies: Applies::AtOnce,
    },
    Setting {
        section: Section::Suppress,
        key: "mascot",
        name: "Mascot",
        kind: Type::Switch,
        applies: Applies::AtOnce,
    },
    Setting {
        section: Section::Suppress,
        key: "save_lossy",
        name: "Save Lossy",
        kind: Type::Switch,
        applies: Applies::AtOnce,
    },
    Setting {
        section: Section::Suppress,
        key: "trust_web",
        name: "Trust Web Content",
        kind: Type::Switch,
        applies: Applies::AtOnce,
    },
];

/// Counts the folders that `value` of a [`Type::Folders`] has searched, such as `3 folders`.
pub fn folder_count(value: &Value) -> String {
    let entries: Vec<String> = serde_json::from_value(value.clone()).unwrap_or_default();
    match search_path::folder_count(&entries) {
        1 => "1 folder".into(),
        count => format!("{count} folders"),
    }
}

/// Looks up `key` among the settings of `section`.
pub fn find(section: Section, key: &str) -> Option<&'static Setting> {
    section.settings().find(|setting| setting.key == key)
}

/// Lists the names of the themes that were last published, [`SYSTEM_THEME`] first.
pub fn themes() -> Vec<String> {
    let themes = ui::resolve_themes(&super::published().themes);
    let names = themes.into_keys().filter(|name| name != SYSTEM_THEME);
    std::iter::once(SYSTEM_THEME.to_string()).chain(names).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_key_of_the_file_has_one_row_whose_default_fits_its_type() {
        let defaults = serde_json::to_value(Main::default()).unwrap();
        for section in Section::ALL {
            let mut keys: Vec<&str> =
                defaults[section.key()].as_object().unwrap().keys().map(String::as_str).collect();
            keys.sort_unstable();
            let mut rows: Vec<&str> = section.settings().map(|setting| setting.key).collect();
            rows.sort_unstable();
            assert_eq!(rows, keys, "{section:?}");
        }
        for setting in SETTINGS {
            assert!(setting.kind.fits(&setting.default()), "{}", setting.path());
        }
        assert_eq!(
            defaults.as_object().unwrap().len(),
            Section::ALL.len() + 1,
            "only `trust` is left out"
        );
    }

    #[test]
    fn a_choice_reads_its_values_and_names_them() {
        let meta = find(Section::Terminal, "option_as_meta").unwrap().kind;
        assert!(meta.fits(&"left".into()) && meta.fits(&true.into()) && !meta.fits(&"up".into()));
        assert_eq!(meta.expected(), "`false`, `\"left\"`, `\"right\"` or `true`");
        assert!(meta.choices().iter().any(|(label, value)| label == "Both" && *value == true));
    }
}

//! The preferences as a table of every key.
//!
//! The rows are grouped by section, and each has the control for its type.
//! The files and folders of `trust` follow, each with a link that forgets it.

use egui::Ui;
use serde_json::{Map, Value};
use ui::table::{self, Editable};

use super::{edit, object, unreadable};
use crate::document::Doc;
use crate::system::preferences::Main;
use crate::system::preferences::keys::{Section, Setting, TRUST, Type, folder_count};
use crate::system::search_path;
use crate::system::{Revision, Seen};
use crate::views::{Preview, PreviewCtx, PreviewState, View};
use crate::window::{Command, Effect, theme_label};
use crate::workspace::paths;

pub(crate) static PREVIEW: Preview = Preview {
    opens: |_| true,
    build: Some(|_, _| Box::new(PreferencesTable::default())),
    ..crate::views::table::CSV
};

const HEADS: &[(&str, f32)] =
    &[("Setting", 0.27), ("Key", 0.31), ("Value", 0.26), ("Default", 0.16)];

/// The hint of the field of a path whose default is `null`.
const LOGIN_SHELL: &str = "Login shell";

/// The key of each list of [`TRUST`] and the name of an entry.
const GRANTS: [(&str, &str); 2] = [("files", "File"), ("folders", "Folder")];

/// The list of folders in [`TRUST`].
const FOLDERS: &str = "folders";

#[derive(Default)]
struct PreferencesTable {
    /// The version of the text and the revision of the settings that `file` was read from.
    read_from: Seen<(i32, Revision)>,
    file: Option<Map<String, Value>>,
    query: String,
}

/// A row of the table.
#[derive(Clone)]
enum Line {
    Heading(&'static str),
    Setting(&'static Setting),
    /// The key of a list of [`TRUST`] and a path in the list.
    Grant(&'static str, String),
}

/// Reads the object that `text` writes.
///
/// A file with a value of the wrong type does not read.
fn read(text: &str) -> Option<Map<String, Value>> {
    let file = object(text)?;
    serde_json::from_value::<Main>(Value::Object(file.clone())).ok()?;
    Some(file)
}

/// The value that the file sets, or else the default.
fn current(file: &Map<String, Value>, setting: &Setting) -> Value {
    setting.value_in(file).cloned().unwrap_or_else(|| setting.default())
}

fn changed(file: &Map<String, Value>, setting: &Setting) -> bool {
    setting.value_in(file).is_some_and(|value| *value != setting.default())
}

/// Sets the key of `setting` to `value`, or removes the key where `value` is none or the default.
///
/// A section that the removal leaves empty goes too.
fn write(file: &mut Map<String, Value>, setting: &Setting, value: Option<Value>) {
    let section = setting.section.key();
    match value.filter(|value| *value != setting.default()) {
        Some(value) => {
            let keys = file.entry(section).or_insert_with(|| Map::new().into());
            if let Some(keys) = keys.as_object_mut() {
                keys.insert(setting.key.into(), value);
            }
        }
        None => {
            let Some(keys) = file.get_mut(section).and_then(Value::as_object_mut) else { return };
            if keys.remove(setting.key).is_some() && keys.is_empty() {
                file.remove(section);
            }
        }
    }
}

/// Lists the paths of the list `list` of [`TRUST`].
fn grants(file: &Map<String, Value>, list: &str) -> Vec<String> {
    let paths = file.get(TRUST).and_then(|trust| trust.get(list)).and_then(Value::as_array);
    paths.into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
}

/// Removes `path` from the list `list` of [`TRUST`].
///
/// A list or a section that the removal leaves empty goes too.
fn forget(file: &mut Map<String, Value>, list: &str, path: &str) {
    let Some(trust) = file.get_mut(TRUST).and_then(Value::as_object_mut) else { return };
    if let Some(paths) = trust.get_mut(list).and_then(Value::as_array_mut) {
        paths.retain(|known| known != path);
        if paths.is_empty() {
            trust.remove(list);
        }
    }
    if trust.is_empty() {
        file.remove(TRUST);
    }
}

/// Names `value` as the control of `setting` shows it.
fn label(setting: &Setting, value: &Value) -> String {
    match (setting.kind, value) {
        (Type::Switch, Value::Bool(on)) => if *on { "On" } else { "Off" }.into(),
        (Type::Path, Value::Null) => LOGIN_SHELL.into(),
        (Type::Folders, value) => folder_count(value),
        (Type::Theme, Value::String(name)) => theme_label(name),
        (Type::Choice(_), value) => {
            let mut choices = setting.kind.choices().into_iter();
            choices
                .find(|(_, choice)| choice == value)
                .map_or_else(|| value.to_string(), |(label, _)| label)
        }
        (_, Value::String(text)) => text.clone(),
        (_, value) => value.to_string(),
    }
}

/// Draws the control that edits the value of `setting`, and returns a new value once one is picked or typed.
///
/// - The value is none where a field is emptied, so that the key goes.
/// - A list is given back as it is, for the code to edit, and one that is not set as [`search_path::BUILTIN`].
fn control(ui: &mut Ui, setting: &Setting, value: &Value, is_set: bool) -> Option<Option<Value>> {
    match setting.kind {
        Type::Switch => {
            let mut on = value.as_bool().unwrap_or_default();
            ui::button::toggle(ui, &mut on).changed().then(|| Some(on.into()))
        }
        Type::Choice(_) | Type::Theme => {
            let choices = setting.kind.choices();
            let labels: Vec<String> = match setting.kind {
                Type::Theme => choices.iter().map(|(name, _)| theme_label(name)).collect(),
                _ => choices.iter().map(|(label, _)| label.clone()).collect(),
            };
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            let at = choices.iter().position(|(_, choice)| choice == value);
            let mut selected = at.unwrap_or(choices.len());
            let other = label(setting, value);
            let picked = ui::button::choice(ui, &setting.path(), (&labels, &other), &mut selected);
            let picked = picked.changed() && Some(selected) != at;
            picked.then(|| choices.into_iter().nth(selected).map(|(_, choice)| choice))
        }
        Type::Folders => {
            let folders = table::value(ui, &label(setting, value), is_set, false);
            let clicked = folders.clicked();
            ui::note(folders, "Edit as code");
            let value = if is_set { value.clone() } else { vec![search_path::BUILTIN].into() };
            clicked.then_some(Some(value))
        }
        Type::Count => {
            let typed = table::typed(ui, &value.to_string(), is_set)?;
            Some(Some(typed.trim().parse::<u64>().ok()?.into()))
        }
        Type::Path => {
            let text = value.as_str().unwrap_or_default();
            let typed = table::typed_with_hint(ui, text, is_set, LOGIN_SHELL)?;
            let typed = typed.trim();
            Some((!typed.is_empty()).then(|| typed.into()))
        }
    }
}

impl PreferencesTable {
    /// Lists the rows that match the filter. Each section comes under its heading, and the grants of
    /// [`TRUST`] come last.
    fn lines(&self, file: &Map<String, Value>) -> Vec<Line> {
        let query = self.query.trim().to_lowercase();
        let matches = |setting: &&Setting| {
            ui::matches(&query, &format!("{} {}", setting.name, setting.path()))
        };
        let mut lines = Vec::new();
        for section in Section::ALL {
            let settings: Vec<&Setting> = section.settings().filter(matches).collect();
            if !settings.is_empty() {
                lines.push(Line::Heading(section.name()));
                lines.extend(settings.into_iter().map(Line::Setting));
            }
        }
        let mut trust = Vec::new();
        for (list, name) in GRANTS {
            let matched = grants(file, list).into_iter().filter(|path| {
                ui::matches(&query, &format!("Trusted {name} {TRUST}.{list} {path}"))
            });
            trust.extend(matched.map(|path| Line::Grant(list, path)));
        }
        if !trust.is_empty() {
            lines.push(Line::Heading("Trust"));
            lines.extend(trust);
        }
        lines
    }
}

/// A change that a row of the table makes.
enum Change {
    Setting(&'static Setting, Option<Value>),
    Forget(&'static str, String),
}

impl PreviewState for PreferencesTable {
    fn show(&mut self, ui: &mut Ui, mut ctx: PreviewCtx) -> Vec<Effect> {
        // The revision changes when a theme is added, which the picker of themes lists.
        if self.read_from.changed((ctx.doc.version(), ctx.shared.settings.revision())) {
            self.file = read(&ctx.doc.text().to_string());
        }
        if self.file.is_none() {
            unreadable(ui);
            return Vec::new();
        }
        table::filter(ui, &mut self.query, "Filter settings");
        let Some(file) = &self.file else { return Vec::new() };
        let lines = self.lines(file);
        let table = Editable { heads: HEADS, rows: lines.len(), ..Editable::default() };
        let mut change = None;
        table::editable(ui, &table, |ui, row| {
            let setting = match &lines[row.index] {
                Line::Heading(name) => return row.heading(ui, name),
                Line::Setting(setting) => *setting,
                Line::Grant(list, path) => {
                    if grant_row(ui, row, list, path) {
                        change = Some(Change::Forget(list, path.clone()));
                    }
                    return;
                }
            };
            let (value, is_set, changed) =
                (current(file, setting), setting.value_in(file).is_some(), changed(file, setting));
            row.text(ui, 0, setting.name, false);
            row.cell(ui, 1, |ui| ui::hint(ui, &setting.path()));
            if let Some(value) = row.cell(ui, 2, |ui| control(ui, setting, &value, is_set)) {
                change = Some(Change::Setting(setting, value));
            }
            if changed {
                let default = label(setting, &setting.default());
                let reset = row.cell(ui, 3, |ui| table::muted_link(ui, &default, None));
                if reset.clicked() {
                    change = Some(Change::Setting(setting, None));
                }
            }
        });
        match change {
            Some(Change::Setting(setting, value)) => {
                let edits_code = setting.kind == Type::Folders && value.is_some();
                edit(&mut ctx, |file| write(file, setting, value));
                if edits_code {
                    return vec![Effect::Command(Command::ShowCode)];
                }
            }
            Some(Change::Forget(list, path)) => {
                edit(&mut ctx, |file| forget(file, list, &path));
            }
            None => {}
        }
        Vec::new()
    }

    fn stale(self: Box<Self>, _: &Doc, _: &egui::Context) -> Option<Box<dyn PreviewState>> {
        Some(self)
    }

    fn saves(&self) -> bool {
        true
    }
}

impl View for PreferencesTable {}

/// Draws the row of the trusted `path` of the list `list`, and returns whether a click forgets the path.
fn grant_row(ui: &mut Ui, row: &table::Row, list: &str, path: &str) -> bool {
    let name = paths::name(path.trim_end_matches('/'));
    let name = if list == FOLDERS { format!("{name}/") } else { name.to_string() };
    let about = format!("{path} may fetch images and scripts from the web.");
    row.text_with_note(ui, 0, &name, &about);
    row.cell(ui, 1, |ui| ui::hint(ui, &format!("{TRUST}.{list}")));
    row.text(ui, 2, path, true);
    row.cell(ui, 3, |ui| table::link(ui, "Forget")).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::preferences::keys::{SETTINGS, find};

    fn after(text: &str, key: (Section, &str), value: Option<Value>) -> String {
        let mut file = read(text).unwrap();
        write(&mut file, find(key.0, key.1).unwrap(), value);
        Value::Object(file).to_string()
    }

    #[test]
    fn a_value_goes_under_its_section_and_the_default_removes_the_key_and_an_empty_section() {
        let scrollback = (Section::Terminal, "scrollback");
        let set = after("{}", scrollback, Some(500.into()));
        assert_eq!(set, r#"{"terminal":{"scrollback":500}}"#);
        assert_eq!(after(&set, scrollback, Some(10_000.into())), "{}");
        let shared = r#"{"terminal": {"scrollback": 500, "shell": "/bin/zsh"}}"#;
        assert_eq!(after(shared, scrollback, None), r#"{"terminal":{"shell":"/bin/zsh"}}"#);
        let meta = after("{}", (Section::Terminal, "option_as_meta"), Some("left".into()));
        assert_eq!(meta, r#"{"terminal":{"option_as_meta":"left"}}"#);
    }

    #[test]
    fn a_row_is_changed_only_where_the_file_sets_a_value_other_than_the_default() {
        let file = read(r#"{"view": {"whitespace": false, "typehints": false}}"#).unwrap();
        let changed_keys: Vec<&str> =
            SETTINGS.iter().filter(|s| changed(&file, s)).map(|s| s.key).collect();
        assert_eq!(changed_keys, ["typehints"]);
        let shell = find(Section::Terminal, "shell").unwrap();
        assert_eq!(label(shell, &current(&file, shell)), LOGIN_SHELL);
        assert!(read(r#"{"view": {"whitespace": "yes"}}"#).is_none());
    }

    #[test]
    fn forgetting_the_last_grant_removes_its_list_and_section() {
        let mut file = read(r#"{"trust": {"files": ["/w/a.md"], "folders": ["/w"]}}"#).unwrap();
        assert_eq!(grants(&file, FOLDERS), ["/w"]);
        forget(&mut file, "files", "/w/a.md");
        assert_eq!(Value::Object(file.clone()).to_string(), r#"{"trust":{"folders":["/w"]}}"#);
        forget(&mut file, FOLDERS, "/w");
        assert!(file.is_empty(), "{file:?}");
    }

    #[test]
    fn an_edit_in_the_table_keeps_the_comments_of_the_file() {
        let text = "{\n  // mine\n  \"view\": {\"theme\": \"dark\"}\n}\n";
        let old = read(text).unwrap();
        let mut new = old.clone();
        write(&mut new, find(Section::View, "whitespace").unwrap(), Some(true.into()));
        let edited = crate::system::jsonc::patch(text, &old.into(), &new.into());
        assert!(edited.contains("// mine") && edited.contains("\"whitespace\": true"), "{edited}");
    }
}

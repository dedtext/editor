//! The shortcuts as a table of every command, in which a press of a key gives the key to a command.

use std::collections::BTreeMap;

use egui::{Context, Key, KeyboardShortcut, Modifiers, Ui};
use serde_json::{Map, Value};
use ui::code::Severity;
use ui::menu::Action;
use ui::shortcut;
use ui::table::{self, Editable, Row};

use super::{changed_first, edit, object, unreadable};
use crate::document::Doc;
use crate::filetype::Spec;
use crate::system::preferences::Keys;
use crate::views::{Preview, PreviewCtx, PreviewState, View};
use crate::window::{Area, Command, Effect, Refusal, resolve_keys};

pub(crate) static PREVIEW: Preview = Preview {
    opens: |_| true,
    build: Some(|_, _| Box::new(ShortcutsTable::default())),
    ..crate::views::table::CSV
};

const HEADS: &[(&str, f32)] =
    &[("Command", 0.32), ("Key", 0.39), ("Builtin", 0.13), ("Where", 0.16)];

#[derive(Default)]
struct ShortcutsTable {
    /// The version of the text that `keymap` was read from.
    version: Option<i32>,
    keymap: Option<Keymap>,
    /// The order of the rows and the number of changed ones at the top.
    ///
    /// Both are fixed when the table opens, so that a row does not move as it is edited.
    order: Option<(Vec<usize>, usize)>,
    query: String,
    field: Option<KeyField>,
    /// The index of the key that the menu acts on.
    menu_slot: usize,
}

/// The key of a command that waits for a press.
#[derive(Clone, Copy)]
struct KeyField {
    command: Command,
    /// The index of the key to replace, or the number of keys to add one.
    slot: usize,
    /// The last chord pressed.
    refused: Option<(KeyboardShortcut, Conflict)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Conflict {
    Refused(Refusal),
    Used(Command),
}

impl Conflict {
    fn message(self) -> String {
        match self {
            Conflict::Refused(Refusal::Unmodified) => "Missing modifier".into(),
            Conflict::Refused(Refusal::Reserved(name)) => format!("Reserved for `{name}`"),
            Conflict::Used(command) => format!("Used by `{}`", command.spec().name),
        }
    }

    /// A swap can free a used key, and nothing can free the others.
    fn severity(self) -> Severity {
        if matches!(self, Conflict::Used(_)) { Severity::Warning } else { Severity::Error }
    }
}

/// The new keys of commands.
type KeyChanges = Vec<(Command, Option<Vec<KeyboardShortcut>>)>;

struct Keymap {
    file: BTreeMap<String, Keys>,
    /// The keys in the order of [`Command::ALL`].
    keys: Vec<Spec<[KeyboardShortcut]>>,
}

impl Keymap {
    fn read(text: &str) -> Option<Keymap> {
        let file = serde_json::from_value(Value::Object(object(text)?)).ok()?;
        Some(Keymap { keys: resolve_keys(&file), file })
    }

    fn keys(&self, command: Command) -> &[KeyboardShortcut] {
        &self.keys[command as usize]
    }

    fn changed(&self, command: Command) -> bool {
        *self.keys(command) != *command.spec().keys
    }

    /// Lists the other commands of the area of `command` that have `key`.
    fn rivals(&self, command: Command, key: KeyboardShortcut) -> impl Iterator<Item = Command> {
        let rivals = Command::ALL.iter().copied();
        rivals.filter(move |&other| {
            other != command && other.area() == command.area() && self.keys(other).contains(&key)
        })
    }

    fn conflict(&self, command: Command, key: KeyboardShortcut) -> Option<Conflict> {
        let used = || self.rivals(command, key).next().map(Conflict::Used);
        command.refusal(&key).map(Conflict::Refused).or_else(used)
    }

    /// Puts `key` at `slot` of `command`, and moves the key that was there to the command that had `key`.
    fn put(&self, command: Command, slot: usize, key: KeyboardShortcut) -> KeyChanges {
        let mut keys = self.keys(command).to_vec();
        let old = keys.get(slot).copied();
        keys.retain(|other| *other != key);
        keys.insert(slot.min(keys.len()), key);
        keys.retain(|other| Some(*other) != old || old == Some(key));
        let mut changes = vec![(command, Some(keys))];
        for rival in self.rivals(command, key) {
            // A rival's builtin key gives way by itself to a key that the file sets.
            if old.is_some() || self.file.contains_key(&rival.id()) {
                changes.push((rival, Some(self.without(rival, key, old))));
            }
        }
        changes
    }

    fn removed(&self, command: Command, slot: usize) -> KeyChanges {
        let mut keys = self.keys(command).to_vec();
        if slot < keys.len() {
            keys.remove(slot);
        }
        vec![(command, Some(keys))]
    }

    /// Lists the keys of `command` with `key` replaced by `new`, or removed.
    fn without(
        &self,
        command: Command,
        key: KeyboardShortcut,
        new: Option<KeyboardShortcut>,
    ) -> Vec<KeyboardShortcut> {
        let keys = self.keys(command).iter();
        keys.filter_map(|other| if *other == key { new } else { Some(*other) }).collect()
    }

    /// Restores the builtin keys of `command`, and removes them from the commands that took them.
    fn reset(&self, command: Command) -> KeyChanges {
        let mut changes = vec![(command, None)];
        for &key in command.spec().keys {
            let rivals = self.rivals(command, key);
            changes.extend(rivals.map(|rival| (rival, Some(self.without(rival, key, None)))));
        }
        changes
    }
}

/// Writes `changes` to the file, without the commands whose keys are the builtin ones.
fn write(file: &mut Map<String, Value>, changes: KeyChanges) {
    for (command, keys) in changes {
        let keys = keys.filter(|keys| **keys != *command.spec().keys);
        let Some(keys) = keys else {
            file.remove(&command.id());
            continue;
        };
        let mut texts: Vec<Value> = keys.iter().map(|key| shortcut::text(key).into()).collect();
        let value = if texts.len() == 1 { texts.remove(0) } else { Value::Array(texts) };
        file.insert(command.id(), value);
    }
}

fn labels(keys: &[KeyboardShortcut]) -> String {
    match keys {
        [] => "None".into(),
        keys => keys.iter().map(shortcut::label).collect::<Vec<_>>().join("  "),
    }
}

fn area_label(area: Area) -> &'static str {
    match area {
        Area::Window => "",
        Area::Image => "Images",
        Area::Tree => "File tree",
    }
}

#[derive(Clone, Copy)]
enum ShortcutAction {
    Change,
    Add,
    Remove,
    Reset,
}

impl ShortcutsTable {
    fn listen(&mut self, ctx: &Context, command: Command, slot: usize) {
        // The keys of this frame were pressed before the field was there.
        shortcut::hear(ctx);
        self.field = Some(KeyField { command, slot, refused: None });
        ctx.request_repaint();
    }

    /// Applies the chords pressed to the key that waits for one.
    fn hear(&mut self, ctx: &Context) -> Option<KeyChanges> {
        let field = self.field.as_mut()?;
        for key in shortcut::hear(ctx) {
            let keymap = self.keymap.as_ref()?;
            let KeyField { command, slot, .. } = *field;
            let changes = match key {
                KeyboardShortcut { modifiers: Modifiers::NONE, logical_key: Key::Escape } => None,
                KeyboardShortcut { modifiers: Modifiers::NONE, logical_key: Key::Backspace } => {
                    Some(keymap.removed(command, slot))
                }
                KeyboardShortcut { modifiers: Modifiers::NONE, logical_key: Key::Enter } => {
                    match field.refused {
                        Some((key, Conflict::Used(_))) => Some(keymap.put(command, slot, key)),
                        _ => continue,
                    }
                }
                key => match keymap.conflict(command, key) {
                    None => Some(keymap.put(command, slot, key)),
                    conflict => {
                        field.refused = conflict.map(|conflict| (key, conflict));
                        continue;
                    }
                },
            };
            self.field = None;
            return changes;
        }
        None
    }

    /// Draws the keys of `command`, and returns the changes that a click on Swap makes.
    fn keys(&mut self, ui: &mut Ui, command: Command) -> Option<KeyChanges> {
        let keymap = self.keymap.as_ref()?;
        let (is_changed, keys) = (keymap.changed(command), keymap.keys(command));
        let field = self.field.filter(|field| field.command == command);
        let (mut clicked_slot, mut changes, mut hovered) = (None, None, false);
        // A command without a key says so, and a click there gives it one.
        let slots = keys.len().max(1).max(field.map_or(0, |field| field.slot + 1));
        for slot in 0..slots {
            let Some(KeyField { refused, .. }) = field.filter(|field| field.slot == slot) else {
                let text = keys.get(slot).map_or("None".into(), shortcut::label);
                let value = table::value(ui, &text, is_changed, false);
                if value.clicked() {
                    clicked_slot = Some(slot);
                }
                if value.secondary_clicked() {
                    self.menu_slot = slot;
                }
                continue;
            };
            let text = refused.map_or("Press a key".into(), |(key, _)| shortcut::label(&key));
            hovered |= table::value(ui, &text, refused.is_some(), true).hovered();
            let Some((key, conflict)) = refused else { continue };
            table::problem(ui, &conflict.message(), conflict.severity());
            if matches!(conflict, Conflict::Used(_)) && slot < keys.len() {
                let swap = table::answer(ui, "Swap ↩");
                hovered |= swap.hovered();
                if swap.clicked() {
                    changes = Some(keymap.put(command, slot, key));
                }
            }
        }
        // A click anywhere else keeps the key as it was.
        if changes.is_some() || field.is_some() && !hovered && ui.input(|i| i.pointer.any_click()) {
            self.field = None;
        }
        if let Some(slot) = clicked_slot {
            self.listen(ui.ctx(), command, slot);
        }
        changes
    }

    /// Opens the menu of `row` on a right click, and returns the changes that its action makes.
    fn menu(&mut self, ui: &Ui, row: &Row, command: Command) -> Option<KeyChanges> {
        let keymap = self.keymap.as_ref()?;
        let has_key = !keymap.keys(command).is_empty();
        let reset = format!("Reset to {}", labels(command.spec().keys));
        let mut edits = vec![Action::new(ShortcutAction::Change, "Change Key")];
        if has_key {
            edits.push(Action::new(ShortcutAction::Add, "Add Another Key"));
            edits.push(Action::new(ShortcutAction::Remove, "Remove Key"));
        }
        let resets = match keymap.changed(command) {
            true => vec![Action::new(ShortcutAction::Reset, reset.as_str())],
            false => Vec::new(),
        };
        let id = ui.scope_id().with(("row menu", command as usize));
        let count = keymap.keys(command).len();
        match ui::menu::context_in(ui, row.rect, id, &[&edits, &resets])? {
            ShortcutAction::Change => self.listen(ui.ctx(), command, self.menu_slot),
            ShortcutAction::Add => self.listen(ui.ctx(), command, count),
            ShortcutAction::Remove => return Some(keymap.removed(command, self.menu_slot)),
            ShortcutAction::Reset => return Some(keymap.reset(command)),
        }
        None
    }
}

impl PreviewState for ShortcutsTable {
    fn show(&mut self, ui: &mut Ui, mut ctx: PreviewCtx) -> Vec<Effect> {
        if self.version != Some(ctx.doc.version()) {
            self.keymap = Keymap::read(&ctx.doc.text().to_string());
            self.version = Some(ctx.doc.version());
        }
        let Some(keymap) = &self.keymap else {
            self.field = None;
            unreadable(ui);
            return Vec::new();
        };
        let changed = |row: usize| keymap.changed(Command::ALL[row]);
        let order = self.order.get_or_insert_with(|| changed_first(Command::ALL.len(), changed));
        let query = self.query.trim().to_lowercase();
        let matches = |&row: &usize| {
            let command = Command::ALL[row];
            let keys = keymap.keys(command);
            let texts: Vec<String> = keys.iter().map(shortcut::text).collect();
            let (name, area) = (command.spec().name, area_label(command.area()));
            ui::matches(&query, &format!("{name} {area} {} {}", labels(keys), texts.join(" ")))
        };
        let rows: Vec<Command> =
            order.0.iter().copied().filter(matches).map(|row| Command::ALL[row]).collect();
        let lead = if query.is_empty() { order.1 } else { 0 };
        let mut changes = self.hear(ui.ctx());
        // The menu acts on the first key unless the click is on another one.
        if ui.input(|i| i.pointer.secondary_pressed()) {
            self.menu_slot = 0;
        }
        table::filter(ui, &mut self.query, "Filter commands and keys");
        let table = Editable { heads: HEADS, rows: rows.len(), lead, ..Editable::default() };
        table::editable(ui, &table, |ui, row| {
            let command = rows[row.index];
            row.text(ui, 0, command.spec().name, false);
            let field = self.field.filter(|field| field.command == command);
            if field.is_some_and(|field| field.refused.is_some()) {
                // The problem and Swap need the width of the columns after them.
                let swapped = row.span(ui, 1..=3, |ui| self.keys(ui, command));
                changes = changes.take().or(swapped);
                return;
            }
            let swapped = row.cell(ui, 1, |ui| self.keys(ui, command));
            let reset = self.keymap.as_ref().filter(|keymap| keymap.changed(command));
            let reset = reset.and_then(|keymap| {
                let builtin = labels(command.spec().keys);
                let reset = row.cell(ui, 2, |ui| table::muted_link(ui, &builtin, None));
                reset.clicked().then(|| keymap.reset(command))
            });
            row.text(ui, 3, area_label(command.area()), true);
            let picked = self.menu(ui, row, command);
            changes = changes.take().or(swapped).or(reset).or(picked);
        });
        if let Some(changes) = changes {
            edit(&mut ctx, |file| write(file, changes));
        }
        Vec::new()
    }

    fn stale(self: Box<Self>, _: &Doc, _: &egui::Context) -> Option<Box<dyn PreviewState>> {
        Some(self)
    }

    fn saves(&self) -> bool {
        true
    }

    fn has_menu(&self) -> bool {
        true
    }
}

impl View for ShortcutsTable {}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str) -> KeyboardShortcut {
        shortcut::parse(text).unwrap()
    }

    /// Applies what `change` makes of the keys of `file`, and returns the file after it.
    fn after(file: &str, change: impl Fn(&Keymap) -> KeyChanges) -> String {
        let mut object = object(file).unwrap();
        write(&mut object, change(&Keymap::read(file).unwrap()));
        Value::Object(object).to_string()
    }

    #[test]
    fn a_key_in_use_is_swapped_for_the_old_one_or_else_taken_by_one_line() {
        let goes_to_file = key("cmd+p");
        let swapped = after("{}", |k| k.put(Command::SplitRight, 0, goes_to_file));
        assert_eq!(swapped, r#"{"go-to-file":"cmd+\\","split-right":"cmd+p"}"#);
        let back = |k: &Keymap| k.put(Command::SplitRight, 0, key("cmd+\\"));
        assert_eq!(after(&swapped, back), "{}");
        let taken = after("{}", |k| k.put(Command::ChangeTheme, 0, goes_to_file));
        assert_eq!(taken, r#"{"change-theme":"cmd+p"}"#);
        let keymap = Keymap::read(&taken).unwrap();
        assert!(keymap.keys(Command::GoToFile).is_empty() && keymap.changed(Command::GoToFile));
        for command in [Command::GoToFile, Command::ChangeTheme] {
            assert_eq!(after(&taken, |k| k.reset(command)), "{}", "{command:?}");
        }
    }

    #[test]
    fn a_command_has_several_keys_or_none() {
        let two = after("{}", |k| k.put(Command::GoToFile, 1, key("cmd+alt+p")));
        assert_eq!(two, r#"{"go-to-file":["cmd+p","cmd+alt+p"]}"#);
        assert_eq!(after(&two, |k| k.removed(Command::GoToFile, 1)), "{}");
        assert_eq!(after("{}", |k| k.removed(Command::GoToFile, 0)), r#"{"go-to-file":[]}"#);
    }

    #[test]
    fn a_key_is_refused_where_it_types_is_reserved_or_runs_another_command_of_the_same_place() {
        let keymap = Keymap::read("").unwrap();
        let conflict = |text| keymap.conflict(Command::SplitRight, key(text));
        assert_eq!(conflict("d"), Some(Conflict::Refused(Refusal::Unmodified)));
        assert_eq!(conflict("cmd+f"), Some(Conflict::Refused(Refusal::Reserved("Find"))));
        assert_eq!(conflict("cmd+p"), Some(Conflict::Used(Command::GoToFile)));
        assert_eq!(conflict("cmd+alt+p"), None);
        let severities = ["d", "cmd+f", "cmd+p"].map(|text| conflict(text).unwrap().severity());
        assert_eq!(severities, [Severity::Error, Severity::Error, Severity::Warning]);
        let keymap = Keymap::read(r#"{"split-right": ["d", "cmd+f", "cmd+alt+p"]}"#).unwrap();
        assert_eq!(keymap.keys(Command::SplitRight), [key("cmd+alt+p")], "invalid keys do not run");
        assert_eq!(keymap.conflict(Command::Delete, key("cmd+p")), None, "the tree has its own");
    }
}

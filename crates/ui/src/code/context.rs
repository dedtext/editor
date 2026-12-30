//! The right-click menu of a text.

use std::ops::Range;

use egui::{Response, Ui};
use ropey::Rope;

use super::{CodeEditor, LineKey};
use crate::menu::{Action, item_actions};

/// A choice of the menu.
#[derive(Clone, Copy)]
pub(super) enum Pick {
    /// The action of the line's gutter key, such as Run Test.
    Key,
    /// The line's other action, such as Clear Output.
    Alternate,
    /// The caller's action at this index of [`CodeEditor::actions`].
    Action(usize),
    /// The key's own action at this place among its [`LineKey::actions`].
    KeyAction(usize),
    /// The caller's action at this place of [`CodeEditor::last_actions`].
    Last(usize),
    Define,
    Rename,
    Cut,
    Copy,
    Paste,
}

/// The place in the text that the menu acts on.
pub(super) struct Spot {
    /// The char under the right click, or none where the click was on a line's key.
    pub(super) at: Option<usize>,
    pub(super) line: Option<usize>,
    /// The chars at the click that have a definition and the index of their name.
    pub(super) name: Option<(Range<usize>, Option<usize>)>,
}

impl Spot {
    /// Remembers where a click opens the menu, and finds the place of the last such click.
    ///
    /// A click on a key opens the menu of the key's line, which does not offer a name.
    fn clicked(
        ui: &Ui,
        response: &Response,
        text: &Rope,
        editor: &CodeEditor,
        hovered: Option<usize>,
        (keys, menu_key): (&[(usize, Response)], Option<usize>),
    ) -> Spot {
        let slot = response.id.with("menu at");
        if let Some(line) = menu_key {
            ui.data_mut(|d| d.insert_temp(slot, (None::<usize>, Some(line))));
        }
        if response.secondary_clicked() {
            ui.data_mut(|d| d.insert_temp(slot, (hovered, None::<usize>)));
        }
        if let Some((line, _)) = keys.iter().find(|(_, key)| key.secondary_clicked()) {
            ui.data_mut(|d| d.insert_temp(slot, (None::<usize>, Some(*line))));
        }
        let (at, keyed_line) =
            ui.data(|d| d.get_temp::<(Option<usize>, Option<usize>)>(slot)).unwrap_or_default();
        // The text may have become shorter since the click.
        let at = at.map(|at| at.min(text.len_chars()));
        let line = keyed_line.or(at.map(|at| text.char_to_line(at)));
        Spot { at, line, name: at.and_then(|at| editor.definition_at(text, at, false)) }
    }

    /// Lists the actions on the name at the place.
    fn name_actions(&self, editor: &CodeEditor) -> Vec<Action<'static, Pick>> {
        let Some((_, k)) = &self.name else { return Vec::new() };
        let name = k.map(|k| &editor.names[k]);
        let (defines, foreign) = name.map_or((false, false), |n| (n.defines, n.foreign));
        if name.is_some_and(|n| n.link) {
            return vec![Action::new(Pick::Define, "Open Link")];
        }
        let define = Action::new(Pick::Define, "Go to Definition").muted(editor.waiting);
        let rename = Action::new(Pick::Rename, "Rename Symbol…").muted(editor.waiting);
        let define = (!defines).then_some(define);
        let rename = (editor.renames && !foreign).then_some(rename);
        let mut actions: Vec<_> = define.into_iter().chain(rename).collect();
        // One row of dots says that the server is at work.
        if let Some(first) = actions.first_mut() {
            *first = first.waiting(editor.waiting);
        }
        actions
    }

    /// Lists the groups of actions of the key on the line.
    fn key_actions<'a>(&self, editor: &'a CodeEditor) -> Vec<Vec<Action<'a, Pick>>> {
        let on_line = |key: &&LineKey| Some(key.line) == self.line;
        let Some(key) = editor.keys.iter().find(on_line) else { return Vec::new() };
        if !key.actions.is_empty() {
            return item_actions(&key.actions, (0..).map(Pick::KeyAction));
        }
        let alternate = key.alternate.as_ref().map(|label| Action::new(Pick::Alternate, label));
        vec![[Action::new(Pick::Key, &key.label)].into_iter().chain(alternate).collect()]
    }
}

/// Lists the actions on the selection.
fn edit_actions(typed: bool, empty: bool) -> Vec<Action<'static, Pick>> {
    let copy = Action::edit(Pick::Copy, crate::icon::COPY, "Copy").muted(empty);
    match typed {
        true => vec![
            Action::new(Pick::Cut, "Cut").muted(empty),
            copy,
            Action::edit(Pick::Paste, crate::icon::CLIPBOARD, "Paste"),
        ],
        false => vec![copy],
    }
}

/// Shows the menu of the text that `response` is of, and returns the choice picked and the place it acts on.
///
/// `hovered` is the char under the pointer. `keys` are the gutter keys on screen by line, and `menu_key` is the line of
/// the one whose menu a click opens. The selection may be `empty`.
pub(super) fn show(
    ui: &Ui,
    response: &Response,
    text: &Rope,
    editor: &CodeEditor,
    hovered: Option<usize>,
    (keys, menu_key): (&[(usize, Response)], Option<usize>),
    empty: bool,
) -> Option<(Pick, Spot)> {
    let spot = Spot::clicked(ui, response, text, editor, hovered, (keys, menu_key));
    let opener = keys.iter().fold(response.clone(), |opener, (_, key)| opener.union(key.clone()));
    // The menu opens in the frame after the click, which would otherwise close it as a click outside it.
    let opening = response.id.with("key menu opening");
    let opens = ui.data_mut(|d| d.remove_temp::<bool>(opening)).is_some();
    if menu_key.is_some() {
        ui.data_mut(|d| d.insert_temp(opening, true));
        ui.ctx().request_repaint();
    }
    let key_actions = spot.key_actions(editor);
    let actions = item_actions(&editor.actions, (0..).map(Pick::Action));
    let text_actions = [spot.name_actions(editor), edit_actions(!editor.fixed, empty)];
    let last = item_actions(&editor.last_actions, (0..).map(Pick::Last));
    let groups: Vec<_> =
        [&key_actions[..], &actions, &text_actions, &last].into_iter().flatten().collect();
    let pick = crate::menu::context_opening(&opener, opens, &groups)?;
    Some((pick, spot))
}

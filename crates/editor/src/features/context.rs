//! The context that a file's tools run in.
//!
//! - The item names the context in use, or that a picked one is gone, or that there is none.
//! - Its card lists the candidates, says where the one in use came from, and names what runs from that one.
//! - A pick is kept for the kind of the file in the folder of the project, and Reset forgets the pick.

use std::path::{Path, PathBuf};

use ui::status::CardRow;
use ui::status::context::{Look, Pick};

use crate::filetype::Formatting;
use crate::filetype::context::{Uses, name_in};
use crate::window::{Purpose, Window};
use crate::workspace::folders;

/// The item and card of the context of one file.
pub(crate) struct ItemCard {
    item: String,
    look: Look,
    /// Each row's name and detail, and whether the row is in use and whether its context is gone.
    rows: Vec<(String, String, bool, bool)>,
    choices: Vec<Choice>,
    notes: Vec<String>,
    reset: bool,
    /// The words of the palette's empty query, such as `Select a Python environment`.
    pub(crate) placeholder: String,
}

impl ItemCard {
    /// Lists the palette's options with their names, details and use.
    ///
    /// The options are the card's rows and its Reset, without the row of a gone context, which picks nothing.
    pub(crate) fn options(&self) -> Vec<(Pick, &str, &str, bool)> {
        let rows = self.rows.iter().enumerate().filter(|(_, (.., gone))| !gone);
        let rows = rows.map(|(at, (name, detail, on, _))| {
            (Pick::Row(at), name.as_str(), detail.as_str(), *on)
        });
        rows.chain(self.reset.then_some((Pick::Reset, "Reset", "", false))).collect()
    }
}

/// The choice that a row of the card makes.
#[derive(Clone)]
enum Choice {
    Context(PathBuf),
    /// The platform's open panel, for a context that the search did not find.
    Other,
    /// The picked context that is gone.
    Gone,
}

/// Composes the item and card of the context of the file `path`.
///
/// It is none where the kind of the file has no context, or hides the item where nothing is found.
pub(crate) fn item_card(window: &Window, path: &str) -> Option<ItemCard> {
    let scope = window.scope(path);
    let (kind, folder) = (scope.kind?, scope.folder.clone()?);
    let resolved = window.context(path)?;
    let contexts = resolved.contexts;
    if resolved.context.own_search && contexts.candidates.is_empty() && resolved.gone.is_none() {
        return None;
    }
    let current = resolved.current.and_then(|at| contexts.candidates.get(at));
    let (mut rows, mut choices) = (Vec::new(), Vec::new());
    for (at, candidate) in contexts.candidates.iter().enumerate() {
        let on = resolved.current == Some(at);
        rows.push((candidate.name.clone(), candidate.detail.clone(), on, false));
        choices.push(Choice::Context(candidate.path.clone()));
    }
    let gone = resolved.gone.as_deref().map(|gone| name_in(&folder, gone));
    if let Some(gone) = &gone {
        let at = rows.partition_point(|(name, ..)| name < gone);
        rows.insert(at, (gone.clone(), "missing".into(), false, true));
        choices.insert(at, Choice::Gone);
    }
    if let Some(other) = &resolved.context.other {
        rows.push((other.label.into(), String::new(), false, false));
        choices.push(Choice::Other);
    }
    let (item, look) = match (&gone, current) {
        (Some(gone), _) => (gone.clone(), Look::Gone),
        (None, Some(current)) => (current.item.clone(), Look::Healthy),
        (None, None) => (resolved.context.none?.to_string(), Look::None),
    };
    let first = match current {
        Some(current) if resolved.chosen && gone.is_none() => format!("Using `{}`", current.name),
        Some(current) => match &contexts.by {
            Some(by) => format!("Using `{}` (from `{by}`)", current.name),
            None => format!("Using `{}` (auto)", current.name),
        },
        None => {
            let none = resolved.context.none.unwrap_or_default();
            format!("{none} in `{}/`", folders::name(&folder))
        }
    };
    let settings = &window.shared.settings;
    let server = settings.server(&scope).map(|server| server.name);
    let formatter = settings.formatter(&scope);
    let formatter = formatter.as_ref().and_then(|f| match &f.formatting {
        Formatting::Command(argv) => argv.first().map(str::to_string),
        _ => None,
    });
    let dir = Path::new(path).parent().unwrap_or(&folder);
    let module = name_in(&folder, dir);
    let second = current.filter(|current| !current.installed).and_then(|current| {
        let context = &current.name;
        let uses = Uses { module: &module, context, server, formatter: formatter.as_deref() };
        (resolved.context.uses)(&uses)
    });
    let notes = std::iter::once(first).chain(second).collect();
    let reset = resolved.chosen || gone.is_some();
    let placeholder = format!("Select a {} {}", kind.name(), resolved.context.noun);
    Some(ItemCard { item, look, rows, choices, notes, reset, placeholder })
}

/// Draws the status line's item of the context `shown` of the file `path`, and carries out what its card picks.
pub(crate) fn item(ui: &mut egui::Ui, window: &mut Window, path: &str, item_card: &ItemCard) {
    let response = ui::status::context::item(ui, &item_card.item, item_card.look);
    let picked = show_card(ui, &response, item_card);
    if let Some(pick) = picked {
        choose(window, path, item_card, pick);
    }
}

/// Shows the card of the context of the file `path` under `response`, and says whether a pick changed the context.
pub(crate) fn card(
    ui: &egui::Ui,
    response: &egui::Response,
    window: &mut Window,
    path: &str,
) -> bool {
    let Some(item_card) = item_card(window, path) else { return false };
    show_card(ui, response, &item_card).is_some_and(|pick| choose(window, path, &item_card, pick))
}

fn show_card(ui: &egui::Ui, response: &egui::Response, item_card: &ItemCard) -> Option<Pick> {
    let rows: Vec<CardRow> = (item_card.rows.iter())
        .map(|(name, detail, current, gone)| CardRow {
            name,
            detail,
            current: *current,
            gone: *gone,
        })
        .collect();
    let notes: Vec<&str> = item_card.notes.iter().map(String::as_str).collect();
    let context = ui::status::context::Context {
        item: &item_card.item,
        look: item_card.look,
        rows: &rows,
        notes: &notes,
        reset: item_card.reset,
    };
    ui::status::context::card(ui, response, &context)
}

/// Carries out `pick` of the card of the file `path`, and says whether it changed the context.
///
/// A pick of another context changes it only once the open panel answers.
pub(crate) fn choose(window: &mut Window, path: &str, item_card: &ItemCard, pick: Pick) -> bool {
    let scope = window.scope(path);
    let context = match pick {
        Pick::Reset => None,
        Pick::Row(at) => match item_card.choices.get(at) {
            Some(Choice::Context(context)) => Some(context.clone()),
            Some(Choice::Other) => {
                let start = scope.folder.clone().unwrap_or_default();
                let ctx = window.ctx.clone();
                window.shared.ask_path(&ctx, Purpose::Context(scope), &start);
                return false;
            }
            Some(Choice::Gone) | None => return false,
        },
    };
    window.shared.settings.choose_context(&scope, context.as_deref());
    true
}

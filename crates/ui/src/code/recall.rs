//! What every find bar shares.
//!
//! A new find starts with the toggles of the find that was used last, and then keeps its own. The histories are kept
//! in egui memory, so they last until the editor quits.

use egui::{Id, Key, Modifiers, Response, Ui};

use super::query::Query;

/// The most entries that a history keeps.
const MAX_ENTRIES: usize = 100;

/// The history that a box of a find bar walks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Query,
    Replacement,
}

/// The toggles of a find.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Toggles {
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}

impl Toggles {
    /// Sets the toggles of `query` to these.
    pub fn put(self, query: &mut Query) {
        (query.case, query.word, query.regex) = (self.case, self.word, self.regex);
    }
}

impl From<&Query> for Toggles {
    fn from(query: &Query) -> Toggles {
        Toggles { case: query.case, word: query.word, regex: query.regex }
    }
}

/// The state that the find bars share.
#[derive(Clone, Default)]
struct Recall {
    /// The queries that were run.
    queries: Vec<String>,
    /// The replacements that were run.
    replacements: Vec<String>,
    toggles: Toggles,
}

impl Recall {
    fn history(&self, kind: Kind) -> &[String] {
        match kind {
            Kind::Query => &self.queries,
            Kind::Replacement => &self.replacements,
        }
    }
}

fn id() -> Id {
    Id::unique("find recall")
}

fn load(ctx: &egui::Context) -> Recall {
    ctx.data(|d| d.get_temp(id())).unwrap_or_default()
}

/// Reads the toggles of the find that was used last.
pub fn toggles(ctx: &egui::Context) -> Toggles {
    load(ctx).toggles
}

/// Keeps `toggles` as those of the find that was used last.
pub(crate) fn use_toggles(ctx: &egui::Context, toggles: Toggles) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Recall>(id()).toggles = toggles);
}

/// Puts `text` at the top of the history `kind`, and takes out an older entry of the same text.
pub(crate) fn remember(ctx: &egui::Context, kind: Kind, text: &str) {
    if text.is_empty() {
        return;
    }
    ctx.data_mut(|d| {
        let recall = d.get_temp_mut_or_default::<Recall>(id());
        let history = match kind {
            Kind::Query => &mut recall.queries,
            Kind::Replacement => &mut recall.replacements,
        };
        history.retain(|entry| entry != text);
        history.push(text.to_owned());
        let over = history.len().saturating_sub(MAX_ENTRIES);
        history.drain(..over);
    });
}

/// Remembers the `query` and the `replacement` of a find that ran.
pub(crate) fn remember_find(ctx: &egui::Context, query: &Query, replacement: Option<&str>) {
    remember(ctx, Kind::Query, &query.text);
    if let Some(replacement) = replacement {
        remember(ctx, Kind::Replacement, replacement);
    }
    use_toggles(ctx, Toggles::from(query));
}

/// A walk through a history in one box.
#[derive(Clone, Default)]
struct Walk {
    /// How many entries back from the newest the box shows.
    back: usize,
    /// The text that was typed before the walk began.
    typed: String,
}

/// Draws the single-line box `id` of `text`.
///
/// A step marks the box changed. A typed key, or the loss of the focus, ends the walk.
pub(crate) fn boxed(
    ui: &mut Ui,
    (id, kind): (Id, Kind),
    text: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    let walk_id = id.with("walk");
    let mut walk: Walk = ui.data(|d| d.get_temp(walk_id)).unwrap_or_default();
    let focused = ui.memory(|m| m.has_focus(id));
    // The keys are taken before the box draws, since a single-line edit would move its caret on them.
    let (up, down) = match focused {
        true => ui.input_mut(|i| {
            let up = i.consume_key(Modifiers::NONE, Key::ArrowUp);
            (up, !up && i.consume_key(Modifiers::NONE, Key::ArrowDown))
        }),
        false => (false, false),
    };
    let stepped = (up || down) && step(&load(ui.ctx()), kind, &mut walk, text, up);
    if stepped {
        let end = text.chars().count();
        crate::face::select_chars(ui.ctx(), id, (end, end));
    }
    let mut response = ui.add(crate::face::edit(ui, text, hint, width).id(id));
    if stepped {
        response.mark_changed();
    } else if response.changed() || !focused {
        walk = Walk::default();
    }
    ui.data_mut(|d| d.insert_temp(walk_id, walk));
    response
}

/// Steps `walk` through the history `kind` and puts its entry into `text`.
///
/// It returns whether the text changed. A step up skips an entry that equals the text, so that it shows another.
fn step(recall: &Recall, kind: Kind, walk: &mut Walk, text: &mut String, up: bool) -> bool {
    let history = recall.history(kind);
    let entry = |back: usize| history[history.len() - back].clone();
    let back = match up {
        true => {
            let mut back = walk.back + 1;
            if back < history.len() && history[history.len() - back] == *text {
                back += 1;
            }
            back
        }
        false => walk.back.saturating_sub(1),
    };
    if back > history.len() || back == walk.back {
        return false;
    }
    if walk.back == 0 {
        walk.typed = text.clone();
    }
    walk.back = back;
    *text = if back == 0 { walk.typed.clone() } else { entry(back) };
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recall(queries: &[&str]) -> Recall {
        Recall { queries: queries.iter().map(|q| q.to_string()).collect(), ..Recall::default() }
    }

    #[test]
    fn up_recalls_the_newest_query_first_and_down_restores_what_was_typed() {
        let recall = recall(&["one", "two"]);
        let (mut walk, mut text) = (Walk::default(), "typed".to_owned());
        assert!(step(&recall, Kind::Query, &mut walk, &mut text, true));
        assert_eq!(text, "two");
        assert!(step(&recall, Kind::Query, &mut walk, &mut text, true));
        assert_eq!(text, "one");
        assert!(!step(&recall, Kind::Query, &mut walk, &mut text, true));
        assert_eq!(text, "one");
        assert!(step(&recall, Kind::Query, &mut walk, &mut text, false));
        assert_eq!(text, "two");
        assert!(step(&recall, Kind::Query, &mut walk, &mut text, false));
        assert_eq!(text, "typed");
        assert!(!step(&recall, Kind::Query, &mut walk, &mut text, false));
    }

    #[test]
    fn up_skips_the_newest_query_where_the_box_already_shows_it() {
        let recall = recall(&["one", "two"]);
        let (mut walk, mut text) = (Walk::default(), "two".to_owned());
        assert!(step(&recall, Kind::Query, &mut walk, &mut text, true));
        assert_eq!(text, "one");
    }

    #[test]
    fn an_empty_history_leaves_the_text_as_it_is() {
        let (mut walk, mut text) = (Walk::default(), "typed".to_owned());
        assert!(!step(&Recall::default(), Kind::Replacement, &mut walk, &mut text, true));
        assert_eq!(text, "typed");
    }

    #[test]
    fn a_query_run_again_moves_to_the_top_of_the_history() {
        let ctx = egui::Context::default();
        for query in ["one", "two", "one", ""] {
            remember(&ctx, Kind::Query, query);
        }
        assert_eq!(load(&ctx).queries, ["two", "one"]);
        assert!(load(&ctx).replacements.is_empty());
    }
}

//! The find bar at the top right of a view.
//!
//! A table, a hex view and a page draw the whole bar through [`show`]. A code view and a workspace's search draw their
//! own rows with replace boxes, from the same card, keys and toggles.

use egui::{
    Align, Button, FontId, Id, InnerResponse, Key, Label, Layout, Modifiers, Rect, RichText,
    TextWrapMode, Ui, Vec2,
};

use crate::code::Query;
use crate::code::recall::{self, Kind, Toggles};
use crate::theme::{self, HINT, SMALL};
use crate::{button, icon};

/// The state of a find bar between frames.
#[derive(Clone, Debug, Default)]
pub struct Bar {
    pub open: bool,
    pub query: Query,
    /// Whether the box takes the focus and selects its text on the next frame.
    pub(crate) aim: bool,
    /// Whether the bar opened after its last frame, so that the next frame gives the bar the toggles of the last find.
    fresh: bool,
    /// Whether the selection goes to the first match at or after it once the search finds one.
    pub(crate) landing: bool,
}

impl Bar {
    /// Opens the bar and focuses the box.
    ///
    /// A bar that was closed starts with the toggles of the find used last, and an open one keeps its own.
    pub fn focus(&mut self) {
        self.fresh |= !self.open;
        (self.open, self.aim) = (true, true);
    }
}

/// Draws `bar` in a [`card`] and gives what changed in the bar.
///
/// - `toggles` draws the view's toggles after the box and says whether one was pressed.
/// - `status` is the count that the view's search gives back, such as `3 of 12`.
///
/// A bar that opened takes the toggles of the find used last, and searches again where they differ from its own. A
/// search or a step keeps the bar's toggles as those of the find used last, and a search lands on the next match.
pub(crate) fn show(
    ui: &Ui,
    id: Id,
    corner: egui::Pos2,
    bar: &mut Bar,
    status: (String, bool),
    toggles: impl FnOnce(&mut Ui, &mut Toggles) -> bool,
) -> Requests {
    let mut search = false;
    if std::mem::take(&mut bar.fresh) {
        let last = recall::toggles(ui.ctx());
        search = last != Toggles::from(&bar.query);
        last.put(&mut bar.query);
    }
    let mut shown = Toggles::from(&bar.query);
    let boxed = (&mut bar.query.text, &mut bar.aim);
    let requests = card(ui, id, corner, |ui| {
        let toggles = |ui: &mut Ui| toggles(ui, &mut shown);
        ui.horizontal(|ui| row(ui, id.with("find box"), boxed, toggles, status)).inner
    });
    shown.put(&mut bar.query);
    let requests = Requests { search: search | requests.inner.search, ..requests.inner };
    if requests.search || requests.step.is_some() {
        recall::use_toggles(ui.ctx(), shown);
    }
    bar.landing |= requests.search;
    bar.open &= !requests.closed;
    requests
}

/// Draws the keys of the toggles of a query, for its case, whole words and a regular expression.
pub(crate) fn query_toggles(ui: &mut Ui, toggles: &mut Toggles) -> bool {
    let Toggles { case, word, regex } = toggles;
    self::toggles(
        ui,
        [
            (case, "Aa", "Match case"),
            (word, "ab", "Match whole words"),
            (regex, ".*", "Match a regular expression"),
        ],
    )
}

/// Draws the [`query_toggles`] of `query` and keeps them as those of the find used last where one was pressed.
pub(crate) fn toggle_query(ui: &mut Ui, query: &mut Query) -> bool {
    let mut toggles = Toggles::from(&*query);
    let toggled = query_toggles(ui, &mut toggles);
    toggles.put(query);
    if toggled {
        recall::use_toggles(ui.ctx(), toggles);
    }
    toggled
}

/// Measures the width of a find bar's box.
pub(crate) fn box_width(t: &theme::Theme) -> f32 {
    (t.row * 9.0).round()
}

/// Finds the match among `matches` that a step from `from` lands on.
///
/// A step goes to the next match after `from`, or where not `forward` to the last before it. A step past either end
/// wraps to the other, and a step from nowhere lands on the first or the last.
pub(crate) fn step<T, K: Ord>(
    matches: &[T],
    key: impl Fn(&T) -> K,
    from: Option<K>,
    forward: bool,
) -> Option<&T> {
    let at = match (from, forward) {
        (None, true) => 0,
        (None, false) => matches.len(),
        (Some(from), true) => matches.partition_point(|m| key(m) <= from),
        (Some(from), false) => matches.partition_point(|m| key(m) < from),
    };
    match forward {
        true => matches.get(at).or(matches.first()),
        false => at.checked_sub(1).and_then(|at| matches.get(at)).or(matches.last()),
    }
}

/// Finds the first match at or after `from` for a bar that lands.
///
/// While the search goes on and has found none at or after `from`, the bar waits rather than wrap to the first match.
pub(crate) fn land<T, K: Ord>(
    matches: &[T],
    key: impl Fn(&T) -> K,
    from: K,
    searching: bool,
) -> (Option<&T>, bool) {
    let at = matches.partition_point(|m| key(m) < from);
    let next = matches.get(at).or(matches.first().filter(|_| !searching));
    (next, next.is_none() && searching)
}

/// Focuses the bar box `into` with all of its text selected.
pub(crate) fn focus(ui: &Ui, into: Id, text: &str) {
    ui.memory_mut(|m| m.request_focus(into));
    crate::face::select_chars(ui.ctx(), into, (0, text.chars().count()));
}

/// The status of a search that has not ended.
pub(crate) const SEARCHING: &str = "Searching…";
/// The status of a query that is meant as a regular expression and is not a valid one.
pub(crate) const WRONG: &str = "Not a regular expression";

/// Consumes Shift+Enter or Enter, and returns whether it steps forward.
pub(crate) fn entered(i: &mut egui::InputState) -> Option<bool> {
    let back = i.consume_key(Modifiers::SHIFT, Key::Enter);
    (back || i.consume_key(Modifiers::NONE, Key::Enter)).then_some(!back)
}

/// Formats the count of `total` matches, such as `3 of 12` where the match `at` is selected.
pub(crate) fn tally(at: Option<usize>, total: u64) -> String {
    match (at, total) {
        (_, 0) => "No matches".to_owned(),
        (Some(at), _) => format!("{} of {total}", at + 1),
        (None, 1) => "1 match".to_owned(),
        (None, _) => format!("{total} matches"),
    }
}

/// Draws the keys that step and close the bar and the count between them.
///
/// It returns whether each key was pressed, in the order that they are drawn.
pub(crate) fn steps(ui: &mut Ui, status: (String, bool)) -> [bool; 3] {
    let [previous, next] = step_keys(ui, true, status);
    [previous, next, button::glyph(ui, icon::X, "Close").clicked()]
}

/// Draws the keys to the previous and the next match and the count's `status`.
///
/// The keys stand a gap from what comes before them, as the count does from the keys. It returns whether each key was
/// pressed, in the order that they are drawn.
pub(crate) fn step_keys(ui: &mut Ui, enabled: bool, status: (String, bool)) -> [bool; 2] {
    ui.add_space(theme::theme(ui).gap - ui.spacing().item_spacing.x);
    let keys = ui.add_enabled_ui(enabled, |ui| {
        let previous = button::glyph(ui, icon::ARROW_UP, "Previous match").clicked();
        [previous, button::glyph(ui, icon::ARROW_DOWN, "Next match").clicked()]
    });
    count_slot(ui, status);
    keys.inner
}

/// Draws the count's `status` in a slot as wide as most counts, in `danger` where it says that the query is wrong.
fn count_slot(ui: &mut Ui, (status, wrong): (String, bool)) {
    let t = theme::theme(ui);
    ui.add_space(t.gap - ui.spacing().item_spacing.x);
    let slot = Vec2::new((t.row * 3.5).round(), t.row);
    ui.allocate_ui_with_layout(slot, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(slot);
        let color = if wrong { t.danger } else { t.muted };
        let label = Label::new(RichText::new(status).size(HINT).color(color));
        ui.add(label.wrap_mode(TextWrapMode::Extend));
    });
}

/// Finds where the top right corner of a find bar's [`card`] sits over `over`.
///
/// The corner is a gap in from the top and a gap in from the scroll bar at the right, so that every bar sits the same way.
pub(crate) fn card_corner(ui: &Ui, over: Rect) -> egui::Pos2 {
    let t = theme::theme(ui);
    let scroll = ui.spacing().scroll;
    over.right_top() + Vec2::new(-t.gap - scroll.bar_width - scroll.bar_outer_margin, t.gap)
}

/// Finds where the find bar under `id` was last drawn.
pub(crate) fn card_rect(ui: &Ui, id: Id) -> Option<Rect> {
    ui.memory(|m| m.area_rect(id.with("find bar")))
}

/// Draws `add` in the card of a find bar and gives the card's response.
///
/// The card's rows run top to bottom, each laid out by `add`, and its area is named by `id` with `"find bar"`.
pub(crate) fn card<R>(
    ui: &Ui,
    id: Id,
    corner: egui::Pos2,
    add: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    let t = theme::theme(ui);
    let frame = crate::popover::framed(ui.style(), t.radius, t.gap * 0.5);
    let shown = egui::Area::new(id.with("find bar"))
        .order(egui::Order::Middle)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(corner)
        .show(ui.ctx(), |ui| {
            frame.show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat((t.gap * 0.5).round());
                add(ui)
            })
        });
    shown.inner
}

/// Measures a [`card`] with its gap above and below.
pub(crate) fn card_band(ui: &Ui) -> f32 {
    let t = theme::theme(ui);
    (t.row + t.gap * 3.0).round()
}

/// The requests of a [`row`] to the view that owns it on one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Requests {
    /// Whether the query or a toggle changed, so the view searches again.
    pub search: bool,
    /// The step to the next match, or to the previous one where it is false.
    pub step: Option<bool>,
    /// Whether the row closed.
    pub closed: bool,
}

/// Draws the row of a find bar that has no replace row.
///
/// - The box of `query` walks the history and takes Enter, Shift+Enter, Escape and ⌘F, which selects its text again.
/// - `toggles` draws the view's own toggles and says whether one was pressed.
/// - The steps and the close key follow, with the count of `status` between them.
///
/// The box takes the focus with its text selected where `aim` is set, which the row then clears.
pub(crate) fn row(
    ui: &mut Ui,
    box_id: Id,
    (query, aim): (&mut String, &mut bool),
    toggles: impl FnOnce(&mut Ui) -> bool,
    status: (String, bool),
) -> Requests {
    let t = theme::theme(ui);
    let mut requests = Requests::default();
    // The keys of the box are taken before it draws, since a single-line edit ends on Enter.
    if crate::face::focused(ui, box_id) {
        let (step, escaped, again) = ui.input_mut(|i| {
            let again = i.consume_key(Modifiers::COMMAND, Key::F);
            (entered(i), i.consume_key(Modifiers::NONE, Key::Escape), again)
        });
        (requests.step, requests.closed) = (step, escaped);
        *aim |= again;
    }
    let typed = recall::boxed(ui, (box_id, Kind::Query), query, "Find", box_width(&t));
    if *aim && !ui.is_sizing_pass() {
        focus(ui, box_id, query);
        *aim = false;
    }
    // A card sizes itself on its first frame, so the box takes the focus on the next, which nothing else asks for.
    if *aim {
        ui.ctx().request_repaint();
    }
    requests.search = typed.changed() | toggles(ui);
    let [previous, next, close] = steps(ui, status);
    requests.step = next.then_some(true).or(previous.then_some(false)).or(requests.step);
    requests.closed |= close;
    if requests.step.is_some() {
        recall::remember(ui.ctx(), Kind::Query, query);
    }
    requests
}

/// Formats the status of a bar's count and says whether the query is wrong.
///
/// A wrong query says why, and a search that goes on says so, before any count.
pub(crate) fn count(
    wrong: Option<&str>,
    searching: bool,
    at: Option<usize>,
    total: u64,
) -> (String, bool) {
    match (wrong, searching) {
        (Some(why), _) => (why.to_owned(), true),
        (None, true) => (SEARCHING.to_owned(), false),
        (None, false) => (tally(at, total), false),
    }
}

/// Draws each of `toggles` as a [`toggle`].
pub(crate) fn toggles<const N: usize>(ui: &mut Ui, toggles: [(&mut bool, &str, &str); N]) -> bool {
    toggles
        .into_iter()
        .fold(false, |pressed, (on, face, note)| toggle(ui, on, face, note) | pressed)
}

/// A square toggle key that shows `face`.
pub(crate) fn toggle(ui: &mut Ui, on: &mut bool, face: &str, note: &str) -> bool {
    let t = theme::theme(ui);
    let face = RichText::new(face).font(FontId::monospace(SMALL));
    let key = Button::new(face).selected(*on).min_size(Vec2::splat(t.row));
    let pressed = crate::note(button::clear_at_rest(ui, key), note).clicked();
    *on ^= pressed;
    pressed
}

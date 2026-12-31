//! Find and replace in an editor.

use crate::tree;
use std::ops::Range;
use std::sync::{Arc, LazyLock};

use egui::{
    Align2, CursorIcon, Id, Key, KeyboardShortcut, Modifiers, Order, Rect, Sense, Ui, Vec2,
};
use regex::Regex;
use ropey::Rope;

use super::Edits;
use super::query::Query;
use super::recall::{self, Kind};
use crate::button;
use crate::find::{self as bar, SEARCHING, WRONG, entered, steps, tally};
use crate::theme;

/// The key in egui memory of a request to open the bar of the focused editor.
const REQUEST: &str = "find request";

/// Makes the focused editor open the find bar and its replace row where `replacing`.
///
/// The request lasts until the end of the next pass, so that an editor drawn before or after the caller sees it.
/// No editor opens a bar where none has the caret.
pub fn request(ctx: &egui::Context, replacing: bool) {
    let pass = ctx.cumulative_pass_nr();
    let key = crate::frame_mark::id(ctx, REQUEST);
    ctx.data_mut(|d| d.insert_temp(key, (pass, replacing)));
}

/// Removes the request of [`request`] from memory and gives its `replacing`.
fn take_request(ctx: &egui::Context) -> Option<bool> {
    let key = crate::frame_mark::id(ctx, REQUEST);
    let (pass, replacing) = ctx.data_mut(|d| d.remove_temp::<(u64, bool)>(key))?;
    (ctx.cumulative_pass_nr() <= pass + 1).then_some(replacing)
}

/// The find state of an editor between frames.
#[derive(Clone, Default)]
pub(super) struct Find {
    pub(super) open: bool,
    pub(super) replacing: bool,
    query: Query,
    replacement: String,
    /// The char to scroll to on the next frame.
    pub(super) reveal: Option<usize>,
    /// The bar box to focus once drawn.
    aim: Option<Id>,
    /// The search of the query.
    search: Option<Pending<Search>>,
    /// The replace of every match of a large text that the caller runs.
    replacing_all: Option<Pending<ReplaceAll>>,
    /// The acts that wait for the search to end.
    pub(super) waiting: Vec<Act>,
    /// The char that the next search keeps its matches around.
    center: Option<usize>,
    /// The width that a drag of the bar's left edge adds to its boxes.
    widen: f32,
    /// The width of the bar with nothing added in the last frame.
    natural: f32,
}

/// The largest number of matches that a search keeps.
///
/// A search counts every match, and keeps those around the selection, at most half of them before it. Tests keep fewer.
pub(super) const MAX_MATCHES: usize = if cfg!(test) { 100 } else { 100_000 };

/// A search that the caller of a find runs off the frame.
#[derive(Debug)]
pub struct Search {
    query: Query,
    text: Rope,
    /// The char that the matches are kept around.
    center: usize,
}

impl Search {
    /// Searches the text until `cancelled`. The matches of a cancelled search are incomplete.
    pub fn run(&self, cancelled: impl Fn() -> bool) -> Found {
        matches(&self.query, &self.text, self.center, cancelled)
    }
}

/// A replace of every match that the caller of a find runs off the frame.
#[derive(Debug)]
pub struct ReplaceAll {
    query: Query,
    replacement: String,
    text: Rope,
}

impl ReplaceAll {
    /// Writes the text with every match replaced, or none once `cancelled`.
    pub fn run(&self, cancelled: impl Fn() -> bool) -> Option<Rope> {
        replaced(&self.query, &self.replacement, &self.text, cancelled)
    }
}

/// The work that the caller of a find runs off the frame.
///
/// A find repeats a request in every frame until its result arrives. The caller runs each `Arc` once, and cancels the
/// run once a frame leaves the request out.
#[derive(Debug, Clone, Default)]
pub struct FindRequests {
    pub search: Option<Arc<Search>>,
    pub replace_all: Option<Arc<ReplaceAll>>,
}

/// The results of [`FindRequests`] and the request of each.
///
/// A find ignores a result whose request it has dropped.
#[derive(Debug, Clone, Default)]
pub struct FindResults {
    pub search: Option<(Arc<Search>, Found)>,
    /// The text is none where the run ended without one.
    pub replace_all: Option<(Arc<ReplaceAll>, Option<Rope>)>,
}

/// Results are equal where they answer the same requests.
impl PartialEq for FindResults {
    fn eq(&self, other: &FindResults) -> bool {
        fn same<A, T>(a: &Option<(Arc<A>, T)>, b: &Option<(Arc<A>, T)>) -> bool {
            match (a, b) {
                (Some((a, _)), Some((b, _))) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
        }
        same(&self.search, &other.search) && same(&self.replace_all, &other.replace_all)
    }
}

/// A request whose result a find awaits or shows.
struct Pending<T> {
    request: Arc<T>,
    /// The latest instance of the request's text.
    ///
    /// Comparing it with the same instance in the next frame is fast.
    text: Rope,
}

impl<T> Clone for Pending<T> {
    fn clone(&self) -> Pending<T> {
        Pending { request: self.request.clone(), text: self.text.clone() }
    }
}

impl<T> Pending<T> {
    /// Whether `text` is the text of the request.
    fn is_of(&self, text: &Rope) -> bool {
        self.text.is_instance(text) || self.text == *text
    }

    /// Returns the result unless it is of another request.
    fn result_in<'a, R>(&self, result: &'a Option<(Arc<T>, R)>) -> Option<&'a R> {
        let (request, out) = result.as_ref()?;
        Arc::ptr_eq(request, &self.request).then_some(out)
    }
}

/// The bytes on either side of a match that a preview of its replacement reads.
const CONTEXT: usize = 4096;

/// The replacement that the text previews after each match.
pub(super) struct Preview {
    query: Query,
    regex: Option<Regex>,
    replacement: String,
}

impl Preview {
    /// Expands the replacement of the match at the chars `chars` of `text`.
    ///
    /// A line break in the replacement becomes a space.
    /// Only [`CONTEXT`] bytes of a long line are read, so that a frame never copies the whole of it.
    pub(super) fn of(&self, text: &Rope, chars: &Range<usize>) -> String {
        let regex = self.regex.as_ref().filter(|_| self.query.regex);
        let Some(regex) = regex.filter(|_| chars.end <= text.len_chars()) else {
            return self.replacement.clone();
        };
        let (start, end) = (text.char_to_byte(chars.start), text.char_to_byte(chars.end));
        let from = text.byte_to_char(start.saturating_sub(CONTEXT));
        let to = text.byte_to_char((end + CONTEXT).min(text.len_bytes()));
        let from = from.max(text.line_to_char(text.char_to_line(chars.start)));
        let to = to.min(text.line_to_char(text.char_to_line(chars.end) + 1)).max(chars.end);
        let (haystack, mut out) = (String::from(text.slice(from..to)), String::new());
        let at = start - text.char_to_byte(from);
        self.query.expand(regex, &haystack, at, &self.replacement, &mut out);
        out.replace("\r\n", " ").replace(['\r', '\n'], " ")
    }
}

/// The most bytes of a text that Replace All replaces on the frame.
///
/// A larger text is replaced off the frame. The tests replace on the frame only a text of a few bytes.
const REPLACE_ON_FRAME: usize = if cfg!(test) { 16 } else { 1 << 20 };

/// The matches of a find query in a text.
#[derive(Debug, Clone, Default)]
pub struct Found {
    /// The query as a regular expression, or none while it is empty or invalid.
    regex: Option<Regex>,
    /// The chars of at most [`MAX_MATCHES`] nonempty matches in order.
    pub(super) chars: super::Matches,
    /// The count of the matches before the first kept.
    first: usize,
    /// The count of every match, kept or not.
    total: usize,
    /// Whether the query was meant as a regular expression and is invalid.
    wrong: bool,
}

/// The place where a step through the matches lands.
enum Landing {
    /// On the kept match at this index.
    At(usize),
    /// Past the matches kept. A new search centers on this char, and the act runs again after it.
    Search(usize, Act),
}

/// Finds which match in `chars` equals `selection`, in either direction.
pub(super) fn current(chars: &[Range<usize>], selection: (usize, usize)) -> Option<usize> {
    let range = selection.0.min(selection.1)..selection.0.max(selection.1);
    chars.binary_search_by_key(&range.start, |m| m.start).ok().filter(|&at| chars[at] == range)
}

impl Found {
    /// Whether the matches kept start at the first match of the text, and whether they end at its last.
    fn ends(&self) -> (bool, bool) {
        (self.first == 0, self.first + self.chars.len() == self.total)
    }

    /// Returns where `act` lands stepping to the first match at or after char `from`, wrapping to the first of the text.
    fn after(&self, from: usize, act: Act) -> Option<Landing> {
        let at = self.chars.partition_point(|m| m.start < from);
        Some(match (at < self.chars.len(), self.ends()) {
            _ if self.total == 0 => return None,
            (true, _) => Landing::At(at),
            (false, (_, false)) => Landing::Search(from, act),
            (false, (true, true)) => Landing::At(0),
            (false, (false, true)) => Landing::Search(0, Act::First),
        })
    }

    /// Returns where `act` lands stepping to the last match starting before char `before`, wrapping to the last of the text.
    fn before(&self, before: usize, act: Act) -> Option<Landing> {
        let at = self.chars.partition_point(|m| m.start < before).checked_sub(1);
        Some(match (at, self.ends()) {
            _ if self.total == 0 => return None,
            (Some(at), _) => Landing::At(at),
            (None, (false, _)) => Landing::Search(before, act),
            (None, (true, true)) => Landing::At(self.chars.len() - 1),
            (None, (true, false)) => Landing::Search(usize::MAX, Act::Last),
        })
    }
}

/// The most bytes of the text that a search copies at once.
const WINDOW: usize = if cfg!(test) { 64 } else { 16 << 20 };

/// The bytes past a window's end that its search also reads.
///
/// A match longer than this may be found shorter or not at all where it crosses that line break.
const OVERLAP: usize = if cfg!(test) { 64 } else { 1 << 20 };

/// Searches `text` for the query `query` with its toggles until `cancelled`.
///
/// Every match is counted, and at most [`MAX_MATCHES`] are kept, those around char `center` with at most half before it.
fn matches(query: &Query, text: &Rope, center: usize, cancelled: impl Fn() -> bool) -> Found {
    let Some(regex) = query.pattern() else { return Found { wrong: true, ..Found::default() } };
    let (mut window, mut first, mut total) = (std::collections::VecDeque::new(), 0, 0);
    // The kept matches that start before `center`, and whether the matches after it fill what is kept.
    let (mut before, mut full) = (0, false);
    // Each match's chars, counted on from the last's in its window rather than from the window's start.
    let (mut part, mut byte, mut char) = (usize::MAX, 0, 0);
    walk(query, &regex, text, &cancelled, |slice, start, m| {
        total += 1;
        if full {
            return;
        }
        if part != start {
            (part, byte, char) = (start, 0, text.byte_to_char(start));
        }
        let mut at = |to: usize| {
            char += slice[byte..to].chars().count();
            byte = to;
            char
        };
        let chars = at(m.start)..at(m.end);
        before += usize::from(chars.start < center);
        window.push_back(chars);
        if window.len() > MAX_MATCHES && before > MAX_MATCHES / 2 {
            window.pop_front();
            (before, first) = (before - 1, first + 1);
        } else if window.len() > MAX_MATCHES {
            window.pop_back();
            full = true;
        }
    });
    let chars = Arc::new(Vec::from(window));
    Found { regex: Some(regex), chars, first, total, wrong: false }
}

/// Calls `each` with every match of `regex` in `text` in order until `cancelled`.
///
/// The text is read a window of whole lines at a time. Each call gives the window, the window's first byte in the text,
/// and the match's bytes in the window. A window reads [`OVERLAP`] bytes past its end, and the next goes on from the
/// end of its last match.
fn walk(
    query: &Query,
    regex: &Regex,
    text: &Rope,
    cancelled: impl Fn() -> bool,
    mut each: impl FnMut(&str, usize, Range<usize>),
) {
    let len = text.len_bytes();
    // The start of the line after the one that holds byte `at`, or the end of the text.
    let after = |at: usize| match at < len {
        true => text.line_to_byte(text.byte_to_line(at) + 1),
        false => len,
    };
    let mut from = 0;
    while from < len && !cancelled() {
        let start = text.line_to_byte(text.byte_to_line(from));
        let cut = after(from + WINDOW);
        let slice = String::from(text.byte_slice(start..after(cut + OVERLAP).max(cut)));
        let mut next = cut;
        for m in query.spans_from(regex, &slice, from - start) {
            if start + m.start >= cut || cancelled() {
                break;
            }
            next = next.max(start + m.end);
            each(&slice, start, m);
        }
        from = next;
    }
}

/// Replaces every match of `query` in `text` with `replacement` unless `cancelled`.
fn replaced(
    query: &Query,
    replacement: &str,
    text: &Rope,
    cancelled: impl Fn() -> bool,
) -> Option<Rope> {
    let regex = query.pattern()?;
    let (mut out, mut shift, mut with) = (text.clone(), 0isize, String::new());
    walk(query, &regex, text, &cancelled, |slice, start, m| {
        with.clear();
        query.expand(&regex, slice, m.start, replacement, &mut with);
        let at = (start + m.start).saturating_add_signed(shift);
        let chars = out.byte_to_char(at)..out.byte_to_char(at + m.len());
        out.remove(chars.clone());
        out.insert(chars.start, &with);
        shift += with.len() as isize - m.len() as isize;
    });
    (!cancelled()).then_some(out)
}

/// An action that a key or the bar performs on the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Act {
    /// Select the first match from the selection on.
    Seek,
    Next,
    Previous,
    /// Replace the selected match and select the next, or only select the next when no match is selected.
    Replace,
    /// Replace every match in one change.
    ReplaceAll,
    /// Select the first match of the text.
    First,
    /// Select the last match of the text.
    Last,
}

/// Derives the ids of the query and replacement boxes under the editor `id`.
fn boxes(id: Id) -> [Id; 2] {
    [id.with("find query"), id.with("find replacement")]
}

impl Find {
    pub(super) fn load(ui: &Ui, id: Id) -> Find {
        ui.data(|d| d.get_temp(id.with("find"))).unwrap_or_default()
    }

    pub(super) fn store(self, ui: &Ui, id: Id) {
        crate::window_memory::store(ui.ctx(), id.with("find"), self);
    }

    /// Returns what the text previews while the bar shows its replace row.
    pub(super) fn preview(&self, results: &FindResults) -> Option<Preview> {
        let found = self.search.as_ref().and_then(|search| search.result_in(&results.search));
        (self.open && self.replacing).then(|| Preview {
            query: self.query.clone(),
            regex: found.and_then(|found| found.regex.clone()),
            replacement: self.replacement.clone(),
        })
    }

    /// Handles the find keys while the bar or the editor `typed` has focus.
    ///
    /// - Opening fills the query with the selection of `text`, as [`Query::seed`] says.
    /// - Closing returns the focus to `typed`.
    /// - Other keys ask for a step through the matches or a replace.
    pub(super) fn keys(
        &mut self,
        ui: &Ui,
        [id, typed]: [Id; 2],
        text: &Rope,
        selection: (usize, usize),
    ) -> Vec<Act> {
        let [query, replacement] = boxes(id);
        let focused = |id| crate::face::focused(ui, id);
        if !focused(typed) && !focused(query) && !focused(replacement) {
            return Vec::new();
        }
        let (querying, replacing) = ui.memory(|m| (m.has_focus(query), m.has_focus(replacement)));
        let shortcut = KeyboardShortcut::new;
        let (replace, next) = match ui.ctx().os() == egui::os::OperatingSystem::Mac {
            true => (
                shortcut(Modifiers::COMMAND | Modifiers::ALT, Key::F),
                shortcut(Modifiers::COMMAND, Key::G),
            ),
            false => (shortcut(Modifiers::COMMAND, Key::H), shortcut(Modifiers::NONE, Key::F3)),
        };
        let previous = shortcut(next.modifiers | Modifiers::SHIFT, next.logical_key);
        let request = focused(typed).then(|| take_request(ui.ctx())).flatten();
        let mut acts = Vec::new();
        let (opening, finding, closing, back, forth, enter) = ui.input_mut(|i| {
            let opening = request == Some(true) || crate::shortcut::consume(i, &replace);
            let find = shortcut(Modifiers::COMMAND, Key::F);
            let finding = request.is_some() || opening || crate::shortcut::consume(i, &find);
            let open = self.open || finding;
            let closing = open && i.consume_key(Modifiers::NONE, Key::Escape);
            let back = open && crate::shortcut::consume(i, &previous);
            let forth = open && !back && crate::shortcut::consume(i, &next);
            // Enter is the text's own newline, and in the bar's boxes it steps or replaces.
            let enter = (open && (querying || replacing)).then(|| entered(i)).flatten();
            (opening, finding, closing, back, forth, enter)
        });
        if finding {
            // A new find starts with the toggles of the find used last, and an open one keeps its own.
            if !self.open {
                recall::toggles(ui.ctx()).put(&mut self.query);
            }
            self.open = true;
            self.replacing |= opening;
            let (from, to) = (selection.0.min(selection.1), selection.0.max(selection.1));
            if let Some(selected) = text.get_slice(from..to)
                && let Some(seeded) = Query::seed(&String::from(selected), self.query.regex)
            {
                self.query.text = seeded;
            }
            self.aim = Some(if opening && querying { replacement } else { query });
            acts.push(Act::Seek);
        }
        if closing {
            self.open = false;
            ui.memory_mut(|m| m.request_focus(typed));
        }
        if back || enter == Some(false) {
            acts.push(Act::Previous);
        }
        if forth || enter == Some(true) && querying {
            acts.push(Act::Next);
        }
        if enter == Some(true) && replacing {
            acts.push(Act::Replace);
        }
        acts
    }

    /// Looks up the matches in `results` and requests a new search when the query or `text` changed.
    ///
    /// A new search keeps the matches around char `caret`, or around the char that a step past them asks for.
    pub(super) fn searched<'a>(
        &mut self,
        text: &Rope,
        caret: usize,
        results: &'a FindResults,
    ) -> Option<&'a Found> {
        // An empty query has no matches, so it shows them at once without a search.
        static NONE: LazyLock<Found> = LazyLock::new(Found::default);
        if self.query.text.is_empty() {
            self.search = None;
            return Some(&NONE);
        }
        let same = |s: &Pending<Search>| s.request.query == self.query && s.is_of(text);
        match &mut self.search {
            Some(search) if same(search) && self.center.is_none() => search.text = text.clone(),
            _ => {
                let center = self.center.take().unwrap_or(caret);
                let search = Search { query: self.query.clone(), text: text.clone(), center };
                self.search = Some(Pending { request: Arc::new(search), text: text.clone() });
            }
        }
        self.search.as_ref()?.result_in(&results.search)
    }

    /// The work that the find still needs.
    pub(super) fn requests(&self) -> FindRequests {
        FindRequests {
            search: self.search.as_ref().map(|s| s.request.clone()),
            replace_all: self.replacing_all.as_ref().map(|r| r.request.clone()),
        }
    }

    /// The splice that replaces the matches `at` of `text`.
    fn spliced(&self, found: &Found, text: &Rope, at: Range<usize>) -> (Range<usize>, String) {
        let chars = &found.chars[at];
        let span = chars[0].start..chars[chars.len() - 1].end;
        // The lines around the matches, so that anchors and word boundaries see what the search saw.
        let lines = text.line_to_char(text.char_to_line(span.start))
            ..text.line_to_char(text.char_to_line(span.end) + 1);
        let (haystack, base) =
            (String::from(text.slice(lines.clone())), text.char_to_byte(lines.start));
        let byte = |char: usize| text.char_to_byte(char) - base;
        let (mut out, mut from, query) = (String::new(), byte(span.start), &self.query);
        for m in chars {
            out.push_str(&haystack[from..byte(m.start)]);
            match &found.regex {
                Some(regex) => {
                    query.expand(regex, &haystack, byte(m.start), &self.replacement, &mut out)
                }
                None => out.push_str(&self.replacement),
            }
            from = byte(m.end);
        }
        (text.char_to_byte(span.start)..base + from, out)
    }

    /// Draws the bar at the top right of `over` and returns the [`Act`]s for [`Find::answer`].
    pub(super) fn bar(
        &mut self,
        ui: &Ui,
        [id, typed]: [Id; 2],
        over: Rect,
        found: Option<&Found>,
        selection: (usize, usize),
    ) -> Vec<Act> {
        let t = theme::theme(ui);
        let [query, replacement] = boxes(id);
        let mut acts = Vec::new();
        let at = bar::card_corner(ui, over);
        let frame = crate::popover::framed(ui.style(), t.radius, t.gap * 0.5);
        let mut pressed = false;
        // The bar may widen until only the theme's gap is left between it and the left of the editor.
        let room = (at.x - over.left() - t.gap - self.natural).max(0.0);
        self.widen = self.widen.clamp(0.0, room);
        let width = bar::box_width(&t) + self.widen.round();
        egui::Area::new(id.with("find bar"))
            .order(Order::Middle)
            .pivot(Align2::RIGHT_TOP)
            .fixed_pos(at)
            .show(ui.ctx(), |ui| {
                let drawn = frame.show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat((t.gap * 0.5).round());
                    ui.horizontal(|ui| {
                        pressed =
                            button::glyph(ui, tree::caret(self.replacing), "Replace").clicked();
                        self.replacing ^= pressed;
                        if self.boxed(ui, query, false, width).changed() {
                            acts.push(Act::Seek);
                        }
                        // The toggles follow the query and the count comes last.
                        let toggled = bar::toggle_query(ui, &mut self.query);
                        let status = status(found, selection, self.replacing_all.is_some());
                        let [previous, next, close] = steps(ui, status);
                        let stepped =
                            [(toggled, Act::Seek), (previous, Act::Previous), (next, Act::Next)];
                        acts.extend(stepped.into_iter().filter_map(|(on, act)| on.then_some(act)));
                        if close {
                            self.open = false;
                            ui.memory_mut(|m| m.request_focus(typed));
                        }
                    });
                    if self.replacing {
                        ui.horizontal(|ui| {
                            ui.add_space(t.row + ui.spacing().item_spacing.x);
                            self.boxed(ui, replacement, true, width);
                            if ui.button("Replace").clicked() {
                                acts.push(Act::Replace);
                            }
                            if ui.button("Replace all").clicked() {
                                acts.push(Act::ReplaceAll);
                            }
                        });
                    }
                });
                let bar = drawn.response.rect;
                self.natural = bar.width() - self.widen.round();
                self.edge(ui, id, (bar, at.x), room);
            });
        // A key pressed leaves the focus where it was typed: in the query, unless the replacement had it.
        if self.open && (pressed || !acts.is_empty()) && !ui.memory(|m| m.has_focus(replacement)) {
            ui.memory_mut(|m| m.request_focus(query));
        }
        acts
    }

    /// Remembers what `acts` run and the toggles of this find.
    pub(super) fn remember(&self, ctx: &egui::Context, acts: &[Act]) {
        let replaces = acts.iter().any(|a| matches!(a, Act::Replace | Act::ReplaceAll));
        if !replaces && !acts.iter().any(|a| matches!(a, Act::Next | Act::Previous)) {
            return;
        }
        recall::remember_find(ctx, &self.query, replaces.then_some(self.replacement.as_str()));
    }

    /// Lets the bar's left edge be dragged to widen it by at most `room`.
    ///
    /// The bar's right side is `right`, because the rect drawn while widening reaches past that side.
    fn edge(&mut self, ui: &Ui, id: Id, (bar, right): (Rect, f32), room: f32) {
        let grip = Rect::from_x_y_ranges(bar.left() - 2.0..=bar.left() + 3.0, bar.y_range());
        let edge = ui.interact(grip, id.with("find edge"), Sense::drag());
        // The edge goes where the pointer is.
        if edge.dragged()
            && let Some(pointer) = edge.interact_pointer_pos()
        {
            self.widen = (right - self.natural - pointer.x).clamp(0.0, room);
            ui.ctx().request_repaint();
        }
        if edge.hovered() || edge.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
    }

    /// Draws the bar box `id` for the replacement where `replacing` and otherwise for the query.
    fn boxed(&mut self, ui: &mut Ui, id: Id, replacing: bool, width: f32) -> egui::Response {
        let (text, hint, kind) = match replacing {
            true => (&mut self.replacement, "Replace", Kind::Replacement),
            false => (&mut self.query.text, "Find", Kind::Query),
        };
        if self.aim == Some(id) && !ui.is_sizing_pass() {
            bar::focus(ui, id, text);
            self.aim = None;
        }
        recall::boxed(ui, (id, kind), text, hint, width)
    }

    /// Answers `acts` in `text` by the matches `found` and pushes each replacement to `edits`.
    ///
    /// The acts wait for the search instead while it runs, and the acts after a replacement wait for its next.
    pub(super) fn answer(
        &mut self,
        ui: &Ui,
        found: Option<&Found>,
        (text, edits): (&Rope, &mut Edits),
        selection: &mut (usize, usize),
    ) {
        let acts = std::mem::take(&mut self.waiting);
        let Some(found) = found.filter(|_| !acts.is_empty()) else { return self.waiting = acts };
        let (count, (starts, ends)) = (found.chars.len(), found.ends());
        for (n, act) in acts.iter().enumerate() {
            let (from, to) = (selection.0.min(selection.1), selection.0.max(selection.1));
            // A large text, or one whose search kept only some of its matches, is replaced off the frame.
            let small = starts && ends && text.len_bytes() <= REPLACE_ON_FRAME;
            if *act == Act::ReplaceAll && !small && found.total > 0 {
                let (query, replacement) = (self.query.clone(), self.replacement.clone());
                let request = Arc::new(ReplaceAll { query, replacement, text: text.clone() });
                self.replacing_all = Some(Pending { request, text: text.clone() });
                self.waiting = acts[n + 1..].to_vec();
                break;
            }
            let replacing = match act {
                Act::Replace => current(&found.chars, *selection).map(|at| at..at + 1),
                Act::ReplaceAll => Some(0..count).filter(|all| !all.is_empty()),
                _ => None,
            };
            if let Some(at) = replacing {
                let (bytes, with) = self.spliced(found, text, at.clone());
                let past = found.chars[at.start].start + with.chars().count();
                *selection = (past, past);
                edits.push((bytes, with));
                let seek = (*act == Act::Replace).then_some(Act::Seek);
                self.waiting = seek.into_iter().chain(acts[n + 1..].iter().copied()).collect();
                break;
            }
            let landing = match act {
                Act::Seek => found.after(from, Act::Seek),
                Act::Next | Act::Replace => found.after(to, *act),
                Act::Previous => found.before(from, Act::Previous),
                _ if found.total == 0 => None,
                Act::First if starts => Some(Landing::At(0)),
                Act::First => Some(Landing::Search(0, Act::First)),
                Act::Last if ends => Some(Landing::At(count - 1)),
                Act::Last => Some(Landing::Search(usize::MAX, Act::Last)),
                Act::ReplaceAll => None,
            };
            match landing {
                Some(Landing::At(at)) => {
                    let m = found.chars[at].clone();
                    *selection = (m.start, m.end);
                    self.reveal = Some(m.start);
                }
                // The new search keeps the match that the step lands on, and the step waits for it.
                Some(Landing::Search(center, step)) => {
                    self.center = Some(center);
                    self.waiting =
                        std::iter::once(step).chain(acts[n + 1..].iter().copied()).collect();
                    break;
                }
                None => {}
            }
        }
        ui.ctx().request_repaint();
    }

    /// Ends a finished replace of every match and returns what it wrote unless `text` changed since.
    pub(super) fn replaced(&mut self, text: &Rope, results: &FindResults) -> Option<Rope> {
        let replacing = self.replacing_all.as_ref()?;
        if !replacing.is_of(text) {
            self.replacing_all = None;
            return None;
        }
        let out = replacing.result_in(&results.replace_all)?.clone();
        self.replacing_all = None;
        out
    }

    /// Drops the search of a closed bar.
    pub(super) fn rest(&mut self) {
        self.search = self.search.take().filter(|_| self.open);
    }
}

/// Formats the status of the bar's count, such as `3 of 12`, and says whether the query is wrong.
fn status(found: Option<&Found>, selection: (usize, usize), replacing: bool) -> (String, bool) {
    match found {
        _ if replacing => ("Replacing…".to_owned(), false),
        None => (SEARCHING.to_owned(), false),
        Some(f) if f.wrong => (WRONG.to_owned(), true),
        // The index of the match selected counts the matches before those that the search kept.
        Some(f) => {
            (tally(current(&f.chars, selection).map(|at| f.first + at), f.total as u64), false)
        }
    }
}

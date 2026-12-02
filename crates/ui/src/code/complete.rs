//! The completion list at the caret, its ghost, and the docs card of the chosen item.

use std::sync::Arc;

use egui::text::{LayoutJob, LayoutSection, TextFormat};
use egui::{
    Align2, Color32, FontId, Id, Key, Modifiers, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2,
};
use ropey::Rope;

use super::{CodeEditor, Edits, Ghost, Lang, Runs, Token, put};
use crate::card::Card;
use crate::theme::{self, CODE, HINT, KEY_GLYPH, SMALL, Theme, theme};

/// The number of rows that the list shows before it scrolls.
const ROWS: usize = 10;

/// The seconds that the choice rests on a row before its docs first show.
const DWELL: f64 = 0.3;

/// The items that complete the word starting at char `start`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Completions {
    pub start: usize,
    /// The items in the server's order.
    pub items: Arc<Vec<Completion>>,
    /// The chars that a name has here besides those of [`in_name`], such as the `-` in `go-to-line`.
    pub name_chars: &'static str,
}

impl Completions {
    fn names(&self, c: char) -> bool {
        in_name(c) || self.name_chars.contains(c)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Completion {
    pub kind: Option<CompletionKind>,
    pub label: String,
    /// The LSP `labelDetails.detail`, drawn right after the label.
    pub label_detail: String,
    /// The text at the right of the row, such as a type.
    pub detail: String,
    pub deprecated: bool,
    /// The text that the typed part is matched against.
    pub filter: String,
    pub insert: String,
    /// The chars before the word that a pick also replaces.
    pub before: usize,
    /// The documentation as Markdown.
    pub doc: String,
    /// Whether the docs are still being resolved.
    pub resolving: bool,
}

/// The kind of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    /// A function or a method.
    Function,
    /// A field or a property.
    Field,
    Variable,
    /// A class, a struct, a constructor or a type parameter.
    Class,
    Interface,
    Module,
    Keyword,
    Snippet,
    /// A constant or a member of an enum.
    Constant,
    Enum,
    /// A word of the file itself.
    Word,
    Color(Color32),
}

/// Picks the glyph of `kind` and its color, or a small dot without a kind.
fn glyph(t: &Theme, kind: Option<CompletionKind>) -> (&'static str, Color32) {
    use crate::icon;
    use lex::Token;
    let token = |token| t.syntax.of(token);
    match kind {
        Some(CompletionKind::Function) => (icon::FUNCTION, token(Token::Function)),
        Some(CompletionKind::Field) => (icon::TAG, token(Token::Builtin)),
        Some(CompletionKind::Variable) => (icon::BRACKETS_SQUARE, t.text),
        Some(CompletionKind::Class) => (icon::CUBE, token(Token::Class)),
        Some(CompletionKind::Interface) => (icon::CUBE_TRANSPARENT, token(Token::Type)),
        Some(CompletionKind::Module) => (icon::SQUARES_FOUR, token(Token::Module)),
        Some(CompletionKind::Keyword) => (icon::TEXT_T, token(Token::Keyword)),
        Some(CompletionKind::Snippet) => (icon::BRACKETS_CURLY, token(Token::Decorator)),
        Some(CompletionKind::Constant) => (icon::PI, token(Token::Number)),
        Some(CompletionKind::Enum) => (icon::LIST_NUMBERS, token(Token::Type)),
        Some(CompletionKind::Word) => (icon::TEXT_AA, t.subtle),
        Some(CompletionKind::Color(_)) | None => (icon::DOT_OUTLINE, t.subtle),
    }
}

/// The reason that the editor wants completions as
/// [`CodeResponse::completion_cause`](super::CodeResponse::completion_cause).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionCause {
    /// Ctrl+Space was pressed.
    Invoked,
    /// A char was typed, other than a name's char in a comment or a string.
    Typed(char),
    /// One char was deleted.
    Deleted,
    /// A key moved the caret without selecting.
    Moved,
}

pub fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Lists the items whose filter has the chars of `typed` in order, in any case.
pub(super) fn ranked(items: &[Completion], typed: &str) -> Vec<usize> {
    let found = items.iter().enumerate().filter(|(_, item)| matched(&item.filter, typed).is_some());
    found.map(|(k, _)| k).collect()
}

/// Whether `a` and `b` are the same char in any case.
fn same(a: char, b: char) -> bool {
    a.to_lowercase().eq(b.to_lowercase())
}

/// The earliest place in `text` of each char of `typed`, in order and in any case.
fn matched(text: &str, typed: &str) -> Option<Vec<usize>> {
    let mut chars = text.chars().enumerate();
    typed.chars().map(|sought| chars.find(|&(_, c)| same(c, sought)).map(|(k, _)| k)).collect()
}

/// The ranked list.
#[derive(Debug, Clone, Default)]
struct Ranking {
    /// The typed part and the items that `found` was ranked from.
    typed: String,
    items: Option<Arc<Vec<Completion>>>,
    found: Arc<Vec<usize>>,
    /// The index into `found` of the chosen item.
    chosen: usize,
    moved: bool,
}

impl Ranking {
    /// Finds the chosen item's index into `found`, panicking when none was found.
    fn place(&self) -> usize {
        self.chosen.min(self.found.len() - 1)
    }
}

/// Ranks the items of the open list.
///
/// The list is closed where:
///
/// - the caret is not in a word that starts at the list's start;
/// - text is selected;
/// - the list was closed at that start;
/// - nothing matches;
/// - the only match is the typed part itself, or the whole word that a pick would replace.
fn open(
    ui: &Ui,
    id: Id,
    editor: &CodeEditor,
    text: &Rope,
    selection: (usize, usize),
) -> Option<Ranking> {
    let completions = editor.completions.as_ref()?;
    let (start, caret) = (completions.start, selection.1);
    let typed = String::from(text.get_slice(start..caret)?);
    let closed = ui.data(|d| d.get_temp::<usize>(id.with("closed")));
    if selection.0 != caret || !typed.chars().all(|c| completions.names(c)) {
        // A closed list may open again once the caret has left its word.
        ui.data_mut(|d| d.remove::<usize>(id.with("closed")));
        return None;
    }
    if closed == Some(start) {
        return None;
    }
    let key = id.with("ranking");
    let mut ranking: Ranking = ui.data(|d| d.get_temp(key)).unwrap_or_default();
    let same = ranking.items.as_ref().is_some_and(|items| Arc::ptr_eq(items, &completions.items));
    if !same || ranking.typed != typed {
        let found = ranked(&completions.items, &typed);
        // New items for the same typed part, such as resolved docs, keep the choice.
        let chosen = if ranking.typed == typed {
            ranking.chosen.min(found.len().saturating_sub(1))
        } else {
            0
        };
        ranking = Ranking {
            moved: ranking.typed != typed,
            typed,
            items: Some(Arc::clone(&completions.items)),
            found: Arc::new(found),
            chosen,
        };
        ui.data_mut(|d| d.insert_temp(key, ranking.clone()));
    }
    let typed = &ranking.typed;
    let word: String =
        typed.chars().chain(text.chars_at(caret).take_while(|c| completions.names(*c))).collect();
    let whole = match ranking.found[..] {
        [only] => {
            let filter = completions.items[only].filter.to_lowercase();
            filter == typed.to_lowercase() || filter == word.to_lowercase()
        }
        _ => false,
    };
    (!ranking.found.is_empty() && !whole).then_some(ranking)
}

/// Handles the list's keys first and gives Ctrl+Space's request and a picked item.
pub(super) fn keys(
    ui: &mut Ui,
    id: Id,
    editor: &CodeEditor,
    text: (&mut Rope, &mut Edits),
    selection: &mut (usize, usize),
) -> (Option<CompletionCause>, Option<usize>) {
    let space = egui::KeyboardShortcut::new(Modifiers::CTRL, Key::Space);
    if ui.input_mut(|i| crate::shortcut::consume(i, &space)) {
        ui.data_mut(|d| d.remove::<usize>(id.with("closed")));
        return (Some(CompletionCause::Invoked), None);
    }
    let opened = open(ui, id, editor, text.0, *selection);
    let (Some(mut ranking), Some(completions)) = (opened, &editor.completions) else {
        return (None, None);
    };
    // A key with a modifier, such as Shift+Down, goes to the text.
    let key = |ui: &mut Ui, key| {
        let plain = egui::KeyboardShortcut::new(Modifiers::NONE, key);
        ui.input_mut(|i| crate::shortcut::consume(i, &plain))
    };
    let count = ranking.found.len();
    let at = ranking.place();
    let step = |by: isize| (at as isize + by).rem_euclid(count as isize) as usize;
    let page = |by: isize| (at as isize + by).clamp(0, count as isize - 1) as usize;
    let moved = match () {
        _ if key(ui, Key::ArrowDown) => Some(step(1)),
        _ if key(ui, Key::ArrowUp) => Some(step(-1)),
        _ if key(ui, Key::PageDown) => Some(page(ROWS as isize)),
        _ if key(ui, Key::PageUp) => Some(page(-(ROWS as isize))),
        _ => None,
    };
    if let Some(chosen) = moved {
        (ranking.chosen, ranking.moved) = (chosen, true);
        ui.data_mut(|d| d.insert_temp(id.with("ranking"), ranking));
    } else if key(ui, Key::Enter) || key(ui, Key::Tab) {
        let k = ranking.found[at];
        pick(ui, id, text, selection, (completions, k));
        return (None, Some(k));
    }
    (None, None)
}

/// Closes an open list on Escape.
///
/// This runs before the text reads its focus, since egui drops that focus on Escape and this function restores it.
pub(super) fn escaped(
    ui: &Ui,
    id: Id,
    editor: &CodeEditor,
    text: &Rope,
    selection: (usize, usize),
) {
    let had = crate::face::focused(ui, id);
    if !had || !ui.input(|i| i.key_pressed(Key::Escape) && i.modifiers.is_none()) {
        return;
    }
    let opened = open(ui, id, editor, text, selection);
    let (Some(_), Some(completions)) = (opened, &editor.completions) else { return };
    ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    ui.data_mut(|d| d.insert_temp(id.with("closed"), completions.start));
    ui.memory_mut(|m| m.request_focus(id));
}

/// Whether the char before `at` is in a comment or a string.
pub(super) fn quiet(runs: &dyn Runs, text: &Rope, at: usize) -> bool {
    let Some(before) = at.checked_sub(1) else { return false };
    let Some(char) = text.get_char(before) else { return false };
    let byte = text.char_to_byte(before);
    runs.runs(text, byte..byte + char.len_utf8()).into_iter().any(|(range, token)| {
        range.contains(&byte)
            && match token {
                Token::Comment | Token::Docstring => true,
                Token::String => !matches!(char, '"' | '\'' | '`'),
                _ => false,
            }
    })
}

/// Previews the rest of the chosen item after the caret.
///
/// The preview is left out where:
///
/// - the item replaces more than the word;
/// - its text does not start with the typed part;
/// - the caret is inside a word.
pub(super) fn typeahead(
    ui: &Ui,
    id: Id,
    editor: &CodeEditor,
    text: &Rope,
    selection: (usize, usize),
) -> Option<Ghost> {
    let ranking = open(ui, id, editor, text, selection)?;
    let completions = editor.completions.as_ref()?;
    if text.get_char(selection.1).is_some_and(|c| completions.names(c)) {
        return None;
    }
    let items = &completions.items;
    let item = &items[ranking.found[ranking.place()]];
    let mut rest = item.insert.chars();
    let starts = ranking.typed.chars().all(|c| rest.next().is_some_and(|r| same(r, c)));
    let rest: String = rest.take_while(|c| *c != '\n').collect();
    (item.before == 0 && starts && !rest.is_empty()).then_some(Ghost {
        at: selection.1,
        text: rest,
        active: None,
    })
}

/// The rest of the choice on one item.
#[derive(Debug, Clone, Copy)]
struct Dwell {
    /// The index of the chosen item.
    item: usize,
    /// The time on egui's clock when the choice came to the item.
    since: f64,
    /// Whether the card has shown since the list opened.
    sticky: bool,
}

/// Draws the list under the caret and gives the chosen and clicked items.
///
/// The docs card first waits for [`DWELL`], and an item without docs hides it.
pub(super) fn show(
    ui: &Ui,
    id: Id,
    editor: &CodeEditor,
    text: (&mut Rope, &mut Edits),
    selection: &mut (usize, usize),
    caret: Rect,
) -> (Option<usize>, Option<usize>) {
    let dwelling = id.with("dwell");
    let focused = ui.memory(|m| m.has_focus(id));
    let opened = open(ui, id, editor, text.0, *selection).filter(|_| focused);
    let (Some(mut ranking), Some(completions)) = (opened, &editor.completions) else {
        ui.data_mut(|d| d.remove::<Dwell>(dwelling));
        return (None, None);
    };
    let items = Arc::clone(&completions.items);
    let t = theme(ui);
    let glyph_width = ui.fonts_mut(|f| f.glyph_width(&FontId::monospace(CODE), ' '));
    let chosen = ranking.place();
    let (margin, pad) = ((t.gap * 0.5).round(), t.gap);
    let lead = KEY_GLYPH + t.gap;
    let measure = |s: &str, size| match s.is_empty() {
        true => 0.0,
        false => ui.fonts_mut(|f| {
            f.layout_no_wrap(s.to_string(), FontId::monospace(size), t.text).size().x
        }),
    };
    // The widest of the first 50 rows, clamped to between 12 and 20 row heights.
    let natural = (ranking.found.iter().take(50))
        .map(|&k| {
            let item = &items[k];
            let detail = match item.detail.is_empty() {
                true => 0.0,
                false => measure(&item.detail, HINT) + t.gap * 2.0,
            };
            measure(&item.label, CODE) + measure(&item.label_detail, CODE) + detail
        })
        .fold(0.0, f32::max);
    let width = (natural + lead + pad * 2.0).clamp(t.row * 12.0, t.row * 20.0).round();
    let rows = ranking.found.len().min(ROWS);
    let height = rows as f32 * t.row + margin * 2.0;
    // The labels line up under the word, and the list goes above the line when there is no room below.
    let typed_chars = ranking.typed.chars().count() as f32;
    let left = caret.left() - typed_chars * glyph_width - lead - pad - margin;
    let screen = ui.ctx().content_rect().shrink(t.gap);
    let below = caret.bottom() + height <= screen.bottom() || caret.top() - height < screen.top();
    let (pivot, at) = match below {
        true => (Align2::LEFT_TOP, pos2(left, caret.bottom())),
        false => (Align2::LEFT_BOTTOM, pos2(left, caret.top())),
    };
    let at = pos2(at.x.min(screen.right() - width - margin * 2.0).max(screen.left()), at.y);
    let frame = crate::popover::framed(ui.style(), t.radius, margin);
    let area = egui::Area::new(id.with("completions"))
        .order(egui::Order::Foreground)
        .default_width(width + margin * 2.0)
        .pivot(pivot)
        .fixed_pos(at);
    let popup = area.show(ui.ctx(), |ui| {
        frame.show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.set_min_width(width);
            let scroll = egui::ScrollArea::vertical()
                .id_salt(id.with("completions scroll"))
                .max_height(rows as f32 * t.row)
                .auto_shrink([false, true]);
            scroll
                .show(ui, |ui| {
                    ui.set_width(width);
                    let mut picked = None;
                    for (place, &k) in ranking.found.iter().enumerate() {
                        let (id, chosen) = (id.with(("row", k)), place == chosen);
                        if row(ui, id, &items[k], &ranking, width, chosen) {
                            picked = Some(k);
                        }
                    }
                    picked
                })
                .inner
        })
    });
    if ranking.moved {
        ranking.moved = false;
        ui.data_mut(|d| d.insert_temp(id.with("ranking"), ranking.clone()));
    }
    let chosen_item = ranking.found[chosen];
    let now = ui.input(|i| i.time);
    let mut dwell = ui.data(|d| d.get_temp::<Dwell>(dwelling));
    let dwell = dwell.get_or_insert(Dwell { item: chosen_item, since: now, sticky: false });
    if dwell.item != chosen_item {
        (dwell.item, dwell.since) = (chosen_item, now);
    }
    let item = &items[chosen_item];
    let documented = !item.doc.trim().is_empty() || item.resolving;
    let rested = now - dwell.since;
    if documented && (dwell.sticky || rested >= DWELL) {
        docs(ui, id, (item, editor.lang), popup.response.rect);
        dwell.sticky = true;
    } else if documented {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(DWELL - rested));
    }
    let dwell = *dwell;
    ui.data_mut(|d| d.insert_temp(dwelling, dwell));
    if let Some(k) = popup.inner.inner {
        pick(ui, id, text, selection, (completions, k));
        ui.memory_mut(|m| m.request_focus(id));
        return (None, Some(k));
    }
    (Some(chosen_item), None)
}

/// Draws the row of `item` and gives whether it was clicked.
fn row(
    ui: &mut Ui,
    id: Id,
    item: &Completion,
    ranking: &Ranking,
    width: f32,
    chosen: bool,
) -> bool {
    let t = theme(ui);
    let (rect, row) = ui.allocate_exact_size(vec2(width, t.row), Sense::click());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    // The caret line's wash does not show on a popover, so a palette's band is used.
    if chosen || row.hovered() {
        let fill = ui.style().interact_selectable(&row, chosen).weak_bg_fill;
        ui.painter().rect_filled(rect, t.radius, fill);
    }
    if chosen && ranking.moved {
        ui.scroll_to_rect(rect, None);
    }
    let (mark, color) = glyph(&t, item.kind);
    let (left, end) = (rect.left() + t.gap, rect.right() - t.gap);
    let cell = Rect::from_min_size(pos2(left, rect.top()), vec2(KEY_GLYPH, t.row));
    match item.kind {
        Some(CompletionKind::Color(color)) => {
            let swatch = Rect::from_center_size(cell.center(), Vec2::splat(super::color::SIDE));
            super::color::swatch(ui.painter(), &t, swatch, color, false);
        }
        _ => _ = crate::glyph::glyph(ui, cell, mark, KEY_GLYPH, color),
    }
    let lead = KEY_GLYPH + t.gap;
    let galley = row_galley(ui, item, &ranking.typed, width - t.gap * 2.0 - lead);
    let at = crate::text::left_center(left + lead, rect.center().y, &galley);
    let fill = ui.visuals().widgets.hovered.weak_bg_fill;
    crate::text::run_on(ui, id, row.hovered(), (at, galley, t.text), (rect, end), fill);
    row.clicked()
}

/// One row's text after its glyph.
///
/// - The chars that match `typed` are semibold in the accent.
/// - A deprecated label is muted and struck through.
/// - The detail is right-aligned where it fits, and follows two gaps after the label otherwise.
fn row_galley(ui: &Ui, item: &Completion, typed: &str, width: f32) -> Arc<egui::Galley> {
    let t = theme(ui);
    let font = FontId::monospace(CODE);
    let label = if item.deprecated { t.muted } else { t.text };
    let format = |font_id, color| TextFormat {
        font_id,
        color,
        strikethrough: if item.deprecated { Stroke::new(1.0, color) } else { Stroke::NONE },
        ..TextFormat::default()
    };
    let face = |hit| match hit {
        true => format(FontId::new(CODE, theme::mono_semibold()), t.accent),
        false => format(font.clone(), label),
    };
    let hits = matched(&item.label, typed).unwrap_or_default();
    let mut job = LayoutJob::default();
    let mut run = String::new();
    let mut hit = false;
    for (k, c) in item.label.chars().enumerate() {
        let here = hits.contains(&k);
        if here != hit && !run.is_empty() {
            job.append(&std::mem::take(&mut run), 0.0, face(hit));
        }
        (hit, run) = (here, run + c.encode_utf8(&mut [0; 4]));
    }
    job.append(&run, 0.0, face(hit));
    if !item.label_detail.is_empty() {
        job.append(&item.label_detail, 0.0, TextFormat::simple(font.clone(), t.muted));
    }
    if !item.detail.is_empty() {
        let so_far = ui.fonts_mut(|f| f.layout_job(job.clone())).size().x;
        let detail = FontId::monospace(HINT);
        let detail_galley =
            ui.fonts_mut(|f| f.layout_no_wrap(item.detail.clone(), detail.clone(), t.subtle));
        let room = width - so_far - detail_galley.size().x;
        let start = job.text.len();
        job.text.push_str(&item.detail);
        job.sections.push(LayoutSection {
            leading_space: room.max(t.gap * 2.0),
            wrap_indent: 0.0,
            byte_range: egui::text::ByteIndex(start)..egui::text::ByteIndex(job.text.len()),
            format: TextFormat::simple(detail, t.subtle),
        });
    }
    job.wrap.max_width = f32::INFINITY;
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Draws the docs card of `item` next to `list` or under it.
fn docs(ui: &Ui, id: Id, (item, lang): (&Completion, Option<Lang>), list: Rect) {
    let t = theme(ui);
    let screen = ui.ctx().content_rect().shrink(t.gap);
    let margin = t.gap * 1.5;
    let gap = t.gap;
    let (right, left) = (screen.right() - list.right() - gap, list.left() - screen.left() - gap);
    let room = right.max(left);
    let (at, outer, pivot) = if room >= t.row * 10.0 {
        let outer = room.min(t.row * 18.0 + margin * 2.0);
        match right >= left {
            true => (pos2(list.right() + gap, list.top()), outer, Align2::LEFT_TOP),
            // A card may be narrower than `outer`, so it is pinned by its right edge.
            false => (pos2(list.left() - gap, list.top()), outer, Align2::RIGHT_TOP),
        }
    } else {
        let outer = (t.row * 18.0 + margin * 2.0).min(screen.width());
        (pos2(list.left(), list.bottom() + gap), outer, Align2::LEFT_TOP)
    };
    let placeholder = |ui: &mut Ui| resolving(ui, ui.available_width().min(t.row * 18.0));
    let card = Card {
        head: Some((item.detail.as_str(), lang)).filter(|(detail, _)| !detail.trim().is_empty()),
        body: Some(item.doc.as_str()).filter(|doc| !doc.trim().is_empty()),
        placeholder: item.doc.trim().is_empty().then_some(&placeholder as &dyn Fn(&mut Ui)),
        ..Card::default()
    };
    let docs = id.with("completion docs");
    egui::Area::new(docs)
        .order(egui::Order::Foreground)
        .default_width(outer)
        .fixed_pos(at)
        .pivot(pivot)
        .interactable(true)
        .show(ui.ctx(), |ui| {
            // An area keeps last frame's size, so the room is set again.
            ui.set_max_size(vec2(outer, screen.bottom() - at.y));
            crate::card::show(ui, docs.with(&item.label), &card);
        });
}

/// The docs card's placeholder while the docs are resolved.
fn resolving(ui: &mut Ui, width: f32) {
    let t = theme(ui);
    for part in [0.6, 0.9, 0.6] {
        let (rect, _) = ui.allocate_exact_size(vec2(width, t.gap * 2.0), Sense::hover());
        let bar = Rect::from_min_size(rect.left_center() - vec2(0.0, 4.0), vec2(width * part, 8.0));
        ui.painter().rect_filled(bar, t.radius, t.line);
    }
    let (rule, _) = ui.allocate_exact_size(vec2(width, t.gap), Sense::hover());
    ui.painter().hline(rule.x_range(), rule.center().y, Stroke::new(1.0, t.line));
    let (foot, _) = ui.allocate_exact_size(vec2(width, t.row), Sense::hover());
    let spinner =
        Rect::from_min_size(foot.left_center() - vec2(0.0, SMALL / 2.0), Vec2::splat(SMALL));
    crate::spinner::ring(ui, spinner, t.accent, None);
    let words =
        ui.painter().layout_no_wrap("Resolving…".into(), FontId::proportional(SMALL), t.subtle);
    let at = pos2(spinner.right() + t.gap, foot.center().y - words.size().y / 2.0);
    ui.painter().galley(at, words, t.subtle);
}

/// Types item `k` over the word and closes the list.
fn pick(
    ui: &Ui,
    id: Id,
    text: (&mut Rope, &mut Edits),
    selection: &mut (usize, usize),
    (completions, k): (&Completions, usize),
) {
    let item = &completions.items[k];
    let rest = text.0.chars_at(selection.1).take_while(|c| completions.names(*c)).count();
    let from = completions.start.saturating_sub(item.before);
    let caret = put(text, from..selection.1 + rest, item.insert.as_str());
    *selection = (caret, caret);
    ui.data_mut(|d| {
        d.insert_temp(id.with("closed"), completions.start);
        d.remove::<Ranking>(id.with("ranking"));
    });
}

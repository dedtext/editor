//! Rows of a file tree, with their marks, tags and carets, and the checkbox rows of a list.

use crate::band::{self, Tab};
use crate::button::TallyKind;
use crate::layout::{allocate_row, ground_row, square};
use crate::text::{baseline, left_center, one_line};
use crate::theme::{HINT, SMALL, TAG};
use crate::{icon, squiggle, theme};
use egui::style::ScrollAnimation;
use egui::text::TextFormat;
use egui::{
    Color32, CornerRadius, FontFamily, FontId, Frame, Rect, Response, Sense, Stroke, Ui, Vec2,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// A folder.
    Folder { open: Option<bool> },
    /// A file.
    File { tag: Option<Tag> },
}

/// The mark on the corner of a file's glyph that tells its kind, in the hue of that kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag {
    pub mark: Mark,
    pub hue: crate::Hue,
}

/// The mark that a [`Tag`] shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// A few letters, such as `rs`.
    Text(&'static str),
    /// An [`icon`], such as a wrench for a settings file.
    Glyph(&'static str),
    /// A symbol in the font of a [`Mark::Text`], such as `∀`, set larger and placed by its ink as a [`Mark::Glyph`] is.
    Symbol(&'static str),
    /// A two-colored `+–` in the font of a [`Mark::Text`].
    ///
    /// Its plus is in the color of what a diff adds, and its minus in the color of what a diff removes.
    Diff,
}

impl Entry {
    /// The glyph that leads its row in a tree, and a file's tab.
    pub fn glyph(self) -> &'static str {
        match self {
            Entry::Folder { open: Some(true) } => icon::FOLDER_OPEN,
            Entry::Folder { .. } => icon::FOLDER,
            Entry::File { .. } => icon::FILE,
        }
    }
}

/// Marks a tree row as the file that the page shows or as a selected row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Highlight {
    None,
    Active,
    /// A selected row.
    Selected {
        active: bool,
    },
}

impl Highlight {
    fn active(self) -> bool {
        matches!(self, Highlight::Active | Highlight::Selected { active: true })
    }
}

/// The counts of each [`TallyKind`] in order, the unsaved dot and the strike that an [`entry`] bears.
#[derive(Debug, Clone, Copy, Default)]
pub struct Marks {
    pub counts: [usize; 3],
    pub unsaved: bool,
    /// Whether the file was deleted.
    pub removed: bool,
    /// Whether git ignores the file or folder.
    pub ignored: bool,
    /// Whether the folder may not be read.
    pub locked: bool,
    /// The matches of a find in the workspace.
    pub found: usize,
}

impl Marks {
    /// Combines the marks of rows marked `self` and `other`.
    pub fn and(self, other: Marks) -> Marks {
        Marks {
            counts: std::array::from_fn(|k| self.counts[k] + other.counts[k]),
            unsaved: self.unsaved || other.unsaved,
            removed: self.removed || other.removed,
            ignored: self.ignored,
            locked: self.locked,
            found: self.found + other.found,
        }
    }
}

/// A file tree row `depth` folders deep.
///
/// A folder's `name` of several folders is a chain of lone folders, whose slashes are subtle. It returns, for each
/// leading folder, the span of its name and slash, so that a click or a drop there may act on that folder. The whole
/// name of an ignored row is subtle.
///
/// Its name is squiggled in `danger` for its errors.
///
/// A `locked` folder has a lock on the corner of its glyph.
///
/// A `removed` file is muted and struck through, and an unsaved one is in italics. An `ignored` file or folder is subtle.
///
/// A [`Highlight::Active`] row is the file on the page, banded in the raised color apart from a
/// [`Highlight::Selected`] row's tint of the accent. The glyph of an active row is in the color of the glyph of its
/// [`Tab`], and other glyphs are muted. The caller decides what its clicks do.
pub fn entry(
    ui: &mut Ui,
    highlight: Highlight,
    depth: usize,
    entry: Entry,
    name: &str,
    Marks { counts, unsaved, removed, ignored, locked, found }: Marks,
) -> (Response, Vec<Rect>) {
    let t = theme(ui);
    let selected = matches!(highlight, Highlight::Selected { .. });
    let (rect, response) = allocate_row(ui, Sense::click());
    let visuals = ui.style().interact_selectable(&response, selected);
    let ground = if selected || response.hovered() {
        Some(visuals.weak_bg_fill)
    } else {
        (highlight == Highlight::Active).then(|| t.raised())
    };
    let band = ground_row(ui, rect, ground);
    let color = if ignored { t.subtle } else { visuals.text_color() };
    let under = ground.unwrap_or(ui.visuals().panel_fill);
    let tone = if highlight.active() { t.text } else { t.muted };
    let x = glyphs(ui, rect, depth, (entry, tone, locked), under);
    let cell = t.cell();
    // The dot tucks into the lane where the marks clear the scroll bar, a small gap from the bar at rest. The lane stays
    // without a dot.
    let (radius, edge) = (dot_radius(ui), dot_edge(ui, band));
    if unsaved {
        dot(ui, egui::pos2(edge - radius, rect.center().y), color);
    }
    let mut right = edge - (radius * 2.0 + t.gap);
    let tallies = counts[1..].iter().copied().zip(TallyKind::ALL[1..].iter().map(|k| k.glyph(&t)));
    let finds = (icon::MAGNIFYING_GLASS, t.muted);
    for (count, (glyph, color)) in std::iter::once((found, finds)).chain(tallies.rev()) {
        if count == 0 {
            continue;
        }
        let font = FontId::new(SMALL, FontFamily::Monospace);
        let count = ui.painter().layout_no_wrap(count.to_string(), font, color);
        right -= count.size().x;
        ui.painter().galley(left_center(right, rect.center().y, &count), count, color);
        right -= t.gap + cell;
        crate::glyph::glyph(ui, square(right, rect.center().y, cell), glyph, SMALL, color);
        right -= t.gap;
    }
    let mut format = TextFormat::simple(FontId::proportional(HINT), color);
    let folder = matches!(entry, Entry::Folder { .. });
    format.italics = !folder && unsaved;
    if removed && !folder {
        format.color = t.muted;
        format.strikethrough = Stroke::new(1.0, t.muted);
    }
    let lead = if folder { name.rfind('/').map_or(0, |at| at + 1) } else { 0 };
    let subtle = TextFormat { color: t.subtle, ..format.clone() };
    let mut job = egui::text::LayoutJob::default();
    for folder in name[..lead].split_terminator('/') {
        job.append(folder, 0.0, format.clone());
        job.append("/", 0.0, subtle.clone());
    }
    job.append(&name[lead..], 0.0, format);
    job.sections.retain(|s| !s.byte_range.is_empty());
    let galley = ui.painter().layout_job(job);
    let size = galley.size();
    let at = egui::pos2(x, rect.center().y - size.y * 0.5);
    let x_at = |chars: usize| at.x + galley.pos_from_cursor(egui::text::CCursor::new(chars)).left();
    let slashes = name[..lead].chars().enumerate().filter(|&(_, c)| c == '/').map(|(at, _)| at);
    let starts = std::iter::once(0).chain(slashes.clone().map(|at| at + 1));
    let span = |(start, slash): (usize, usize)| {
        let x = egui::Rangef::new(x_at(start), x_at(slash + 1)).expand(t.gap * 0.25);
        Rect::from_x_y_ranges(x, rect.y_range())
    };
    let leading = starts.zip(slashes).map(span).collect();
    // A proportional name has deeper descenders and less room under them than the editor's monospace line, so the wave
    // sits low enough to clear them and keep the editor's gap.
    let under = at.y + size.y + 2.7;
    // A name is cut at the pane's edge, or before its counts, and is whole under the pointer above what is beside it.
    let tallied = found > 0 || counts[1..].iter().any(|&count| count > 0);
    let end = if tallied || unsaved { right } else { band.right() };
    if response.hovered() && at.x + size.x > end {
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, response.id));
        // The fill starts under the name, so that it covers the pane's border and scroll bar too. A selected row's
        // tint is see-through, so the fill lays it over the pane's ground to hide them.
        let run = band.with_min_x(at.x.min(end)).with_max_x(at.x + size.x + t.gap * 0.5);
        let fill = ui.visuals().panel_fill.blend(visuals.weak_bg_fill);
        painter.rect_filled(run, CornerRadius::ZERO, fill);
        painter.galley(at, galley, color);
        if counts[0] > 0 {
            squiggle::under(&painter, at.x, at.x + size.x, under, t.danger);
        }
    } else {
        let painter = ui.painter().with_clip_rect(band.with_max_x(end));
        painter.galley(at, galley, color);
        if counts[0] > 0 {
            let width = (end - at.x).min(size.x).max(0.0);
            squiggle::under(&painter, at.x, at.x + width, under, t.danger);
        }
    }
    (response, leading)
}

/// The muted row under the files of a folder that says what the tree leaves out of the folder.
///
/// Its text starts where the glyph of an [`entry`] at `depth` starts, so that it does not read as the name of a file.
pub fn entry_note(ui: &mut Ui, depth: usize, text: &str) -> Response {
    let t = theme(ui);
    let bearing = (t.cell() - ink_width(ui, icon::FILE)) * 0.5;
    let inset = level_left(&t, 0.0, depth + 1) + bearing;
    note_row(ui, inset, text, false)
}

/// Draws the header of a section of a tree, such as a folder of the workspace.
///
/// The ink of the name starts where the ink of a closed caret on the folder's first level starts, and the caret of the
/// fold hangs a gap before it. The header is banded under the pointer and while `selected`, as an [`entry`] is, and the
/// caller decides what its clicks and drags do. They are sensed as `id`, which a drag that lifts the header names.
/// A hairline runs along its top across the pane, unless the header is `first` in the tree, whose top is the hairline
/// under the [`band_filter`](band::band_filter).
pub fn section(
    ui: &mut Ui,
    id: egui::Id,
    name: &str,
    selected: bool,
    open: bool,
    first: bool,
) -> Response {
    let t = theme(ui);
    let (rect, _) = allocate_row(ui, Sense::hover());
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let ground = (selected || response.hovered())
        .then(|| ui.style().interact_selectable(&response, selected).weak_bg_fill);
    let band = ground_row(ui, rect, ground);
    let mut format = TextFormat::simple(FontId::new(SMALL, theme::semibold()), t.muted);
    format.extra_letter_spacing = 0.6;
    let job = egui::text::LayoutJob::single_section(name.to_uppercase(), format);
    let galley = ui.painter().layout_job(job);
    let x = section_lead(ui, (rect, band), open, first);
    let at = left_center(x - bearing(&galley), rect.center().y, &galley);
    ui.painter().with_clip_rect(band).galley(at, galley, t.muted);
    response
}

/// Draws a [`section`]'s header whose name is typed in a box like the box of [`naming`].
pub fn section_naming(
    ui: &mut Ui,
    (name, selected): (&mut String, std::ops::Range<usize>),
    (open, first): (bool, bool),
    blocked: bool,
) -> Option<bool> {
    let (rect, row) = allocate_row(ui, Sense::hover());
    let band = ground_row(ui, rect, None);
    let x = section_lead(ui, (rect, band), open, first);
    name_box(ui, (rect, x, row.id), (name, selected), blocked, FontFamily::Proportional)
}

/// Paints the hairline and the caret of a [`section`], and returns where the ink of its name starts.
fn section_lead(ui: &Ui, (rect, band): (Rect, Rect), open: bool, first: bool) -> f32 {
    let t = theme(ui);
    // A hairline parts each folder from the rows above it.
    if !first {
        ui.painter().hline(band.x_range(), band.top() + 0.5, Stroke::new(1.0, t.line));
    }
    let (middle, x) = hang(ui, rect);
    let fold = Rect::from_center_size(middle, Vec2::splat(t.group_caret()));
    crate::glyph::glyph(ui, fold, caret(open), SMALL, t.muted);
    x
}

/// The muted row under a tree's last [`section`] that says why it is empty.
///
/// Its text starts where the header's name starts, and is cut at the pane's edge.
pub fn placeholder(ui: &mut Ui, text: &str) -> Response {
    note_row(ui, caret_inset(ui), text, false)
}

/// Shows a [`placeholder`] after a muted ring once a load has gone on for `delay`.
///
/// A load that ends sooner shows an empty row, so that a quick one does not flash.
pub fn placeholder_loading(ui: &mut Ui, text: &str, delay: std::time::Duration) -> Response {
    let shows = crate::spinner::waited(ui, ui.scope_id().with(("loading", text)), delay);
    match shows {
        true => note_row(ui, caret_inset(ui), text, true),
        false => allocate_row(ui, Sense::hover()).1,
    }
}

fn note_row(ui: &mut Ui, inset: f32, text: &str, ringed: bool) -> Response {
    let t = theme(ui);
    let (rect, response) = allocate_row(ui, Sense::hover());
    let mut x = rect.left() + inset;
    if ringed {
        crate::spinner::ring(ui, square(x, rect.center().y, SMALL), t.muted, None);
        x += SMALL + t.gap * 0.5;
    }
    let format = TextFormat::simple(FontId::proportional(HINT), t.muted);
    let galley = one_line(ui, text, format);
    let at = left_center(x - bearing(&galley), rect.center().y, &galley);
    // Cut at the pane's edge, it runs on in place under the pointer.
    let fill = ui.visuals().panel_fill;
    crate::text::run_on(
        ui,
        response.id,
        response.hovered(),
        (at, galley, t.muted),
        (rect, rect.right()),
        fill,
    );
    response
}

/// Places a glyph that hangs before the name of a [`section`] in the row `rect`.
///
/// The glyph centers on the middle of the section's caret, where an open caret's ink ends a gap before the name.
/// It returns that middle and the x where the ink of the name starts.
fn hang(ui: &Ui, rect: Rect) -> (egui::Pos2, f32) {
    let t = theme(ui);
    let x = rect.left() + caret_inset(ui);
    (egui::pos2(x - t.gap - ink_width(ui, caret(true)) * 0.5, rect.center().y), x)
}

/// Places the glyph of a [`tab_row`] under the start of a [`section`]'s name.
///
/// It returns the glyph's cell and the x where the title starts, which is the same for every glyph.
fn tab_lead(ui: &Ui, rect: Rect, glyph: &str) -> (Rect, f32) {
    let t = theme(ui);
    let (_, x) = hang(ui, rect);
    let cell = t.cell();
    let ink = ink_width(ui, glyph);
    let ink = if ink > 0.0 { ink.min(cell) } else { cell };
    let middle = egui::pos2(x + ink * 0.5, rect.center().y);
    (Rect::from_center_size(middle, Vec2::splat(cell)), x + cell + t.gap * 0.5)
}

/// The distance from a row's edge to the ink of a closed first-level caret.
///
/// `glyphs` centers a row's caret by its ink in a glyph's cell.
pub(crate) fn caret_inset(ui: &Ui) -> f32 {
    let t = theme(ui);
    let cell = t.cell();
    t.gap * 0.5 + root_inset(&t) + (cell - ink_width(ui, caret(false))) * 0.5
}

/// Measures the width of the ink of `glyph` at the size of a tree's glyphs.
fn ink_width(ui: &Ui, glyph: &str) -> f32 {
    let font = FontId::new(SMALL, theme::icons());
    let galley = ui.painter().layout_no_wrap(glyph.to_owned(), font, Color32::PLACEHOLDER);
    crate::glyph::ink(&galley).width()
}

/// Measures how far the ink of `galley` starts past its left edge.
fn bearing(galley: &egui::Galley) -> f32 {
    let ink = crate::glyph::ink(galley);
    if ink.is_positive() { ink.left() } else { 0.0 }
}

fn dot_radius(ui: &Ui) -> f32 {
    ((theme(ui).row * 0.7).round() * 0.2).round()
}

/// Measures where the unsaved dot of the row `band` ends before the scroll bar at rest.
fn dot_edge(ui: &Ui, band: Rect) -> f32 {
    let scroll = ui.spacing().scroll;
    band.right() - scroll.bar_outer_margin - scroll.floating_width - BAR_GAP
}

/// Paints the dot that marks a dirty [`Tab`] or an unsaved [`entry`].
pub(crate) fn dot(ui: &Ui, at: egui::Pos2, color: Color32) {
    ui.painter().circle_filled(at, dot_radius(ui), color);
}

/// The space in points between an [`entry`]'s unsaved dot and the scroll bar at rest.
const BAR_GAP: f32 = 2.0;

/// The space between two pluses in a row in a tag, in points.
const PLUS_GAP: f32 = 0.25;

/// The distance in points that a letter of a tag is pulled toward a plus after it.
const PLUS_KERN: f32 = 0.5;

/// The space in points between the brackets of a `<>`.
const BRACKET_GAP: f32 = 0.75;

/// The points by which a plus is set smaller than a tag's letters.
const PLUS_SHRINK: f32 = 1.0;

/// The width in points of two letters of a tag, in which a narrower mark is centered.
const TAG_SLOT: f32 = 6.25;

/// The size in points by which a [`Mark::Symbol`] is set larger than the letters of a tag.
const SYMBOL_GROWTH: f32 = 2.0;

/// Paints `tag` over the bottom right of a file glyph's `ink`.
pub(crate) fn tag(ui: &Ui, ink: Rect, tag: Tag, ground: Color32) {
    let t = theme(ui);
    let ground = ui.visuals().panel_fill.blend(ground);
    let corner = ink.right_bottom() + Vec2::new(2.0, 1.0);
    let color = t.hues.of(tag.hue);
    let letters = FontId::new(TAG, theme::mono_semibold());
    let galley = match tag.mark {
        Mark::Text(text) => {
            let mut job = egui::text::LayoutJob::default();
            let mut previous = None;
            for c in text.chars() {
                let mut format = TextFormat::simple(letters.clone(), color);
                if c == '+' {
                    format.font_id.size -= PLUS_SHRINK;
                    format.valign = egui::Align::Center;
                }
                // A plus fills its cell in the mono font, so two pluses in a row touch, and a letter before one stands
                // apart. Each is evened out. The space goes before each letter because egui spaces letters only within
                // a section, and each letter here is a section of its own.
                let space = match (previous, c) {
                    (Some('+'), '+') => PLUS_GAP,
                    (Some(_), '+') => -PLUS_KERN,
                    (Some('<'), '>') => BRACKET_GAP,
                    _ => 0.0,
                };
                job.append(c.encode_utf8(&mut [0; 4]), space, format);
                previous = Some(c);
            }
            ui.painter().layout_job(job)
        }
        // A glyph is a point larger than the letters.
        Mark::Glyph(glyph) => {
            let font = FontId::new(TAG + 1.0, theme::icons());
            ui.painter().layout_no_wrap(glyph.to_owned(), font, color)
        }
        Mark::Symbol(symbol) => {
            let font = FontId::new(TAG + SYMBOL_GROWTH, theme::mono_semibold());
            ui.painter().layout_no_wrap(symbol.to_owned(), font, color)
        }
        Mark::Diff => {
            let mut job = egui::text::LayoutJob::default();
            job.append("+", 0.0, TextFormat::simple(letters.clone(), t.success));
            // The minus is an en dash, since the font's hyphen is shorter than the bar of its plus.
            job.append("\u{2013}", 0.0, TextFormat::simple(letters.clone(), t.danger));
            ui.painter().layout_job(job)
        }
    };
    let shape = crate::glyph::ink(&galley);
    // Letters stand on their baseline at the corner so that a descender hangs below it. A glyph or a symbol is about
    // twice as tall as a letter, so it is centered on the middle of a lowercase letter, or it would ride high.
    let top = match tag.mark {
        Mark::Text(_) | Mark::Diff => corner.y - baseline(&galley).unwrap_or(shape.max.y),
        Mark::Glyph(_) | Mark::Symbol(_) => {
            let x = ui.painter().layout_no_wrap("x".to_owned(), letters, color);
            let x_height = baseline(&x).unwrap_or(0.0) - crate::glyph::ink(&x).min.y;
            corner.y - x_height * 0.5 - shape.center().y
        }
    };
    let inset = ((TAG_SLOT - shape.width()) / 2.0).max(0.0);
    let at = egui::pos2(corner.x - inset - shape.max.x, top);
    ui.painter().rect_filled(shape.translate(at.to_vec2()).expand(1.0), 1.0, ground);
    ui.painter().galley(at, galley, color);
}

/// Paints an [`entry`]'s caret and its glyph in `tone`, and returns where its name starts.
fn glyphs(
    ui: &Ui,
    rect: Rect,
    depth: usize,
    (entry, tone, locked): (Entry, Color32, bool),
    ground: Color32,
) -> f32 {
    let t = theme(ui);
    // A glyph's cell, square at the row's height less its padding.
    let cell = t.cell();
    let mut x = level_left(&t, rect.left(), depth);
    // A file's caret cell is empty.
    let carets = match entry {
        Entry::Folder { open } => open.map(caret),
        Entry::File { .. } => None,
    };
    if let Some(caret) = carets {
        crate::glyph::glyph(ui, square(x, rect.center().y, cell), caret, SMALL, t.muted);
    }
    x += cell;
    let ink = crate::glyph::glyph(ui, square(x, rect.center().y, cell), entry.glyph(), SMALL, tone);
    let lock = Tag { mark: Mark::Glyph(icon::LOCK_SIMPLE), hue: crate::Hue::Text };
    let corner = match entry {
        Entry::Folder { .. } => locked.then_some(lock),
        Entry::File { tag } => tag,
    };
    if let Some(label) = corner {
        tag(ui, ink, label, ground);
    }
    rect.left() + label_inset(ui, depth)
}

/// Paints the [`entry`] of `row`, `depth` folders deep.
///
/// It lies on the selected rows' ground, at a row's height and a gap wider than its glyph and name on each side.
/// It moves by `delta` from the row, and further right where the pointer would otherwise be past its end.
pub(crate) fn lifted_entry(
    ui: &Ui,
    id: egui::Id,
    (row, depth): (Rect, usize),
    (entry, name): (Entry, &str),
    (delta, pointer): (Vec2, egui::Pos2),
    opacity: f32,
) -> Rect {
    let t = theme(ui);
    let cell = t.cell();
    // The glyph keeps its place in the row, and the name starts where the row's name starts.
    let glyph = level_left(&t, row.left(), depth + 1);
    let selection = ui.visuals().selection;
    let font = FontId::proportional(HINT);
    let galley = ui.painter().layout_no_wrap(name.to_owned(), font, selection.stroke.color);
    let width = t.gap + cell + t.gap * 0.5 + galley.size().x + t.gap;
    let rect = Rect::from_min_size(egui::pos2(glyph - t.gap, row.top()), Vec2::new(width, t.row));
    let past = (pointer.x + t.gap - (rect.right() + delta.x)).max(0.0);
    let layer = egui::LayerId::new(egui::Order::Tooltip, id);
    let builder = egui::UiBuilder::new().layer_id(layer).max_rect(rect);
    let mut ui = Ui::new(ui.ctx().clone(), id.with("lifted"), builder);
    ui.set_clip_rect(ui.ctx().content_rect());
    ui.set_opacity(opacity);
    let ground = ui.visuals().panel_fill.blend(selection.bg_fill);
    ui.painter().rect_filled(rect, CornerRadius::ZERO, ground);
    let ink = crate::glyph::glyph(
        &ui,
        square(glyph, rect.center().y, cell),
        entry.glyph(),
        SMALL,
        t.muted,
    );
    if let Entry::File { tag: Some(label) } = entry {
        tag(&ui, ink, label, selection.bg_fill);
    }
    let at = left_center(glyph + cell + t.gap * 0.5, rect.center().y, &galley);
    ui.painter().galley(at, galley, selection.stroke.color);
    let shift = egui::emath::TSTransform::from_translation(delta + Vec2::new(past, 0.0));
    ui.ctx().transform_layer_shapes(layer, shift);
    shift * rect
}

/// An [`entry`] whose name is typed in a box in its place.
///
/// The box takes the focus as it is first drawn, with the chars `selected` of `name` selected. While `blocked` the box
/// is outlined in `danger`, and Enter keeps the box focused. It returns `Some(true)` once Enter is pressed,
/// and `Some(false)` once the box loses the focus otherwise.
pub fn naming(
    ui: &mut Ui,
    depth: usize,
    entry: Entry,
    (name, selected): (&mut String, std::ops::Range<usize>),
    blocked: bool,
) -> Option<bool> {
    let t = theme(ui);
    let (rect, row) = allocate_row(ui, Sense::hover());
    let x = glyphs(ui, rect, depth, (entry, t.muted, false), ui.visuals().panel_fill);
    name_box(ui, (rect, x, row.id), (name, selected), blocked, FontFamily::Proportional)
}

/// Draws a terminal's [`tab_row`] whose title is typed in a box like the box of [`naming`].
pub fn terminal_naming(ui: &mut Ui, glyph: &str, title: &mut String) -> Option<bool> {
    let t = theme(ui);
    let (rect, row) = allocate_row(ui, Sense::hover());
    let (cell, x) = tab_lead(ui, rect, glyph);
    crate::glyph::glyph(ui, cell, glyph, SMALL, t.muted);
    let all = title.chars().count();
    name_box(ui, (rect, x, row.id), (title, 0..all), false, theme::terminal_title())
}

/// Draws the box of a name typed in `family` in the row `rect` from `x`, and gives the outcome of [`naming`].
fn name_box(
    ui: &mut Ui,
    (rect, x, id): (Rect, f32, egui::Id),
    (name, selected): (&mut String, std::ops::Range<usize>),
    blocked: bool,
    family: FontFamily,
) -> Option<bool> {
    let t = theme(ui);
    let inset = crate::face::inset(ui);
    let boxed = Rect::from_min_max(egui::pos2(x - f32::from(inset.left), rect.top()), rect.max);
    let stroke = egui::Stroke::new(1.0, if blocked { t.danger } else { t.accent });
    ui.painter().rect(boxed, t.radius, t.sunken, stroke, egui::StrokeKind::Inside);
    // The edit's width is its text's, inside the margin, so that the box it fills is exactly `boxed`.
    let width = boxed.width() - f32::from(inset.left + inset.right);
    let edit = crate::face::edit(ui, name, "", width).font(FontId::new(HINT, family));
    let edit = edit.frame(Frame::NONE.inner_margin(inset));
    let id = id.with("naming");
    let typed = ui.put(boxed, edit.id(id));
    // Focused and selected once, as it is first drawn, so what is typed after is not selected again.
    let begun = id.with("begun");
    if !ui.data(|d| d.get_temp::<bool>(begun).unwrap_or_default()) {
        ui.data_mut(|d| d.insert_temp(begun, true));
        typed.request_focus();
        crate::face::select_chars(ui.ctx(), id, (selected.start, selected.end));
    }
    if !typed.lost_focus() {
        return None;
    }
    let entered = ui.input(|i| i.key_pressed(egui::Key::Enter));
    if entered && blocked {
        typed.request_focus();
        return Some(true);
    }
    ui.data_mut(|d| d.remove::<bool>(begun));
    Some(entered)
}

/// Picks a fold's caret.
pub(crate) fn caret(open: bool) -> &'static str {
    if open { icon::CARET_DOWN } else { icon::CARET_RIGHT }
}

/// Measures how far a tree's first level is inset.
fn root_inset(t: &theme::Theme) -> f32 {
    t.group_caret() - t.gap
}

/// Measures where a caret's cell starts `depth` levels deep in a tree row whose edge is at `left`.
pub(crate) fn level_left(t: &theme::Theme, left: f32, depth: usize) -> f32 {
    left + t.gap * 0.5 + root_inset(t) + depth as f32 * t.cell()
}

/// Returns the distance from a tree row's edge to the start of the name of an [`entry`] `depth` folders deep.
pub(crate) fn label_inset(ui: &Ui, depth: usize) -> f32 {
    let t = theme(ui);
    t.gap + root_inset(&t) + (depth + 2) as f32 * t.cell()
}

/// A row of a [`check`] list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Check<'a> {
    pub name: &'a str,
    /// Whether its box is checked.
    pub checked: Option<bool>,
    /// The folders above the row and the tree entry that the row shows, in a tree.
    pub entry: Option<(usize, Entry)>,
}

/// Draws a row of a checked list with a box before its name.
///
/// The row has a tree row's height, band and arrow. Its box is quiet while unchecked. Checked, the box is tinted and
/// edged with the accent as `primary` is and bears a tick. Partly checked, the box bears a bar.
/// A click on a partly checked box checks it. The name is set as a palette's row sets a path, with its folder in
/// `subtle`, and it recedes to `muted` while unchecked. A name too long for the row is cut and runs on under the pointer.
///
/// A row of a tree draws the [`entry`] row's caret, glyph and tag after its box, and a click on the caret folds it.
pub(crate) fn check(ui: &mut Ui, row: &mut Check) -> Response {
    let t = theme(ui);
    let (rect, mut response) = allocate_row(ui, Sense::click());
    let side = (t.row * 0.625).round();
    let tick = square(rect.left() + t.gap, rect.center().y, side);
    let tree = Rect::from_x_y_ranges(tick.right() - root_inset(&t).., rect.y_range());
    // The caret's lane runs from the box to the folder's glyph.
    let cell = t.cell();
    let caret = |depth| tick.right()..tree.left() + label_inset(ui, depth) - cell - t.gap * 0.5;
    let pointer = response.interact_pointer_pos();
    if response.clicked() {
        match &mut row.entry {
            Some((depth, Entry::Folder { open: Some(open) }))
                if pointer.is_some_and(|at| caret(*depth).contains(&at.x)) =>
            {
                *open = !*open;
            }
            _ => row.checked = Some(row.checked != Some(true)),
        }
        response.mark_changed();
    }
    if response.gained_focus() {
        response.scroll_to_me_animation(None, ScrollAnimation::none());
    }
    let visuals = ui.style().interact_selectable(&response, false);
    let lit = response.hovered() || response.has_focus();
    ground_row(ui, rect, lit.then_some(visuals.weak_bg_fill));
    tick_box(ui, tick, row.checked, lit);
    let x = match row.entry {
        Some((depth, entry)) => {
            let ground = if lit { t.sunken.blend(visuals.weak_bg_fill) } else { t.sunken };
            glyphs(ui, tree, depth, (entry, t.muted, false), ground)
        }
        None => tick.right() + t.gap,
    };
    let color = if row.checked == Some(false) { t.muted } else { t.text };
    let name = row.name;
    let (folder, file) = name.rsplit_once('/').map_or(("", name), |(f, n)| (f, n));
    let mut job = egui::text::LayoutJob::default();
    let font = FontId::proportional(HINT);
    if !folder.is_empty() {
        job.append(folder, 0.0, TextFormat::simple(font.clone(), t.subtle));
        job.append("/", 0.0, TextFormat::simple(font.clone(), t.subtle));
    }
    job.append(file, 0.0, TextFormat::simple(font, color));
    let galley = ui.painter().layout_job(job);
    let at = left_center(x, rect.center().y, &galley);
    let end = rect.right() - t.gap;
    let line = (at, galley, color);
    crate::text::run_on(
        ui,
        response.id,
        response.hovered(),
        line,
        (rect, end),
        visuals.weak_bg_fill,
    );
    let checked = row.checked == Some(true);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), checked, name)
    });
    response
}

/// Paints the box `tick` of a row, checked, unchecked or with a bar where `checked` is none.
fn tick_box(ui: &Ui, tick: Rect, checked: Option<bool>, lit: bool) {
    let t = theme(ui);
    let corner = CornerRadius::same(t.radius.min(3));
    let tint = if lit { t.tint_hover(t.accent) } else { t.tint(t.accent) };
    match checked {
        Some(false) => {
            let stroke = Stroke::new(1.0, if lit { t.muted } else { t.subtle });
            ui.painter().rect_stroke(tick, corner, stroke, egui::StrokeKind::Inside);
        }
        checked => {
            let stroke = Stroke::new(1.0, t.accent);
            ui.painter().rect(tick, corner, tint, stroke, egui::StrokeKind::Inside);
            match checked {
                Some(_) => _ = crate::glyph::glyph(ui, tick, icon::CHECK, SMALL, t.accent),
                None => {
                    let bar =
                        Rect::from_center_size(tick.center(), Vec2::new(tick.width() * 0.5, 1.5));
                    ui.painter().rect_filled(bar, CornerRadius::ZERO, t.accent);
                }
            }
        }
    }
}

/// The kind of a row in the tree of changed files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangedEntry {
    Folder,
    Tracked,
    Untracked,
}

/// A row of the tree of changed files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Changed<'a> {
    pub name: &'a str,
    pub entry: ChangedEntry,
    /// Whether the file is under a folder's row.
    pub nested: bool,
    /// The lines added and removed.
    pub counts: (usize, usize),
    /// Whether the changes of the row are staged, or none where only some of them are.
    pub staged: Option<bool>,
    /// Whether the page shows the row's file, or the diff is of the row's folder.
    pub active: bool,
}

/// Draws a row of the tree of changed files, and gives its response and that of its box.
///
/// The box stands at the right of the counts. The caller decides what a click on either does.
pub fn changed(ui: &mut Ui, row: &Changed) -> (Response, Response) {
    let t = theme(ui);
    let (rect, response) = allocate_row(ui, Sense::click());
    let visuals = ui.style().interact_selectable(&response, false);
    let hovered = ui.rect_contains_pointer(rect);
    let ground = match () {
        () if hovered => Some(visuals.weak_bg_fill),
        () if row.active => Some(t.raised()),
        () => None,
    };
    let band = ground_row(ui, rect, ground);
    let middle = rect.center().y;
    let cell = t.cell();
    let (glyph, tone) = match row.entry {
        ChangedEntry::Folder => (icon::FOLDER, t.muted),
        ChangedEntry::Tracked => (icon::SQUARE, t.accent),
        ChangedEntry::Untracked => (icon::PLUS_SQUARE, t.subtle),
    };
    let x = level_left(&t, rect.left(), usize::from(row.nested));
    crate::glyph::glyph(ui, square(x, middle, cell), glyph, SMALL, tone);
    let side = (t.row * 0.625).round();
    let tick = square(dot_edge(ui, band) - side, middle, side);
    let sensed = Rect::from_center_size(tick.center(), Vec2::splat(t.row));
    let checked = ui.interact(sensed, response.id.with("box"), Sense::click());
    tick_box(ui, tick, row.staged, checked.hovered());
    let note = if row.staged == Some(true) { "Unstage" } else { "Stage" };
    checked.widget_info(|| {
        let checked = row.staged == Some(true);
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), checked, row.name)
    });
    let checked = crate::note(checked, note);
    let mut right = tick.left() - t.gap;
    for (count, gain) in crate::diff::counts(row.counts.0, row.counts.1).into_iter().rev() {
        let color = if gain { t.success } else { t.danger };
        let count = ui.painter().layout_no_wrap(count, FontId::proportional(SMALL), color);
        right -= count.size().x;
        ui.painter().galley(left_center(right, middle, &count), count, color);
        right -= t.gap * 0.5;
    }
    let format = TextFormat::simple(FontId::proportional(HINT), visuals.text_color());
    let galley = one_line(ui, row.name, format);
    let at = left_center(x + cell + t.gap * 0.5, middle, &galley);
    let fill = ui.visuals().panel_fill.blend(visuals.weak_bg_fill);
    let (id, line) = (response.id, (at, galley, visuals.text_color()));
    let over = response.hovered() && !checked.hovered();
    crate::text::run_on(ui, id, over, line, (band, right - t.gap * 0.5), fill);
    (response, checked)
}

/// Draws the header of a section of the tree of changed files.
pub fn changed_section(ui: &mut Ui, name: &str, untracked: bool) -> Response {
    let t = theme(ui);
    let (rect, response) = allocate_row(ui, Sense::click());
    ground_row(ui, rect, response.hovered().then(|| ui.style().interact(&response).weak_bg_fill));
    let color = if untracked { t.subtle } else { t.muted };
    let mut format = TextFormat::simple(FontId::new(SMALL, theme::semibold()), color);
    format.extra_letter_spacing = 0.6;
    let galley = one_line(ui, &name.to_uppercase(), format);
    let x = rect.left() + t.gap * 0.5;
    ui.painter().galley(left_center(x - bearing(&galley), rect.center().y, &galley), galley, color);
    response
}

/// The parts of the width of a [`branch`] row where the type and the value start.
const BRANCH_COLUMNS: [f32; 2] = [0.4, 0.64];

/// A row of a tree of values, such as a notebook's variables and their members.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Branch<'a> {
    /// The count of levels above the row.
    pub depth: usize,
    /// Whether the row is open. A row without members has none.
    pub open: Option<bool>,
    /// The glyph of the value's kind, such as a table's or a number's.
    pub glyph: &'static str,
    pub name: &'a str,
    pub kind: &'a str,
    /// The value, or its size where the size says more, such as `1,204 × 6`.
    pub value: &'a str,
    /// The tokens of `value` that take a syntax color, such as its numbers.
    pub tokens: &'a [(std::ops::Range<usize>, lex::Token)],
    /// Whether the value may no longer match the code.
    pub faded: bool,
    /// Whether the row takes the stripe of every other row.
    pub striped: bool,
}

/// Draws the headings of the columns of [`branch`] rows, in a row of their own above them.
///
/// The last heading is set to the right, over the values.
pub fn branch_heads(ui: &mut Ui, names: [&str; 3]) {
    let t = theme(ui);
    let (rect, _) = allocate_row(ui, Sense::hover());
    let lefts = branch_lefts(ui, rect, 0);
    for (k, (name, left)) in names.into_iter().zip(lefts).enumerate() {
        let galley = ui.painter().layout_job(crate::text::eyebrow_job(ui, name));
        let x = if k == 2 { rect.right() - t.gap - galley.size().x } else { left };
        ui.painter().galley(left_center(x, rect.center().y, &galley), galley, t.muted);
    }
    let across = ui.clip_rect().x_range();
    ui.painter().hline(across, rect.bottom() - 0.5, Stroke::new(1.0, t.line));
}

/// Measures where the name, the type and the value of a [`branch`] row `depth` rows deep start.
fn branch_lefts(ui: &Ui, rect: Rect, depth: usize) -> [f32; 3] {
    let [kind, value] = BRANCH_COLUMNS.map(|part| rect.left() + (rect.width() * part).round());
    [rect.left() + label_inset(ui, depth), kind, value]
}

/// Draws a row of a tree of values in columns under [`branch_heads`].
///
/// The row has a file tree row's height, band, caret and glyph, in `muted`, and the stripe of the rows of the
/// structure of a binary file. Each column is in the code's font, the name in the color of types, the type muted and
/// the value set to the right. A column's text that is too long is cut at the next column. A `faded` row recedes as a
/// finding of an older text does.
pub fn branch(ui: &mut Ui, row: Branch) -> Response {
    let t = theme(ui);
    let (rect, response) = allocate_row(ui, Sense::click());
    let ground = match () {
        () if response.hovered() => {
            Some(ui.style().interact_selectable(&response, false).weak_bg_fill)
        }
        () if row.striped => Some(t.stripe()),
        () => None,
    };
    ground_row(ui, rect, ground);
    let fade = |color: Color32| if row.faded { t.stale(color) } else { color };
    let cell = t.cell();
    let x = level_left(&t, rect.left(), row.depth);
    if let Some(open) = row.open {
        crate::glyph::glyph(ui, square(x, rect.center().y, cell), caret(open), SMALL, t.muted);
    }
    let middle = rect.center().y;
    crate::glyph::glyph(ui, square(x + cell, middle, cell), row.glyph, SMALL, fade(t.muted));
    let [name, kind, value] = branch_lefts(ui, rect, row.depth);
    let code = FontId::monospace(HINT);
    let job = |text: &str, color| {
        egui::text::LayoutJob::simple_singleline(text.into(), code.clone(), fade(color))
    };
    let plain = TextFormat::simple(code.clone(), fade(t.text));
    let mut valued = egui::text::LayoutJob::default();
    let mut at = 0;
    for (range, token) in row.tokens {
        if range.start < at
            || range.end > row.value.len()
            || !row.value.is_char_boundary(range.start)
        {
            continue;
        }
        valued.append(&row.value[at..range.start], 0.0, plain.clone());
        let mut format = crate::code::token_format(&t, *token, &plain);
        format.color = fade(format.color);
        valued.append(&row.value[range.clone()], 0.0, format);
        at = range.end;
    }
    valued.append(&row.value[at..], 0.0, plain);
    let end = rect.right() - t.gap;
    let columns = [
        (name, kind, job(row.name, t.syntax.of(lex::Token::Type)), egui::Align::LEFT),
        (kind, value, job(row.kind, t.muted), egui::Align::LEFT),
        (value, end, valued, egui::Align::RIGHT),
    ];
    for (left, right, mut job, align) in columns {
        let room = (right - left - if align == egui::Align::LEFT { t.gap } else { 0.0 }).max(0.0);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let galley = ui.painter().layout_job(job);
        let x = left + (room - galley.size().x) * align.to_factor();
        ui.painter().galley(left_center(x, middle, &galley), galley, t.text);
    }
    response
}

/// Draws a muted row under the members of a [`branch`] `depth` rows deep that says how many it leaves out.
pub fn branch_more(ui: &mut Ui, depth: usize, more: &str) {
    branch_row(ui, depth, more, false);
}

/// Shows a [`branch_more`] after a muted ring once a load has gone on for `delay`.
///
/// A load that ends sooner shows an empty row, so that a quick one does not flash.
pub fn branch_loading(ui: &mut Ui, depth: usize, words: &str, delay: std::time::Duration) {
    let shows = crate::spinner::waited(ui, ui.scope_id().with(("loading", depth, words)), delay);
    branch_row(ui, depth, if shows { words } else { "" }, shows);
}

fn branch_row(ui: &mut Ui, depth: usize, more: &str, ringed: bool) {
    let t = theme(ui);
    let (rect, _) = allocate_row(ui, Sense::hover());
    let [mut name, ..] = branch_lefts(ui, rect, depth);
    if ringed {
        crate::spinner::ring(ui, square(name, rect.center().y, SMALL), t.muted, None);
        name += SMALL + t.gap * 0.5;
    }
    let galley = ui.painter().layout_no_wrap(more.to_owned(), FontId::proportional(HINT), t.muted);
    ui.painter().galley(left_center(name, rect.center().y, &galley), galley, t.muted);
}

/// Draws the row of an open tab in the sidebar's Tabs or Terminals section.
///
/// The row shows the glyph, the title and the folder in subtle text at its right edge. The glyph starts where the
/// name of the [`section`] starts. A long title is cut short before the folder, and a dirty tab's dot stands where
/// the dot of an unsaved [`entry`] does.
///
/// The row is lit while its tab is `active`, as a file's row is.
pub fn tab_row(ui: &mut Ui, tab: &Tab, active: bool) -> Response {
    let t = theme(ui);
    let (rect, response) = allocate_row(ui, Sense::click());
    let response = crate::popover::note_line(response, tab.path);
    let visuals = ui.style().interact_selectable(&response, false);
    let ground = match () {
        () if response.hovered() => Some(visuals.weak_bg_fill),
        () if active => Some(t.raised()),
        () => None,
    };
    let band = ground_row(ui, rect, ground);
    let glyph = tab.file.map(Entry::glyph).or(tab.glyph).unwrap_or_default();
    let (cell, x) = tab_lead(ui, rect, glyph);
    let tone = if active && tab.file.is_some() { t.text } else { t.muted };
    band::lead_glyph(ui, tab, cell, tone, ground.unwrap_or(ui.visuals().panel_fill));
    let format = band::label_format(ui, tab);
    let painter = ui.painter().with_clip_rect(band.intersect(ui.clip_rect()));
    let folder = painter.layout_no_wrap(tab.folder.to_owned(), format.font_id.clone(), t.subtle);
    let end = match tab.dirty {
        true => {
            let (radius, edge) = (dot_radius(ui), dot_edge(ui, band));
            dot(ui, egui::pos2(edge - radius, rect.center().y), visuals.text_color());
            edge - (radius * 2.0 + t.gap)
        }
        false => rect.right() - t.gap,
    };
    let folder_left = end - folder.size().x;
    let middle = rect.center().y;
    let title = if tab.row_title.is_empty() { tab.label } else { tab.row_title };
    let title = crate::text::elided(ui, title, format, (folder_left - t.gap - x).max(0.0));
    let at = left_center(x, middle, &title);
    painter.galley(at, title, visuals.text_color());
    painter.galley(left_center(folder_left, middle, &folder), folder, t.subtle);
    response
}

#[cfg(test)]
mod tests;

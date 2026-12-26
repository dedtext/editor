//! A view of a file's bytes in hexadecimal and as text.
//!
//! Each byte is colored by its [`Class`], in both columns. A strip down the right edge samples the whole file, as the
//! [`Codemap`] mode chooses, and a click or drag on the strip scrolls the view to that place.
//!
//! Where the [`Bytes`] take writes, the keys edit the bytes in place:
//!
//!   - a typed digit overwrites the byte at the cursor in the hex column;
//!   - a typed ASCII char overwrites it in the text column;
//!   - Backspace gives the byte before the cursor back its byte in the file, or each byte of a selection.
//!
//! The view scrolls by whole rows from a first row of its own, rather than in a `ScrollArea`. A file of many
//! gigabytes has more rows than an `f32` offset can count exactly.

use std::ops::Range;

use dissect::Field;
use egui::text::LayoutJob;
use egui::{
    Align2, Color32, CornerRadius, Event, FontId, Id, Key, Pos2, Rect, Response, Sense, Stroke,
    StrokeKind, TextFormat, Ui, pos2,
};

use crate::code::recall::Toggles;
use crate::find;
use crate::icon;
use crate::menu::Action;
use crate::theme::{self, CODE, Hue, Theme};

use looks::Look;

mod inspection;
mod looks;
mod marks;
pub mod tree;

pub use inspection::{Cell, Value};

#[cfg(test)]
mod tests;

/// The bytes of a row.
pub(crate) const ROW: u64 = 16;

/// The bytes at the start of a selection that its [`Value`]s read at most.
pub const LEAD: u64 = 8;

/// The width in points of the mark in the gutter of a row with a changed byte.
const CHANGE_MARK: f32 = 3.0;

/// The bytes that a [`view`] draws.
pub trait Bytes {
    fn len(&self) -> u64;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Readies the bytes `visible` that the view draws next.
    fn prepare(&mut self, _visible: Range<u64>) {}

    /// The byte at `at` if it has been read.
    fn byte(&self, at: u64) -> Option<u8>;

    /// Reads the bytes `selection` as values of each type that fits in them.
    ///
    /// It is empty where the bytes have not been read.
    fn values(&self, _selection: Range<u64>) -> Vec<Value> {
        Vec::new()
    }

    /// Whether an unsaved overwrite changed the byte at `at`.
    fn changed(&self, _at: u64) -> bool {
        false
    }

    /// Overwrites the byte at `at` and returns whether the write took.
    ///
    /// A `joined` write finishes the last one, as a byte's second digit finishes its first, so one undo takes back both.
    fn write(&mut self, _at: u64, _byte: u8, _joined: bool) -> bool {
        false
    }

    /// Whether the bytes of a range were set back to those in the file.
    fn revert(&mut self, _range: Range<u64>) -> bool {
        false
    }
}

/// The kind of a byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Class {
    Null,
    /// A printable ASCII char other than the space.
    Printable,
    /// A tab, a line feed, a carriage return or a space.
    Whitespace,
    /// An ASCII control char other than whitespace, such as `0x04` or `0x7F`.
    Control,
    /// A byte above `0x7F`, which ASCII leaves out.
    High,
}

impl From<u8> for Class {
    fn from(byte: u8) -> Class {
        match byte {
            0 => Class::Null,
            b'\t' | b'\n' | b'\r' | b' ' => Class::Whitespace,
            0x21..=0x7E => Class::Printable,
            0x80.. => Class::High,
            _ => Class::Control,
        }
    }
}

impl Class {
    fn color(self, t: &Theme) -> Color32 {
        match self {
            Class::Null => t.subtle,
            Class::Printable => t.text,
            Class::Whitespace => t.hues.of(Hue::Teal),
            Class::Control => t.hues.of(Hue::Orange),
            Class::High => t.hues.of(Hue::Purple),
        }
    }
}

/// One stretch of a file as the codemap samples it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// The class of most of its bytes.
    pub class: Class,
    /// Its bytes' entropy from 0 for one repeated value to 1 for random bytes.
    pub entropy: f32,
}

/// The measure of each [`Sample`] that the codemap shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Codemap {
    /// The class's color.
    Class,
    /// The entropy as brightness.
    Entropy,
    /// The class's color, brighter as the entropy rises.
    #[default]
    Auto,
}

impl Codemap {
    pub const ALL: [Codemap; 3] = [Codemap::Auto, Codemap::Entropy, Codemap::Class];

    pub fn name(self) -> &'static str {
        match self {
            Codemap::Class => "Class",
            Codemap::Entropy => "Entropy",
            Codemap::Auto => "Auto",
        }
    }

    fn color(self, sample: Sample, t: &Theme) -> Color32 {
        let class = sample.class.color(t);
        let e = sample.entropy.clamp(0.0, 1.0);
        match self {
            Codemap::Class => t.bg.lerp_to_gamma(class, 0.7),
            Codemap::Entropy if e < 0.7 => t.bg.lerp_to_gamma(t.accent, e / 0.7),
            Codemap::Entropy => t.accent.lerp_to_gamma(t.text, (e - 0.7) / 0.3),
            Codemap::Auto => t.bg.lerp_to_gamma(class, 0.18 + 0.82 * e),
        }
    }
}

/// The column that a selection started in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Column {
    #[default]
    Hex,
    Text,
}

/// A form that the bytes selected are copied in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// Pairs of hexadecimal digits apart by spaces, such as `2F 6C 69`.
    Hex,
    /// The bytes read as UTF-8.
    Text,
    /// A C array of the bytes.
    C,
    /// A Rust array of the bytes.
    Rust,
    Base64,
}

/// A request of a [`view`] to its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// A copy of the bytes selected in the form.
    Copy(Form),
    /// A copy of the offset of the selection.
    CopyOffset,
    /// A new search for the query of the find bar.
    Seek,
    /// An undo of the newest overwrite.
    Undo,
    /// A redo of the newest overwrite that an undo took back.
    Redo,
    /// A tab of the file's structure next to the view.
    OpenStructure,
}

/// The matches of the find bar's query.
#[derive(Clone, Copy, Debug)]
pub struct Found<'a> {
    /// The matches kept, in order and none of them empty.
    pub matches: &'a [Range<u64>],
    /// The count of every match, kept or not.
    pub total: u64,
    /// Whether the search is still going on.
    pub searching: bool,
    /// Why the query cannot be searched, such as a regular expression that does not parse.
    pub wrong: Option<&'a str>,
}

/// The state of a [`view`] between frames.
#[derive(Clone, Debug, Default)]
pub struct Hex {
    /// The byte that a selection started at.
    pub anchor: u64,
    /// The byte of the cursor at the end of the selection.
    pub head: u64,
    pub column: Column,
    /// Whether the cursor is on the second digit of its byte.
    nibble: bool,
    pub codemap: Codemap,
    pub find: find::Bar,
    /// Whether the find's query is bytes in hexadecimal such as `7F 45 4C 46`.
    pub bytes: bool,
    /// Whether the view leaves the fields of the file unmarked.
    pub plain: bool,
    /// The first row in view.
    top: u64,
    /// The part of a row that the wheel has turned past [`Hex::top`].
    turned: f32,
    /// Whether the next frame scrolls the cursor into view.
    reveal: bool,
    /// Whether the view takes the focus on the next frame.
    focusing: bool,
    /// The id that the view was last drawn with.
    id: Option<egui::Id>,
    /// The rows that the view last drew, for a press to find its byte.
    drawn: Vec<Placed>,
}

/// A row of bytes in its place in the view.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placed {
    row: u64,
    /// Its top in points below the top of the first row.
    y: f32,
    /// The height in points of the row and of the strip that a look opens under the row.
    height: f32,
    /// Whether it is pinned to the top of the view, out of its place.
    pinned: bool,
}

impl Hex {
    /// The bytes selected from the anchor to the cursor inclusive.
    pub fn selection(&self, len: u64) -> Range<u64> {
        let (low, high) = (self.anchor.min(self.head), self.anchor.max(self.head));
        low.min(len)..(high + 1).min(len)
    }

    /// Selects `range` and scrolls it into view.
    pub fn select(&mut self, range: Range<u64>) {
        self.anchor = range.start;
        self.head = range.end.max(range.start + 1) - 1;
        (self.reveal, self.nibble) = (true, false);
    }

    /// The form that a copy writes.
    pub fn form(&self) -> Form {
        match self.column {
            Column::Hex => Form::Hex,
            Column::Text => Form::Text,
        }
    }

    /// Whether the view had the keys when last drawn.
    pub fn has_focus(&self, ctx: &egui::Context) -> bool {
        self.id.is_some_and(|id| ctx.memory(|m| m.has_focus(id)))
    }

    /// Hands the view the keys on the next frame.
    pub fn focus(&mut self) {
        self.focusing = true;
    }
}

/// The places across a row of its columns, in points from the left of the view.
struct Columns {
    char: f32,
    row: f32,
    offset: f32,
    hex: f32,
    text: f32,
    /// The hex digits of an offset.
    digits: usize,
}

impl Columns {
    fn new(ui: &Ui, len: u64, left: f32) -> Columns {
        let font = FontId::monospace(CODE);
        let char = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let row = ui.fonts_mut(|f| f.row_height(&font)).ceil();
        let digits = (64 - len.saturating_sub(1).leading_zeros()).div_ceil(4).max(8) as usize;
        let offset = left;
        let hex = offset + (digits as f32 + 2.0) * char;
        let text = hex + (3.0 * ROW as f32 + 2.0) * char;
        Columns { char, row, offset, hex, text, digits }
    }

    /// Measures the left of byte `i` of a row in the hex column.
    fn hex_x(&self, i: u64) -> f32 {
        self.hex + (3 * i + u64::from(i >= ROW / 2)) as f32 * self.char
    }

    fn text_x(&self, i: u64) -> f32 {
        self.text + i as f32 * self.char
    }

    /// The span across a row of bytes `first` through `last` in `column`.
    fn span(&self, column: Column, first: u64, last: u64) -> (f32, f32) {
        match column {
            Column::Hex => {
                (self.hex_x(first) - 0.5 * self.char, self.hex_x(last) + 2.5 * self.char)
            }
            Column::Text => (self.text_x(first), self.text_x(last) + self.char),
        }
    }

    /// Locates a row's column and byte at `x`, or none outside both columns.
    fn byte_at(&self, x: f32) -> Option<(Column, u64)> {
        let half = ROW / 2;
        let hex_end = self.hex_x(ROW - 1) + 2.5 * self.char;
        if x >= self.hex - 0.5 * self.char && x < hex_end {
            let mut cell = ((x - self.hex) / self.char + 0.5).max(0.0) as u64 / 3;
            // The gap between the halves widens the second half by a char.
            if cell >= half {
                cell = (((x - self.hex) / self.char - 0.5).max(0.0) as u64 / 3).max(half);
            }
            return Some((Column::Hex, cell.min(ROW - 1)));
        }
        let text_end = self.text_x(ROW);
        if x >= self.text - 0.5 * self.char && x < text_end + self.char {
            let i = ((x - self.text) / self.char).max(0.0) as u64;
            return Some((Column::Text, i.min(ROW - 1)));
        }
        None
    }
}

/// Draws the bytes of `bytes` in the rest of the page.
///
/// `samples` are the codemap's, in order through the file, and `found` the matches of the find's query. The
/// `fields` of the file's structure are marked in the look that [`crate::Decorations`] sets.
/// Returns its requests to the owner.
pub fn view(
    ui: &mut Ui,
    hex: &mut Hex,
    bytes: &mut impl Bytes,
    samples: &[Sample],
    (found, fields): (Option<Found>, Option<&Field>),
) -> Vec<Request> {
    let t = theme::theme(ui);
    let mut requests = Vec::new();
    let len = bytes.len();
    let id = ui.scope_id().with("hex");
    let page = ui.available_rect_before_wrap();
    let strip = crate::codemap::strip(ui, page);
    let area = Rect::from_min_max(page.min, pos2(strip.left(), page.bottom()));
    let response = ui.interact(area, id, Sense::click_and_drag());
    hex.id = Some(id);
    ui.allocate_rect(page, Sense::hover());
    let layout = Columns::new(ui, len, area.left() + t.gap * 2.0);
    // The rows start under the column header, a row tall with half a gap above it and half a gap under its hairline.
    let top_pad = t.gap + layout.row;
    let rows = len.div_ceil(ROW).max(1);
    let fit = (((area.height() - top_pad) / layout.row).floor() as u64).max(1);
    let last_top = rows.saturating_sub(fit);
    // A press takes the focus at once, rather than on its release, so that a key pressed during a click is the view's.
    let pressed = response.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed());
    if pressed || std::mem::take(&mut hex.focusing) {
        ui.memory_mut(|m| m.request_focus(id));
    }
    // The view takes the keys only while it has the focus, since the tree takes them while nothing has it. It keeps
    // the arrows and Tab, which egui would otherwise spend moving the focus to the widget beside it.
    let focused = ui.memory(|m| m.has_focus(id));
    if focused {
        let filter = egui::EventFilter {
            tab: true,
            horizontal_arrows: true,
            vertical_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        if !crate::menu::takes_keys(ui.ctx()) {
            keys(ui, hex, bytes, fit, &mut requests);
        }
    }
    if response.hovered() {
        let wheel = ui.input(|i| i.smooth_scroll_delta.y);
        if wheel != 0.0 {
            hex.turned -= wheel / layout.row;
            let whole = hex.turned.trunc();
            hex.turned -= whole;
            hex.top = (hex.top as i128 + whole as i128).clamp(0, last_top as i128) as u64;
        }
    }
    pointer(ui, &response, hex, &layout, (area, top_pad), len);
    if let Some(found) = found {
        land(hex, found, len);
    }
    let selection = hex.selection(len);
    let path = fields.map(|root| root.focus(&selection, hex.head)).unwrap_or_default();
    let marks =
        fields.filter(|_| !hex.plain).and_then(|root| marks::Marks::new(root, &path, hex.head));
    let look = looks::look(crate::decorations(ui.ctx()).structure, marks);
    let room = area.height() - top_pad;
    if hex.reveal {
        let row = hex.head / ROW;
        // A step just past the rows in view scrolls by as little as it can, and a jump further puts the row in the
        // middle.
        let far = row + fit < hex.top || row >= hex.top + 2 * fit;
        if far {
            hex.top = row.saturating_sub(fit / 2);
        } else if row < hex.top {
            hex.top = row;
        } else if row >= hex.top + fit {
            hex.top = row + 1 - fit;
        }
        // The strips that the look opens take room from the rows, so the view steps on until the row is whole.
        for _ in 0..fit {
            let placed = place(look.as_ref(), &layout, (hex.top, rows), room);
            let whole = |p: &Placed| p.row == row && !p.pinned && p.y + layout.row <= room;
            if hex.top >= row || placed.iter().any(whole) {
                break;
            }
            hex.top += 1;
        }
        hex.reveal = false;
    }
    hex.top = hex.top.min(last_top);
    if rows > fit {
        scrub(ui, id.with("strip"), strip, hex, (rows, fit));
    }
    let placed = place(look.as_ref(), &layout, (hex.top, rows), room);
    if let Some(pinned) = placed.first().filter(|p| p.pinned) {
        bytes.prepare(pinned.row * ROW..((pinned.row + 1) * ROW).min(len));
    }
    let visible = hex.top * ROW..((hex.top + fit + 1) * ROW).min(len);
    bytes.prepare(visible.clone());
    let painter = ui.painter_at(area);
    painter.rect_filled(area, CornerRadius::ZERO, t.syntax.ground);
    let current = found.and_then(|f| current(f.matches, &selection));
    for p in &placed {
        let y = area.top() + top_pad + p.y;
        if p.pinned {
            // The pinned row covers the rows that scroll under it, down to a hairline.
            let bottom = y + p.height + t.gap * 0.25;
            let cover = Rect::from_x_y_ranges(area.x_range(), y - t.gap * 0.25..=bottom);
            painter.rect_filled(cover, CornerRadius::ZERO, t.syntax.ground);
            painter.hline(area.x_range(), bottom, Stroke::new(1.0, t.line));
        }
        let row = looks::Row {
            painter: &painter,
            layout: &layout,
            t: &t,
            y,
            row: p.row,
            pinned: p.pinned,
        };
        draw_row(ui, &row, bytes, (hex, focused), (&selection, found, current), look.as_ref());
    }
    hex.drawn = placed;
    let cursor = (len > 0).then_some(hex.head % ROW);
    draw_header(ui, &painter, (&layout, area), cursor);
    if selection.end - selection.start > 1 {
        // The selection may start on a page that is no longer kept. The rows in view are read first, because each
        // call drops the reads of the call before it.
        let lead = selection.start..(selection.start + LEAD).min(selection.end);
        let read = |range: &Range<u64>| {
            bytes.byte(range.start).is_some() && bytes.byte(range.end - 1).is_some()
        };
        if !read(&lead) && read(&visible) {
            bytes.prepare(lead);
        }
        let card = hex.find.open.then(|| find::card_rect(ui, id)).flatten();
        inspection::draw(ui, &painter, (&layout, area), card, &bytes.values(selection.clone()));
    }
    let ticks = found.map(|f| Ticks { matches: f.matches, current, len });
    codemap(ui, strip, samples, hex, (rows, fit), ticks);
    if hex.find.open {
        bar(ui, id, page, hex, found, current, &mut requests);
    }
    menu(&response, hex, fields.is_some(), &mut requests);
    requests
}

/// Lays out the rows from `top` of the `rows` of a file and the strips of `look` in `room` points.
///
/// A pinned row comes first, and the other rows start below the pinned row.
fn place(look: &dyn Look, layout: &Columns, (top, rows): (u64, u64), room: f32) -> Vec<Placed> {
    let height = |row: u64| layout.row + look.strip(row, layout);
    let pinned =
        look.pinned(top).map(|row| Placed { row, y: 0.0, height: height(row), pinned: true });
    let mut y = pinned.map_or(0.0, |p| p.height + layout.row * 0.5);
    let mut placed: Vec<Placed> = pinned.into_iter().collect();
    for row in top..rows {
        if y >= room {
            break;
        }
        placed.push(Placed { row, y, height: height(row), pinned: false });
        y += height(row);
    }
    placed
}

/// Handles the keys of a focused view.
fn keys(ui: &mut Ui, hex: &mut Hex, bytes: &mut impl Bytes, fit: u64, requests: &mut Vec<Request>) {
    let len = bytes.len();
    let last = len.saturating_sub(1);
    let page = fit.saturating_sub(1).max(1) * ROW;
    let mut moved = false;
    // Each key that the view answers, which it takes so that nothing after it answers the same press.
    let mut keys_taken = Vec::new();
    let events = ui.input(|i| i.events.clone());
    for event in events {
        if let Event::Text(text) = &event {
            text.chars().for_each(|c| moved |= overwrite(hex, bytes, c));
            continue;
        }
        let Event::Key { key, pressed: true, modifiers, .. } = event else { continue };
        let head = hex.head;
        let target = match key {
            Key::ArrowLeft => Some(head.saturating_sub(1)),
            Key::ArrowRight => Some(head + 1),
            Key::ArrowUp if modifiers.command => Some(0),
            Key::ArrowDown if modifiers.command => Some(last),
            Key::ArrowUp => Some(head.saturating_sub(ROW)),
            Key::ArrowDown => Some(head + ROW),
            Key::PageUp => Some(head.saturating_sub(page)),
            Key::PageDown => Some(head + page),
            Key::Home if modifiers.command => Some(0),
            Key::End if modifiers.command => Some(last),
            Key::Home => Some(head - head % ROW),
            Key::End => Some(head - head % ROW + ROW - 1),
            Key::Tab if modifiers.is_none() => {
                hex.column = match hex.column {
                    Column::Hex => Column::Text,
                    Column::Text => Column::Hex,
                };
                hex.nibble = false;
                None
            }
            Key::Backspace if modifiers.is_none() => {
                moved |= revert(hex, bytes);
                None
            }
            Key::Z if modifiers.command => {
                requests.push(if modifiers.shift { Request::Redo } else { Request::Undo });
                None
            }
            Key::A if modifiers.command => {
                (hex.anchor, hex.head) = (0, last);
                None
            }
            Key::F if modifiers.command => {
                hex.find.focus();
                None
            }
            Key::Escape if hex.find.open => {
                hex.find.open = false;
                None
            }
            _ => continue,
        };
        keys_taken.push((modifiers, key));
        if let Some(target) = target {
            hex.head = target.min(last);
            if !modifiers.shift {
                hex.anchor = hex.head;
            }
            (moved, hex.nibble) = (true, false);
        }
    }
    hex.reveal |= moved;
    ui.input_mut(|i| {
        for (modifiers, key) in keys_taken {
            i.consume_key(modifiers, key);
        }
    });
}

/// Overwrites the byte at the cursor with the typed char `c`, and returns whether it did.
fn overwrite(hex: &mut Hex, bytes: &mut impl Bytes, c: char) -> bool {
    let head = hex.head;
    let Some(old) = bytes.byte(head).filter(|_| head < bytes.len()) else { return false };
    let byte = match hex.column {
        Column::Hex => {
            let Some(digit) = c.to_digit(16).map(|d| d as u8) else { return false };
            if hex.nibble { (old & 0xF0) | digit } else { (digit << 4) | (old & 0x0F) }
        }
        Column::Text if c == ' ' || c.is_ascii_graphic() => c as u8,
        Column::Text => return false,
    };
    let second = hex.column == Column::Hex && hex.nibble;
    if !bytes.write(head, byte, second) {
        return false;
    }
    let whole = hex.column == Column::Text || second;
    hex.nibble = !whole;
    if whole {
        hex.head = (head + 1).min(bytes.len() - 1);
    }
    hex.anchor = hex.head;
    true
}

/// Whether Backspace gave bytes back their bytes in the file.
fn revert(hex: &mut Hex, bytes: &mut impl Bytes) -> bool {
    let len = bytes.len();
    let (head, selected) = (hex.head, hex.anchor != hex.head);
    let range = match () {
        () if len == 0 => return false,
        () if selected => hex.selection(len),
        () if hex.nibble => head..head + 1,
        () if head == 0 => return false,
        () => head - 1..head,
    };
    if !bytes.revert(range.clone()) {
        return false;
    }
    (hex.anchor, hex.head, hex.nibble) = (range.start, range.start, false);
    true
}

/// Selects by pointer.
///
/// A press sets the cursor. A drag extends the selection, and Shift extends it from the anchor.
fn pointer(
    ui: &Ui,
    response: &Response,
    hex: &mut Hex,
    layout: &Columns,
    (area, top_pad): (Rect, f32),
    len: u64,
) {
    if len == 0 {
        return;
    }
    let row_under = |y: f32| {
        let y = y - area.top() - top_pad;
        row_at(&hex.drawn, y, layout.row)
            .unwrap_or_else(|| hex.top + (y / layout.row).floor().max(0.0) as u64)
    };
    let at = |pos: Pos2| -> Option<(Column, u64)> {
        let (column, i) = layout.byte_at(pos.x)?;
        Some((column, (row_under(pos.y) * ROW + i).min(len - 1)))
    };
    let shift = ui.input(|i| i.modifiers.shift);
    // A right press within the selection keeps it.
    let pressed = response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed());
    if pressed && let Some((column, byte)) = response.interact_pointer_pos().and_then(at) {
        (hex.column, hex.head, hex.nibble) = (column, byte, false);
        if !shift {
            hex.anchor = byte;
        }
    } else if response.dragged_by(egui::PointerButton::Primary)
        && let Some(pos) = response.interact_pointer_pos()
        && let Some(from) = ui.input(|i| i.pointer.press_origin())
        && layout.byte_at(from.x).is_some()
    {
        // A drag beside the columns goes to the nearest byte.
        let nearest = if pos.x < layout.hex { 0 } else { ROW - 1 };
        let i = layout.byte_at(pos.x).map_or(nearest, |(_, i)| i);
        // A drag held past the rows scrolls by a row a frame.
        let whole = |p: &&Placed| !p.pinned && p.y + layout.row <= area.height() - top_pad;
        let last = hex.drawn.iter().rev().find(whole).map_or(hex.top, |p| p.row);
        let (row, scrolls) = match pos.y {
            y if y < area.top() + top_pad => (hex.top.saturating_sub(1), hex.top > 0),
            y if y > area.bottom() => (last + 1, (last + 1) * ROW < len),
            y => (row_under(y), false),
        };
        hex.head = (row.min((len - 1) / ROW) * ROW + i).min(len - 1);
        if scrolls {
            hex.reveal = true;
            ui.ctx().request_repaint();
        }
    }
    if response.secondary_clicked()
        && let Some((column, byte)) = response.interact_pointer_pos().and_then(at)
        && !hex.selection(len).contains(&byte)
    {
        (hex.column, hex.anchor, hex.head, hex.nibble) = (column, byte, byte, false);
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
}

/// Finds the row at `y` points below the top of the first of the rows `drawn`.
///
/// Past the rows drawn, each row is `row` points tall.
/// A row's strip is the row's, and a point above the rows is in the first row that scrolls.
fn row_at(drawn: &[Placed], y: f32, row: f32) -> Option<u64> {
    let first = drawn.iter().find(|p| !p.pinned)?;
    let Some(p) = drawn.iter().rev().find(|p| p.y <= y) else { return Some(first.row) };
    let below = y - p.y - p.height;
    Some(match () {
        () if below < 0.0 => p.row,
        () if p.pinned => first.row,
        () => p.row + 1 + (below / row).floor() as u64,
    })
}

/// Centers the view on where the codemap is pressed or dragged.
fn scrub(ui: &Ui, id: Id, strip: Rect, hex: &mut Hex, (rows, fit): (u64, u64)) {
    if let (_, Some(share)) = crate::codemap::press(ui, id, strip) {
        let row = (share as f64 * rows as f64) as u64;
        hex.top = row.saturating_sub(fit / 2).min(rows.saturating_sub(fit));
    }
}

/// Moves the selection to the first match at or after it once a search for a new query ends.
fn land(hex: &mut Hex, found: Found, len: u64) {
    if !hex.find.landing || found.searching {
        return;
    }
    let from = hex.selection(len).start;
    let (next, _) = find::land(found.matches, |m| m.start, from, false);
    if let Some(m) = next {
        hex.select(m.clone());
    }
    hex.find.landing = false;
}

/// Locates the match equal to the selection, or none.
fn current(matches: &[Range<u64>], selection: &Range<u64>) -> Option<usize> {
    let at = matches.binary_search_by_key(&selection.start, |m| m.start).ok()?;
    (matches[at] == *selection).then_some(at)
}

/// Draws the column header at the top of `area`.
///
/// It names the offset's column and the place of each byte within a row, in both columns. The place of the cursor's
/// byte is set in the text's color.
fn draw_header(
    ui: &Ui,
    painter: &egui::Painter,
    (layout, area): (&Columns, Rect),
    cursor: Option<u64>,
) {
    let t = theme::theme(ui);
    let font = FontId::monospace(CODE);
    let y = area.top() + t.gap * 0.5;
    painter.text(pos2(layout.offset, y), Align2::LEFT_TOP, "Offset", font.clone(), t.subtle);
    let color = |i: u64| if Some(i) == cursor { t.text } else { t.subtle };
    let (mut hex_job, mut text_job) = (LayoutJob::default(), LayoutJob::default());
    for i in 0..ROW {
        let format = TextFormat::simple(font.clone(), color(i));
        let gap = if i == ROW / 2 - 1 { "  " } else { " " };
        hex_job.append(&format!("{i:02X}{gap}"), 0.0, format.clone());
        text_job.append(&format!("{i:X}"), 0.0, format);
    }
    painter.galley(pos2(layout.hex, y), painter.layout_job(hex_job), t.subtle);
    painter.galley(pos2(layout.text, y), painter.layout_job(text_job), t.subtle);
    let rule = y + layout.row + t.gap * 0.25;
    painter.hline(area.x_range(), rule, Stroke::new(1.0, t.line));
}

/// Draws a row of bytes, marked by `look`.
fn draw_row(
    ui: &Ui,
    marked: &looks::Row,
    bytes: &impl Bytes,
    (hex, focused): (&Hex, bool),
    (selection, found, current): (&Range<u64>, Option<Found>, Option<usize>),
    look: &dyn Look,
) {
    let t = theme::theme(ui);
    let looks::Row { painter, layout, y, row, .. } = *marked;
    let font = FontId::monospace(CODE);
    let start = row * ROW;
    let len = bytes.len();
    let end = (start + ROW).min(len);
    let band = |column: Column, range: &Range<u64>, color: Color32| {
        let (first, last) = (range.start.max(start), range.end.min(end));
        if first < last {
            let (left, right) = layout.span(column, first - start, last - 1 - start);
            let rect = Rect::from_min_max(pos2(left, y), pos2(right, y + layout.row));
            painter.rect_filled(rect, CornerRadius::ZERO, color);
        }
    };
    look.under(marked);
    for column in [Column::Hex, Column::Text] {
        if selection.end > selection.start + 1 || hex.anchor != hex.head {
            band(column, selection, t.selected_code());
        }
    }
    let matches = found.map_or(&[][..], |f| f.matches);
    let from = matches.partition_point(|m| m.end <= start);
    for (k, m) in matches[from..].iter().enumerate().take_while(|(_, m)| m.start < end) {
        let color = if Some(from + k) == current { t.found_current } else { t.found() };
        band(Column::Hex, m, color);
        band(Column::Text, m, color);
    }
    if (start..end).any(|at| bytes.changed(at)) {
        let (x, half) = (layout.offset - t.gap, CHANGE_MARK * 0.5);
        let mark = Rect::from_x_y_ranges(x - half..=x + half, y..=y + layout.row);
        painter.rect_filled(mark, CornerRadius::ZERO, t.change_mark(t.accent));
    }
    let offset = format!("{:0width$X}", start, width = layout.digits);
    painter.text(pos2(layout.offset, y), Align2::LEFT_TOP, offset, font.clone(), t.subtle);
    let mut hex_job = LayoutJob::default();
    let mut text_job = LayoutJob::default();
    for at in start..end {
        let i = at - start;
        let in_current = current.is_some_and(|c| matches[c].contains(&at));
        let Some(byte) = bytes.byte(at) else {
            let blank = TextFormat::simple(font.clone(), t.subtle);
            hex_job.append(if i == ROW / 2 - 1 { "    " } else { "   " }, 0.0, blank.clone());
            text_job.append(" ", 0.0, blank);
            continue;
        };
        let changed = bytes.changed(at);
        // The current match keeps its own text color, which reads on its band.
        let color = match () {
            () if in_current => t.found_current_text,
            () if changed => t.accent,
            () => look.color(at, Class::from(byte).color(&t)),
        };
        let format = TextFormat::simple(font.clone(), color);
        let marked = match changed {
            true => TextFormat { underline: Stroke::new(1.0, t.accent), ..format.clone() },
            false => format.clone(),
        };
        hex_job.append(&format!("{byte:02X}"), 0.0, marked.clone());
        hex_job.append(if i == ROW / 2 - 1 { "  " } else { " " }, 0.0, format);
        let glyph = if (0x21..=0x7E).contains(&byte) { byte as char } else { '·' };
        text_job.append(glyph.encode_utf8(&mut [0; 4]), 0.0, marked);
    }
    let hex_galley = painter.layout_job(hex_job);
    painter.galley(pos2(layout.hex, y), hex_galley, t.text);
    let text_galley = painter.layout_job(text_job);
    painter.galley(pos2(layout.text, y), text_galley, t.text);
    let head = hex.head;
    if (start..end.max(start + 1)).contains(&head) && len > 0 {
        let i = head - start;
        for column in [Column::Hex, Column::Text] {
            let (mut left, mut right) = layout.span(column, i, i);
            if column == Column::Hex && hex.nibble {
                (left, right) =
                    (layout.hex_x(i) + layout.char - 1.0, right - 0.5 * layout.char + 1.0);
            }
            let rect = Rect::from_min_max(pos2(left, y), pos2(right, y + layout.row));
            // The cursor is drawn in the accent in the column that it moves in, and a step quieter in the other.
            let color = match column == hex.column && focused {
                true => t.accent,
                false => t.muted,
            };
            painter.rect_stroke(
                rect,
                CornerRadius::ZERO,
                Stroke::new(1.0, color),
                StrokeKind::Inside,
            );
        }
    }
    look.over(marked);
}

/// The matches that the codemap ticks, out of the `len` bytes of the file.
struct Ticks<'a> {
    matches: &'a [Range<u64>],
    current: Option<usize>,
    len: u64,
}

/// Draws the codemap in `strip`.
fn codemap(
    ui: &Ui,
    strip: Rect,
    samples: &[Sample],
    hex: &Hex,
    (rows, fit): (u64, u64),
    ticks: Option<Ticks>,
) {
    let t = theme::theme(ui);
    let painter = ui.painter_at(strip);
    painter.rect_filled(strip, CornerRadius::ZERO, t.bg);
    crate::codemap::bands(&painter, strip, samples.len(), |b| hex.codemap.color(samples[b], &t));
    if let Some(Ticks { matches, current, len }) = ticks {
        let step = (matches.len() / 2000).max(1);
        let tick = |at: u64, color: Color32| {
            let share = (at as f64 / len.max(1) as f64) as f32;
            crate::codemap::tick(&painter, strip, share, color);
        };
        for m in matches.iter().step_by(step) {
            tick(m.start, t.muted);
        }
        if let Some(c) = current {
            tick(matches[c].start, t.found_current_text);
        }
    }
    if rows <= fit {
        return;
    }
    let share = |row: u64| (row as f64 / rows.max(1) as f64) as f32;
    crate::codemap::handle(ui, strip, (share(hex.top), share(hex.top + fit)));
}

/// Draws the find bar at the top right of `over` and answers its keys.
fn bar(
    ui: &Ui,
    id: Id,
    over: Rect,
    hex: &mut Hex,
    found: Option<Found>,
    current: Option<usize>,
    requests: &mut Vec<Request>,
) {
    let len = found.map_or(0, |f| f.matches.last().map_or(0, |m| m.end));
    let status =
        found.map(|f| find::count(f.wrong, f.searching, current, f.total)).unwrap_or_default();
    let bytes = &mut hex.bytes;
    // The view has no whole-word toggle, so it leaves that of the find used last as it is.
    let toggles = |ui: &mut Ui, toggles: &mut Toggles| {
        let mut pressed = find::toggles(ui, [(&mut *bytes, "0x", "Match bytes in hexadecimal")]);
        ui.add_enabled_ui(!*bytes, |ui| {
            let Toggles { case, regex, .. } = toggles;
            let keys = [(case, "Aa", "Match case"), (regex, ".*", "Match a regular expression")];
            pressed |= find::toggles(ui, keys);
        });
        pressed
    };
    let find_requests =
        find::show(ui, id, find::card_corner(ui, over), &mut hex.find, status, toggles);
    if find_requests.closed {
        ui.memory_mut(|m| m.request_focus(id));
    }
    if find_requests.search {
        requests.push(Request::Seek);
    }
    if let (Some(forward), Some(found)) = (find_requests.step, found) {
        let from = hex.selection(len.max(hex.head + 1)).start;
        if let Some(m) = find::step(found.matches, |m| m.start, Some(from), forward) {
            hex.select(m.clone());
        }
    }
}

/// Opens the view's menu of copies on a right click.
///
/// A file with a structure offers a tab of it.
fn menu(response: &Response, hex: &Hex, structure: bool, requests: &mut Vec<Request>) {
    if !crate::menu::context_open(response) {
        return;
    }
    let copy = [Action::edit(Request::Copy(hex.form()), icon::COPY, "Copy").shortcut(Some("⌘C"))];
    let forms = [
        Action::new(Request::Copy(Form::Hex), "Copy as Hex"),
        Action::new(Request::Copy(Form::Text), "Copy as Text"),
        Action::new(Request::Copy(Form::C), "Copy as C Array"),
        Action::new(Request::Copy(Form::Rust), "Copy as Rust Array"),
        Action::new(Request::Copy(Form::Base64), "Copy as Base64"),
    ];
    let offset = [Action::new(Request::CopyOffset, "Copy Offset")];
    let open = [Action::new(Request::OpenStructure, "Open Structure")];
    let open = if structure { &open[..] } else { &[] };
    let groups: Vec<&[Action<Request>]> =
        [&copy[..], &forms, &offset, open].into_iter().filter(|group| !group.is_empty()).collect();
    if let Some(request) = crate::menu::context(response, &groups) {
        requests.push(request);
    }
}

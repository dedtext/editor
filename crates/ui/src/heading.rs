//! The heading of a file over the lines of it that a page shows, in a diff and in Find in Workspace.
//!
//! The heading is a thin line that runs on either side of the file's name.

use egui::text::{CCursor, LayoutJob, TextFormat};
use egui::{Color32, FontFamily, FontId, Id, Rect, Sense, Stroke, Ui, UiBuilder, Vec2, pos2};

use crate::text::left_center;
use crate::theme::{self, CODE, SMALL, theme};
use crate::tree::{self, Entry, Tag};
use crate::{icon, layout};

/// The glyph, the note and the request of a key.
pub(crate) type Key<P> = (&'static str, &'static str, P);

/// The parts of a file's heading.
pub(crate) struct Heading<'a, P> {
    /// The path of the file as the page words it.
    pub(crate) path: &'a str,
    pub(crate) tag: Option<Tag>,
    /// Whether the page leaves the file out and strikes its name.
    pub(crate) struck: bool,
    /// Whether the parts of the file are hidden. A caret then takes the place of the start of the line.
    pub(crate) folded: bool,
    /// The words after the folder and the space before each.
    pub(crate) words: Vec<(String, f32, TextFormat)>,
    /// The keys at the right that show under the pointer.
    pub(crate) keys: &'a [Key<P>],
    /// The note and the request of a folder that is a link.
    pub(crate) folder: Option<(&'static str, P)>,
    /// The request of a press elsewhere on the row.
    pub(crate) press: P,
}

/// Draws `heading` across a row of `ui`, and gives the request of the press on it.
pub(crate) fn draw<P: Copy>(ui: &mut Ui, heading: &Heading<P>) -> Option<P> {
    let t = theme(ui);
    let (rect, row) = layout::allocate_row(ui, Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter().rect_filled(rect, 0.0, t.hover_wash());
    }
    let (folder, name) = heading.path.rsplit_once('/').unwrap_or(("", heading.path));
    let cell = t.cell();
    let rule = Stroke::new(1.0, t.line);
    let middle = rect.center().y.round() + 0.5;
    let lead = rect.left() + t.gap..=rect.left() + t.gap * 4.0;
    let mut x = lead.end() + t.gap;
    if heading.folded {
        let center = pos2((lead.start() + lead.end()) * 0.5, rect.center().y);
        let place = Rect::from_center_size(center, Vec2::splat(cell));
        crate::glyph::glyph(ui, place, icon::CARET_RIGHT, SMALL, t.muted);
    } else {
        ui.painter().hline(lead, middle, rule);
    }
    let square = layout::square(x, rect.center().y, cell);
    let entry = Entry::File { tag: heading.tag };
    let ink = crate::glyph::glyph(ui, square, entry.glyph(), SMALL, t.muted);
    if let Some(tag) = heading.tag {
        tree::tag(ui, ink, tag, Color32::TRANSPARENT);
    }
    x += cell + t.gap;
    let color = if heading.struck { t.muted } else { t.text };
    let strike = if heading.struck { Stroke::new(1.0, t.muted) } else { Stroke::NONE };
    let face = |family, color| TextFormat {
        font_id: FontId::new(CODE, family),
        color,
        strikethrough: strike,
        ..Default::default()
    };
    let mut job = LayoutJob::default();
    job.append(name, 0.0, face(theme::mono_semibold(), color));
    if !folder.is_empty() {
        job.append(folder, t.gap, face(FontFamily::Monospace, t.muted));
    }
    for (words, before, format) in &heading.words {
        job.append(words, *before, format.clone());
    }
    let galley = ui.painter().layout_job(job);
    let at = left_center(x, rect.center().y, &galley);
    // The line gives way to the keys under the pointer.
    let keys = rect.right() - t.gap - t.row * heading.keys.len() as f32;
    let clear = keys - t.gap;
    let end = if hovered { clear } else { rect.right() - t.gap };
    let (from, to) = (at.x + galley.size().x + t.gap, end);
    if from < to {
        ui.painter().hline(from..=to, middle, rule);
    }
    let link = heading.folder.filter(|_| !folder.is_empty()).map(|(note, press)| {
        let edge = |chars: usize| at.x + galley.pos_from_cursor(CCursor::new(chars)).left();
        let start = name.chars().count();
        let across = edge(start) + t.gap..=edge(start + folder.chars().count());
        let place = Rect::from_x_y_ranges(across, rect.y_range());
        (place.intersect(rect.with_max_x(clear)), note, press)
    });
    ui.painter()
        .with_clip_rect(rect.with_max_x(clear).intersect(ui.clip_rect()))
        .galley(at, galley, color);
    let mut pressed = row.clicked().then_some(heading.press);
    if let Some((place, note, press)) = link.filter(|(place, ..)| place.is_positive()) {
        let link = ui.interact(place, row.id.with("folder"), Sense::click());
        if link.hovered() {
            let y = place.center().y + CODE * 0.5;
            ui.painter().hline(place.x_range(), y, Stroke::new(1.0, t.muted));
        }
        if crate::note(link.on_hover_cursor(theme::key_cursor()), note).clicked() {
            pressed = Some(press);
        }
    }
    if hovered {
        for (k, &(glyph, note, press)) in heading.keys.iter().enumerate() {
            let place = layout::square(keys + t.row * k as f32, rect.center().y, t.row);
            if key(ui, place, row.id.with(k), glyph, note) {
                pressed = Some(press);
            }
        }
    }
    pressed
}

/// Draws a key over a row in `place`, and gives whether it was pressed.
pub(crate) fn key(ui: &mut Ui, place: Rect, id: Id, glyph: &str, note: &str) -> bool {
    let mut inside = ui.new_child(UiBuilder::new().max_rect(place).id_salt(id));
    crate::button::bare(&mut inside, glyph, note).clicked()
}

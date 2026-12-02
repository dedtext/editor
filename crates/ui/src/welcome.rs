//! The welcome page of a window with no tab.
//!
//! The commands keep large rows, each with its shortcut lined up in a column at the right.

use std::sync::Arc;

use egui::{FontId, Galley, Key, Modifiers, Rect, Sense, Stroke, Ui, Vec2};

use crate::theme::{self, BODY, HINT, SMALL, theme};
use crate::tree::{Entry, Tag};
use crate::{glyph, icon, layout, menu, text};

/// A recent folder, workspace or file, by the name and the path that the row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recent<'a> {
    pub kind: Kind,
    pub name: &'a str,
    /// Where it is, such as `~/src`.
    pub path: &'a str,
    /// The hue that grounds the row of a workspace.
    pub tint: Option<theme::Hue>,
}

/// The kind of thing that a [`Recent`] opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    /// A workspace of several folders.
    Folders,
    File(Option<Tag>),
}

/// A section of recent places under its heading.
pub struct Section<'a, T> {
    pub heading: &'a str,
    pub recents: &'a [Recent<'a>],
    /// The groups of actions in the menu that a right click on one of its rows opens.
    pub menu: &'a [&'a [menu::Action<'a, T>]],
}

/// The request that a click on the welcome page makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick<T> {
    /// Run the command at this index.
    Command(usize),
    /// Open the recent place at this index of the section at the first index.
    Open(usize, usize),
    /// Remove the recent place at this index of the section at the first index from the history.
    Remove(usize, usize),
    /// Do the action of the menu of the recent place at this index of the section at the first index.
    Menu(usize, usize, T),
}

/// The row of the welcome page that the keys have chosen.
#[derive(Clone, Copy, Default)]
struct Cursor {
    /// The index among the commands and then the rows of the sections shown.
    at: Option<usize>,
    /// Whether a key or the pointer has moved the cursor since the page appeared.
    ///
    /// Until then the cursor stays on the first recent place, even one that loads after the page appears.
    moved: bool,
    /// The pass that last drew the page.
    pass: u64,
}

/// The request that a click on a row makes.
enum Click<T> {
    Open,
    Remove,
    Menu(T),
}

/// Draws the welcome page's commands over `sections` of recent places.
///
/// The keys of the shortcuts line up in a column of their own, with each shortcut's modifiers right-aligned against
/// that column, as a menu of macOS aligns them. Each command bands under the pointer, as a row of a menu does.
///
/// The whole block is centered in the page. Where some section has a row, the block is wide enough for paths.
///
/// While `keys` is set, Up and Down move a band through the commands and the recent places, and Enter picks the row
/// under it. The band starts on the first recent place, or on no row where there is none, and then Down chooses the
/// first row and Up the last. A move of the pointer over a row brings the band to it.
pub fn welcome<T: Copy>(
    ui: &mut Ui,
    lines: &[(&str, String)],
    sections: &[Section<T>],
    keys: bool,
) -> Option<Pick<T>> {
    let t = theme(ui);
    let rows = launcher_rows(ui, lines);
    // Each section keeps its index among `sections`, which a pick names.
    let sections: Vec<(usize, &Section<T>)> =
        sections.iter().enumerate().filter(|(_, s)| !s.recents.is_empty()).collect();
    let picks: Vec<Pick<T>> = (0..rows.len())
        .map(Pick::Command)
        .chain(
            sections
                .iter()
                .flat_map(|&(at, s)| (0..s.recents.len()).map(move |k| Pick::Open(at, k))),
        )
        .collect();
    let mut cursor = steer(ui, &picks, rows.len(), keys);
    let mut picked = cursor
        .at
        .filter(|_| keys && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)))
        .map(|at| picks[at]);
    let chosen = cursor.at;
    let moving = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
    let ctx = ui.ctx().clone();
    let mut point = |index: usize, response: &egui::Response| {
        if moving && response.hovered() && cursor.at != Some(index) {
            cursor = Cursor { at: Some(index), moved: true, ..cursor };
            // The band follows on the next pass, since the rows before this one have drawn.
            ctx.request_repaint();
        }
    };
    let narrow = launcher_width(ui, &rows);
    let width = if sections.is_empty() { narrow } else { narrow.max((t.row * 21.0).round()) };
    crate::layout::centered(ui, width, |ui| {
        let commands = rows.len();
        picked = launch(ui, rows, width, chosen, &mut point).map(Pick::Command).or(picked);
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut index = commands;
        for (shown, &(at, section)) in sections.iter().enumerate() {
            // The first heading stands further from the commands than the sections stand from each other.
            ui.add_space(if shown == 0 { t.gap * 6.0 } else { t.gap * 4.0 });
            heading(ui, section.heading);
            ui.add_space(t.gap);
            for (k, recent) in section.recents.iter().enumerate() {
                let (click, response) = row(ui, recent, section.menu, chosen == Some(index));
                point(index, &response);
                index += 1;
                picked = match click {
                    Some(Click::Open) => Some(Pick::Open(at, k)),
                    Some(Click::Remove) => Some(Pick::Remove(at, k)),
                    Some(Click::Menu(value)) => Some(Pick::Menu(at, k, value)),
                    None => picked,
                };
            }
        }
    });
    let id = ui.scope_id().with("welcome cursor");
    ui.data_mut(|d| d.insert_temp(id, cursor));
    picked
}

/// Moves the cursor of the welcome page over `picks` by the keys, and gives it.
///
/// The cursor starts over where the page was not drawn on the pass before, as in a new window or once the last tab
/// closes. The recent places start at the index `commands`.
fn steer<T>(ui: &mut Ui, picks: &[Pick<T>], commands: usize, keys: bool) -> Cursor {
    let id = ui.scope_id().with("welcome cursor");
    let pass = ui.ctx().cumulative_pass_nr();
    let stored: Option<Cursor> = ui.data(|d| d.get_temp(id));
    let mut cursor = stored.filter(|c| c.moved && c.pass + 1 >= pass).unwrap_or_default();
    cursor.pass = pass;
    if !cursor.moved {
        cursor.at = (commands < picks.len()).then_some(commands);
    }
    cursor.at = cursor.at.filter(|&at| at < picks.len());
    let Some(last) = picks.len().checked_sub(1).filter(|_| keys) else { return cursor };
    let [down, up] = [Key::ArrowDown, Key::ArrowUp]
        .map(|key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key)));
    let at = match (cursor.at, down, up) {
        (None, true, _) => Some(0),
        (None, false, true) => Some(last),
        (Some(at), true, false) => Some((at + 1).min(last)),
        (Some(at), false, true) => Some(at.saturating_sub(1)),
        (at, ..) => at,
    };
    if at != cursor.at {
        cursor = Cursor { at, moved: true, ..cursor };
    }
    cursor
}

/// Draws `title` in semibold at body size in a hairline that runs across the column.
fn heading(ui: &mut Ui, title: &str) {
    let t = theme(ui);
    let font = FontId::new(BODY, theme::semibold());
    let galley = ui.painter().layout_no_wrap(title.to_owned(), font, t.text);
    let (rect, _) = layout::allocate_row(ui, Sense::hover());
    // The title lines up with the rows' names. The hairline runs between the edges where the commands' words start and
    // end, leading into the title as a find leads into a file's header, and a gap from it.
    let x = rect.left() + name_inset(&t);
    let y = rect.center().y.round() + 0.5;
    let line = Stroke::new(1.0, t.line);
    let edges = rect.shrink2(Vec2::new(t.gap, 0.0));
    ui.painter().hline(edges.left()..=x - t.gap, y, line);
    ui.painter().hline(x + galley.size().x + t.gap..=edges.right(), y, line);
    ui.painter().galley(text::left_center(x, rect.center().y, &galley), galley, t.text);
}

/// Measures how far the ink of a file's glyph stands in from the left end of its cell.
fn glyph_inset(ui: &Ui, t: &crate::Theme) -> f32 {
    let font = FontId::new(SMALL, theme::icons());
    let glyph = Entry::File { tag: None }.glyph().to_owned();
    let galley = ui.painter().layout_no_wrap(glyph, font, t.muted);
    ((t.cell() - glyph::ink(&galley).width()) * 0.5).round()
}

/// Measures the distance from the column's edge to a row's name.
fn name_inset(t: &crate::Theme) -> f32 {
    t.gap + t.cell() + t.gap
}

/// Draws the row of `recent` and gives its response and the request that a click on the row makes.
///
/// A right click opens the menu of `groups`. While `chosen` or under the pointer, the row bands square between the ends
/// of a heading's hairline, in the colors of a palette's row. A workspace's row bands in a deeper shade of its hue.
/// Under the pointer a × stands in for its path.
fn row<T: Copy>(
    ui: &mut Ui,
    recent: &Recent,
    groups: &[&[menu::Action<T>]],
    chosen: bool,
) -> (Option<Click<T>>, egui::Response) {
    let plain = theme(ui);
    let t = recent.tint.map_or(plain, |hue| plain.tinted(hue, theme::Share::Half));
    let (rect, response) = layout::allocate_row(ui, Sense::click());
    let hovered = response.hovered() || response.contains_pointer();
    // As a palette's row does, a plain row bands in the selection's color while chosen. A workspace's row deepens its
    // own hue instead, so that the band does not hide it.
    let base = if recent.tint.is_some() { t.bg } else { ui.visuals().panel_fill };
    let band = rect.shrink2(Vec2::new(t.gap, 0.0));
    let ground = match (recent.tint, chosen, hovered) {
        (Some(hue), true, _) | (Some(hue), false, true) => plain.hue_band(hue, chosen),
        (None, true, _) => base.blend(ui.visuals().selection.bg_fill),
        (None, false, true) => t.raised_hover(),
        (_, false, false) => base,
    };
    if ground != ui.visuals().panel_fill {
        ui.painter().rect_filled(band, 0.0, ground);
    }
    let cell = t.cell();
    let glyph_at = layout::square(rect.left() + t.gap, rect.center().y, cell);
    let glyph = match recent.kind {
        Kind::Folder => Entry::Folder { open: None }.glyph(),
        Kind::Folders => icon::FOLDERS,
        Kind::File(_) => Entry::File { tag: None }.glyph(),
    };
    let ink = glyph::glyph(ui, glyph_at, glyph, SMALL, t.muted);
    if let Kind::File(Some(tag)) = recent.kind {
        crate::tree::tag(ui, ink, tag, ground);
    }
    let name_x = rect.left() + name_inset(&t);
    let mut right = rect.right() - t.gap;
    // The path stands as far in from the band's right end as a file's glyph stands in from its left end.
    let path_end = right - glyph_inset(ui, &t);
    let mut removed = false;
    if hovered {
        let x = layout::square(right - cell, rect.center().y, cell);
        let hit = ui.interact(x, response.id.with("remove"), Sense::click());
        let color = if hit.hovered() { t.text } else { t.muted };
        glyph::glyph(ui, x, icon::X, SMALL, color);
        removed =
            crate::note(hit.on_hover_cursor(theme::key_cursor()), "Remove from Recents").clicked();
        right = x.left() - t.gap;
    }
    // The name comes first, and the path has the room after it, cut at the path's start where it runs longer.
    let font = FontId::proportional(HINT);
    let name = ui.painter().layout_no_wrap(recent.name.to_owned(), font, t.text);
    let clip = Rect::from_x_y_ranges(name_x..=right.max(name_x), rect.y_range());
    let at = text::left_center(name_x, rect.center().y, &name);
    let name_end = name_x + name.size().x;
    ui.painter().with_clip_rect(clip).galley(at, name, t.text);
    let room = name_end + t.gap * 2.0..=right;
    if !hovered && room.start() < room.end() {
        let font = FontId::proportional(SMALL);
        let path = ui.painter().layout_no_wrap(recent.path.to_owned(), font, t.subtle);
        let at = text::left_center(path_end - path.size().x, rect.center().y, &path);
        let clip = Rect::from_x_y_ranges(*room.start()..=path_end, rect.y_range());
        ui.painter().with_clip_rect(clip).galley(at, path, t.subtle);
    }
    let picked = match groups.is_empty() || !menu::context_open(&response) {
        true => None,
        false => menu::context(&response, groups),
    };
    let click = if removed {
        Some(Click::Remove)
    } else if response.clicked() {
        Some(Click::Open)
    } else {
        picked.map(Click::Menu)
    };
    (click, response)
}

/// Lays out the name, modifiers and key of each of `lines` for the commands.
fn launcher_rows(ui: &Ui, lines: &[(&str, String)]) -> Vec<Row> {
    let t = theme(ui);
    let font = FontId::proportional(BODY);
    let layout = |s: &str, color| ui.fonts_mut(|f| f.layout_no_wrap(s.into(), font.clone(), color));
    lines
        .iter()
        .map(|(name, key)| {
            let (modifiers, key) = split_shortcut(key);
            (layout(name, t.text), layout(modifiers, t.muted), layout(key, t.muted))
        })
        .collect()
}

/// Measures the narrowest width that every row of `rows` fits in.
fn launcher_width(ui: &Ui, rows: &[Row]) -> f32 {
    let t = theme(ui);
    let widest =
        |side: fn(&Row) -> &Arc<Galley>| rows.iter().map(|r| side(r).size().x).fold(0.0, f32::max);
    let (names, modifiers, keys) = (widest(|r| &r.0), widest(|r| &r.1), widest(|r| &r.2));
    (names + t.gap * 4.0 + modifiers + keys + t.gap * 2.0).ceil()
}

/// Draws `rows` of the commands `width` wide, and returns the index of the row that is clicked.
///
/// The rows at `chosen` and under the pointer band as a palette's rows do. `point` sees each row's response.
fn launch(
    ui: &mut Ui,
    rows: Vec<Row>,
    width: f32,
    chosen: Option<usize>,
    point: &mut impl FnMut(usize, &egui::Response),
) -> Option<usize> {
    let t = theme(ui);
    let keys = rows.iter().map(|r| r.2.size().x).fold(0.0, f32::max);
    let mut clicked = None;
    ui.spacing_mut().item_spacing.y = t.gap * 0.25;
    for (at, (name, modifier, key)) in rows.into_iter().enumerate() {
        let size = Vec2::new(width, (t.row * 1.5).round());
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        point(at, &response);
        let highlighted = chosen == Some(at);
        if highlighted || response.hovered() {
            let fill = ui.style().interact_selectable(&response, highlighted).weak_bg_fill;
            ui.painter().rect_filled(rect, t.radius, fill);
        }
        let inner = rect.shrink2(Vec2::new(t.gap, 0.0));
        let middle = rect.center().y;
        let column = inner.right() - keys;
        let left = text::left_center(inner.left(), middle, &name);
        let modifier_at = text::left_center(column - modifier.size().x, middle, &modifier);
        let key_at = text::left_center(column, middle, &key);
        ui.painter().galley(left, name, t.text);
        ui.painter().galley(modifier_at, modifier, t.muted);
        ui.painter().galley(key_at, key, t.muted);
        if response.on_hover_cursor(theme::key_cursor()).clicked() {
            clicked = Some(at);
        }
    }
    clicked
}

/// The name of a row of the commands, the modifiers of its shortcut and the key of its shortcut.
type Row = (Arc<Galley>, Arc<Galley>, Arc<Galley>);

/// Splits the formatted `shortcut` into the modifiers and the key.
///
/// A shortcut that egui writes with `+` splits after its last `+`, and one of macOS's symbols splits after them.
fn split_shortcut(shortcut: &str) -> (&str, &str) {
    let key = match shortcut.rfind('+') {
        Some(at) if at + 1 < shortcut.len() => &shortcut[at + 1..],
        _ => shortcut.trim_start_matches(['⌃', '⌥', '⇧', '⌘']),
    };
    shortcut.split_at(shortcut.len() - key.len())
}

#[cfg(test)]
mod tests;

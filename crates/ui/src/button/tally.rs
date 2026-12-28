//! The tally of findings.

use crate::layout::square;
use crate::text::left_center;
use crate::theme::{HINT, SMALL};
use crate::tree::caret;
use crate::{icon, theme};
use egui::{Button, Color32, FontId, Popup, Response, RichText, Sense, Ui, Vec2};

use super::*;

/// The things that a count in a tree's row or on the status line counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TallyKind {
    Errors,
    Warnings,
    /// The conflicts that a rebase marked and that are not yet resolved.
    Conflicts,
    /// The slices of an array that have a NaN or an infinity.
    NonFinite,
    /// The slices of an array whose least or greatest value lies far from those of the others.
    Outliers,
}

impl TallyKind {
    /// The kinds that a tree's row counts.
    pub(crate) const ALL: [TallyKind; 3] =
        [TallyKind::Errors, TallyKind::Warnings, TallyKind::Conflicts];

    /// The glyph and the tone of its count.
    ///
    /// The kinds of an array describe data rather than faults in code, so they avoid `danger` and `warn`.
    pub(crate) fn glyph(self, t: &theme::Theme) -> (&'static str, Color32) {
        match self {
            TallyKind::Errors => (icon::X_CIRCLE, t.danger),
            TallyKind::Warnings => (icon::WARNING, t.warn),
            TallyKind::Conflicts => (icon::GIT_DIFF, t.conflicted()),
            TallyKind::NonFinite => (icon::EMPTY, t.hues.of(theme::Hue::Teal)),
            TallyKind::Outliers => (icon::PULSE, t.hues.of(theme::Hue::Purple)),
        }
    }

    /// Names the kind in the singular and the plural.
    fn nouns(self) -> [&'static str; 2] {
        match self {
            TallyKind::Errors => ["error", "errors"],
            TallyKind::Warnings => ["warning", "warnings"],
            TallyKind::Conflicts => ["conflict", "conflicts"],
            TallyKind::NonFinite => ["slice with NaN or infinity", "slices with NaN or infinity"],
            TallyKind::Outliers => ["outlier", "outliers"],
        }
    }
}

/// One error, warning or conflict in the file `path`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Finding<'a> {
    pub path: Option<&'a str>,
    pub place: Option<(usize, usize)>,
    pub message: &'a str,
}

/// Counts `findings` and opens their filterable list.
///
/// - A file's row names the file, with its folder muted after the name, and counts its findings that match the filter.
/// - An error's or a warning's file row folds under it a line for each, which a click picks alone.
/// - A conflict's file row is picked whole, as its first conflict.
pub fn tally(ui: &mut Ui, id_salt: &str, findings: &[Finding], kind: TallyKind) -> Option<usize> {
    if findings.is_empty() {
        return None;
    }
    let t = theme(ui);
    let [one, many] = kind.nouns();
    let noun = if findings.len() == 1 { one } else { many };
    let response = tally_key(ui, id_salt, findings.len(), kind);
    let width = (t.row * 28.0).min((ui.ctx().content_rect().width() - t.gap * 4.0).max(t.row));
    let query_id = response.id.with("filter");
    let mut query = ui.data_mut(|d| d.get_temp::<String>(query_id).unwrap_or_default());
    // The files that are folded shut, which all open again as the list opens.
    let shut_id = response.id.with("shut");
    let mut shut = ui.data_mut(|d| d.get_temp::<Vec<Option<String>>>(shut_id).unwrap_or_default());
    if response.clicked() {
        query.clear();
        shut.clear();
    }
    let mut picked = None;
    placed(ui, Popup::menu(&response), &response)
        .width(width)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(width);
            let hint = format!("Filter {} {noun}", findings.len());
            let changed = crate::face::filter(ui, &mut query, &hint).changed();
            let lowered = query.to_lowercase();
            let mut files: Vec<(Option<&str>, Vec<usize>)> = Vec::new();
            for (at, f) in findings.iter().enumerate() {
                let text = format!("{} {}", f.path.unwrap_or(""), f.message);
                if !crate::face::matches(&lowered, &text) {
                    continue;
                }
                match files.iter_mut().find(|(path, _)| *path == f.path) {
                    Some((_, ats)) => ats.push(at),
                    None => files.push((f.path, vec![at])),
                }
            }
            let height = (t.row * 18.0).min(ui.ctx().content_rect().height() * 0.5);
            // The popup's room is its size the frame before, so the list asks for its own height or never grows past it.
            let mut scroll =
                egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height);
            if changed {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            scroll.show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if files.is_empty() {
                    crate::hint(ui, &format!("No matching {many}"));
                }
                for (path, ats) in &files {
                    picked = picked.or(file_findings(ui, (*path, ats), &mut shut, findings, kind));
                }
            });
            if picked.is_some() {
                ui.close();
            }
        });
    ui.data_mut(|d| (d.insert_temp(query_id, query), d.insert_temp(shut_id, shut)));
    picked
}

/// Draws the row of a [`tally`]'s file `path`, then the lines of the findings `ats` under the row while open.
fn file_findings(
    ui: &mut Ui,
    (path, ats): (Option<&str>, &[usize]),
    shut: &mut Vec<Option<String>>,
    findings: &[Finding],
    kind: TallyKind,
) -> Option<usize> {
    let t = theme(ui);
    let folds = kind != TallyKind::Conflicts;
    let key = path.map(str::to_string);
    let mut open = folds && !shut.contains(&key);
    if let Some(path) = path {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let caret = folds.then(|| (caret(open), t.muted));
        let lead = [caret, Some((icon::FILE, t.muted))];
        let row = tally_row(ui, lead, [name, folder], &ats.len().to_string());
        if !folds {
            return row.clicked().then_some(ats[0]);
        }
        if row.clicked() {
            open = !open;
            if open { shut.retain(|p| *p != key) } else { shut.push(key) }
        }
    }
    if !open {
        return None;
    }
    // A finding's glyph stands under the glyph of its file, one caret's cell in from the left.
    let (glyph, color) = kind.glyph(&t);
    let lead = [path.map(|_| ("", t.muted)), Some((glyph, color))];
    let mut picked = None;
    for &at in ats {
        let f = &findings[at];
        let end = f
            .place
            .map_or(String::new(), |(line, column)| format!("Ln {}, Col {}", line + 1, column + 1));
        if tally_row(ui, lead, [f.message, ""], &end).clicked() {
            picked = Some(at);
        }
    }
    picked
}

/// Draws a row of a [`tally`].
///
/// - Each glyph of `lead` sits in a cell of its own, and an empty glyph leaves its cell blank.
/// - `name` follows, each of its lines cut before `end`, with `detail` muted after it.
/// - `end` is muted at the row's far end.
///
/// A name of more than one line, such as rustc's message with its note, makes the row taller by its lines after the
/// first. The glyphs and `end` are level with its first line.
fn tally_row(
    ui: &mut Ui,
    lead: [Option<(&str, Color32)>; 2],
    [name, detail]: [&str; 2],
    end: &str,
) -> Response {
    let t = theme(ui);
    let font = FontId::proportional(HINT);
    let job = crate::markup::message(name.trim_end(), font.clone(), t.text, &t);
    let galley = ui.painter().layout_job(job);
    let first = galley.rows.first().map_or(0.0, |row| row.height());
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), t.row + galley.size().y - first),
        Sense::click(),
    );
    if response.hovered() {
        ui.painter().rect_filled(rect, t.radius, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let middle = rect.top() + t.row * 0.5;
    let cell = t.cell();
    let mut x = rect.left() + t.gap * 0.5;
    for (glyph, color) in lead.into_iter().flatten() {
        if !glyph.is_empty() {
            crate::glyph::glyph(ui, square(x, middle, cell), glyph, SMALL, color);
        }
        x += cell;
    }
    x += t.gap * 0.5;
    let mut right = rect.right() - t.gap * 0.5;
    if !end.is_empty() {
        let end = ui.painter().layout_no_wrap(end.to_owned(), font.clone(), t.muted);
        right -= end.size().x;
        ui.painter().galley(left_center(right, middle, &end), end, t.muted);
        right -= t.gap;
    }
    // The name is cut at the row's end and runs on in place under the pointer, and its detail shows where it fits.
    let fill = ui.visuals().widgets.hovered.weak_bg_fill;
    let line = |galley: std::sync::Arc<egui::Galley>, left: f32, color: Color32| {
        let at = egui::pos2(left, middle - first * 0.5);
        let width = galley.size().x;
        let id = response.id.with(left.to_bits());
        let over = crate::text::run_on(
            ui,
            id,
            response.hovered(),
            (at, galley, color),
            (rect, right),
            fill,
        );
        (!over).then_some(left + width)
    };
    let x = line(galley, x, t.text).map(|x| x + t.gap * 0.5);
    if let Some(x) = x.filter(|&x| !detail.is_empty() && x < right) {
        let detail = ui.painter().layout_no_wrap(detail.into(), font, t.muted);
        line(detail, x, t.muted);
    }
    response
}

/// Draws the faceless key of a count of `kind`, led by its glyph.
fn tally_key(ui: &mut Ui, id_salt: &str, count: usize, kind: TallyKind) -> Response {
    let t = theme(ui);
    let (glyph, color) = kind.glyph(&t);
    let glyph = RichText::new(glyph).size(HINT).family(theme::icons()).color(color);
    let count = RichText::new(count.to_string()).size(HINT).color(color);
    quiet(ui, id_salt, Button::new((glyph, count)))
}

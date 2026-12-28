//! Text boxes, the add key of a list and the command palette.

use crate::face::inset;
use crate::theme::HINT;
use crate::{icon, theme};
use egui::{
    Color32, CornerRadius, FontId, Key, Modifiers, Rect, Response, RichText, TextEdit, Ui, Vec2,
};

/// Edits the title of a notebook's code cell in place.
///
/// The text is set in from the edge as a control's is, and the box is as tall as the text. The text is written to
/// `value` once the box loses the focus. A title too long for the box wraps, as a heading does. The title stays one
/// line, so Enter leaves the box and a pasted line break becomes a space.
pub fn name(ui: &mut Ui, value: &mut String, placeholder: &str) -> Response {
    let (margin, size) = (inset(ui), crate::code::cell_heading());
    on_leave(ui, value, |ui, typed| in_place(ui, typed, placeholder, size, margin))
}

/// Measures the height of the first line of a [`name`].
pub fn name_row(ui: &Ui) -> f32 {
    let font = egui::FontId::new(crate::code::cell_heading(), theme::semibold());
    let margin = inset(ui);
    ui.fonts_mut(|f| f.row_height(&font)) + f32::from(margin.top) + f32::from(margin.bottom)
}

fn in_place(
    ui: &mut Ui,
    value: &mut String,
    placeholder: &str,
    size: f32,
    margin: egui::Margin,
) -> Response {
    let t = theme(ui);
    let font = egui::FontId::new(size, theme::semibold());
    let width = ui.available_width();
    let hint = RichText::new(placeholder).font(font.clone()).color(t.muted);
    let id = ui.auto_id_with("field");
    if ui.memory(|m| m.has_focus(id))
        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
    {
        ui.memory_mut(|m| m.surrender_focus(id));
    }
    let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, wrap: f32| {
        let text = text.as_str().to_owned();
        let job = egui::text::LayoutJob::simple(text, font.clone(), t.text, wrap);
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let response = ui
        .scope(|ui| {
            let visuals = ui.visuals_mut();
            visuals.text_edit_bg_color = Some(egui::Color32::TRANSPARENT);
            // Only the focus outlines the title.
            visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
            visuals.widgets.hovered.bg_stroke = egui::Stroke::NONE;
            ui.add(
                TextEdit::multiline(value)
                    .id(id)
                    .font(font.clone())
                    .text_color(t.text)
                    .hint_text(hint)
                    .margin(margin)
                    .desired_width(width)
                    .desired_rows(1)
                    .return_key(None)
                    .layouter(&mut layouter),
            )
        })
        .inner;
    if value.contains(['\n', '\r']) {
        *value = value.replace("\r\n", " ").replace(['\n', '\r'], " ");
    }
    response
}

/// Draws `field` and writes its text to `value` once its box loses the focus.
fn on_leave(
    ui: &mut Ui,
    value: &mut String,
    field: impl FnOnce(&mut Ui, &mut String) -> Response,
) -> Response {
    let key = ui.auto_id_with("text");
    let mut copy = ui.data(|d| d.get_temp::<String>(key)).unwrap_or_else(|| value.clone());
    let response = field(ui, &mut copy);
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(key, copy));
    } else if ui.data_mut(|d| d.remove_temp::<String>(key)).is_some() {
        *value = copy;
    }
    response
}

/// The side of a [`Swatch`].
const SWATCH: f32 = 10.0;

/// One choice drawn by a [`palette`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub name: String,
    /// The folder of `name`, drawn `subtle` before it and a slash.
    pub folder: String,
    /// Muted after the name on the same line.
    pub detail: String,
    /// The zero-based chars that the query matches in the path.
    pub matched: Vec<usize>,
    /// Words drawn muted at the row's right end, such as the shortcut `⌘N` or the folder of a worktree.
    pub keys: String,
    /// Whether ⌘↩ edits the choice.
    pub edits: bool,
    /// Whether the spans of its name between backticks are code, as in "New Theme `Dusk`".
    pub spans: bool,
    /// The commits behind and ahead of an upstream, drawn after the keys as the status line draws them.
    pub behind: usize,
    pub ahead: usize,
    /// Whether the choice cannot run now.
    pub muted: bool,
    /// Whether the row recedes like an ignored file in the tree.
    pub faint: bool,
    /// Whether its name is code, such as a line number.
    pub code: bool,
    /// The mark in a column before the name.
    ///
    /// The column is kept on every row where any choice is `Some`, so that the names line up.
    pub mark: Option<Mark>,
    /// The swatch between the mark and the name.
    pub swatch: Option<Swatch>,
    /// Whether a hairline parts this choice from the choices under it.
    ///
    /// The hairline scrolls with the choices. Only the first divided choice has one, and the last choice never does.
    pub divided: bool,
    /// The name of the section that this choice starts, or empty.
    pub label: String,
}

/// The mark in the column before a choice's name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    Blank,
    /// The choice in use, drawn as a check in the accent.
    Check,
    /// A choice in use somewhere else, such as a branch that another worktree has checked out, drawn as a muted `+`.
    Elsewhere,
}

/// A color that leads the name of a [`Choice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swatch {
    Hue(theme::Hue),
    /// An empty ring, for a color that the editor picks.
    Automatic,
    /// An empty ring struck through, for no color.
    None,
}

/// The choices of a [`palette`] that a frame picked and highlighted, and whether the pick had the primary modifier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PaletteResponse {
    /// The choice picked, which also closes it.
    pub picked: Option<usize>,
    /// The choice that the keys or the pointer last rested on, while it stays open with choices.
    pub highlighted: Option<usize>,
    /// Whether the primary modifier (⌘ or Ctrl) was pressed.
    pub modified: bool,
    /// Whether Escape or Backspace in the empty box of a [`palette_under`] goes back to the list above.
    pub back: bool,
}

/// A mode of a [`palette`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Runs a command.
    Command,
    /// Goes to a place in the file shown, such as a line.
    GoTo,
}

impl Mode {
    pub fn prefix(self) -> char {
        match self {
            Mode::Command => '>',
            Mode::GoTo => ':',
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Mode::Command => icon::CARET_RIGHT,
            Mode::GoTo => icon::HASH,
        }
    }

    /// The mode that `query` is in among `modes`.
    fn matching<'a>(query: &str, modes: &[(Mode, &'a str)]) -> Option<(Mode, &'a str)> {
        modes.iter().copied().find(|(mode, _)| query.starts_with(mode.prefix()))
    }
}

/// The choices that match a [`palette`]'s query out of all that it searched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tally {
    pub matched: usize,
    pub searched: usize,
    /// Whether the choices are still being matched and may be those of an earlier query.
    pub pending: bool,
}

/// The fewest [`palette`] choices shown at once, even where the page is short.
const CHOICE_ROWS: usize = 12;
const EDIT: &str = if cfg!(target_os = "macos") { "Edit ⌘↩" } else { "Edit Ctrl+Enter" };

/// The share of the page that a [`palette`]'s list may reach down.
const REACH: f32 = 2.0 / 3.0;

/// Draws a search box at the top of the page while `open`.
///
/// - Up and Down move the highlight, and so does a moving pointer. Typing moves it back to the top.
/// - Enter or a click picks a choice. Escape or a click outside closes the palette.
/// - A pick with ⌘ or Ctrl down sets [`PaletteResponse::modified`].
/// - A `query` that starts with a mode's prefix shows that mode's glyph and placeholder. Backspace in the empty box
///   leaves the mode.
///
/// A caller that changes `query` starts the list at its top again, with the caret at the end of the query.
///
/// A [`Tally`] from `choose` is shown at the right end of the box.
pub fn palette(
    ui: &mut Ui,
    open: &mut bool,
    query: &mut String,
    prompt: (&str, &[(Mode, &str)]),
    choose: impl Fn(&str) -> (Vec<Choice>, Option<Tally>),
) -> PaletteResponse {
    draw(ui, (open, query), prompt, None, choose)
}

/// Draws a [`palette`] that shows the name `parent` of the list above before the query.
///
/// Escape or Backspace in the empty box leaves it open and sets [`PaletteResponse::back`], for the list above to take its
/// place. A click outside still closes it.
pub fn palette_under(
    ui: &mut Ui,
    (open, query): (&mut bool, &mut String),
    parent: &str,
    placeholder: &str,
    choose: impl Fn(&str) -> (Vec<Choice>, Option<Tally>),
) -> PaletteResponse {
    draw(ui, (open, query), (placeholder, &[]), Some(parent), choose)
}

fn draw(
    ui: &mut Ui,
    (open, query): (&mut bool, &mut String),
    (placeholder, modes): (&str, &[(Mode, &str)]),
    parent: Option<&str>,
    choose: impl Fn(&str) -> (Vec<Choice>, Option<Tally>),
) -> PaletteResponse {
    if !*open {
        return PaletteResponse::default();
    }
    crate::popover::cover(ui.ctx());
    let t = theme(ui);
    let id = ui.scope_id().with("palette");
    let highlight_id = id.with("highlight");
    let page = ui.max_rect();
    // Take the keys before the box draws, or the text edit uses them.
    let (down, up, entered, escaped, modified) = ui.input_mut(|i| {
        let modified = i.consume_key(Modifiers::COMMAND, Key::Enter);
        // A list under another reads Backspace in the empty box as Escape.
        let erased =
            parent.is_some() && query.is_empty() && i.consume_key(Modifiers::NONE, Key::Backspace);
        (
            i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown),
            i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::Enter) || modified,
            i.consume_key(Modifiers::NONE, Key::Escape) || erased,
            modified,
        )
    });
    let mut highlight: usize = ui.data(|d| d.get_temp(highlight_id)).unwrap_or(0);
    let query_id = id.with("query");
    let replaced = ui.data(|d| d.get_temp::<String>(query_id)).is_some_and(|last| last != *query);
    let width = (t.row * 24.0).min(page.width() - t.gap * 4.0).round();
    let left = page.center().x - width * 0.5;
    // A palette that would reach the window's buttons starts under them.
    let under = crate::band::lights(ui) && left < page.left() + crate::band::LIGHTS_WIDTH;
    let drop = if under { crate::band::band_floor(ui, true) } else { t.gap * 2.0 };
    let at = egui::pos2(left, page.top() + drop);
    let frame = crate::popover::framed(ui.style(), t.card_radius, t.gap);
    let (mut picked, mut highlighted, mut picked_modified) = (None, None, false);
    let area = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .fade_in(false)
        .show(ui.ctx(), |ui| {
            frame.show(ui, |ui| {
                ui.set_width(width - 2.0 * t.gap);
                let mode = Mode::matching(query, modes);
                if let Some((mode, _)) = mode
                    && query.len() == mode.prefix().len_utf8()
                {
                    ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Backspace))
                        .then(|| query.clear());
                }
                let prefix = mode.map(|(mode, _)| mode.prefix());
                let mut bare =
                    prefix.and_then(|p| query.strip_prefix(p)).unwrap_or(query).to_string();
                let glyph = mode.map_or(icon::MAGNIFYING_GLASS, |(mode, _)| mode.glyph());
                let hint = mode.map_or(placeholder, |(_, hint)| hint);
                let typed = crate::face::led(ui, &mut bare, hint, (glyph, parent));
                let box_bottom = ui.min_rect().bottom();
                if typed.changed() {
                    *query = match prefix {
                        Some(p) => format!("{p}{}", bare.trim_start_matches(p)),
                        None => bare,
                    };
                }
                if !typed.has_focus() || replaced {
                    typed.request_focus();
                    // A reopened palette puts the caret at the end of the query.
                    egui::text_edit::TextEditState::default().store(ui.ctx(), typed.id);
                }
                let changed = typed.changed() || replaced;
                let (choices, tally) = choose(query);
                let pending = tally.is_some_and(|t| t.pending);
                if let Some(Tally { matched, searched, pending: false }) = tally {
                    // The count sits at the right end of the box.
                    let end = typed.rect.right_center();
                    let font = FontId::proportional(HINT);
                    let count = format!("{matched}/{searched}");
                    ui.painter().text(end, egui::Align2::RIGHT_CENTER, count, font, t.muted);
                }
                if changed {
                    highlight = 0;
                }
                let last = choices.len().saturating_sub(1);
                highlight = (highlight + down).saturating_sub(up).min(last);
                if entered && !choices.is_empty() {
                    (picked, picked_modified) = (Some(highlight), modified);
                }
                if choices.is_empty() && pending {
                    return;
                }
                if choices.is_empty() {
                    // Place the message one margin under the box, lined up with the rows' names.
                    ui.add_space(ui.min_rect().bottom() + t.gap - ui.cursor().top());
                    ui.horizontal(|ui| {
                        ui.add_space(t.gap);
                        crate::hint(ui, "No matches.");
                    });
                    return;
                }
                let (moved, keyed) = (down + up > 0, highlight);
                ui.add_space(t.gap * 0.5);
                ui.spacing_mut().item_spacing.y = 0.0;
                let column = code_column(ui, &choices);
                let moving = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
                let mut add = |ui: &mut Ui, at: usize| {
                    let choice = &choices[at];
                    let row = unfaded(ui, !choice.muted, |ui| {
                        chosen(ui, choice, at == highlight, column)
                    });
                    if row.clicked() {
                        picked = Some(at);
                        picked_modified = ui.input(|i| i.modifiers.command);
                    }
                    // Only a moving pointer takes the highlight, so the keys still work under a still one.
                    if row.hovered() && moving {
                        highlight = at;
                    }
                };
                // A divided choice has a hairline under it, as far from the rows on each side as the first row is
                // from the box. The last choice never has one.
                let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
                let margin = ui.cursor().top() - box_bottom;
                let divided = choices.iter().position(|c| c.divided).filter(|&at| at < last);
                let row = choice_row(&t);
                let rule = 2.0 * margin + stroke.width;
                // The top of each choice and the top of the label over it.
                let mut bottom = 0.0;
                let tops: Vec<(f32, f32)> = (choices.iter().enumerate())
                    .map(|(at, choice)| {
                        let start =
                            bottom + if at > 0 && divided == Some(at - 1) { rule } else { 0.0 };
                        let top = start + label_height(at, choice);
                        bottom = top + row;
                        (top, if choice.label.is_empty() { top } else { start })
                    })
                    .collect();
                let content = bottom;
                // Fit whole rows down to the list's reach on the page, but never fewer than `CHOICE_ROWS`.
                let top = ui.cursor().top();
                let reach =
                    (page.top() + page.height() * REACH - top).max(CHOICE_ROWS as f32 * row);
                let room = reach.min(page.bottom() - t.gap - top);
                let whole = tops.iter().map(|(top, _)| top + row).take_while(|&end| end <= room);
                let height = whole.last().unwrap_or(row);
                // Pad the end so that the list also starts on a whole row once it is scrolled down to its last one.
                let start =
                    tops.iter().map(|&(_, start)| start).find(|&y| y + height >= content - 0.5);
                let total = start.map_or(content, |start| (start + height).max(content));
                // A new query scrolls to the top. A key scrolls just enough to show the highlight.
                let offset_id = id.with("offset");
                let mut offset: f32 = ui.data(|d| d.get_temp(offset_id)).unwrap_or(0.0);
                if changed {
                    offset = 0.0;
                }
                if moved {
                    let (top, at) = tops[keyed];
                    offset = offset.min(at).max(top + row - height);
                    // Start the list on a row's top, so its first row is whole.
                    let whole = tops.iter().map(|&(_, start)| start).find(|&y| y >= offset - 0.5);
                    offset = whole.unwrap_or(offset).min(at);
                }
                let mut list = egui::ScrollArea::vertical()
                    .id_salt(id.with("choices"))
                    .min_scrolled_height(height)
                    .max_height(height)
                    .auto_shrink([false, true]);
                if changed || moved {
                    list = list.vertical_scroll_offset(offset);
                }
                // Lay out only the rows in view. `show_rows` cannot do it because the hairlines make the rows uneven.
                let output = list.show_viewport(ui, |ui, viewport| {
                    ui.set_height(total);
                    let origin = ui.max_rect().left_top();
                    let width = ui.available_width();
                    for (at, &(y, start)) in tops.iter().enumerate() {
                        if y + row < viewport.top() || start > viewport.bottom() {
                            continue;
                        }
                        if start < y {
                            let top = origin + Vec2::new(0.0, y - LABEL_BELOW - LABEL_ROW);
                            let line = Rect::from_min_size(top, Vec2::new(width, LABEL_ROW));
                            label(ui, &choices[at].label, line);
                        }
                        let rect =
                            Rect::from_min_size(origin + Vec2::new(0.0, y), Vec2::new(width, row));
                        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| add(ui, at));
                    }
                    if let Some(at) = divided {
                        let across = egui::Rangef::new(origin.x, origin.x + width).expand(t.gap);
                        let clip = ui.clip_rect().expand2(Vec2::new(t.gap, 0.0));
                        let y = origin.y + tops[at].0 + row + margin + stroke.width * 0.5;
                        ui.painter().with_clip_rect(clip).hline(across, y, stroke);
                    }
                });
                highlighted = Some(highlight);
                ui.data_mut(|d| d.insert_temp(offset_id, output.state.clamped_offset().y));
            });
        });
    ui.data_mut(|d| d.insert_temp(query_id, query.clone()));
    let outside = ui.input(|i| {
        i.pointer.any_pressed()
            && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p))
    });
    let back = escaped && parent.is_some() && picked.is_none() && !outside;
    if picked.is_some() || escaped || outside {
        *open = back;
        ui.data_mut(|d| d.remove::<usize>(highlight_id));
        highlighted = None;
    } else {
        ui.data_mut(|d| d.insert_temp(highlight_id, highlight));
    }
    PaletteResponse { picked, highlighted, modified: picked_modified, back }
}

/// Adds `add` in a `Ui` that is disabled unless `enabled`, without the fade.
///
/// A disabled row ignores clicks and reads as disabled to assistive technology, while its own colors say that
/// the row recedes. The fade would take a `subtle` row below `subtle`.
fn unfaded<R>(ui: &mut Ui, enabled: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    let opacity = ui.opacity();
    ui.add_enabled_ui(enabled, |ui| {
        ui.set_opacity(opacity);
        add(ui)
    })
    .inner
}

/// Measures the height of a [`palette`]'s row.
fn choice_row(t: &theme::Theme) -> f32 {
    t.row - t.gap * 0.5
}

/// The height of a label's line, and the space between it and the choices on each side.
const LABEL_ROW: f32 = 17.0;
const LABEL_ABOVE: f32 = 6.0;
const LABEL_BELOW: f32 = 3.0;

/// Measures the label over `choice` with the space around it.
///
/// The label of the first choice has the box's margin over it and needs no space of its own.
fn label_height(at: usize, choice: &Choice) -> f32 {
    match choice.label.is_empty() {
        true => 0.0,
        false => LABEL_ROW + LABEL_BELOW + if at > 0 { LABEL_ABOVE } else { 0.0 },
    }
}

/// Draws `text` over the choices' names in a hairline that crosses the card at `row`.
fn label(ui: &Ui, text: &str, row: Rect) {
    let t = theme(ui);
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    let painter = ui.painter().with_clip_rect(ui.clip_rect().expand2(Vec2::new(t.gap, 0.0)));
    let galley = painter.layout_job(crate::text::eyebrow_job(ui, text));
    let at = crate::text::left_center(row.left() + t.gap, row.center().y, &galley);
    let (left, right) = (at.x - t.gap * 0.5, at.x + galley.size().x + t.gap * 0.5);
    let y = row.center().y.round() + stroke.width * 0.5;
    painter.hline(row.left() - t.gap..=left, y, stroke);
    painter.hline(right..=row.right() + t.gap, y, stroke);
    painter.galley(at, galley, t.muted);
}

/// Measures the widest name of the `choices` whose names are code.
fn code_column(ui: &Ui, choices: &[Choice]) -> f32 {
    let font = FontId::monospace(theme::BODY);
    let coded = choices.iter().filter(|choice| choice.code);
    coded.fold(0.0, |widest, choice| {
        let galley = ui.painter().layout_no_wrap(choice.name.clone(), font.clone(), Color32::WHITE);
        f32::max(widest, galley.size().x)
    })
}

/// A palette's row.
///
/// A `muted` row is drawn whole in `subtle`. A name that is code is set in the code font and takes at least `column`.
fn chosen(ui: &mut Ui, choice: &Choice, highlighted: bool, column: f32) -> Response {
    let t = theme(ui);
    let size = Vec2::new(ui.available_width(), choice_row(&t));
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    // A row is banded as a tree row is, in its colors and across the card's margin to the card's edges.
    let visuals = ui.style().interact_selectable(&response, highlighted);
    if highlighted || response.hovered() {
        let band = rect.expand2(Vec2::new(t.gap, 0.0));
        let clip = ui.clip_rect().expand2(Vec2::new(t.gap, 0.0));
        ui.painter().with_clip_rect(clip).rect_filled(
            band,
            CornerRadius::ZERO,
            visuals.weak_bg_fill,
        );
    }
    let painter = ui.painter();
    let (end, font) = (rect.right_center() - Vec2::new(t.gap, 0.0), FontId::proportional(HINT));
    let key_color = if choice.muted { t.subtle } else { t.muted };
    // The counts end the row, right to left, and the keys end before them.
    let mut counts = crate::status::git::distance(ui, choice.behind, choice.ahead);
    if let Some(first) = counts.first_mut() {
        first.1 = 0.0;
    }
    let mut right = end.x;
    for (galley, before) in counts.into_iter().rev() {
        let size = galley.size();
        right -= size.x;
        painter.galley(egui::pos2(right, end.y - size.y * 0.5), galley, Color32::PLACEHOLDER);
        right -= before;
    }
    if right < end.x && !choice.keys.is_empty() {
        right -= t.gap;
    }
    let at = egui::pos2(right, end.y);
    let words = match highlighted && choice.edits {
        true => EDIT,
        false => &choice.keys,
    };
    let keys = painter.text(at, egui::Align2::RIGHT_CENTER, words, font, key_color);
    // A mark's column comes before the name, a gap from it.
    let marked = if choice.mark.is_some() { HINT + t.gap } else { 0.0 };
    let lead = marked + if choice.swatch.is_some() { SWATCH + t.gap } else { 0.0 };
    let width = keys.left() - rect.left() - 2.0 * t.gap - lead;
    let name_color = if choice.muted || choice.faint { t.subtle } else { visuals.text_color() };
    let mut parts = vec![(choice.name.as_str(), name_color)];
    if !choice.folder.is_empty() {
        parts.splice(0..0, [(choice.folder.as_str(), t.subtle), ("/", t.subtle)]);
    }
    let mut job = egui::text::LayoutJob::default();
    let font = match choice.code {
        true => FontId::monospace(theme::BODY),
        false => FontId::proportional(theme::BODY),
    };
    let chars = parts.iter().flat_map(|&(text, color)| text.chars().map(move |c| (c, color)));
    for (at, (c, color)) in chars.enumerate() {
        let mut format = egui::TextFormat::simple(font.clone(), color);
        // A match in a choice that cannot run keeps its ground but not the accent.
        if choice.matched.contains(&at) {
            format.background = t.found();
            format.color = if choice.muted { t.subtle } else { t.accent };
        }
        job.append(c.encode_utf8(&mut [0; 4]), 0.0, format);
    }
    if choice.spans {
        job = crate::markup::message(&choice.name, font, name_color, &t);
    }
    // The path and its detail are cut before the row's keys, and run on in place under the pointer.
    let path = painter.layout_job(job);
    let name_width = if choice.code { path.size().x.max(column) } else { path.size().x };
    let room = width - name_width - t.gap;
    let detail = (room > 0.0 && !choice.detail.is_empty()).then(|| {
        let font = FontId::proportional(HINT);
        painter.layout_no_wrap(choice.detail.clone(), font, t.muted)
    });
    let (mut x, end) = (rect.left() + t.gap, rect.left() + t.gap + lead + width);
    let column = Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(HINT, rect.height()));
    match choice.mark {
        Some(Mark::Check) => {
            crate::glyph::glyph(ui, column, icon::CHECK, HINT, t.accent);
        }
        // A plus is set as text, as `git branch` prints it, because the icon's plus outweighs the names.
        Some(Mark::Elsewhere) => {
            let font = FontId::proportional(HINT);
            ui.painter().text(column.center(), egui::Align2::CENTER_CENTER, "+", font, t.muted);
        }
        Some(Mark::Blank) | None => {}
    }
    if let Some(swatch) = choice.swatch {
        let center = egui::pos2(x + marked + SWATCH / 2.0, rect.center().y);
        let (radius, ring) = (SWATCH / 2.0, egui::Stroke::new(1.0, t.subtle));
        match swatch {
            Swatch::Hue(hue) => _ = ui.painter().circle_filled(center, radius, t.hues.of(hue)),
            Swatch::Automatic => _ = ui.painter().circle_stroke(center, radius - 0.5, ring),
            Swatch::None => {
                ui.painter().circle_stroke(center, radius - 0.5, ring);
                let reach = Vec2::splat((radius - 0.5) * std::f32::consts::FRAC_1_SQRT_2);
                _ = ui.painter().line_segment([center - reach, center + reach], ring);
            }
        }
    }
    x += lead;
    for (n, galley) in std::iter::once(path).chain(detail).enumerate() {
        let (size, id) = (galley.size(), response.id.with(n));
        let at = egui::pos2(x, rect.center().y - size.y * 0.5);
        let line = (at, galley, t.text);
        crate::text::run_on(ui, id, response.hovered(), line, (rect, end), visuals.weak_bg_fill);
        x += if n == 0 { name_width } else { size.x } + t.gap;
    }
    response
}

#[cfg(test)]
mod tests;

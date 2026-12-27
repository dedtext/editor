//! The tab band of a pane.

use crate::button::{placed, row_padding};
use crate::drag::Ghost;
use crate::drag::Landing::{After, Before};
use crate::layout::square;
use crate::text::{left_center, one_line};
use crate::theme::oklab::mix_oklab;
use crate::theme::{HINT, SMALL};
use crate::tree::{Entry, dot, tag};
use crate::{icon, theme};
use egui::text::TextFormat;
use egui::{
    Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Rect, Response, Sense,
    Stroke, Ui, Vec2,
};

/// One tab of a [`tabs_with_leading`] band.
///
/// - A transient tab is italic and is replaced by the next one opened, until it is double-clicked.
/// - A dirty tab shows a dot in place of its close glyph.
/// - A deleted file's tab is struck through, as its row in the tree is.
/// - A faded tab's label and glyph recede, as a stale finding does.
#[derive(Debug, Clone, Copy, Default)]
pub struct Tab<'a> {
    pub label: &'a str,
    pub file: Option<Entry>,
    pub transient: bool,
    pub dirty: bool,
    /// Whether the file was deleted.
    pub removed: bool,
    /// The labels of the caller's own rows in the tab's right-click menu, such as Show as Hex.
    pub actions: &'a [&'a str],
    /// The labels of the rows that show the tab in another pane, such as Split Right.
    ///
    /// They end the menu, and follow the [`Tab::actions`] in the place that a picked row gives.
    pub places: &'a [&'a str],
    /// The glyph that leads the label of a tab that is not a file's, such as a search's icon or a terminal's symbol.
    pub glyph: Option<&'a str>,
    /// The full path of the file that a note shows on a long rest. An empty path shows no note.
    pub path: &'a str,
    /// The color of the glyph.
    pub mark: Option<TerminalMark>,
    /// Whether a pane shows the terminal of the tab.
    pub showing: Showing,
    /// Whether the tab is a terminal's, so its label draws a symbol as the terminal does.
    pub terminal: bool,
    pub faded: bool,
    /// The title of the tab's row in the menu of hidden tabs and in the sidebar. An empty title shows the label.
    pub row_title: &'a str,
    /// The folder at the right of the tab's row in the menu of hidden tabs and in the sidebar.
    pub folder: &'a str,
}

/// The place where a terminal shows, for the color of the glyph in the tab band and the sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Showing {
    /// A pane shows the terminal and its timer marks the work, so the glyph stays muted.
    #[default]
    InPane,
    /// Only the tab and the row show the terminal, so the ring and the hourglass are accent.
    ///
    /// The symbol that an app sets turns `heat` of the way to accent, from 0 to 1, after the symbol turns.
    Hidden { heat: f32 },
}

/// A mark on the glyph of a terminal's tab and [`tab_row`](crate::tree::tab_row).
///
/// The mark shows until the tab is seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalMark {
    /// The bell, in the warn color.
    Bell,
    Passed,
    Failed,
}

impl TerminalMark {
    pub(crate) fn color(self, t: &crate::theme::Theme) -> Color32 {
        match self {
            TerminalMark::Bell => t.warn,
            TerminalMark::Passed => t.success,
            TerminalMark::Failed => t.danger,
        }
    }
}

/// The pane under a [`tabs_with_leading`] band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    Code,
    Page,
}

/// Draws a band of tabs with compact controls fixed before the scrolling tabs.
///
/// It returns the [`BandEvents`] of the frame, which include a tab dragged in from another band of the window.
pub fn tabs_with_leading(
    ui: &mut Ui,
    selected: &mut usize,
    tabs: &[Tab],
    over: Over,
    leading: impl FnOnce(&mut Ui),
    actions: impl FnOnce(&mut Ui),
) -> BandEvents {
    let t = theme(ui);
    let height = t.page_header();
    let (band, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    // What follows the band starts at its foot, so that a pane under it is cut at the hairline as it is at its bottom.
    flush(ui);
    ui.painter().rect_filled(band, 0.0, t.sunken);
    // The band's foot, which the shown tab covers.
    ui.painter().hline(band.x_range(), band.bottom() - 0.5, Stroke::new(1.0, t.line));
    let end = Layout::right_to_left(Align::Center);
    let mut ui = ui.new_child(bar(band).layout(end));
    // A sunken control on the band, such as a pill's track, takes the page's ground.
    ui.visuals_mut().extreme_bg_color = t.bg;
    ui.spacing_mut().item_spacing.x = t.gap;
    ui.add_space(t.gap);
    let edge = ui.cursor().right();
    // The band may meet the window's rounded corner at its right, which its last control then follows.
    crate::window_corner::in_corner(&mut ui, crate::window_corner::Corner::TopRight, actions);
    // The controls stand a gap in from each side, and the spacing after the last one is its gap from the tabs.
    // Without any, the tabs reach the band's end.
    let has_controls = ui.cursor().right() < edge;
    if !has_controls {
        ui.add_space(-t.gap);
    }
    let ground = match over {
        Over::Code => t.syntax.ground,
        Over::Page => t.bg,
    };
    let band = ui.scope_id();
    let mut events = BandEvents {
        band,
        closed: Vec::new(),
        discarded: None,
        moved: None,
        pin: None,
        acted: None,
        arrived: None,
    };
    // One row however many, scrolled across rather than wrapped.
    let strip = egui::ScrollArea::horizontal()
        .id_salt("tabs")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    let remembered = ui.scope_id().with("shown tab");
    ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let area = ui.available_rect_before_wrap();
        let mut head = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("leading")
                .max_rect(area)
                .layout(Layout::left_to_right(Align::Center)),
        );
        crate::theme::flatten(&mut head);
        leading(&mut head);
        if head.min_rect().width() > 0.0 {
            let (head, _) =
                ui.allocate_exact_size(Vec2::new(head.min_rect().width(), height), Sense::hover());
            // The controls end in the rule that each tab draws at its right, so the first tab is closed at both sides.
            if !tabs.is_empty() {
                let rule = Stroke::new(1.0, t.line);
                ui.painter().vline(head.right() - 0.5, head.top()..=head.bottom() - 1.0, rule);
            }
        }
        let room = ui.available_width();
        let cap = strip_cap(ui, tabs, room);
        // The keys of the tabs out of sight take their room by the last frame's count, and the strip the rest.
        let remembered_hidden = ui.scope_id().with("hidden tabs");
        let last: Hidden = match strip_width(ui, tabs, cap) > room {
            true => ui.data(|d| d.get_temp(remembered_hidden)).unwrap_or_default(),
            false => Hidden::default(),
        };
        let before = (!last.before.is_empty()).then(|| {
            let width = more_width(ui, last.before.len());
            ui.allocate_exact_size(Vec2::new(width, height), Sense::hover()).0
        });
        let after_width = match last.after.is_empty() {
            true => 0.0,
            false => more_width(ui, last.after.len()),
        };
        let strip = strip.max_width((ui.available_width() - after_width).max(0.0));
        let mut rects = Vec::with_capacity(tabs.len());
        let output = strip.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                for (i, each) in tabs.iter().enumerate() {
                    let id = ui.scope_id().with(("tab", i));
                    // A lifted tab is drawn as the shown one.
                    let (picked, close, response) =
                        crate::drag::lifted::<TabDrag, _>(ui, id, |ui, lifted| {
                            let chosen = i == *selected || lifted;
                            tab(ui, id, chosen, each, (height, ground), (i, tabs.len()), cap)
                        });
                    let rect = response.rect;
                    rects.push(rect);
                    let drag = TabDrag { band, at: i };
                    crate::drag::source(ui, &response, || Some((drag, Ghost::Lifted)));
                    let landing = |from: &TabDrag| {
                        // A tab from another band lands before this one.
                        if from.band != band {
                            return Some(Before);
                        }
                        (from.at != i).then_some(if from.at < i { After } else { Before })
                    };
                    if let Some((from, _)) = crate::drag::target(ui, &response, landing) {
                        events.land(&from, i);
                    }
                    match close {
                        Some(Close::Tab) => events.closed = vec![i],
                        Some(Close::Discard) => events.discarded = Some(i),
                        Some(Close::Action(k)) => events.acted = Some((i, k)),
                        Some(Close::Others) => {
                            *selected = i;
                            events.closed = (0..tabs.len()).filter(|at| *at != i).collect();
                        }
                        Some(Close::Right) => {
                            *selected = (*selected).min(i);
                            events.closed = (i + 1..tabs.len()).collect();
                        }
                        None => {}
                    }
                    let close = close.filter(|c| !matches!(c, Close::Action(_)));
                    if picked && close.is_none() {
                        *selected = i;
                    }
                    if response.double_clicked() && close.is_none() {
                        events.pin = Some(i);
                    }
                    // A tab newly shown is scrolled into sight, so opening a file brings its tab in, and so is
                    // the shown tab when the strip narrows, as it does when the file's actions appear. A shown tab
                    // in sight stays there as titles grow. Otherwise it is left where the user scrolled. The room
                    // is measured before the keys of the hidden tabs, which come and go as the strip scrolls.
                    if i == *selected {
                        let shown = (i, room.round() as i32);
                        let end = (rect.right() - ui.max_rect().left()).round() as i32;
                        // A strip scrolled to its end may leave a fraction of a point out of sight.
                        let in_sight = ui.clip_rect().expand(1.0).contains_rect(rect);
                        let last: Option<((usize, i32), i32, bool)> =
                            ui.data(|d| d.get_temp(remembered));
                        let follows = last.is_none_or(|(last_shown, last_end, was_in_sight)| {
                            last_shown != shown || (last_end != end && was_in_sight)
                        });
                        // Until it is wholly in sight, since the strip may only now be growing to it.
                        if in_sight || !follows {
                            ui.data_mut(|d| d.insert_temp(remembered, (shown, end, in_sight)));
                        } else {
                            ui.scroll_to_rect_animation(
                                rect,
                                None,
                                egui::style::ScrollAnimation::none(),
                            );
                        }
                    }
                }
                // The strip's room after its last tab takes a tab dropped there as the last. It is measured from
                // the strip's start rather than from what shows, so that the room does not grow as the strip scrolls.
                let used = ui.cursor().left() - ui.max_rect().left();
                let room = (ui.clip_rect().width() - used).max(0.0);
                let end = ui.allocate_response(Vec2::new(room, height), Sense::hover());
                let after = |from: &TabDrag| {
                    let last = from.band == band && from.at + 1 == tabs.len();
                    (!last).then_some(Before)
                };
                if let Some((from, _)) = crate::drag::target(ui, &end, after) {
                    events.land(&from, tabs.len().saturating_sub(usize::from(from.band == band)));
                }
            });
        });
        let after = (after_width > 0.0)
            .then(|| ui.allocate_exact_size(Vec2::new(after_width, height), Sense::hover()).0);
        let view = output.inner_rect;
        // A tab counts as hidden once more than half of it is out of sight, since the rest still takes a click.
        let middles: Vec<f32> = rects.iter().map(|rect| rect.center().x).collect();
        let hidden = Hidden {
            before: (0..middles.len()).filter(|&i| middles[i] < view.left()).collect(),
            after: (0..middles.len()).filter(|&i| middles[i] > view.right()).collect(),
        };
        let keys = [(before, End::Before, &hidden.before), (after, End::After, &hidden.after)];
        for (rect, end, at) in keys {
            if let Some(i) = rect.and_then(|rect| more(ui, rect, end, at, tabs)) {
                *selected = i;
            }
        }
        if hidden != last {
            ui.ctx().request_repaint();
            ui.data_mut(|d| d.insert_temp(remembered_hidden, hidden));
        }
    });
    events
}

/// The tabs before and after a strip that are mostly out of sight.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Hidden {
    before: Vec<usize>,
    after: Vec<usize>,
}

/// The end of a strip that a key of its hidden tabs stands at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum End {
    Before,
    After,
}

/// Measures the width of a key that counts `count` hidden tabs.
fn more_width(ui: &Ui, count: usize) -> f32 {
    let t = theme(ui);
    let digits = one_line(ui, &count.to_string(), count_format()).size().x;
    (t.gap * 3.0 + (t.row * 0.7).round() + t.gap * 0.5 + digits).ceil()
}

fn count_format() -> TextFormat {
    TextFormat::simple(FontId::proportional(HINT), Color32::PLACEHOLDER)
}

/// Draws the key at `end` of a strip that counts the `hidden` tabs there, and gives the tab picked from its menu.
///
/// It draws nothing while no tab is hidden there, until the strip gives up the key's room.
fn more(ui: &mut Ui, rect: Rect, end: End, hidden: &[usize], tabs: &[Tab]) -> Option<usize> {
    if hidden.is_empty() {
        return None;
    }
    let t = theme(ui);
    let id = ui.scope_id().with(("more tabs", end));
    let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(theme::key_cursor());
    let note = match hidden.len() {
        1 => "1 More Tab".to_owned(),
        n => format!("{n} More Tabs"),
    };
    let response = crate::note(response, &note);
    let open = egui::Popup::menu(&response).is_open() || response.clicked();
    let painter = ui.painter();
    if response.hovered() || open {
        painter.rect_filled(rect.with_max_y(rect.bottom() - 1.0), 0.0, t.raised_hover());
    }
    // The key is parted from the tabs by the rule that a tab draws at its right.
    let rule = Stroke::new(1.0, t.line);
    let x = match end {
        End::Before => rect.right() - 0.5,
        End::After => rect.left() + 0.5,
    };
    painter.vline(x, rect.top()..=rect.bottom() - 1.0, rule);
    let color = if response.hovered() || open { t.text } else { t.muted };
    let glyph = (t.row * 0.7).round();
    let count = one_line(ui, &hidden.len().to_string(), count_format());
    let (caret, at_caret, at_count) = match end {
        End::Before => {
            let caret = rect.left() + t.gap * 1.5 + glyph / 2.0;
            (icon::CARET_LEFT, caret, caret + glyph / 2.0 + t.gap * 0.5)
        }
        End::After => {
            let caret = rect.right() - t.gap * 1.5 - glyph / 2.0;
            let count_at = caret - glyph / 2.0 - t.gap * 0.5 - count.size().x;
            (icon::CARET_RIGHT, caret, count_at)
        }
    };
    let font = FontId::new(SMALL, theme::icons());
    let middle = rect.center().y;
    painter.text(egui::pos2(at_caret, middle), Align2::CENTER_CENTER, caret, font, color);
    let at_count = egui::pos2(at_count, middle - count.size().y / 2.0);
    painter.galley(at_count, count, color);
    hidden_list(ui, &response, hidden, tabs)
}

/// Lists the `hidden` tabs once `button` is clicked, and gives the tab picked.
///
/// Each row leads with the glyph of its tab. A terminal's row shows the title and the folder that its row in the
/// sidebar shows.
fn hidden_list(ui: &Ui, button: &Response, hidden: &[usize], tabs: &[Tab]) -> Option<usize> {
    let t = theme(ui);
    let inset = (t.gap * 0.5).round();
    let frame = egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(inset as i8));
    let pad = row_padding(&t);
    let lead = t.cell() + t.gap;
    let rows: Vec<_> = (hidden.iter())
        .map(|&i| {
            let tab = &tabs[i];
            let title = if tab.row_title.is_empty() { tab.label } else { tab.row_title };
            let format = label_format(ui, tab);
            let folder = TextFormat::simple(format.font_id.clone(), t.subtle);
            (i, one_line(ui, title, format), one_line(ui, tab.folder, folder))
        })
        .collect();
    let folder_room = |width: f32| if width > 0.0 { width + t.gap * 2.0 } else { 0.0 };
    let widest = (rows.iter())
        .map(|(_, title, folder)| title.size().x + folder_room(folder.size().x))
        .fold(0.0, f32::max);
    let width = (widest + lead + pad.x * 2.0).min(t.row * 16.0);
    let width = width.max(button.rect.width() - inset * 2.0);
    let mut picked = None;
    placed(ui, egui::Popup::menu(button), button).frame(frame).show(|ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, title, folder) in rows {
            let tab = &tabs[i];
            let size = Vec2::new(width, title.size().y + pad.y * 2.0);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let fill = ui.visuals().widgets.hovered.weak_bg_fill;
            let ground = if response.hovered() { fill } else { ui.visuals().window_fill };
            if response.hovered() {
                ui.painter().rect_filled(rect, t.radius, fill);
            }
            let fade = |color: Color32| if tab.faded { t.stale(color) } else { color };
            let (left, middle) = (rect.left() + pad.x, rect.center().y);
            lead_glyph(ui, tab, square(left, middle, t.cell()), fade(t.muted), ground);
            let right = rect.right() - pad.x;
            let folder_left = right - folder.size().x;
            let end = right - folder_room(folder.size().x);
            let at_folder = left_center(folder_left, middle, &folder);
            ui.painter().galley(at_folder, folder, t.subtle);
            let at = left_center(left + lead, middle, &title);
            let line = (at, title, fade(t.text));
            crate::text::run_on(ui, response.id, response.hovered(), line, (rect, end), fill);
            if response.clicked() {
                picked = Some(i);
            }
        }
    });
    picked
}

/// Draws the glyph that leads `tab` in `cell`, in `color` unless the tab's state colors it.
///
/// A file's tag is cut out of the glyph in `ground`.
pub(crate) fn lead_glyph(ui: &Ui, tab: &Tab, cell: Rect, color: Color32, ground: Color32) {
    let t = theme(ui);
    if let Some(file) = tab.file {
        let ink = crate::glyph::glyph(ui, cell, file.glyph(), SMALL, color);
        if let Entry::File { tag: Some(label) } = file {
            tag(ui, ink, label, ground);
        }
    } else if let Some(glyph) = tab.glyph {
        let tone = busy_tone(&t, glyph, color, tab.showing);
        let ink = tab.mark.map_or(tone, |mark| mark.color(&t));
        crate::glyph::glyph(ui, cell, glyph, SMALL, ink);
    }
}

/// The events of a frame of a band of [`tabs_with_leading`].
#[derive(Debug)]
#[non_exhaustive]
pub struct BandEvents {
    /// The id of the band.
    pub band: egui::Id,
    /// The tabs closed.
    pub closed: Vec<usize>,
    /// The file's tab whose unsaved changes its menu discards.
    pub discarded: Option<usize>,
    /// A tab dropped along the band.
    pub moved: Option<(usize, usize)>,
    /// The tab double-clicked.
    pub pin: Option<usize>,
    /// The tab whose own row of its menu was picked, and the place of the row among its [`Tab::actions`].
    pub acted: Option<(usize, usize)>,
    /// A tab dropped from another band.
    pub arrived: Option<(egui::Id, usize, usize)>,
}

impl BandEvents {
    /// Notes the tab `from` dropped to take the place `at`.
    fn land(&mut self, from: &TabDrag, at: usize) {
        match from.band == self.band {
            true => self.moved = Some((from.at, at)),
            false => self.arrived = Some((from.band, from.at, at)),
        }
    }
}

/// Washes `pane` while a tab of a [`tabs_with_leading`] band hovers and catches the drop.
///
/// It returns the band that the tab came from and the tab's place there. While no tab is dragged it does not take
/// the pointer, so the pane's own widgets keep their hover.
pub fn tab_drop(ui: &Ui, pane: Rect) -> Option<(egui::Id, usize)> {
    if !egui::DragAndDrop::has_payload_of_type::<TabDrag>(ui.ctx()) {
        return None;
    }
    let below = pane.with_min_y((pane.top() + theme(ui).page_header()).min(pane.bottom()));
    let id = ui.scope_id().with(("tab drop", below.left().round() as i32));
    let response = ui.interact(below, id, Sense::hover());
    let (from, _) =
        crate::drag::target(ui, &response, |_: &TabDrag| Some(crate::drag::Landing::Onto))?;
    Some((from.band, from.at))
}

/// Reports which tab of a [`tabs_with_leading`] band is being dragged.
pub fn dragged_tab(ctx: &egui::Context) -> Option<(egui::Id, usize)> {
    egui::DragAndDrop::payload::<TabDrag>(ctx).map(|tab| (tab.band, tab.at))
}

/// A tab dragged from a band.
struct TabDrag {
    band: egui::Id,
    at: usize,
}

/// How far the window's buttons on macOS reach down from the top of the window, in points.
pub const LIGHTS: f32 = 23.0;

/// The width that a band leaves clear for the window's buttons on macOS, in points.
pub const LIGHTS_WIDTH: f32 = 78.0;

/// Returns whether macOS draws the window's buttons over the top left of the page.
pub fn lights(ui: &Ui) -> bool {
    cfg!(target_os = "macos") && ui.input(|i| i.viewport().fullscreen == Some(false))
}

/// Draws a [`crate::filter`] at the top of a pane next to a band.
///
/// A hairline across the pane ends the filter's part. The next item starts under the hairline, so that scrolled rows
/// never cover the line. The `actions` stand at the right end of the strip.
///
/// - While `clear`, the strip is left clear for the window's buttons and the filter sits under them.
///   The space over the filter and the hairline's distance under it both match the margin at the pane's sides.
///   The actions stand in the middle of the space over the filter.
/// - Otherwise the filter sits in the strip and stops `trail` points short of the actions, for the caller.
///   The hairline lies on the band's foot.
///
/// It returns the filter and the rect of the actions. [`band_floor`] gives where the strip ends, for what stands on the
/// filter or on the hairline.
pub fn band_filter(
    ui: &mut Ui,
    clear: bool,
    trail: f32,
    (value, placeholder): (&mut String, &str),
    actions: impl FnOnce(&mut Ui),
) -> (Response, Rect) {
    let t = theme(ui);
    let start = ui.cursor().top();
    let top = ui.max_rect().top();
    let floor = top + band_floor(ui, clear);
    // The actions and the filter are centred between the pane's top and the filter's top or the hairline's top.
    let bottom = if clear { floor } else { floor - 0.5 };
    let middle = (top + bottom) / 2.0;
    let half = (middle - top).min(t.row / 2.0);
    let strip = Rect::from_x_y_ranges(ui.max_rect().x_range(), middle - half..=middle + half);
    let end = Layout::right_to_left(Align::Center);
    let mut end =
        ui.new_child(egui::UiBuilder::new().id_salt("band actions").max_rect(strip).layout(end));
    end.spacing_mut().item_spacing.x = t.gap;
    actions(&mut end);
    let actions = end.min_rect();
    // The actions take the room at the strip's right, and the filter keeps at least a gap from them.
    let reserve = match actions.width() > 0.0 {
        true => ui.max_rect().right() - actions.left() + trail.max(t.gap),
        false => trail,
    };
    let (response, line) = if clear {
        ui.add_space(floor - start);
        (crate::filter(ui, value, placeholder), floor + t.row + t.gap)
    } else {
        let size = Vec2::new(ui.available_width(), bottom - start);
        let line = Layout::left_to_right(Align::Center);
        let response = ui.allocate_ui_with_layout(size, line, |ui| {
            ui.set_max_width((ui.available_width() - reserve).max(0.0));
            crate::filter(ui, value, placeholder)
        });
        (response.inner, floor - 0.5)
    };
    ui.painter().hline(ui.clip_rect().x_range(), line + 0.5, Stroke::new(1.0, t.line));
    ui.add_space(line + 1.0 - ui.cursor().top());
    (response, actions)
}

/// Measures how far below the pane's top a [`band_filter`]'s strip ends.
///
/// While `clear`, the strip ends at the filter's top, and otherwise in the middle of the hairline on the band's foot.
pub fn band_floor(ui: &Ui, clear: bool) -> f32 {
    let t = theme(ui);
    if clear { LIGHTS + t.gap } else { t.page_header() - 0.5 }
}

/// Starts a bar across the top of a pane at `rect`.
///
/// [`menu_anchor`](crate::button::menu_anchor) opens the menus of its keys on its foot.
fn bar(rect: Rect) -> egui::UiBuilder {
    let info = egui::UiStackInfo::new(egui::UiKind::TopPanel);
    egui::UiBuilder::new().max_rect(rect).ui_stack_info(info)
}

/// Moves the cursor of `ui` back over the spacing after its last item, so that the next item starts where the last ends.
fn flush(ui: &mut Ui) {
    let spacing = ui.spacing().item_spacing.y;
    ui.add_space(-spacing);
}

/// The width that a label keeps before the band gives up the room of its controls.
fn roomy_label(ui: &Ui) -> f32 {
    (theme(ui).row * 8.0).round()
}

/// The narrowest that a label shrinks to. It fits about 14 characters.
fn label_floor(ui: &Ui) -> f32 {
    (theme(ui).row * 4.0).round()
}

/// Whether `tabs` fit a strip `room` wide with each label at least [`roomy_label`] wide.
///
/// A band moves its controls aside while the tabs do not fit, and its labels shrink further only once they are gone.
pub fn tabs_fit(ui: &Ui, tabs: &[Tab], room: f32) -> bool {
    let roomy = roomy_label(ui);
    let width = |tab: &Tab| one_line(ui, tab.label, label_format(ui, tab)).size().x.min(roomy);
    tabs.iter().map(|tab| chrome(ui, tab) + width(tab)).sum::<f32>() <= room
}

/// Measures the width that `draw` takes in a row of `ui`.
///
/// The row has the spacing of a band's controls. `salt` keeps the ids of what it draws apart from those of the same
/// controls drawn where they show.
pub fn measure(ui: &mut Ui, salt: &str, draw: impl FnOnce(&mut Ui)) -> f32 {
    let builder = egui::UiBuilder::new().id_salt(salt).invisible();
    let mut hidden = ui.new_child(builder.layout(Layout::left_to_right(Align::Center)));
    hidden.set_clip_rect(Rect::NOTHING);
    hidden.spacing_mut().item_spacing.x = theme(ui).gap;
    draw(&mut hidden);
    hidden.min_rect().width()
}

/// Draws a row under a [`tabs_with_leading`] band.
///
/// The path starts `indent` in from the row's left. The row takes the ground of the pane under it, so that the row
/// reads as one piece with the shown tab. Over code the row ends in a hairline above the code. Over a page the row has
/// no hairline, since the page's own margin parts the two.
pub fn band_row(ui: &mut Ui, path: &str, indent: f32, over: Over, actions: impl FnOnce(&mut Ui)) {
    let t = theme(ui);
    let size = Vec2::new(ui.available_width(), t.page_header());
    let (row, _) = ui.allocate_exact_size(size, Sense::hover());
    flush(ui);
    let ground = match over {
        Over::Code => t.syntax.ground,
        Over::Page => t.bg,
    };
    ui.painter().rect_filled(row, 0.0, ground);
    if let Over::Code = over {
        ui.painter().hline(row.x_range(), row.bottom() - 0.5, Stroke::new(1.0, t.line));
    }
    let end = Layout::right_to_left(Align::Center);
    let mut keys = ui.new_child(bar(row).layout(end));
    keys.spacing_mut().item_spacing.x = t.gap;
    keys.add_space(t.gap);
    actions(&mut keys);
    // The path is cut where the actions start, as a row of a fixed height is.
    let room = Rect::from_x_y_ranges(row.left()..=keys.min_rect().left() - t.gap, row.y_range());
    let galley = ui.painter().layout_no_wrap(path.to_owned(), crate::face::face(), t.muted);
    let at = egui::pos2(row.left() + indent, row.center().y - galley.size().y / 2.0);
    ui.painter().with_clip_rect(room).galley(at, galley, t.muted);
}

/// Formats the label of `tab`.
pub(crate) fn label_format(ui: &Ui, tab: &Tab) -> TextFormat {
    let t = theme(ui);
    let family = if tab.terminal { theme::terminal_title() } else { FontFamily::Proportional };
    let font = FontId::new(HINT, family);
    let mut format =
        TextFormat { italics: tab.transient, ..TextFormat::simple(font, Color32::PLACEHOLDER) };
    if tab.removed {
        format.color = t.muted;
        format.strikethrough = Stroke::new(1.0, t.muted);
    }
    format
}

/// Measures the width of a tab besides its label.
fn chrome(ui: &Ui, tab: &Tab) -> f32 {
    let t = theme(ui);
    // The tree's glyph cell, so a file's glyph is the size it is in the sidebar.
    let cell = t.cell();
    let glyph = (t.row * 0.7).round();
    let led = if tab.file.is_some() || tab.glyph.is_some() { cell + t.gap } else { 0.0 };
    t.gap * 2.0 + led + t.gap * 1.5 + glyph + t.gap
}

/// Measures the width of `tabs` with each label cut at `cap`.
fn strip_width(ui: &Ui, tabs: &[Tab], cap: f32) -> f32 {
    let label = |tab: &Tab| one_line(ui, tab.label, label_format(ui, tab)).size().x.min(cap);
    tabs.iter().map(|tab| chrome(ui, tab) + label(tab)).sum()
}

/// The widest that any label of `tabs` may be in a strip `room` wide.
fn strip_cap(ui: &Ui, tabs: &[Tab], room: f32) -> f32 {
    let floor = label_floor(ui);
    let labels: Vec<(f32, f32)> = (tabs.iter())
        .map(|tab| {
            let full = one_line(ui, tab.label, label_format(ui, tab));
            (full.size().x, chrome(ui, tab))
        })
        .collect();
    label_cap(&labels, room, floor)
}

/// The widest that a label may be in a strip `room` wide.
///
/// A tab may take half the strip. When the tabs do not fit, the cap falls until they do, so that the longest labels
/// shrink first and a label shorter than the cap is never cut. The cap stops at `floor`, past which the strip scrolls.
fn label_cap(labels: &[(f32, f32)], room: f32, floor: f32) -> f32 {
    let widest_chrome = labels.iter().map(|(_, chrome)| *chrome).fold(0.0, f32::max);
    let ceiling = floor.max(room / 2.0 - widest_chrome);
    let widths: Vec<f32> = labels.iter().map(|(label, _)| *label).collect();
    // The room for labels once every tab's chrome is drawn.
    let left = room - labels.iter().map(|(_, chrome)| chrome).sum::<f32>();
    crate::table::cap(&widths, left).map_or(ceiling, |cap| cap.floor().clamp(floor, ceiling))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Close {
    Tab,
    Others,
    Right,
    Discard,
    /// The caller's own row.
    Action(usize),
}

/// Draws one tab and returns whether it was clicked and what was closed.
///
/// The tab is at `place` of `count` tabs. Its right-click menu mutes each closing that would close nothing.
/// It offers Discard Unsaved Changes only for a dirty file.
fn tab(
    ui: &mut Ui,
    id: egui::Id,
    selected: bool,
    tab: &Tab,
    (height, ground): (f32, Color32),
    (place, count): (usize, usize),
    cap: f32,
) -> (bool, Option<Close>, Response) {
    let t = theme(ui);
    let label = one_line(ui, tab.label, label_format(ui, tab));
    let label_width = label.size().x.min(cap);
    // The tree's glyph cell, so a file's glyph is the size it is in the sidebar.
    let cell = t.cell();
    let glyph = (t.row * 0.7).round();
    let led = if tab.file.is_some() || tab.glyph.is_some() { cell + t.gap } else { 0.0 };
    let width = chrome(ui, tab) + label_width;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let response = ui.interact(rect, id, Sense::click_and_drag());
    // Registered after the tab, so it is the one under the pointer where the two overlap.
    let at = square(rect.right() - t.gap - glyph, rect.center().y, glyph);
    let close = ui.interact(at, response.id.with("close"), Sense::click());
    let close = crate::note(close.on_hover_cursor(theme::key_cursor()), "Close Tab");
    let on_tab = !close.contains_pointer() && !response.dragged();
    // A tab that is not a file's, such as a terminal's, notes its whole label once the label is cut.
    let whole = if tab.path.is_empty() && label.size().x > cap { tab.label } else { tab.path };
    let response = crate::popover::note_line(response, if on_tab { whole } else { "" });
    let over = ui.rect_contains_pointer(rect) && !response.dragged();
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 0.0, if over { t.raised_hover() } else { ground });
        let top = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 2.0));
        painter.rect_filled(top, 0.0, t.mark);
    } else if over {
        painter.rect_filled(rect.with_max_y(rect.bottom() - 1.0), 0.0, t.raised_hover());
    }
    let rule = Stroke::new(1.0, t.line);
    painter.vline(rect.right() - 0.5, rect.top()..=rect.bottom() - 1.0, rule);
    let color = if selected || over { t.text } else { t.muted };
    let color = if tab.faded { t.stale(color) } else { color };
    let mut x = rect.left() + t.gap * 2.0;
    let under = match (selected, over) {
        (_, true) => t.raised_hover(),
        (true, false) => ground,
        (false, false) => ui.visuals().panel_fill,
    };
    lead_glyph(ui, tab, square(x, rect.center().y, cell), color, under);
    x += led;
    let at_label = left_center(x, rect.center().y, &label);
    // A label that fits is cut past its end, because an italic one leans out of the width that it measures.
    let cut = if label.size().x > cap { x + cap } else { x + label_width + t.gap };
    let label = if label.size().x > cap {
        crate::text::elided(ui, tab.label, label_format(ui, tab), cap)
    } else {
        label
    };
    let clip = rect.with_max_x(cut).intersect(ui.clip_rect());
    ui.painter().with_clip_rect(clip).galley(at_label, label, color);
    let painter = ui.painter();
    if tab.dirty && !over {
        dot(ui, at.center(), color);
    } else if selected || over {
        if close.hovered() {
            painter.rect_filled(at, CornerRadius::same(t.radius), t.raised());
        }
        let color = if close.hovered() { t.text } else { t.muted };
        let glyph_font = FontId::new(SMALL, theme::icons());
        painter.text(at.center(), Align2::CENTER_CENTER, icon::X, glyph_font, color);
    }
    use crate::menu::Action;
    let close_tab = Action::new(Close::Tab, "Close Tab");
    let rest = Action::new(Close::Others, "Close Other Tabs").muted(count < 2);
    let right = Action::new(Close::Right, "Close Tabs to the Right").muted(place + 1 >= count);
    let discard = Action::new(Close::Discard, "Discard Unsaved Changes").muted(!tab.dirty);
    let discards = tab.file.is_some().then_some(discard);
    let mut rows = (tab.actions.iter().chain(tab.places).enumerate())
        .map(|(k, label)| Action::new(Close::Action(k), label));
    let tab_actions: Vec<_> = rows.by_ref().take(tab.actions.len()).chain(discards).collect();
    let places: Vec<_> = rows.collect();
    let closed =
        crate::menu::context(&response, &[&[close_tab, rest, right][..], &tab_actions, &places]);
    let closed = closed.or((close.clicked() || response.middle_clicked()).then_some(Close::Tab));
    (response.clicked(), closed, response)
}

/// Picks the color of a terminal's glyph in the tab band or the sidebar.
///
/// The glyph is `rest` while a pane shows the terminal. A hidden terminal's ring or hourglass is `accent`, and any
/// other glyph mixes the heat of `accent` into `rest`.
pub(crate) fn busy_tone(t: &crate::Theme, glyph: &str, rest: Color32, showing: Showing) -> Color32 {
    let heat = match showing {
        Showing::InPane => return rest,
        Showing::Hidden { heat } => heat,
    };
    match glyph == crate::icon::CIRCLE_NOTCH || glyph == crate::icon::HOURGLASS {
        true => t.accent,
        false if heat <= 0.0 => rest,
        false => mix_oklab(rest, t.accent, heat.min(1.0)),
    }
}

#[cfg(test)]
mod tests;

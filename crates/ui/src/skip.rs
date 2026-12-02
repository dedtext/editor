//! The row that stands for hidden lines.
//!
//! A diff, a terminal and Find in Workspace each hide lines behind this row, whose `⋮` stands in the gutter where the
//! numbers of the lines would.

use egui::{FontId, Id, Rect, Response, Sense, Ui, Vec2, pos2};

use crate::text::left_center;
use crate::theme::{self, GUTTER, HINT, theme};
use crate::{glyph, icon};

/// The mark that stands in place of a number.
const MARK: &str = "⋮";

/// The lines that a press on Show 20 More shows.
pub const STEP: usize = 20;

/// The most hidden lines whose row offers only to show them all.
const FEW: usize = 40;

/// The side of the glyph of a button of the row, and the space between two.
const GLYPH: f32 = 12.0;
const APART: f32 = 14.0;

/// The extent to which hidden lines show again around their row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extent {
    None,
    Some,
    All,
}

/// The request of a press on a [`row`] of hidden lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Show [`STEP`] more of the lines.
    More,
    All,
    Hide,
}

/// Words a count of lines, such as `1 line`.
pub fn count(lines: usize) -> String {
    if lines == 1 { "1 line".to_owned() } else { format!("{lines} lines") }
}

/// Draws only the mark of hidden lines at the end of a `gutter` in `rect`.
pub fn mark(ui: &Ui, rect: Rect, gutter: f32) {
    let t = theme(ui);
    let mark = ui.painter().layout_no_wrap(MARK.to_owned(), FontId::monospace(GUTTER), t.subtle);
    let x = rect.left() + gutter - t.gap - mark.size().x;
    ui.painter().galley(left_center(x, rect.center().y, &mark), mark, t.subtle);
}

/// Draws a row for `lines` hidden lines in `rect` after a `gutter`.
///
/// `lines` counts the lines that are still hidden, or all of the lines once `extent` says that they all show. A click on
/// the row shows all of the lines, or hides them once they all show. Its buttons appear only under the pointer.
pub fn row(
    ui: &mut Ui,
    id: Id,
    (rect, gutter): (Rect, f32),
    lines: usize,
    extent: Extent,
) -> Option<Pick> {
    let t = theme(ui);
    let row = ui.interact(rect, id, Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter().rect_filled(rect, 0.0, t.hover_wash());
    }
    mark(ui, rect, gutter);
    let words = count(lines);
    let galley = ui.painter().layout_no_wrap(words.clone(), FontId::proportional(HINT), t.subtle);
    let at = left_center(rect.left() + gutter, rect.center().y, &galley);
    ui.painter().galley(at, galley, t.subtle);
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &words));
    let mut picked = None;
    if hovered {
        // The buttons are placed from the right, so the list is in reverse.
        let mut right = rect.right() - t.gap * 2.0;
        for &(pick, glyph, name) in offers(lines, extent).iter().rev() {
            let key =
                Rect::from_min_max(pos2(right - GLYPH, rect.top()), pos2(right, rect.bottom()));
            right -= GLYPH + APART;
            if button(ui, id.with(name), key, glyph, name).clicked() {
                picked = Some(pick);
            }
        }
    }
    let whole = if extent == Extent::All { Pick::Hide } else { Pick::All };
    picked.or(row.clicked().then_some(whole))
}

/// Lists the buttons of a row from the left by glyph and name.
fn offers(lines: usize, extent: Extent) -> Vec<(Pick, &'static str, &'static str)> {
    let hide = (Pick::Hide, icon::ARROWS_IN_LINE_VERTICAL, HIDE);
    if extent == Extent::All {
        return vec![hide];
    }
    let mut offers = match lines > FEW {
        true => vec![
            (Pick::More, icon::LIST_PLUS, "Show 20 More"),
            (Pick::All, icon::ARROWS_OUT_LINE_VERTICAL, "Show All"),
        ],
        false => vec![(Pick::All, icon::ARROWS_OUT_LINE_VERTICAL, "Show")],
    };
    offers.extend((extent == Extent::Some).then_some(hide));
    offers
}

/// The name of the button that hides lines.
const HIDE: &str = "Hide";

/// Draws the button at `right` that hides the lines under the row `rect`.
///
/// It draws nothing unless the pointer is on the row. The button covers what the row shows under the button.
pub fn hide(ui: &mut Ui, id: Id, rect: Rect, right: f32) -> bool {
    if !ui.rect_contains_pointer(rect) {
        return false;
    }
    let t = theme(ui);
    let right = right - t.gap * 2.0;
    let key = Rect::from_min_max(pos2(right - GLYPH, rect.top()), pos2(right, rect.bottom()));
    ui.painter().rect_filled(key.expand2(Vec2::new(t.gap, 0.0)), 0.0, t.syntax.ground);
    button(ui, id, key, icon::ARROWS_IN_LINE_VERTICAL, HIDE).clicked()
}

/// Draws a button of a row as a glyph with a note of its name.
fn button(ui: &mut Ui, id: Id, key: Rect, name_glyph: &str, name: &str) -> Response {
    let t = theme(ui);
    // The buttons abut, so that the pointer cannot fall between two of them and press the row.
    let sensed = ui.interact(key.expand2(Vec2::new(APART * 0.5, 0.0)), id, Sense::click());
    let color = if sensed.hovered() { t.text } else { t.muted };
    glyph::glyph(ui, key, name_glyph, GLYPH, color);
    sensed.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    crate::note(sensed.on_hover_cursor(theme::key_cursor()), name)
}

#[cfg(test)]
mod tests {
    use egui::{Event, vec2};

    use super::*;
    use crate::testing::{Screen, Screenshot};

    const AT: Rect = Rect { min: pos2(0.0, 40.0), max: pos2(400.0, 56.0) };

    fn drawn(
        screen: &Screen,
        events: Vec<Event>,
        lines: usize,
        extent: Extent,
    ) -> (Screenshot, Option<Pick>) {
        let mut picked = None;
        let shot = screen.draw(events, |ui| {
            picked = picked.take().or(row(ui, Id::unique("row"), (AT, 33.0), lines, extent));
        });
        (shot, picked)
    }

    /// The glyphs that the row shows from the left while the pointer is on it.
    fn glyphs(lines: usize, extent: Extent) -> Vec<&'static str> {
        let screen = Screen::new(vec2(400.0, 100.0));
        drawn(&screen, vec![Event::PointerMoved(AT.center())], lines, extent);
        let shot = drawn(&screen, Vec::new(), lines, extent).0;
        let all = [icon::LIST_PLUS, icon::ARROWS_OUT_LINE_VERTICAL, icon::ARROWS_IN_LINE_VERTICAL];
        let mut found: Vec<_> = all.into_iter().filter(|g| shot.has(g)).collect();
        found.sort_by(|a, b| shot.at(a).x.total_cmp(&shot.at(b).x));
        found
    }

    #[test]
    fn a_row_at_rest_shows_only_its_mark_and_its_count() {
        let screen = Screen::new(vec2(400.0, 100.0));
        let (shot, _) = drawn(&screen, Vec::new(), 1, Extent::None);
        assert_eq!(shot.texts(), ["⋮", "1 line"]);
        assert_eq!(shot.find("1 line").rect.left(), 33.0);
        assert!(shot.find("⋮").rect.right() <= 33.0);
    }

    #[test]
    fn the_buttons_under_the_pointer_go_from_more_to_all_to_hide() {
        let [more, all, hide] =
            [icon::LIST_PLUS, icon::ARROWS_OUT_LINE_VERTICAL, icon::ARROWS_IN_LINE_VERTICAL];
        assert_eq!(glyphs(41, Extent::Some), [more, all, hide]);
        assert_eq!(glyphs(41, Extent::None), [more, all]);
        assert_eq!(glyphs(40, Extent::Some), [all, hide]);
        assert_eq!(glyphs(41, Extent::All), [hide]);
    }

    #[test]
    fn a_click_on_the_row_shows_every_line_and_then_hides_them() {
        for (extent, want) in [(Extent::None, Pick::All), (Extent::All, Pick::Hide)] {
            let screen = Screen::new(vec2(400.0, 100.0));
            drawn(&screen, Vec::new(), 90, extent);
            let clicks = crate::testing::click_frames(pos2(120.0, 48.0));
            let picks: Vec<_> =
                clicks.into_iter().filter_map(|e| drawn(&screen, e, 90, extent).1).collect();
            assert_eq!(picks, [want]);
        }
    }

    #[test]
    fn a_click_on_a_button_does_only_what_the_button_says() {
        let screen = Screen::new(vec2(400.0, 100.0));
        drawn(&screen, vec![Event::PointerMoved(AT.center())], 90, Extent::None);
        let at = drawn(&screen, Vec::new(), 90, Extent::None).0.find(icon::LIST_PLUS).rect.center();
        let clicks = crate::testing::click_frames(at);
        let picks: Vec<_> =
            clicks.into_iter().filter_map(|e| drawn(&screen, e, 90, Extent::None).1).collect();
        assert_eq!(picks, [Pick::More]);
    }
}

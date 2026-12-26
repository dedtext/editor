//! The find bar of a page that egui cannot draw over.
//!
//! The strip draws the same bar as a hex view's, through [`find::show`]. The page itself searches, so the bar only
//! reports what changed and shows the count that the page gives back.

use egui::{Align2, Color32, Id, Pos2, Ui, Vec2};

use crate::overlay::{self, Overlay};

use crate::find;
pub use crate::find::Requests;
use crate::theme::Theme;

/// The state of a page's find.
#[derive(Clone, Debug, Default)]
pub struct PageFind {
    pub bar: find::Bar,
    /// Whether the card's own window is to take the keys.
    keys: bool,
}

impl PageFind {
    /// Opens the bar with the box focused and its text selected.
    ///
    /// A bar that was closed starts with the toggles of the find used last, and an open one keeps its own.
    pub fn find(&mut self) {
        self.bar.focus();
        self.keys = true;
    }
}

/// The count that the page gives back for the bar's query.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// The count of every match.
    pub total: u64,
    /// The match that is current, from 0.
    pub current: Option<usize>,
    /// Whether the page is still searching.
    pub searching: bool,
    /// Why the query cannot be searched, such as a regular expression that does not parse.
    pub wrong: Option<String>,
}

/// Draws the bar of `page_find` and returns what changed in the bar.
///
/// The card sits at the top right of the rest of `ui`, as a code view's does.
///
/// - Where `floating`, the card floats in a window of its own over a page that egui cannot draw over.
/// - Where the platform cannot place that window, the card sits in a band that the bar takes from the top of `ui`.
/// - Elsewhere the card is drawn in the window, as over a picture of the page that stands in under a popup.
pub fn bar(
    ui: &mut Ui,
    id: Id,
    page_find: &mut PageFind,
    found: Option<&Found>,
    floating: bool,
) -> Requests {
    let status = found
        .map(|f| find::count(f.wrong.as_deref(), f.searching, f.current, f.total))
        .unwrap_or_default();
    let corner = find::card_corner(ui, ui.available_rect_before_wrap());
    let overlay_id = id.with("find overlay");
    let overlay = Overlay {
        id: overlay_id,
        area: id.with("find bar"),
        corner,
        pivot: Align2::RIGHT_TOP,
        focus: page_find.keys,
    };
    let shown = match floating {
        true => overlay::show(ui, overlay, |ui, at| card(ui, id, at, page_find, status.clone())),
        false => Some(card(ui, id, corner, page_find, status.clone())),
    };
    // The card stops asking for the keys once its window has them on this frame, so a click in the page keeps them.
    page_find.keys &= !overlay::focused(ui.ctx(), overlay_id);
    let requests = match shown {
        Some(requests) => requests,
        None => {
            let band = ui.allocate_space(Vec2::new(ui.available_width(), find::card_band(ui))).1;
            card(ui, id, find::card_corner(ui, band), page_find, status)
        }
    };
    if requests.closed {
        overlay::give_back_keys(ui.ctx());
    }
    requests
}

/// Draws the card of the bar of `page_find` with its top right corner at `corner`.
fn card(
    ui: &Ui,
    id: Id,
    corner: Pos2,
    page_find: &mut PageFind,
    status: (String, bool),
) -> Requests {
    find::show(ui, id, corner, &mut page_find.bar, status, find::query_toggles)
}

/// The colors of the marks that a page puts on the find's matches.
///
/// A page is a document, light whatever the editor's theme, so the marks follow the light palette.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct MarkColors {
    pub current_ground: Color32,
    pub current_text: Color32,
    pub other_ground: Color32,
    pub other_text: Color32,
}

/// Picks the opaque colors that a page marks the find's matches with.
///
/// The ground of the other matches is the accent's tint as it shows over white.
pub fn mark_colors() -> MarkColors {
    let light = Theme::light();
    MarkColors {
        current_ground: light.found_current,
        current_text: light.found_current_text,
        other_ground: Color32::WHITE.blend(light.found()),
        other_text: light.accent,
    }
}

#[cfg(test)]
mod tests {
    use egui::{Event, Key, Modifiers, vec2};

    use super::*;
    use crate::testing::{Screen, key};

    fn frame(screen: &Screen, page_find: &mut PageFind, events: Vec<Event>) -> Requests {
        let mut requests = Requests::default();
        screen.draw(events, |ui| requests = bar(ui, Id::unique("page"), page_find, None, true));
        requests
    }

    #[test]
    fn typing_in_the_box_asks_for_a_search_and_enter_steps_forward() {
        let screen = Screen::new(vec2(800.0, 200.0));
        let mut page_find = PageFind::default();
        page_find.find();
        // The card is an area, which sizes itself on its first frame and focuses its box on the next.
        frame(&screen, &mut page_find, Vec::new());
        frame(&screen, &mut page_find, Vec::new());
        let requests = frame(&screen, &mut page_find, vec![Event::Text("needle".into())]);
        assert!(requests.search, "{requests:?}");
        assert_eq!(page_find.bar.query.text, "needle");
        let requests = frame(&screen, &mut page_find, vec![key(Key::Enter, Modifiers::NONE)]);
        assert_eq!(requests.step, Some(true));
        let requests = frame(&screen, &mut page_find, vec![key(Key::Enter, Modifiers::SHIFT)]);
        assert_eq!(requests.step, Some(false));
    }

    #[test]
    fn every_mark_color_is_opaque_and_the_current_match_is_the_palettes() {
        let colors = mark_colors();
        let all =
            [colors.current_ground, colors.current_text, colors.other_ground, colors.other_text];
        assert!(all.iter().all(|color| color.a() == 255), "{colors:?}");
        assert_eq!(colors.current_ground, Theme::light().found_current);
    }

    #[test]
    fn escape_in_the_box_closes_the_bar() {
        let screen = Screen::new(vec2(800.0, 200.0));
        let mut page_find = PageFind::default();
        page_find.find();
        // The card is an area, which sizes itself on its first frame and focuses its box on the next.
        frame(&screen, &mut page_find, Vec::new());
        frame(&screen, &mut page_find, Vec::new());
        let requests = frame(&screen, &mut page_find, vec![key(Key::Escape, Modifiers::NONE)]);
        assert!(requests.closed && !page_find.bar.open);
    }
}

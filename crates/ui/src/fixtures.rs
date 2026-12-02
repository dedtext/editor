//! The helpers that the tests of several atoms share, such as the reference window and a frame of it.

use egui::{Color32, Context, Event, Pos2, Rect, Response, ThemePreference, Ui, Vec2, vec2};
use std::cell::Cell;

use crate::testing::{Screen, Screenshot};
use crate::*;

pub(crate) const WINDOW: Vec2 = vec2(1280.0, 840.0);

/// The size of a pane.
pub(crate) const PANE: Vec2 = vec2(640.0, 480.0);

/// Returns a screen the size of a pane.
pub(crate) fn pane() -> Screen {
    Screen::new(PANE)
}

/// Draws one frame the size of a pane as [`testing::frame`] does, and returns what it painted.
pub(crate) fn draw_pane(add: impl FnMut(&mut Ui)) -> Screenshot {
    draw_sized(PANE, add)
}

/// Draws one frame at `size` as [`testing::frame`] does, and returns what it painted.
pub(crate) fn draw_sized(size: Vec2, add: impl FnMut(&mut Ui)) -> Screenshot {
    Screenshot::new(testing::frame(size, add).1)
}

/// Keep the pointer still past the informational hover delay, including the panel's sizing pass.
pub(crate) fn dwell<T>(mut draw: impl FnMut(Vec<Event>) -> T) -> T {
    // A frame of a test advances egui's clock by a sixtieth of a second.
    let frames = (crate::popover::NOTE_REST * 60.0).ceil() as usize + 4;
    for _ in 0..frames {
        draw(Vec::new());
    }
    draw(Vec::new())
}

/// Collects the id-clash warnings of one frame at `size` on a fresh context.
pub(crate) fn frame_at(size: Vec2, add: impl FnMut(&mut Ui)) -> Vec<String> {
    testing::clashes(&testing::frame(size, add).1)
}

/// Collects the id-clash warnings of one frame at the reference window size.
pub(crate) fn frame(add: impl FnMut(&mut Ui)) -> Vec<String> {
    frame_at(WINDOW, add)
}

pub(crate) fn drawn_theme(ctx: &Context) -> Theme {
    let mut theme = None;
    testing::draw(ctx, testing::input_at(WINDOW, Vec::new()), |ui| theme = Some(crate::theme(ui)));
    theme.expect("a frame was drawn")
}

pub(crate) fn palette_under(preference: ThemePreference) -> Theme {
    let ctx = testing::context();
    ctx.set_theme(preference);
    drawn_theme(&ctx)
}

/// Returns how far `c` sits from `bg`.
///
/// Positive is a key lifted off the page, and negative is a well sunk into it, in either mode.
pub(crate) fn lift(t: Theme, c: Color32) -> f32 {
    let luma = |c: Color32| 0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32;
    let toward_text = (luma(t.text) - luma(t.bg)).signum();
    (luma(c) - luma(t.bg)) * toward_text
}

/// Every word painted in `shot` without glyphs.
pub(crate) fn plain_words(shot: &Screenshot) -> Vec<&str> {
    let glyph = |text: &str| text.chars().all(|c| ('\u{e000}'..='\u{f8ff}').contains(&c));
    shot.texts().into_iter().filter(|text| !glyph(text)).collect()
}

/// Draws a band of `tabs` without controls.
pub(crate) fn plain_band(
    ui: &mut Ui,
    selected: &mut usize,
    tabs: &[band::Tab],
    over: band::Over,
) -> band::BandEvents {
    band::tabs_with_leading(ui, selected, tabs, over, |_| {}, |_| {})
}

pub(crate) fn labeled_tabs<'a>(labels: &[&'a str]) -> Vec<band::Tab<'a>> {
    labels.iter().map(|label| band::Tab { label, ..band::Tab::default() }).collect()
}

fn face_at(shot: &Screenshot, rect: Rect) -> Color32 {
    let face = shot.rects().find(|r| r.rect.expand(1.0).contains_rect(rect.shrink(1.0)));
    face.expect("the widget painted a face").fill
}

pub(crate) type Add = fn(&mut Ui) -> Response;

/// The face a button paints at rest, then with the pointer over it.
pub(crate) fn rest_and_hover(mut add: impl FnMut(&mut Ui) -> Response) -> (Color32, Color32) {
    let screen = Screen::new(WINDOW);
    let rect = Cell::new(Rect::NOTHING);
    let rest = face_at(&screen.draw(Vec::new(), |ui| rect.set(add(ui).rect)), rect.get());
    let moved = vec![Event::PointerMoved(rect.get().center())];
    let shot = screen.draw(moved, |ui| {
        add(ui);
    });
    (rest, face_at(&shot, rect.get()))
}

pub(crate) fn circles(shot: &Screenshot) -> Vec<Pos2> {
    shot.circles().map(|circle| circle.center).collect()
}

pub(crate) const FILE: tree::Entry = tree::Entry::File { tag: None };

pub(crate) fn plain_row(
    ui: &mut Ui,
    depth: usize,
    entry: tree::Entry,
    name: &str,
    marks: tree::Marks,
) {
    tree::entry(ui, tree::Highlight::None, depth, entry, name, marks);
}

pub(crate) fn terminal_tab(glyph: &str, showing: band::Showing) -> band::Tab<'_> {
    let (row_title, folder) = ("cargo", "editor");
    band::Tab {
        glyph: Some(glyph),
        showing,
        terminal: true,
        row_title,
        folder,
        ..band::Tab::default()
    }
}

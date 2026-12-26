//! Sections that split the height of a sidebar, and the line between two panes.
//!
//! - Each section has a header. An open section with content scrolls its own body.
//! - Bodies share the height left by the headers. A short body takes only its content.
//! - The last body takes the rest, so later headers rest at the foot.
//! - A drag on the line between bodies resizes them. A double click evens them.

use egui::{Stroke, vec2};
use std::collections::HashMap;
use std::hash::Hash;

use egui::{Id, Rect, ScrollArea, Sense, Ui, UiBuilder};

use crate::theme;

/// The fewest rows that a drag leaves in a body.
pub(crate) const MIN_ROWS: f32 = 3.0;

/// A section of [`sections`].
#[derive(Clone, Copy, Debug)]
pub struct Section {
    /// Keys the section's share, so the share follows a reorder.
    pub id: Id,
    pub open: bool,
    pub content: f32,
}

impl Section {
    fn bodied(&self) -> bool {
        self.open && self.content > 0.0
    }
}

/// The part of a section that the caller draws.
pub enum Part {
    /// A row for the header, such as [`crate::tree::section`].
    Header,
    /// A scroll area for the body.
    Body(ScrollArea),
}

/// Each section's share of the bodies' height after a drag.
type Shares = HashMap<Id, f32>;

/// Draws `sections` down the rest of `ui`, calling `draw` for each part.
///
/// Each part's clip spans the width of `ui`'s clip, so bands and lines reach the pane's edges.
/// It returns the room under the headers when no section has a body.
pub fn sections(
    ui: &mut Ui,
    salt: impl Hash + std::fmt::Debug,
    sections: &[Section],
    mut draw: impl FnMut(&mut Ui, usize, Part),
) -> Option<Rect> {
    let t = theme(ui);
    let room = ui.available_rect_before_wrap();
    let key = crate::window_id(ui.ctx(), ("ui::split", salt));
    let mut shares: Shares = ui.data(|d| d.get_temp(key)).unwrap_or_default();
    let bodies = room.height() - t.row * sections.len() as f32;
    let heights = layout(bodies.max(0.0), sections, &shares);
    let clip = ui.clip_rect();
    let mut y = room.top();
    let mut tops = Vec::with_capacity(sections.len());
    for (at, (section, height)) in sections.iter().zip(&heights).enumerate() {
        let header = Rect::from_x_y_ranges(room.x_range(), y..=y + t.row);
        part(ui, header, clip, |ui| draw(ui, at, Part::Header));
        y = header.bottom();
        tops.push(y);
        if section.bodied() && *height >= 1.0 {
            let body = Rect::from_x_y_ranges(room.x_range(), y..=y + height);
            let area = crate::scrolled(ui)
                .id_salt(section.id.with("ui::split body"))
                .auto_shrink(false)
                .max_height(*height);
            part(ui, body, clip, |ui| draw(ui, at, Part::Body(area)));
        }
        y += height;
    }
    // Grips come after the headers so they win the pointer on a header's top edge.
    let bodied: Vec<usize> = (0..sections.len()).filter(|&at| sections[at].bodied()).collect();
    for pair in bodied.windows(2) {
        let (above, below) = (pair[0], pair[1]);
        let at = tops[above] + heights[above];
        let line = Rect::from_x_y_ranges(clip.x_range(), at..=at + 1.0);
        let id = key.with(("grip", sections[above].id));
        let response = grip(ui, line, id, Sense::click_and_drag());
        if response.double_clicked() {
            shares.clear();
        } else if response.dragged() && response.drag_delta().y != 0.0 {
            let min = t.row * MIN_ROWS;
            let moved = resize(&heights, sections, (above, below), min, response.drag_delta().y);
            shares = remember(&moved, sections);
        } else {
            continue;
        }
        crate::window_memory::store(ui.ctx(), key, shares.clone());
        ui.ctx().request_repaint();
    }
    ui.allocate_rect(room, Sense::hover());
    let rest = Rect::from_x_y_ranges(room.x_range(), y..=room.bottom());
    (bodied.is_empty() && rest.height() > 0.0).then_some(rest)
}

/// Draws in a child of `ui` that fills `rect` and clips to the width of `clip`.
fn part(ui: &mut Ui, rect: Rect, clip: Rect, draw: impl FnOnce(&mut Ui)) {
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
    child.set_clip_rect(Rect::from_x_y_ranges(clip.x_range(), rect.y_range()).intersect(clip));
    draw(&mut child);
}

/// Lays out the height of each body within `room`.
///
/// A body without a share takes the mean share. Only such a body is cut to its content.
fn layout(room: f32, sections: &[Section], shares: &Shares) -> Vec<f32> {
    let bodied: Vec<usize> = (0..sections.len()).filter(|&at| sections[at].bodied()).collect();
    let known: Vec<f32> =
        bodied.iter().filter_map(|&at| shares.get(&sections[at].id).copied()).collect();
    let mean = if known.is_empty() { 1.0 } else { known.iter().sum::<f32>() / known.len() as f32 };
    let share = |at: usize| shares.get(&sections[at].id).copied();
    let weight = |at: usize| share(at).unwrap_or(mean).max(f32::EPSILON);
    let mut heights = vec![0.0; sections.len()];
    let (mut free, mut left) = (bodied.clone(), room);
    while !free.is_empty() {
        let total: f32 = free.iter().map(|&at| weight(at)).sum();
        let fits = |at: &&usize| {
            share(**at).is_none() && sections[**at].content <= left * weight(**at) / total
        };
        let (short, long): (Vec<usize>, Vec<usize>) = free.iter().partition(fits);
        if short.is_empty() {
            for &at in &long {
                heights[at] = left * weight(at) / total;
            }
            left = 0.0;
            break;
        }
        for &at in &short {
            heights[at] = sections[at].content;
            left -= heights[at];
        }
        free = long;
    }
    if let Some(&last) = bodied.last() {
        heights[last] += left.max(0.0);
    }
    heights
}

/// Moves the line between `above` and `below` by `dy`.
///
/// Their total height stays the same. Neither shrinks below `min` or its content.
fn resize(
    heights: &[f32],
    sections: &[Section],
    (above, below): (usize, usize),
    min: f32,
    dy: f32,
) -> Vec<f32> {
    let floor = |at: usize| min.min(sections[at].content).min(heights[at]);
    let sum = heights[above] + heights[below];
    let top = sum - floor(below);
    let mut moved = heights.to_vec();
    moved[above] = (heights[above] + dy).clamp(floor(above).min(top), top);
    moved[below] = sum - moved[above];
    moved
}

/// Turns the heights after a drag into shares.
fn remember(heights: &[f32], sections: &[Section]) -> Shares {
    let room: f32 = heights.iter().sum();
    let bodied = sections.iter().zip(heights).filter(|(s, _)| s.bodied() && room > 0.0);
    bodied.map(|(section, height)| (section.id, height / room)).collect()
}

/// Draws the line between two panes side by side at `x` down `area`.
///
/// It returns where a drag moved the line to, as a part of the width of `area` between 0.2 and 0.8.
pub fn pane_line(ui: &mut Ui, area: Rect, x: f32) -> Option<f32> {
    let line = Rect::from_x_y_ranges(x..=x + 1.0, area.y_range());
    let id = ui.scope_id().with("pane line");
    let drag = grip(ui, line, id, Sense::drag());
    let at = drag.interact_pointer_pos().filter(|_| drag.dragged())?;
    Some(((at.x - area.left()) / area.width()).clamp(0.2, 0.8))
}

/// Draws the hairline `line` and lets a drag move it.
///
/// The line runs across a pane where `line` is wider than tall, and down a pane otherwise. The line lights up as the
/// edge of a resizable panel does, fading in under the pointer and at once during a drag.
pub(crate) fn grip(ui: &mut Ui, line: Rect, id: Id, sense: Sense) -> egui::Response {
    let across = line.width() > line.height();
    let (reach, cursor) = match across {
        true => (vec2(0.0, 3.0), egui::CursorIcon::ResizeVertical),
        false => (vec2(3.0, 0.0), egui::CursorIcon::ResizeHorizontal),
    };
    let response = ui.interact(line.expand2(reach), id, sense);
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(cursor);
    }
    let idle = Stroke::new(1.0, theme(ui).line);
    let stroke = ui.resize_line_stroke(id, egui::HighlightState::from(&response), idle);
    let center = line.center();
    match across {
        true => ui.painter().hline(line.x_range(), center.y, stroke),
        false => ui.painter().vline(center.x, line.y_range(), stroke),
    };
    response
}

#[cfg(test)]
mod tests {
    use egui::{Vec2, pos2};

    use super::*;
    use crate::testing::{Screen, Screenshot, button, click_frames};

    fn section(name: &str, open: bool, content: f32) -> Section {
        Section { id: Id::unique(name), open, content }
    }

    #[test]
    fn open_bodies_share_the_room_evenly_when_each_overflows_its_share() {
        let sections = [section("a", true, 900.0), section("b", true, 900.0)];
        assert_eq!(layout(600.0, &sections, &Shares::new()), [300.0, 300.0]);
    }

    #[test]
    fn a_short_body_takes_its_content_and_gives_the_rest_to_the_others() {
        let sections =
            [section("a", true, 60.0), section("b", true, 900.0), section("c", true, 900.0)];
        assert_eq!(layout(660.0, &sections, &Shares::new()), [60.0, 300.0, 300.0]);
    }

    #[test]
    fn the_last_open_body_takes_the_leftover_so_closed_headers_after_it_rest_at_the_foot() {
        let sections =
            [section("a", true, 40.0), section("b", false, 0.0), section("c", false, 0.0)];
        assert_eq!(layout(500.0, &sections, &Shares::new()), [500.0, 0.0, 0.0]);
        let both = [section("a", true, 40.0), section("b", true, 60.0), section("c", false, 0.0)];
        assert_eq!(layout(500.0, &both, &Shares::new()), [40.0, 460.0, 0.0]);
    }

    #[test]
    fn closed_sections_get_no_body() {
        let sections = [section("a", false, 900.0), section("b", true, 900.0)];
        assert_eq!(layout(400.0, &sections, &Shares::new()), [0.0, 400.0]);
    }

    #[test]
    fn a_drag_moves_the_line_and_the_shares_it_leaves_lay_the_same_heights_out_again() {
        let sections =
            [section("a", true, 900.0), section("b", true, 900.0), section("c", true, 50.0)];
        let heights = layout(650.0, &sections, &Shares::new());
        assert_eq!(heights, [300.0, 300.0, 50.0]);
        let moved = resize(&heights, &sections, (0, 1), 60.0, 100.0);
        assert_eq!(moved, [400.0, 200.0, 50.0]);
        let shares = remember(&moved, &sections);
        let again = layout(650.0, &sections, &shares);
        for (a, b) in again.iter().zip(&moved) {
            assert!((a - b).abs() < 0.01, "{again:?} is not {moved:?}");
        }
    }

    #[test]
    fn a_drag_stops_at_the_min_height_or_a_shorter_content() {
        let sections =
            [section("a", true, 900.0), section("b", true, 900.0), section("c", true, 900.0)];
        let heights = [200.0, 200.0, 200.0];
        assert_eq!(resize(&heights, &sections, (0, 1), 60.0, 500.0), [340.0, 60.0, 200.0]);
        let tiny = [section("a", true, 900.0), section("b", true, 20.0)];
        assert_eq!(resize(&[200.0, 200.0], &tiny, (0, 1), 60.0, 500.0), [380.0, 20.0]);
    }

    #[test]
    fn a_drag_makes_a_body_taller_than_its_content_and_the_layout_keeps_it() {
        let sections = [section("a", true, 100.0), section("b", true, 900.0)];
        let heights = layout(600.0, &sections, &Shares::new());
        assert_eq!(heights, [100.0, 500.0]);
        let moved = resize(&heights, &sections, (0, 1), 60.0, 200.0);
        assert_eq!(moved, [300.0, 300.0]);
        let again = layout(600.0, &sections, &remember(&moved, &sections));
        assert!((again[0] - 300.0).abs() < 0.01, "{again:?}");
    }

    #[test]
    fn an_open_section_without_content_takes_only_its_header() {
        let sections = [section("a", true, 0.0), section("b", true, 40.0), section("c", true, 0.0)];
        assert_eq!(layout(500.0, &sections, &Shares::new()), [0.0, 500.0, 0.0]);
    }

    #[test]
    fn a_section_without_a_share_takes_the_mean_of_the_others() {
        let sections =
            [section("a", true, 900.0), section("b", true, 900.0), section("c", true, 900.0)];
        let shares = Shares::from([(Id::unique("a"), 0.5), (Id::unique("b"), 0.25)]);
        let heights = layout(500.0, &sections, &shares);
        let (a, b, c) = (heights[0], heights[1], heights[2]);
        assert!((a - 2.0 * b).abs() < 0.01 && (c - (a + b) / 2.0).abs() < 0.01, "{a} {b} {c}");
    }

    #[test]
    fn each_part_clips_to_the_full_width_of_an_inset_ui() {
        let screen = Screen::new(egui::vec2(300.0, 400.0));
        let list = [section("a", true, 900.0), section("b", false, 0.0)];
        let mut clips = Vec::new();
        screen.draw(Vec::new(), |ui| {
            clips.clear();
            let outer = ui.clip_rect().x_range();
            let inset = ui.available_rect_before_wrap().shrink2(egui::vec2(12.0, 0.0));
            let mut child = ui.new_child(UiBuilder::new().max_rect(inset));
            sections(&mut child, "inset", &list, |ui, _, part| {
                let clip = match part {
                    Part::Header => ui.clip_rect(),
                    Part::Body(area) => area.show(ui, |ui| ui.clip_rect()).inner,
                };
                clips.push((clip.x_range(), outer));
            });
        });
        assert_eq!(clips.len(), 3);
        for (clip, outer) in &clips {
            assert_eq!(clip.min, outer.min, "{clips:?}");
        }
    }

    #[test]
    fn headers_stack_in_order_with_closed_ones_pinned_above_and_below_the_open_one() {
        let screen = Screen::new(egui::vec2(300.0, 400.0));
        let list = [section("a", false, 0.0), section("b", true, 40.0), section("c", false, 0.0)];
        let mut headers = Vec::new();
        screen.draw(Vec::new(), |ui| {
            headers.clear();
            sections(ui, "test", &list, |ui, at, part| {
                if let Part::Header = part {
                    headers.push((at, ui.max_rect().top()));
                }
            });
        });
        let row = crate::Theme::dark().row;
        let bottom = headers[2].1;
        assert_eq!(headers.iter().map(|h| h.0).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(headers[0].1 < headers[1].1 && headers[1].1 < bottom);
        assert!(bottom + row > 390.0, "the last header rests at {bottom}, not the foot");
    }

    #[test]
    fn dragging_the_line_between_two_open_sections_moves_it_and_a_double_click_evens_them() {
        let screen = Screen::new(egui::vec2(300.0, 400.0));
        let list = [section("a", true, 900.0), section("b", true, 900.0)];
        let mut tops = Vec::new();
        let mut frame = |events: Vec<egui::Event>| {
            tops.clear();
            screen.draw(events, |ui| {
                sections(ui, "drag", &list, |ui, _, part| {
                    if let Part::Header = part {
                        tops.push(ui.max_rect().top());
                    }
                });
            });
            tops[1]
        };
        let line = frame(Vec::new());
        let (from, to) = (egui::pos2(100.0, line), egui::pos2(100.0, line - 80.0));
        frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
        frame(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
        frame(vec![egui::Event::PointerMoved(to)]);
        frame(vec![button(to, false)]);
        let moved = frame(Vec::new());
        assert!((moved - (line - 80.0)).abs() < 1.0, "the line moved from {line} to {moved}");
        for events in [click_frames(to), click_frames(to)].concat() {
            frame(events);
        }
        assert!((frame(Vec::new()) - line).abs() < 1.0);
    }

    #[test]
    fn the_line_between_two_bodies_fades_in_under_the_pointer_and_out_once_it_leaves() {
        let screen = Screen::new(egui::vec2(300.0, 400.0));
        let list = [section("a", true, 900.0), section("b", true, 900.0)];
        let frame = |time: f64, events: Vec<egui::Event>| {
            let mut line = 0.0;
            let shot = screen.draw_at(time, events, |ui| {
                sections(ui, "lit", &list, |ui, at, part| {
                    if let (1, Part::Header) = (at, part) {
                        line = ui.max_rect().top();
                    }
                });
            });
            (shot, line)
        };
        let text = crate::theme::Theme::dark().text;
        let lit = |shot: &Screenshot| shot.segments().any(|(_, stroke)| stroke.color == text);
        let (shot, line) = frame(0.0, Vec::new());
        assert!(!lit(&shot));
        frame(0.1, vec![egui::Event::PointerMoved(egui::pos2(100.0, line + 1.0))]);
        assert!(lit(&frame(2.0, Vec::new()).0));
        frame(2.1, vec![egui::Event::PointerMoved(egui::pos2(100.0, line + 60.0))]);
        assert!(!lit(&frame(2.2, Vec::new()).0));
    }

    #[test]
    fn the_line_between_panes_fades_in_as_a_panels_edge_does_under_the_pointer() {
        let screen = Screen::new(Vec2::new(600.0, 400.0));
        let frame = |time: f64, events: Vec<egui::Event>| {
            screen.draw_at(time, events, |ui: &mut Ui| {
                let area = ui.max_rect();
                pane_line(ui, area, 300.0);
            })
        };
        let lit = crate::Theme::dark().text;
        let shows = |shot: &Screenshot| shot.segments().any(|(_, stroke)| stroke.color == lit);
        assert!(!shows(&frame(0.0, Vec::new())));
        frame(0.1, vec![egui::Event::PointerMoved(pos2(301.0, 200.0))]);
        assert!(!shows(&frame(0.11, Vec::new())), "the line fades in");
        assert!(shows(&frame(2.0, Vec::new())));
    }
}

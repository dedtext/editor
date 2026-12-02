//! The scrollbar of a text.
//!
//! The thumb and the ticks are placed by byte.

use std::ops::Range;
use std::sync::Arc;

use egui::{Id, Rect, Sense, Ui, pos2, vec2};
use ropey::Rope;

use super::{Matches, ticked};
use crate::theme::theme;

/// The scrollbar of the text drawn under `id`.
pub(super) struct Scrollbar {
    id: Id,
    track: Rect,
    width: f32,
    /// Whether the pointer is on the track or drags the thumb.
    hot: bool,
}

impl Scrollbar {
    pub(super) fn new(id: Id, track: Rect, width: f32) -> Scrollbar {
        Scrollbar { id, track, width, hot: false }
    }

    /// Moves the thumb by a drag, and returns the part of the text from 0 to 1 that the drag scrolls to.
    ///
    /// A drag keeps the point of the thumb that it grabbed under the pointer. A press off the thumb grabs its
    /// middle, so that the thumb jumps to center on the pointer.
    pub(super) fn drag(&mut self, ui: &Ui) -> Option<f32> {
        let (track, grab) = (self.track, self.id.with("grab"));
        let dragged = ui.interact(track, self.id.with("bar"), Sense::click_and_drag());
        self.hot = dragged.hovered() || dragged.is_pointer_button_down_on();
        let fraction = dragged.interact_pointer_pos().map(|pointer| {
            if dragged.is_pointer_button_down_on()
                && !ui.data(|d| d.get_temp::<f32>(grab).is_some())
            {
                let thumb = ui.data(|d| d.get_temp::<Rect>(self.id.with("thumb")));
                let offset = match thumb {
                    Some(thumb) if thumb.y_range().contains(pointer.y) => pointer.y - thumb.top(),
                    thumb => thumb.map_or(0.0, |thumb| thumb.height() / 2.0),
                };
                ui.data_mut(|d| d.insert_temp(grab, offset));
            }
            let offset = ui.data(|d| d.get_temp::<f32>(grab)).unwrap_or_default();
            ((pointer.y - offset - track.top()) / track.height()).clamp(0.0, 1.0)
        });
        if !ui.input(|i| i.pointer.any_down()) {
            ui.data_mut(|d| d.remove_temp::<f32>(grab));
        }
        fraction
    }

    /// Draws the thumb over the bytes `shown` of `text` in the view `rect`, and a tick for each of `matches`.
    pub(super) fn show(
        &self,
        ui: &Ui,
        rect: Rect,
        text: &Rope,
        shown: Range<usize>,
        (matches, current): (&Matches, Option<usize>),
    ) {
        let t = theme(ui);
        let (track, bar, scroll) = (self.track, self.width, ui.spacing().scroll);
        let (len, painter) = (text.len_bytes().max(1) as f32, ui.painter());
        let y = |byte: usize| track.top() + byte as f32 / len * track.height();
        let size = (y(shown.end) - y(shown.start)).max(t.row);
        let thumb = pos2(track.left(), y(shown.start).min(track.bottom() - size));
        let thumb = Rect::from_min_size(thumb, vec2(bar, size));
        ui.data_mut(|d| d.insert_temp(self.id.with("thumb"), thumb));
        // The handle is drawn as egui draws the bar of a scroll area, to the measures of the style. It is opaque, so
        // that the band of the caret's line does not brighten it, and clears the window's outline at the edge.
        let hot = ui.ctx().animate_bool_responsive(self.id.with("bar hot"), self.hot);
        let over = ui
            .ctx()
            .animate_bool_responsive(self.id.with("bar over"), ui.rect_contains_pointer(rect));
        let width = egui::lerp(scroll.floating_width..=scroll.bar_width, hot);
        let right =
            track.right() - scroll.bar_outer_margin - crate::window_corner::outline(ui, rect);
        let handle = thumb.with_min_x(right - width).with_max_x(right);
        let opacity = match self.hot {
            true => scroll.interact_handle_opacity,
            false => egui::lerp(scroll.dormant_handle_opacity..=scroll.active_handle_opacity, over),
        };
        let visuals = &ui.visuals().widgets.inactive;
        let fill = t.syntax.ground.blend(visuals.fg_stroke.color.gamma_multiply(opacity));
        painter.rect_filled(handle, visuals.corner_radius, fill);
        for (row, starting) in self.ticks(ui, text, matches) {
            let current = current.is_some_and(|at| starting.contains(&at));
            ticked(painter, &t, pos2(track.left(), track.top() + row as f32), bar, current);
        }
    }

    /// Lists the rows of the track that a match starts in and the matches of each row.
    ///
    /// The list is cached until the matches change.
    fn ticks(&self, ui: &Ui, text: &Rope, matches: &Matches) -> Vec<(usize, Range<usize>)> {
        let (height, len) = (self.track.height(), text.len_bytes().max(1) as f32);
        let slot = self.id.with(("ticks", height as usize));
        if let Some((cached, rows)) = ui.data(|d| d.get_temp::<(Matches, Vec<_>)>(slot))
            && Arc::ptr_eq(&cached, matches)
        {
            return rows;
        }
        let before = |row: usize| {
            let byte = (row as f32 / height * len) as usize;
            let char = text.byte_to_char(byte.min(text.len_bytes()));
            matches.partition_point(|m| m.start < char)
        };
        let rows = (0..height as usize).filter(|_| !matches.is_empty());
        let rows = rows.map(|row| (row, before(row)..before(row + 1)));
        let rows: Vec<_> = rows.filter(|(_, starting)| !starting.is_empty()).collect();
        ui.data_mut(|d| d.insert_temp(slot, (matches.clone(), rows.clone())));
        rows
    }
}

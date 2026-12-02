use crate::card::{Card, Place};
use crate::markup::BacktickLabel;
use crate::theme::{HINT, Theme, icons, semibold};
use crate::{icon, theme};
use egui::{
    AreaState, Color32, FontId, Frame, Id, Label, LayerId, Margin, Order, Popup, PopupKind, Pos2,
    Rect, Response, RichText, Ui, Vec2, pos2,
};

/// The seconds that the pointer rests on a control before its note shows.
///
/// Wait long enough to not trigger on passing pointers, nor quick intentional clicks.
pub(crate) const NOTE_REST: f64 = 1.2;

/// The seconds that the pointer rests on a target before a popover that it opens shows, such as a picker.
const POPOVER_REST: f64 = 0.25;

/// The seconds of rest on a change's mark before its old lines open.
///
/// Old lines push the code below them down, so they wait for a longer rest than a popover that floats over the code.
const CHANGE_REST: f64 = 0.75;

/// Marks the page as covered by a palette or a menu on this frame.
///
/// The cards and notes of the page stay down while the cover is up, even where the pointer rests outside the cover.
pub(crate) fn cover(ctx: &egui::Context) {
    crate::frame_mark::mark(ctx, COVER);
}

/// Whether a recent palette or menu covers `layer`.
fn covered(ctx: &egui::Context, layer: LayerId) -> bool {
    crate::frame_mark::marked(ctx, COVER) && layer.order < Order::Foreground
}

/// The mark of a frame on which a palette or a menu covered the page.
const COVER: &str = "popover-cover";

/// Shows `text` under `response` after a long rest, even when it is disabled.
///
/// A note is a tight label with an outline and no shadow, so that it never reads as a card or a popover that takes
/// the pointer. It never shows the whole of a text that is cut, which wraps or runs on in place instead.
///
/// Long notes wrap and scroll, and stay open while the pointer moves into them. An empty `text` shows nothing.
pub fn note(response: Response, text: &str) -> Response {
    note_with_key(response, text, "")
}

/// Shows a [`note`] of `text` with the shortcut `key` muted after it.
pub fn note_with_key(response: Response, text: &str, key: &str) -> Response {
    if text.trim().is_empty() {
        return response;
    }
    // The note is the accessible name of a key that shows only a glyph.
    response.ctx.accesskit_node_builder(response.id, |node| {
        if node.label().is_none() {
            node.set_label(text);
        }
    });
    let id = response.id.with("popover");
    let ctx = &response.ctx;
    present(ctx, id, &response, response.rect, (NOTE_REST, None), |ui| {
        let t = theme(ui);
        if !key.is_empty() {
            let font = FontId::proportional(HINT);
            // The row is as high as its text, because egui's own row is as high as a key and pads the note.
            ui.spacing_mut().interact_size.y = 0.0;
            ui.horizontal(|ui| {
                ui.add(crate::text::toned(text, t.text));
                ui.add(Label::new(RichText::new(key).font(font).color(t.muted)).selectable(false));
            });
            return;
        }
        let height = (t.row * 12.0).min(ui.ctx().content_rect().height() * 0.5);
        egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
            ui.add(crate::text::toned(text, t.text).wrap());
        });
    });
    response
}

/// Shows a [`note`] of `text` on one line, such as a path.
///
/// The line wraps only where the window is too narrow for it.
pub fn note_line(response: Response, text: &str) -> Response {
    if text.trim().is_empty() {
        return response;
    }
    let id = response.id.with("popover");
    let ctx = &response.ctx;
    let font = FontId::proportional(HINT);
    let natural = ctx.fonts_mut(|f| f.layout_no_wrap(text.into(), font.clone(), Color32::WHITE));
    let width = natural.size().x.ceil();
    present(ctx, id, &response, response.rect, (NOTE_REST, Some(width)), |ui| {
        let color = theme(ui).text;
        ui.add(Label::new(RichText::new(text).font(font).color(color)).wrap().selectable(false));
    });
    response
}

/// Explains why `response` is disabled.
pub fn disabled(response: Response, title: &str, detail: &str) -> Response {
    let id = response.id.with("popover");
    let ctx = &response.ctx;
    present(ctx, id, &response, response.rect, (NOTE_REST, None), |ui| {
        alert(ui, theme(ui).warn, title, Some(detail).filter(|detail| !detail.is_empty()));
    });
    response
}

/// Draws `title` next to a glyph in `color` with `detail` muted under it.
pub(crate) fn alert(ui: &mut Ui, color: Color32, title: &str, detail: Option<&str>) {
    let t = theme(ui);
    ui.horizontal_top(|ui| {
        let glyph = RichText::new(icon::WARNING_CIRCLE).font(FontId::new(HINT, icons()));
        ui.add(Label::new(glyph.color(color)));
        ui.vertical(|ui| {
            ui.add(BacktickLabel::new(title, FontId::new(HINT, semibold()), t.text));
            if let Some(detail) = detail {
                ui.add(crate::text::toned(detail, t.muted));
            }
        });
    });
}

/// Shows `add` under `under` while the pointer is on `over` or the popover.
#[cfg(test)]
pub(crate) fn show<R>(
    ctx: &egui::Context,
    id: Id,
    over: &Response,
    under: Rect,
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    present(ctx, id, over, under, (0.0, None), add)
}

/// Splits `text` into its parts in order.
///
/// An address is written bare, or between angle brackets as CommonMark writes one. A bare address ends at a space,
/// and a stop or a comma after it is left to the words.
pub(crate) fn addressed(text: &str) -> Vec<(&str, Option<&str>)> {
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("https://").or_else(|| rest.find("http://")) {
        let bracketed = rest[..at].ends_with('<');
        let start = if bracketed { at - 1 } else { at };
        let end = match bracketed {
            true => rest[at..].find('>').map_or(rest.len(), |k| at + k + 1),
            false => rest[at..].find(char::is_whitespace).map_or(rest.len(), |k| at + k),
        };
        let part = rest[start..end].trim_end_matches(['.', ',', ';', ')']);
        let address = part.trim_start_matches('<').trim_end_matches('>');
        if start > 0 {
            parts.push((&rest[..start], None));
        }
        parts.push((part, Some(address)));
        rest = &rest[start + part.len()..];
    }
    if !rest.is_empty() {
        parts.push((rest, None));
    }
    parts
}

/// Frames a popup on `surface`, ruled in `line`, rounded by `radius` and inset by `margin` on every side.
pub(crate) fn framed(style: &egui::Style, radius: u8, margin: f32) -> Frame {
    let t = Theme::from_visuals(&style.visuals);
    let frame = Frame::popup(style).inner_margin(Margin::same(margin.round() as i8));
    frame.corner_radius(radius).fill(t.surface).stroke(egui::Stroke::new(1.0, t.line))
}

/// Shows `add` under `under` while the popover `id` is open.
///
/// The popover is opened by [`Popup::open_id`] with the same `id`, and is ten rows wide. It closes in these cases:
///
/// - the pointer leaves both `under` and the popover before the popover is `pinned`;
/// - a press lands outside both of them;
/// - Escape is pressed.
///
/// A press on `under` or in the popover pins the popover.
pub(crate) fn picker<R>(
    ctx: &egui::Context,
    id: Id,
    layer: LayerId,
    under: Rect,
    pinned: &mut bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    if !Popup::is_id_open(ctx, id) {
        return None;
    }
    let on = within(ctx, LayerId::new(Order::Foreground, id), id, under);
    let (pressed, down) = ctx.input(|i| (i.pointer.any_pressed(), i.pointer.any_down()));
    *pinned |= pressed && on;
    if pressed && !on || !*pinned && !on && !down {
        Popup::close_id(ctx, id);
        return None;
    }
    let style = ctx.global_style();
    let t = Theme::from_visuals(&style.visuals);
    Popup::new(id, ctx.clone(), under, layer)
        .kind(PopupKind::Popup)
        .open_memory(None)
        .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
        .gap(t.gap * 0.5)
        .width(t.row * 10.0)
        .frame(framed(&style, t.radius, t.gap * 1.5))
        .show(|ui| {
            ui.set_max_width(t.row * 10.0);
            add(ui)
        })
        .map(|inner| inner.inner)
}

/// Whether the pointer is on `under` or the popover `id` in `layer` or the gap between them.
fn within(ctx: &egui::Context, layer: LayerId, id: Id, under: Rect) -> bool {
    let visible = ctx.memory(|m| m.areas().visible_last_frame(&layer));
    let area = AreaState::load(ctx, id).filter(|_| visible).map(|area| area.rect());
    ctx.pointer_hover_pos().is_some_and(|p| {
        under.contains(p)
            || area.is_some_and(|rect| rect.contains(p) || between(rect, under).contains(p))
    })
}

/// The gap between a popover's `rect` and the `under` that it was opened from.
fn between(rect: Rect, under: Rect) -> Rect {
    Rect::from_min_max(
        pos2(rect.left().max(under.left()), rect.bottom().min(under.bottom())),
        pos2(rect.right().min(under.right()), rect.top().max(under.top())),
    )
}

/// A continuous hover over one control or code range.
#[derive(Clone, Copy)]
struct Hover {
    frame: u64,
    since: f64,
    under: Rect,
}

/// Whether the pointer has rested on `under` for the hover delay.
pub(crate) fn rested(ctx: &egui::Context, id: Id, under: Rect) -> bool {
    rested_for(ctx, id, under, POPOVER_REST)
}

/// Whether the pointer has rested on `under` for [`CHANGE_REST`].
pub(crate) fn rested_on_change(ctx: &egui::Context, id: Id, under: Rect) -> bool {
    rested_for(ctx, id, under, CHANGE_REST)
}

/// Whether the pointer has rested on `under` for `rest` seconds, repainting even when the pointer stays still.
fn rested_for(ctx: &egui::Context, id: Id, under: Rect, rest: f64) -> bool {
    let frame = ctx.cumulative_frame_nr();
    let now = ctx.input(|i| i.time);
    let since = ctx.data_mut(|data| {
        let previous = data.get_temp::<Hover>(id);
        let since =
            previous.filter(|h| h.frame + 1 >= frame && h.under == under).map_or(now, |h| h.since);
        data.insert_temp(id, Hover { frame, since, under });
        since
    });
    let remaining = rest - (now - since);
    if remaining > 0.0 {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(remaining));
    }
    remaining <= 0.0
}

/// Whether the pointer reaches the popover that `id` drew under `under`.
///
/// - It is on the popover.
/// - It is on `under`.
/// - It is in the gap directly between them.
pub(crate) fn reaches(ctx: &egui::Context, id: Id, under: Rect) -> bool {
    let layer = LayerId::new(Order::Tooltip, id);
    let visible = ctx.memory(|m| m.areas().visible_last_frame(&layer));
    let area_rect = AreaState::load(ctx, id).filter(|_| visible).map(|area| area.rect());
    let pointer = ctx.pointer_hover_pos();
    area_rect.is_some_and(|rect| {
        // Only bridge the gap to the panel: its control may extend over neighboring rows chips it.
        let gap = between(rect, under);
        pointer.is_some_and(|p| rect.contains(p) || gap.contains(p) || under.contains(p))
    })
}

/// Shows `add` like [`show`] once the pointer has rested `rest` seconds.
///
/// It is framed as a tight label on the surface, with an outline and no shadow.
/// It is `fit` wide where given and fourteen rows wide otherwise, but never wider than the window.
fn present<R>(
    ctx: &egui::Context,
    id: Id,
    over: &Response,
    under: Rect,
    (rest, fit): (f64, Option<f32>),
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let hovered = over.contains_pointer() || reaches(ctx, id, under);
    let open = hovered && !Popup::is_any_open(ctx) && !covered(ctx, over.layer_id);
    let hover = id.with("hover");
    if !open {
        ctx.data_mut(|data| data.remove::<Hover>(hover));
        return None;
    }
    if rest > 0.0 && !rested_for(ctx, hover, under, rest) {
        return None;
    }
    let style = ctx.global_style();
    let t = Theme::from_visuals(&style.visuals);
    let frame = (Frame::NONE.fill(t.surface).stroke(egui::Stroke::new(1.0, t.line)))
        .corner_radius(t.radius)
        .inner_margin(Margin::symmetric(t.gap as i8, (t.gap * 0.5) as i8));
    let width = fit
        .unwrap_or(t.row * 14.0)
        .round()
        .min((ctx.content_rect().width() - t.gap * 4.0).max(t.row));
    Popup::new(id, ctx.clone(), under, over.layer_id)
        .kind(PopupKind::Tooltip)
        .gap(t.gap * 0.5)
        .width(width)
        .sense(egui::Sense::hover())
        // Framed inside so the area adds no fade once the popover is ready to show.
        .frame(Frame::NONE)
        .show(|ui| {
            ui.set_opacity(1.0);
            frame
                .show(ui, |ui| {
                    ui.set_max_width(width);
                    ui.spacing_mut().item_spacing = Vec2::new(t.gap, t.gap * 0.5);
                    add(ui)
                })
                .inner
        })
        .map(|inner| inner.inner)
}

/// The place where a card was put.
#[derive(Clone, Copy)]
struct Anchor {
    frame: u64,
    at: Pos2,
    /// Whether the place was chosen with the card's size known.
    sized: bool,
}

/// Shows `card` under `under` while the pointer is on `over` or the card, or always where a key opened it `by_key`.
///
/// A card of findings lies flush under `under`, and a card without findings half a gap under `under`.
///
/// - The card is set right of the `chips` on the rows that the card covers, where the card still fits the window.
/// - The top left of the card stays put while the card stays open, so that the card grows only down.
/// - Near the foot of the window the card lies over `under` instead, and its bottom left stays put.
pub(crate) fn card(
    ctx: &egui::Context,
    id: Id,
    over: &Response,
    (under, chips): (Rect, &[Rect]),
    card: &Card,
    by_key: bool,
) -> Option<Option<Place>> {
    let hovered = by_key || over.contains_pointer() || reaches(ctx, id, under);
    if !hovered || Popup::is_any_open(ctx) || covered(ctx, over.layer_id) || card.is_empty() {
        return None;
    }
    let style = ctx.global_style();
    let t = Theme::from_visuals(&style.visuals);
    let now = ctx.cumulative_frame_nr();
    let slot = id.with("anchor");
    let anchor = ctx.data(|d| d.get_temp::<Anchor>(slot)).filter(|a| a.frame + 1 >= now);
    let size = AreaState::load(ctx, id).and_then(|area| area.size);
    let screen = ctx.content_rect().shrink(t.gap);
    let below = under.bottom() + if card.findings.is_empty() { t.gap * 0.5 } else { 0.0 };
    // A card goes over its span where it could not grow to its full height under it and there is more room over it.
    let (room_under, room_over) = (screen.bottom() - below, under.top() - screen.top());
    let over = room_under < crate::card::TALLEST && room_over > room_under;
    let at = match anchor {
        Some(anchor) if anchor.sized => anchor.at,
        _ => {
            let size = size.unwrap_or_default();
            let (top, y) = if over { (under.top(), under.top() - size.y) } else { (below, below) };
            let covered = |r: &&Rect| r.bottom() > y && r.top() < y + size.y;
            let right = chips.iter().filter(covered).map(|r| r.right() + t.gap);
            let left = right.fold(under.left(), f32::max);
            // Right of the chips only where a card of a fair width still fits there.
            let fits = left + size.x.max(crate::card::WIDEST * 0.6) <= screen.right();
            pos2(if fits { left } else { under.left() }, top)
        }
    };
    let sized = anchor.is_some() && size.is_some();
    ctx.data_mut(|d| d.insert_temp(slot, Anchor { frame: now, at, sized }));
    // A card under its span keeps its top left and grows down, and one over its span keeps its bottom left and grows up.
    let pivot = if over { egui::Align2::LEFT_BOTTOM } else { egui::Align2::LEFT_TOP };
    let room = egui::vec2(screen.right() - at.x, if over { room_over } else { room_under });
    let shown = egui::Area::new(id)
        .order(Order::Tooltip)
        .fixed_pos(at)
        .pivot(pivot)
        .fade_in(false)
        .constrain(true)
        // It is measured unseen until it is put where it fits.
        .sizing_pass(!sized)
        .sense(egui::Sense::hover())
        .show(ctx, |ui| {
            // An area is as large as it was the frame before, so a card that grows is given its room again.
            ui.set_max_size(egui::vec2(crate::card::WIDEST.min(room.x), room.y));
            crate::card::show(ui, id, card)
        });
    Some(shown.inner)
}

#[cfg(test)]
mod tests;

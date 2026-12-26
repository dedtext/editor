//! Pickers that open a list behind a caret, and the rows of that list.

use crate::theme::HINT;
use crate::{icon, theme};
use egui::{
    Align, Atom, Button, CornerRadius, FontId, Frame, Layout, Margin, Popup, Rect, Response,
    RichText, Ui, UiKind, Vec2,
};

use super::*;

/// A flat list row without a hairline, cut at the list's width.
///
/// A list packs rows by zeroing its own vertical item spacing, which a row cannot reach.
pub(super) fn row(ui: &mut Ui, selected: bool, text: &str) -> Response {
    let t = theme(ui);
    ui.scope(|ui| {
        theme::flatten(ui);
        let widgets = &mut ui.visuals_mut().widgets;
        for state in
            [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active, &mut widgets.open]
        {
            state.corner_radius = CornerRadius::same(t.radius);
        }
        let spacing = ui.spacing_mut();
        spacing.button_padding = row_padding(&t);
        spacing.interact_size.y = 0.0;
        // A row of a list is not a button, so it keeps the arrow.
        ui.visuals_mut().interact_cursor = None;
        // Cut at the list's width, and run on in place under the pointer where it is cut.
        let font = egui::FontId::proportional(HINT);
        let galley = ui.painter().layout_no_wrap(text.into(), font, t.text);
        let pad = row_padding(&t);
        let size = Vec2::new(ui.available_width(), galley.size().y + pad.y * 2.0);
        let row = ui.add(Button::selectable(selected, "").min_size(size));
        let look = ui.style().interact_selectable(&row, selected);
        let at = egui::pos2(row.rect.left() + pad.x, row.rect.center().y - galley.size().y * 0.5);
        let line = (at, galley, look.text_color());
        let end = row.rect.right() - pad.x;
        crate::text::run_on(ui, row.id, row.hovered(), line, (row.rect, end), look.weak_bg_fill);
        row
    })
    .inner
}

/// The room around the text of a list row.
pub(crate) fn row_padding(t: &theme::Theme) -> Vec2 {
    Vec2::new((t.gap * 1.33).round(), t.gap * 0.5)
}

/// The list opened by every picker, returning the row clicked this frame.
///
/// The caller anchors the popup and decides when it opens and closes. The list is as wide as its widest row and at
/// least `width`, and capped so that a list of long names never runs across the window.
///
/// The rows are inset from the border and rounded, so that a band never meets the card's corners.
pub(crate) fn list(
    ui: &Ui,
    popup: Popup<'_>,
    width: f32,
    labels: &[impl AsRef<str>],
    selected: usize,
) -> Option<usize> {
    let t = theme(ui);
    let inset = (t.gap * 0.5).round();
    let frame = Frame::popup(ui.style()).inner_margin(Margin::same(inset as i8));
    let font = egui::FontId::proportional(HINT);
    let words = (labels.iter())
        .map(|l| {
            ui.fonts_mut(|f| f.layout_no_wrap(l.as_ref().into(), font.clone(), t.text).size().x)
        })
        .fold(0.0, f32::max);
    let fitted = words + row_padding(&t).x * 2.0;
    let fitted = fitted.min(t.row * 16.0);
    // The button is wider than the frame's inside by the inset on each side.
    let inner = fitted.max(width - inset * 2.0);
    let mut picked = None;
    popup.frame(frame).show(|ui| {
        ui.set_width(inner);
        ui.spacing_mut().item_spacing.y = 0.0;
        // Justified, so a row's hover and highlight span the whole list rather than
        // stopping at the end of its text.
        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
            for (i, label) in labels.iter().enumerate() {
                if row(ui, i == selected, label.as_ref()).clicked() {
                    picked = Some(i);
                }
            }
        });
    });
    picked
}

/// `popup` opened from [`menu_anchor`] of `button`.
pub(crate) fn placed<'a>(ui: &Ui, popup: Popup<'a>, button: &Response) -> Popup<'a> {
    popup.anchor(menu_anchor(ui, button.rect)).gap(0.0)
}

/// The rect under or over which a menu of the key at `key` opens.
///
/// The menu's frame lies on the hairline at the inner edge of the key's bar, such as the status line or the tab band.
/// Elsewhere it stands a quarter gap from the key.
pub(crate) fn menu_anchor(ui: &Ui, key: Rect) -> Rect {
    let hairline = ui.visuals().widgets.noninteractive.bg_stroke.width;
    let edge = ui.stack().iter().find_map(|frame| match frame.kind()? {
        UiKind::BottomPanel => Some(key.with_min_y(frame.max_rect.top() + hairline)),
        UiKind::TopPanel => Some(key.with_max_y(frame.max_rect.bottom() - hairline)),
        _ => None,
    });
    edge.unwrap_or_else(|| key.expand2(Vec2::new(0.0, theme(ui).gap * 0.25)))
}

/// The [`list`] opened by a click on `button`.
pub(crate) fn menu(
    ui: &Ui,
    button: &mut Response,
    selected: &mut usize,
    labels: &[impl AsRef<str>],
) {
    let popup = placed(ui, Popup::menu(button), button);
    if let Some(i) = list(ui, popup, button.rect.width(), labels, *selected) {
        *selected = i;
        button.mark_changed();
    }
}

/// A muted button that names the selected label and opens a menu.
///
/// A pick sets `selected` and marks the response changed. A `selected` past the labels names `other` and checks no row.
/// The choice is as tall as its room, up to a row.
pub fn choice(
    ui: &mut Ui,
    id_salt: &str,
    (labels, other): (&[&str], &str),
    selected: &mut usize,
) -> Response {
    let t = theme(ui);
    let name = labels.get(*selected).copied().unwrap_or(other);
    let caret = RichText::new(icon::CARET_DOWN).size(HINT).family(theme::icons()).color(t.muted);
    let label = RichText::new(name).font(FontId::proportional(HINT)).color(t.muted);
    let side = ui.available_height().min(t.row);
    let mut response = quiet_sized(ui, id_salt, Button::new((label, Atom::from(caret))), side);
    menu(ui, &mut response, selected, labels);
    response
}

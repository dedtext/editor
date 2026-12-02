use crate::theme::HINT;
use crate::{icon, theme};
use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{
    Align, CornerRadius, FontId, Frame, Label, Layout, Margin, Response, RichText, Stroke,
    TextEdit, Ui, Vec2,
};

/// Measures text's inset from the sides of every control box.
pub fn inset(ui: &Ui) -> Margin {
    Margin::symmetric(theme(ui).gap as i8, 0)
}

pub(crate) fn face() -> FontId {
    FontId::proportional(HINT)
}

/// A single-line edit one row tall, showing `placeholder` while empty.
pub(crate) fn edit<'t>(
    ui: &Ui,
    value: &'t mut String,
    placeholder: &str,
    width: f32,
) -> TextEdit<'t> {
    TextEdit::singleline(value)
        .font(face())
        .hint_text(RichText::new(placeholder).font(face()))
        .margin(inset(ui))
        .min_size(Vec2::new(width, theme(ui).row))
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(width)
}

pub(crate) fn select_chars(ctx: &egui::Context, id: egui::Id, (anchor, head): (usize, usize)) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(anchor), CCursor::new(head))));
    state.store(ctx, id);
}

/// Whether `id` has the focus or had it last frame.
///
/// Egui takes the focus from a focused widget as Escape is pressed.
pub(crate) fn focused(ui: &Ui, id: egui::Id) -> bool {
    ui.memory(|m| m.has_focus(id) || m.had_focus_last_frame(id))
}

/// Whether every word of `query` occurs in `text` ignoring case and order, so `smith ac` finds `ACME · John Smith`.
pub fn matches(query: &str, text: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|word| text.contains(word))
}

/// A box with a funnel that narrows the list under it.
pub(crate) fn filter(ui: &mut Ui, value: &mut String, placeholder: &str) -> Response {
    led(ui, value, placeholder, (icon::FUNNEL_SIMPLE, None))
}

/// A [`filter`] box led by `glyph`.
///
/// A `parent` stands before the text in muted words and a `›`, over a placeholder in `subtle`.
pub fn led(
    ui: &mut Ui,
    value: &mut String,
    placeholder: &str,
    (glyph, parent): (&str, Option<&str>),
) -> Response {
    let t = theme(ui);
    // The stroke is kept clear rather than dropped, so that the focus outlines the box without a change of size.
    let stroke = Stroke::new(1.0, egui::Color32::TRANSPARENT);
    // A frame's stroke is outside its margin, so both come off to leave the box a row.
    let pad = inset(ui) - Margin::same(stroke.width as i8);
    let mut frame = Frame::new()
        .fill(t.sunken)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(t.radius))
        .inner_margin(Margin { top: 0, bottom: 0, ..pad })
        .begin(ui);
    let response = {
        let ui = &mut frame.content_ui;
        ui.set_min_width(ui.available_width());
        let size = Vec2::new(ui.available_width(), t.row - stroke.width * 2.0);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            let glyph = RichText::new(glyph).size(HINT).family(theme::icons()).color(t.muted);
            ui.add(Label::new(glyph).selectable(false));
            if let Some(parent) = parent {
                let words = RichText::new(format!("{parent} ›")).font(face()).color(t.muted);
                ui.add(Label::new(words).selectable(false));
            }
            if parent.is_some() {
                // The edit paints its placeholder in the weak color.
                ui.visuals_mut().weak_text_color = Some(t.subtle);
            }
            // An edit is at least as tall as an interactive widget, so the box's height becomes that floor.
            ui.spacing_mut().interact_size.y = size.y;
            // The frame around both is the box, so the edit draws none of its own.
            ui.add(
                TextEdit::singleline(value)
                    .frame(Frame::NONE)
                    .align(egui::Align2::LEFT_CENTER)
                    .font(face())
                    .hint_text(RichText::new(placeholder).font(face()))
                    .desired_width(ui.available_width()),
            )
        })
        .inner
    };
    // The focus ring the edit would have drawn, moved out to the box it sits in.
    if response.has_focus() {
        frame.frame.stroke = Stroke::new(1.0, t.accent);
    }
    frame.end(ui);
    response
}

/// A glyph key without a face until hovered.
pub(crate) fn faceless(ui: &mut Ui, glyph: &str) -> Response {
    let t = theme(ui);
    // A button places its contents by the vertical align of the layout it is
    // added to, so in a list's `horizontal_top` row the glyph would hug the top
    // of the key. Its own centered layout keeps it in the middle wherever it sits.
    let centered = Layout::left_to_right(Align::Center);
    let side = ui.available_height().min(t.row);
    ui.allocate_ui_with_layout(Vec2::splat(side), centered, |ui| {
        ui.spacing_mut().interact_size.y = side;
        ui.visuals_mut().widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
        crate::button::ink_key(ui, glyph, (HINT, side), Some(t.muted))
    })
    .inner
}

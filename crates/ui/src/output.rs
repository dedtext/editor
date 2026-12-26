//! A program's output.

use crate::glyph::glyph_shape;
use crate::markup::BacktickLabel;
use crate::text::{hint, hint_text, toned};
use crate::theme;
use crate::theme::{CODE, HINT, SMALL};
use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Align2, Color32, FontId, Frame, Id, Label, Margin, Rect, Response, Sense, Stroke, Ui,
    UiBuilder, Vec2, WidgetText, pos2,
};
use lex::ansi::Run;
use std::ops::Range;

/// Draws what a program printed.
///
/// Where `faded`, from a text that has changed since, the text recedes in `muted`. It is a text field that cannot be
/// typed in, because a label loses its selection to a click elsewhere.
fn printed(ui: &mut Ui, id: Id, text: &str, colors: Colors, faded: bool) -> Response {
    let t = theme(ui);
    let mut text = text;
    // A faded output is muted whole, as its plain text is.
    let (runs, tokens) = if faded { (&[][..], &[][..]) } else { colors };
    let mut layouter = |ui: &Ui, buffer: &dyn egui::TextBuffer, width: f32| {
        let mut job = styled(&t, buffer.as_str(), runs, tokens);
        job.wrap.max_width = width;
        ui.painter().layout_job(job)
    };
    let mut field = egui::TextEdit::multiline(&mut text)
        .id(id)
        .frame(Frame::NONE)
        .margin(Margin::ZERO)
        .font(FontId::new(HINT, theme::terminal()))
        .text_color(if faded { t.muted } else { t.text })
        .desired_width(f32::INFINITY)
        .desired_rows(1);
    if !runs.is_empty() || !tokens.is_empty() {
        field = field.layouter(&mut layouter);
    }
    // egui moves the caret on any press, but a right click keeps the selection for the menu that it opens to act on.
    let right_click = ui.input(|i| {
        i.pointer.button_pressed(egui::PointerButton::Secondary)
            && !i.pointer.button_pressed(egui::PointerButton::Primary)
    });
    // egui collapses the selection of a field without focus, but an output keeps its selection until it is pressed.
    let before = egui::text_edit::TextEditState::load(ui.ctx(), id);
    let response = ui.add(field);
    let keeps = (right_click && response.hovered()) || !response.has_focus();
    if let Some(state) = before.filter(|_| keeps) {
        state.store(ui.ctx(), id);
    }
    response
}

/// The spans of an output that the program colored, and the spans that the editor colored as code by their token.
pub type Colors<'a> = (&'a [Run], &'a [(Range<usize>, lex::Token)]);

/// Lays out `text` in the theme's text color.
///
/// A run is drawn in the style that the program set, and a token in its syntax color.
/// Where two spans overlap, the one that starts first is drawn and the other is left out.
pub(crate) fn styled(
    t: &theme::Theme,
    text: &str,
    runs: &[Run],
    tokens: &[(Range<usize>, lex::Token)],
) -> LayoutJob {
    let font_id = FontId::new(HINT, theme::terminal());
    let plain = TextFormat::simple(font_id, t.text);
    let ansi = runs.iter().map(|run| (run.range(), format(t, &run.style, &plain)));
    let lexed = tokens.iter().map(|(range, token)| {
        let mut format = crate::code::token_format(t, *token, &plain);
        // A token keeps its weight in the terminal's face, so a symbol in it has no color.
        format.font_id.family = match format.font_id.family == theme::mono_semibold() {
            true => theme::terminal_semibold(),
            false => theme::terminal(),
        };
        (range.clone(), format)
    });
    let mut spans: Vec<_> = ansi.chain(lexed).collect();
    spans.sort_by_key(|(range, _)| range.start);
    let mut job = LayoutJob::default();
    let mut at = 0;
    for (range, format) in spans {
        if range.start < at || range.end > text.len() || !text.is_char_boundary(range.start) {
            continue;
        }
        if at < range.start {
            job.append(&text[at..range.start], 0.0, plain.clone());
        }
        job.append(&text[range.clone()], 0.0, format);
        at = range.end;
    }
    if at < text.len() {
        job.append(&text[at..], 0.0, plain);
    }
    job
}

/// Returns the format that draws `style` over the `plain` format.
///
/// Bold is the semibold terminal face and dim is the color halfway to the page. A ground is a tint of its color rather than
/// a fill, as a button's is, except that black is the sunken ground. Inverse lays a stronger tint of the text's color.
fn format(t: &theme::Theme, style: &lex::ansi::Style, plain: &TextFormat) -> TextFormat {
    let mut color = style.fg.map_or(t.text, |c| t.ansi(c));
    if style.dim {
        color = if style.fg.is_some() { color.lerp_to_gamma(t.bg, 0.5) } else { t.muted };
    }
    let background = match (style.inverse, style.bg) {
        (true, _) => t.tint_hover(color),
        (false, Some(lex::ansi::Color::Ansi(0))) => t.sunken,
        (false, Some(bg)) => t.tint(t.ansi(bg)),
        (false, None) => Color32::TRANSPARENT,
    };
    let line = |on: bool| if on { Stroke::new(1.0, color) } else { Stroke::NONE };
    let family = if style.bold { theme::terminal_semibold() } else { theme::terminal() };
    TextFormat {
        font_id: FontId::new(HINT, family),
        color,
        background,
        italics: style.italic,
        underline: line(style.underline),
        strikethrough: line(style.strike),
        ..plain.clone()
    }
}

/// The text selected in the [`output`] kept under `id`.
pub fn output_selection(ctx: &egui::Context, id: Id, text: &str) -> Option<String> {
    let state = egui::text_edit::TextEditState::load(ctx, id.with("text"))?;
    let range = state.cursor.char_range()?;
    let (a, b) = (range.primary.index.0, range.secondary.index.0);
    let (low, high) = (a.min(b), a.max(b));
    (low < high).then(|| text.chars().skip(low).take(high - low).collect())
}

/// A failure's message as [`printed`] in `danger`.
pub fn failure(ui: &mut Ui, message: &str, faded: bool) -> Response {
    let t = theme(ui);
    let text = hint_text(message, if faded { t.muted } else { t.danger });
    ui.add(Label::new(text).wrap())
}

/// Draws the text that a program printed as [`printed`].
///
/// The close key floats over its top right, as the key that shows a scrolled output whole does at its left.
///
/// Its rows are counted as they wrap, so one line too long for the width, such as a command, scrolls too.
///
/// Its text is `indent` in from the left edge, where the `sunken` ground starts. The area stays at the newest line
/// until scrolled up, and passes the wheel to the page at either end. Its scroll is kept under the caller's `id`.
pub fn output(ui: &mut Ui, id: Id, text: &str, colors: Colors, faded: bool, indent: f32) -> bool {
    let close = output_text(ui, id, text, colors, faded, indent);
    output_key(ui, close, crate::icon::X, "Close")
}

/// Draws a block of an output's text that lies between its images.
///
/// The output that it is a block of has one close key, which [`output_close`] draws. A block that scrolls gets the
/// key that shows the block whole. Returns the square that the close key of the output goes in.
pub fn output_text(
    ui: &mut Ui,
    id: Id,
    text: &str,
    colors: Colors,
    faded: bool,
    indent: f32,
) -> Rect {
    let t = theme(ui);
    let width = ui.available_width() - indent - t.gap * 2.0;
    let long = text.lines().count() > OUTPUT_LINES || rows(ui, text, width) > OUTPUT_LINES;
    let whole = ui.data(|d| d.get_temp(id)).unwrap_or(false);
    let line = ui.fonts_mut(|f| f.row_height(&FontId::monospace(HINT)));
    let inset = Margin { left: indent as i8, ..Margin::same(if long { t.gap as i8 } else { 0 }) };
    let fill = if long { t.sunken } else { Color32::TRANSPARENT };
    let frame = Frame::NONE.fill(fill).corner_radius(t.radius).inner_margin(inset);
    let inner = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        if whole || !long {
            printed(ui, id.with("text"), text, colors, faded);
            return;
        }
        let height = line * OUTPUT_LINES as f32;
        let area = egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, true]);
        // Its least height too, since a column of cells leaves no height of its own to fill.
        let area = area.stick_to_bottom(true).max_height(height).min_scrolled_height(height);
        area.show(ui, |ui| printed(ui, id.with("text"), text, colors, faded));
    });
    let corner = inner.response.rect;
    // A short output's key is centred on its first line, and a scrolled one's sits inside its ground.
    let top = if long { corner.top() + t.gap * 0.5 } else { corner.top() + (line - t.row) * 0.5 };
    let close = Rect::from_min_size(pos2(corner.right() - t.row - t.gap, top), Vec2::splat(t.row));
    let (glyph, note) = match whole {
        true => (crate::icon::ARROWS_IN_SIMPLE, "Show Less"),
        false => (crate::icon::ARROWS_OUT_SIMPLE, "Show All"),
    };
    if long && output_key(ui, close.translate(Vec2::new(-t.row - t.gap * 0.5, 0.0)), glyph, note) {
        ui.data_mut(|d| d.insert_temp(id, !whole));
    }
    close
}

/// A note over an output that shows only its last lines.
pub fn output_tail(ui: &mut Ui, note: &str, link: &str) -> bool {
    ui.horizontal_wrapped(|ui| {
        hint(ui, note);
        crate::muted_link(ui, link).clicked()
    })
    .inner
}

/// Draws the close key of an output with images at `area`'s top right.
///
/// The key is centred on a first line of text, as [`output`] centres its own. Returns whether the key was pressed.
pub fn output_close(ui: &mut Ui, area: Rect) -> bool {
    let t = theme(ui);
    let line = ui.fonts_mut(|f| f.row_height(&FontId::monospace(HINT)));
    let top = area.top() + (line - t.row) * 0.5;
    let at = Rect::from_min_size(pos2(area.right() - t.row - t.gap, top), Vec2::splat(t.row));
    output_key(ui, at, crate::icon::X, "Close")
}

/// Draws a key of `glyph` in the square `at` and returns whether the key was pressed.
fn output_key(ui: &mut Ui, at: Rect, glyph: &str, note: &str) -> bool {
    let key = crate::face::faceless(&mut ui.new_child(UiBuilder::new().max_rect(at)), glyph);
    crate::note(key, note).clicked()
}

/// The output of a run, shown in a drawer at the foot of a page by [`drawer`].
pub struct Drawer<'a, T> {
    /// The outcome of the run, and that outcome in words, such as `Failed · 3.1s`.
    pub status: (crate::outcome::Outcome, &'a str),
    pub text: &'a str,
    /// The spans of its text that the program colored, and those that the editor colored by their token.
    pub colors: Colors<'a>,
    /// Why the run failed.
    pub why: Option<&'a str>,
    /// Whether the run is of an older text.
    pub faded: bool,
    /// The groups of actions of its right-click menu.
    pub actions: &'a [&'a [crate::menu::Action<'a, T>]],
    /// The context that the run ran from, such as a plan's root module.
    ///
    /// A click on the name opens the card of the context, which the caller shows.
    pub origin: Option<&'a str>,
    /// The context that the run ran in where the file's context has since changed.
    pub stale: Option<&'a str>,
}

/// The presses on a [`drawer`] in this frame.
#[non_exhaustive]
pub struct DrawerEvents<T> {
    /// Whether its close key was pressed.
    pub close: bool,
    /// The value of the action picked from its menu.
    pub action: Option<T>,
    /// The height that shows the status and all of the text.
    pub height: f32,
    /// The name of the origin.
    pub origin: Option<Response>,
    /// Whether Run again was pressed after the name of a stale run's context.
    pub again: bool,
}

/// Whether `action`, such as `Run again`, was clicked after `lead` and `name`, such as `Ran in` and `.venv`.
pub fn stale_run(ui: &mut Ui, lead: &str, name: &str, action: &str) -> bool {
    let t = theme(ui);
    ui.add(toned(lead, t.subtle));
    ui.add(BacktickLabel::new(name, FontId::monospace(CODE), t.text));
    ui.add_space(t.gap);
    crate::link::action_link(ui, action).clicked()
}

/// Fills the rest of `ui` with `drawer`.
///
/// The text scrolls in the drawer and stays at the newest line until scrolled up. Its selection is kept under
/// `id` as an [`output`]'s is, so [`output_selection`] reads it.
pub fn drawer<T: Copy>(ui: &mut Ui, id: Id, drawer: &Drawer<T>) -> DrawerEvents<T> {
    let t = theme(ui);
    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, 0.0, t.sunken);
    ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, t.line));
    let key = Rect::from_min_size(
        pos2(rect.right() - t.row - t.gap, rect.top() + t.gap * 0.5),
        Vec2::splat(t.row),
    );
    let close = output_key(ui, key, crate::icon::X, "Close");
    let (outcome, words) = drawer.status;
    let color = if outcome == crate::outcome::Outcome::Failed { t.danger } else { t.muted };
    let glyph = crate::outcome::outcome_face(&t, outcome, false).0;
    let mut right = pos2(key.left() - t.gap, key.center().y);
    let fonts = [FontId::proportional(HINT), FontId::new(SMALL, theme::icons())];
    for (text, font) in [words, glyph].into_iter().zip(fonts) {
        let galley = ui.painter().layout_no_wrap(text.to_string(), font, color);
        let at = Align2::RIGHT_CENTER.anchor_size(right, galley.size());
        right.x = at.left() - t.gap * 0.5;
        let shape = glyph_shape(ui, text, at.min, galley, color);
        ui.painter().add(shape);
    }
    let left = crate::inset(ui).left as f32 * 2.0;
    let (mut origin, mut again) = (None, false);
    if drawer.origin.is_some() || drawer.stale.is_some() {
        let row =
            Rect::from_min_max(pos2(rect.left() + left, key.top()), pos2(right.x, key.bottom()));
        let layout = egui::Layout::left_to_right(Align::Center);
        let mut header = ui.new_child(UiBuilder::new().max_rect(row).layout(layout));
        header.spacing_mut().item_spacing.x = t.gap * 0.5;
        if let Some(stale) = drawer.stale {
            again = stale_run(&mut header, "Ran in", stale, "Run again");
        } else if let Some(label) = drawer.origin {
            header.add(toned("from", t.subtle));
            let name = BacktickLabel::new(label, FontId::monospace(CODE), t.text);
            let response = header.add(name).interact(Sense::click());
            origin = Some(response.on_hover_cursor(crate::theme::key_cursor()));
        }
    }
    let top = key.bottom() + (t.gap * 0.5).round();
    let body = Rect::from_min_max(pos2(rect.left() + left, top), rect.max);
    let mut inner = ui.new_child(UiBuilder::new().max_rect(body).id_salt(id));
    let area = egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]);
    let scroll = area.stick_to_bottom(true).show(&mut inner, |ui| {
        ui.spacing_mut().item_spacing.y = t.gap * 0.5;
        printed(ui, id.with("text"), drawer.text, drawer.colors, drawer.faded);
        if let Some(why) = drawer.why {
            failure(ui, why, drawer.faded);
        }
        ui.add_space(t.gap);
    });
    let height = body.top() - rect.top() + scroll.content_size.y;
    ui.allocate_rect(rect, Sense::hover());
    let action = crate::menu::context_in(ui, rect, id.with("menu"), drawer.actions);
    DrawerEvents { close, action, height, origin, again }
}

/// Counts the rows that `text` takes as [`printed`] in a column `width` wide.
fn rows(ui: &Ui, text: &str, width: f32) -> usize {
    let wrapped = Some(egui::TextWrapMode::Wrap);
    let text = WidgetText::from(hint_text(text, Color32::PLACEHOLDER));
    text.into_galley(ui, wrapped, width.max(1.0), egui::FontSelection::Default).rows.len()
}

/// The lines of an [`output`] shown before it scrolls.
pub const OUTPUT_LINES: usize = 20;

#[cfg(test)]
mod tests;

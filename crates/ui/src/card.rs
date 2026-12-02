//! The card that a span of code opens.
//!
//! A card has these parts, each optional, in this order:
//!
//! - the findings, worst first, each a section with a bar in the color of the severity and a hairline between them;
//! - a head in a sunken band, such as a name's type or signature, or a spinner while the head loads;
//! - a muted note after the head, such as the size of the name's value in a running program;
//! - the first rows of a value that is a table, in a sunken band of their own under a hairline;
//! - the documentation under the head, as Markdown;
//! - a foot of small parts, such as rule codes and links to documentation.
//!
//! A card stops at [`TALLEST`] and its body scrolls under a pinned foot. Once the body scrolls, its first line stays
//! pinned at the top, as the worst finding's headline or else the head on one line.

use std::ops::RangeInclusive;

use egui::style::ScrollStyle;
use egui::text::LayoutJob;
use egui::{
    Align, Color32, CornerRadius, FontId, Frame, Id, Layout, Margin, Rect, Shape, Stroke, Ui, Vec2,
    layers::ShapeIdx, pos2, vec2,
};

use crate::code::{CodeLine, Explanation, FootPart, Related};
use crate::markup::{BacktickLabel, message};
use crate::text::toned;
use crate::theme::{HINT, SMALL, theme};
use lex::Lang;

/// The tallest that a card grows before its body scrolls.
pub(crate) const TALLEST: f32 = 360.0;

/// The widest that a card grows before its words wrap.
pub(crate) const WIDEST: f32 = 560.0;

/// The padding of a section across and down, and of a band down.
const ACROSS: f32 = 12.0;
const DOWN: f32 = 8.0;
const BAND: f32 = 6.0;

/// The width of a finding's bar at the left of its section.
const BAR: f32 = 3.0;

/// The place in a file that a click on a link in a card opens.
pub(crate) type Place = (String, (usize, usize));

/// The parts of a card.
#[derive(Default)]
pub(crate) struct Card<'a> {
    /// The findings on the span, worst first.
    pub(crate) findings: Vec<(Color32, &'a Explanation)>,
    /// The type or signature that heads the card, in the language that colors it.
    pub(crate) head: Option<(&'a str, Option<Lang>)>,
    /// The muted text after the head, such as the size of the name's value.
    pub(crate) note: Option<&'a str>,
    /// The first rows of the name's value, and whether they may no longer match the code.
    pub(crate) sample: Option<(&'a crate::table::Sample, bool)>,
    /// The documentation under the head, as Markdown.
    pub(crate) body: Option<&'a str>,
    /// What the caller draws in place of the body while the body is fetched.
    pub(crate) placeholder: Option<&'a dyn Fn(&mut Ui)>,
    /// Whether the head is still loading.
    pub(crate) loading: bool,
    pub(crate) foot: &'a [FootPart],
    /// The language that colors the lines of code that its findings set apart.
    pub(crate) lang: Option<Lang>,
}

impl Card<'_> {
    /// Whether it has nothing to draw.
    pub(crate) fn is_empty(&self) -> bool {
        let body = self.body.is_some_and(|body| !body.trim().is_empty());
        let placeholder = self.placeholder.is_some() || self.sample.is_some();
        self.findings.is_empty() && self.head.is_none() && !body && !self.loading && !placeholder
    }
}

/// A card's measurements from the frame before.
#[derive(Clone, Copy, Default)]
struct CardMetrics {
    frame: u64,
    /// Whether the body was taller than the card allows, so that the rule codes move to the pinned foot.
    overflows: bool,
    foot: f32,
    /// The height of the parts.
    height: f32,
}

/// Draws `card` and gives the place that a click on a link opens.
///
/// It is as wide as its parts, up to [`WIDEST`]. Where the parts are taller than [`TALLEST`], they scroll above a
/// pinned foot, and the rule codes of the findings move from their sections into that foot.
pub(crate) fn show(ui: &mut Ui, id: Id, card: &Card) -> Option<Place> {
    let t = theme(ui);
    let frame = crate::popover::framed(ui.style(), t.radius, 0.0);
    let state = id.with("measured");
    let now = ui.ctx().cumulative_frame_nr();
    let measured = ui.data(|d| d.get_temp::<CardMetrics>(state));
    // A card that was not drawn the frame before starts again from its parts.
    let measured = measured.filter(|m| m.frame + 1 >= now).unwrap_or_default();
    let mut foot: Vec<FootPart> = Vec::new();
    if measured.overflows {
        let codes = card.findings.iter().filter_map(|(_, why)| why.code.as_ref());
        foot.extend(
            codes.map(|code| FootPart { text: code.text.clone(), href: code.href.clone() }),
        );
    }
    foot.extend(card.foot.iter().cloned());
    let mut open = None;
    let inner = frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.set_max_width(WIDEST.min(ui.available_width()));
        let foot_height = if foot.is_empty() { 0.0 } else { measured.foot };
        let tallest = TALLEST - 2.0 - foot_height;
        let style = scrolling(ui);
        let scrolled = ui
            .scope(|ui| {
                ui.spacing_mut().scroll = style;
                ui.visuals_mut().widgets.inactive.fg_stroke.color = t.subtle;
                ui.visuals_mut().widgets.hovered.fg_stroke.color = t.muted;
                ui.visuals_mut().widgets.active.fg_stroke.color = t.muted;
                egui::ScrollArea::vertical().id_salt(id.with("scroll")).max_height(tallest).show(
                    ui,
                    |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        let spans = parts(ui, card, !measured.overflows, &mut open);
                        (spans, ui.min_rect())
                    },
                )
            })
            .inner;
        let viewport = scrolled.inner_rect;
        let (spans, content) = scrolled.inner;
        if scrolled.state.clamped_offset().y > 0.5 {
            pinned(ui, viewport, card);
        }
        let overflows = scrolled.content_size.y > viewport.height() + 0.5;
        // The viewport is as tall as the card allows, even when its parts are shorter, so the foot's rule goes where
        // the foot starts.
        let foot_top = ui.cursor().top();
        let foot_height = match foot.is_empty() {
            true => 0.0,
            false => footing(ui, &foot),
        };
        // The parts are as wide as the card, which is as wide as its widest part or its foot.
        let width = ui.min_rect().x_range();
        let painter = ui.painter().with_clip_rect(viewport.intersect(ui.clip_rect()));
        spanned(
            &painter,
            content.with_min_x(width.min).with_max_x(width.max),
            spans,
            foot.is_empty(),
        );
        if foot_height > 0.0 {
            let y = foot_top + 0.5;
            ui.painter().hline(width, y, Stroke::new(1.0, t.line));
        }
        (overflows, foot_height, scrolled.content_size.y)
    });
    let (overflows, foot, height) = inner.inner;
    let next = CardMetrics { frame: now, overflows, foot, height };
    // A card whose parts change their height or move between the body and the foot is drawn again at once.
    if (next.overflows, next.foot, next.height)
        != (measured.overflows, measured.foot, measured.height)
    {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(state, next));
    open
}

/// Styles a card's scroll bar as a thin handle, shown only while the pointer is over the body.
fn scrolling(ui: &Ui) -> ScrollStyle {
    ScrollStyle {
        floating: true,
        bar_width: 2.0,
        floating_width: 2.0,
        bar_inner_margin: 3.0,
        foreground_color: true,
        dormant_handle_opacity: 0.0,
        active_handle_opacity: 1.0,
        interact_handle_opacity: 1.0,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.0,
        interact_background_opacity: 0.0,
        ..ui.spacing().scroll
    }
}

/// A shape of a card that spans its width.
enum Across {
    /// The sunken ground of a band.
    Band,
    /// A hairline at the top of the span.
    Rule,
    /// A finding's bar at the left.
    Bar(Color32),
}

/// The shapes across a card.
type Spans = Vec<(ShapeIdx, RangeInclusive<f32>, Across)>;

fn slot(ui: &Ui) -> ShapeIdx {
    ui.painter().add(Shape::Noop)
}

/// Adds a hairline above each part but the first one below `top`.
fn ruled(ui: &Ui, spans: &mut Spans, top: f32) {
    let y = ui.cursor().top();
    if y > top {
        spans.push((slot(ui), y..=y, Across::Rule));
    }
}

/// Draws `add` in a sunken band.
fn band(ui: &mut Ui, spans: &mut Spans, add: impl FnOnce(&mut Ui)) {
    let ground = slot(ui);
    let start = ui.cursor().top();
    padded(ui, BAND, add);
    spans.push((ground, start..=ui.min_rect().bottom(), Across::Band));
}

fn padded(ui: &mut Ui, down: f32, add: impl FnOnce(&mut Ui)) {
    Frame::NONE.inner_margin(Margin::symmetric(ACROSS as i8, down as i8)).show(ui, add);
}

/// Draws the parts of `card` above its foot.
///
/// It gives the shapes that span the card's width, for [`spanned`] to draw once the width is known.
fn parts(ui: &mut Ui, card: &Card, codes: bool, open: &mut Option<Place>) -> Spans {
    let t = theme(ui);
    let top = ui.cursor().top();
    let mut spans = Vec::new();
    for (color, why) in &card.findings {
        ruled(ui, &mut spans, top);
        let start = ui.cursor().top();
        section(ui, (*color, card.lang), why, codes, open);
        let color = if why.unused { t.subtle } else { *color };
        spans.push((slot(ui), start..=ui.min_rect().bottom(), Across::Bar(color)));
    }
    let head = card.head.filter(|(head, _)| !head.trim().is_empty());
    if head.is_some() || card.loading {
        ruled(ui, &mut spans, top);
        band(ui, &mut spans, |ui| match head {
            Some((head, lang)) => noted(ui, (head, lang), card.note),
            None => {
                // As tall as a row of the head that the spinner holds the place of.
                let row = ui.fonts_mut(|f| f.row_height(&FontId::monospace(HINT)));
                let size = vec2(ui.available_width(), row);
                let layout = Layout::left_to_right(Align::Center);
                ui.allocate_ui_with_layout(size, layout, crate::spinner::spinner);
            }
        });
    }
    if let Some((sample, faded)) = card.sample {
        ruled(ui, &mut spans, top);
        let id = ui.scope_id().with("sample");
        band(ui, &mut spans, |ui| {
            crate::table::sample_rows(ui, id, sample, (faded, false), None);
        });
    }
    if let Some(body) = card.body.filter(|body| !body.trim().is_empty()) {
        // A thematic break in the body is a hairline across the card, as between its other parts.
        for chunk in broken_apart(body) {
            ruled(ui, &mut spans, top);
            padded(ui, DOWN, |ui| crate::code::document(ui, chunk));
        }
    } else if let Some(placeholder) = card.placeholder {
        ruled(ui, &mut spans, top);
        padded(ui, DOWN, |ui| placeholder(ui));
    }
    spans
}

/// Draws the head of a card with `note` muted after the head.
///
/// The note stays on the line of a head of one line, and goes under a longer head.
fn noted(ui: &mut Ui, (head, lang): (&str, Option<Lang>), note: Option<&str>) {
    let head = broken(ui, head);
    let Some(note) = note.filter(|note| !note.trim().is_empty()) else {
        crate::code::block(ui, &head, lang);
        return;
    };
    let t = theme(ui);
    let note = egui::RichText::new(note).font(FontId::monospace(HINT)).color(t.muted);
    let note = egui::Label::new(note).wrap_mode(egui::TextWrapMode::Extend);
    if head.contains('\n') {
        crate::code::block(ui, &head, lang);
        ui.add(note);
        return;
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = t.gap;
        crate::code::block(ui, &head, lang);
        ui.add(note);
    });
}

/// Draws `spans` across `whole` with `painter`.
///
/// A ground or a bar at the top or the bottom of the card takes the card's rounded corners. The bottom is rounded only
/// where `last` says that no foot follows.
fn spanned(painter: &egui::Painter, whole: Rect, spans: Spans, last: bool) {
    let t = crate::Theme::from_visuals(&painter.ctx().global_style().visuals);
    let corners = |y: &RangeInclusive<f32>, bar: bool| {
        let r = t.radius;
        let up = *y.start() <= whole.top() + 0.5;
        let down = last && *y.end() >= whole.bottom() - 0.5;
        let right = |at: bool| if at && !bar { r } else { 0 };
        CornerRadius {
            nw: if up { r } else { 0 },
            ne: right(up),
            sw: if down { r } else { 0 },
            se: right(down),
        }
    };
    for (slot, y, across) in spans {
        let shape = match across {
            Across::Band => {
                let rect = Rect::from_x_y_ranges(whole.x_range(), y.clone());
                Shape::rect_filled(rect, corners(&y, false), t.sunken)
            }
            Across::Rule => {
                Shape::hline(whole.x_range(), *y.start() + 0.5, Stroke::new(1.0, t.line))
            }
            Across::Bar(color) => {
                let rect = Rect::from_x_y_ranges(whole.left()..=whole.left() + BAR, y.clone());
                Shape::rect_filled(rect, corners(&y, true), color)
            }
        };
        painter.set(slot, shape);
    }
}

/// Draws a finding's section.
///
/// The headline is in the color of the severity only where words follow the headline, and in `text` otherwise. A
/// hint's headline is always in `text`.
/// The words after the headline are muted, and a related place among them is a link to that place.
fn section(
    ui: &mut Ui,
    (color, lang): (Color32, Option<Lang>),
    why: &Explanation,
    codes: bool,
    open: &mut Option<Place>,
) {
    let t = theme(ui);
    padded(ui, DOWN, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        // The first line is the headline, and the lines after it explain it, each at its own indent.
        let mut lines = why.headline.lines().filter(|line| !line.trim().is_empty());
        let headline = lines.next().unwrap_or_default();
        let detail = why.detail.iter().flat_map(|paragraph| paragraph.lines());
        let detail: Vec<_> = lines.chain(detail.filter(|line| !line.trim().is_empty())).collect();
        let follows = !detail.is_empty() || !why.code_lines.is_empty();
        let follows = follows || !why.related.is_empty() || why.help.is_some();
        // A hint's color is fainter than the words under it, so its headline is always in the body's color.
        let hint = crate::code::severity_color(&t, crate::code::Severity::Hint);
        let tone = if follows && color != hint { color } else { t.text };
        ui.add(toned(headline, tone).wrap());
        code_lines(ui, &why.code_lines, lang);
        for line in detail {
            explained(ui, line);
        }
        notes(ui, &why.related, open);
        if let Some(help) = why.help.as_deref().filter(|help| !help.trim().is_empty()) {
            ui.add(toned(help, t.muted).wrap());
        }
        if let Some(code) = why.code.as_ref().filter(|_| codes) {
            ui.add_space(t.gap * 0.5);
            let part = FootPart { text: code.text.clone(), href: code.href.clone() };
            foot_row(ui, std::slice::from_ref(&part));
        }
    });
}

/// Draws each line of code that a finding sets apart.
fn code_lines(ui: &mut Ui, lines: &[CodeLine], lang: Option<Lang>) {
    let t = theme(ui);
    let font = FontId::proportional(HINT);
    let width = |label: &str| {
        ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), t.muted).size().x)
    };
    let set_in = |line: &CodeLine| if line.code.is_empty() { 0.0 } else { width(&line.label) };
    let widths: Vec<f32> = lines.iter().map(set_in).collect();
    let widest = widths.iter().copied().fold(0.0, f32::max);
    for (CodeLine { label, lead, code }, label_width) in lines.iter().zip(widths) {
        if code.is_empty() {
            explained(ui, label);
            continue;
        }
        // One galley for the row, so that the label and the code share a baseline.
        let mut job = egui::text::LayoutJob::default();
        job.append(label, 0.0, egui::TextFormat::simple(font.clone(), t.muted));
        let colored = crate::code::highlighted(ui, &format!("{lead}{code}"), lang);
        let at = job.text.len();
        job.text.push_str(code);
        let drawn = colored.sections.into_iter().filter(|s| s.byte_range.end.0 > lead.len());
        for (k, section) in drawn.enumerate() {
            let [start, end] = [section.byte_range.start, section.byte_range.end]
                .map(|byte| at + byte.0.saturating_sub(lead.len()));
            // The first section starts the code where the widest label ends, so that the code of every line aligns.
            let labeled = k == 0 && widest > 0.0;
            let leading_space = if labeled { widest - label_width + t.gap } else { 0.0 };
            let byte_range = start.into()..end.into();
            job.sections.push(egui::text::LayoutSection { leading_space, byte_range, ..section });
        }
        if widest > 0.0 {
            ui.add(egui::Label::new(job));
            continue;
        }
        // Code without labels wraps at its own indent.
        let inset = Margin { left: t.gap as i8, ..Margin::ZERO };
        Frame::NONE.inner_margin(inset).show(ui, |ui| ui.add(egui::Label::new(job).wrap()));
    }
}

/// Draws the places that a finding relates to.
fn notes(ui: &mut Ui, related: &[Related], open: &mut Option<Place>) {
    let t = theme(ui);
    if related.is_empty() {
        return;
    }
    ui.add_space(t.gap * 0.5);
    for Related { message, replacements, at } in related {
        wrapped(ui, |ui| {
            let words = match (message.is_empty(), at.is_some()) {
                (false, true) => format!("{message} · "),
                _ => message.clone(),
            };
            if !words.is_empty() {
                ui.add(toned(&words, t.muted).wrap());
            }
            if let Some((label, path, place)) = at
                && crate::link::quiet_link(ui, label).clicked()
            {
                *open = Some((path.clone(), *place));
            }
        });
        if !replacements.is_empty() && !quotes_code(message, replacements) {
            // The code sits a gap in under its suggestion.
            let inset = Margin { left: t.gap as i8, ..Margin::ZERO };
            Frame::NONE.inner_margin(inset).show(ui, |ui| {
                ui.add(toned(&replaced(replacements), t.muted).wrap());
            });
        }
    }
}

/// Draws the foot of a card, and gives its height.
fn footing(ui: &mut Ui, parts: &[FootPart]) -> f32 {
    let top = ui.cursor().top();
    padded(ui, (BAND * 0.75).round(), |ui| foot_row(ui, parts));
    ui.min_rect().bottom() - top
}

/// Draws the parts of a foot in a row with a dot between two parts.
fn foot_row(ui: &mut Ui, parts: &[FootPart]) {
    let t = theme(ui);
    wrapped(ui, |ui| {
        for (k, part) in parts.iter().enumerate() {
            if k > 0 {
                ui.add(BacktickLabel::new(" · ", FontId::proportional(SMALL), t.subtle));
            }
            match &part.href {
                Some(href) => {
                    if crate::link::web_link(ui, &part.text).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(href));
                    }
                }
                None => {
                    _ = ui.add(BacktickLabel::new(
                        &part.text,
                        FontId::proportional(SMALL),
                        t.subtle,
                    ))
                }
            }
        }
    });
}

/// Draws the first line of `card` pinned over the top of `viewport`.
///
/// It is the worst finding's headline in its color, with `+N` of the others, or else the head on one line. It is cut at
/// the card's edge, since scrolling back to the top shows the whole.
fn pinned(ui: &Ui, viewport: Rect, card: &Card) {
    let t = theme(ui);
    let painter = ui.painter().with_clip_rect(viewport.intersect(ui.clip_rect()));
    let (job, ground, bar, pad) = match (card.findings.first(), card.head) {
        (Some((color, why)), _) => {
            let headline = why.headline.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
            let mut job = message(headline, FontId::proportional(HINT), *color, &t);
            if card.findings.len() > 1 {
                let more = format!(" +{}", card.findings.len() - 1);
                let format = egui::TextFormat::simple(FontId::proportional(HINT), t.subtle);
                job.append(&more, 0.0, format);
            }
            let bar = if why.unused { t.subtle } else { *color };
            (job, t.surface, Some(bar), DOWN)
        }
        (None, Some((head, lang))) => {
            let line = head.split_whitespace().collect::<Vec<_>>().join(" ");
            (crate::code::highlighted(ui, &line, lang), t.sunken, None, BAND)
        }
        (None, None) => return,
    };
    let mut job: LayoutJob = job;
    job.wrap.max_width = f32::INFINITY;
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let rect =
        Rect::from_min_size(viewport.min, vec2(viewport.width(), galley.size().y + pad * 2.0));
    let rounded = CornerRadius { nw: t.radius, ne: t.radius, ..CornerRadius::ZERO };
    painter.rect_filled(rect, rounded, ground);
    if let Some(color) = bar {
        let left = Rect::from_min_size(rect.min, vec2(BAR, rect.height()));
        painter.rect_filled(left, CornerRadius { nw: t.radius, ..CornerRadius::ZERO }, color);
    }
    painter.galley(pos2(rect.left() + ACROSS, rect.top() + pad), galley, t.text);
}

/// Breaks `head` before each `->` and `=>` that follows a space when it is too wide.
fn broken(ui: &Ui, head: &str) -> String {
    let font = FontId::monospace(HINT);
    let wide = |line: &str| {
        ui.fonts_mut(|f| f.layout_no_wrap(line.into(), font.clone(), Color32::PLACEHOLDER))
    };
    let width = ui.available_width();
    if head.lines().all(|line| wide(line).size().x <= width) {
        return head.to_string();
    }
    let mut out = String::new();
    for (k, line) in head.lines().enumerate() {
        if k > 0 {
            out.push('\n');
        }
        if wide(line).size().x <= width {
            out.push_str(line);
            continue;
        }
        let mut rest = line;
        while let Some(at) = [" -> ", " => ", " → ", " ⇒ "]
            .iter()
            .filter_map(|arrow| rest.match_indices(arrow).map(|(at, _)| at).find(|&at| at > 0))
            .min()
        {
            out.push_str(&rest[..at]);
            out.push_str("\n    ");
            rest = &rest[at + 1..];
        }
        out.push_str(rest);
    }
    out
}

/// Splits the Markdown `body` into its parts at its thematic breaks.
///
/// A break is a line of three or more `-`, `*` or `_` outside a fence. A line of `-` right under words is not a break,
/// because it underlines a heading.
fn broken_apart(body: &str) -> Vec<&str> {
    let mut chunks = Vec::new();
    let (mut start, mut at, mut fence, mut after_words) = (0, 0, None::<&str>, false);
    for line in body.split_inclusive('\n') {
        let bare = line.trim();
        let marker = ["```", "~~~"].into_iter().find(|m| bare.starts_with(m));
        match (fence, marker) {
            (Some(open), Some(marker)) if open == marker => fence = None,
            (None, Some(marker)) => fence = Some(marker),
            _ => {}
        }
        let mark = bare.chars().next().filter(|c| matches!(c, '-' | '*' | '_'));
        let thematic = fence.is_none()
            && marker.is_none()
            && mark.is_some_and(|mark| {
                let marks = bare.chars().filter(|c| *c == mark).count();
                marks >= 3 && bare.chars().all(|c| c == mark || c == ' ')
            })
            && !(after_words && mark == Some('-'))
            && line.len() - line.trim_start().len() < 4;
        if thematic {
            chunks.push(&body[start..at]);
            start = at + line.len();
        }
        after_words = !thematic && !bare.is_empty();
        at += line.len();
    }
    chunks.push(&body[start..]);
    chunks.into_iter().filter(|chunk| !chunk.trim().is_empty()).collect()
}

/// Lays out what `add` adds as the lines of one paragraph.
fn wrapped(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let row = Layout::left_to_right(Align::Max).with_main_wrap(true);
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 0.0), row, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        add(ui);
    });
}

/// Draws a line after a finding's headline.
///
/// A link reads as its site, such as `doc.rust-lang.org`, and a click opens the whole address in the browser.
fn explained(ui: &mut Ui, line: &str) {
    let t = theme(ui);
    let words = line.trim_start();
    let spaces = line.len() - words.len();
    let inset = Margin { left: (spaces as f32 * t.gap * 0.5).round() as i8, ..Margin::ZERO };
    Frame::NONE.inner_margin(inset).show(ui, |ui| {
        wrapped(ui, |ui| {
            for (part, address) in crate::popover::addressed(words) {
                match address {
                    Some(address) => {
                        if crate::link::quiet_link(ui, site(address)).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(address));
                        }
                    }
                    None => _ = ui.add(toned(part, t.muted).wrap()),
                }
            }
        });
    });
}

/// Extracts the host of the web `address` without a leading `www.`.
fn site(address: &str) -> &str {
    let host = address.split("://").nth(1).unwrap_or(address);
    let host = host.split(['/', '?', '#']).next().unwrap_or(host);
    host.strip_prefix("www.").unwrap_or(host)
}

/// Whether the words of a suggestion already quote each part of the code that it puts in, between backticks.
fn quotes_code(message: &str, replacements: &[String]) -> bool {
    replacements.iter().all(|r| !r.is_empty() && message.contains(&format!("`{r}`")))
}

/// The line under a suggestion that shows the code that it puts in.
///
/// The parts of the code are set apart by an ellipsis, and an empty part reads as a removal.
fn replaced(replacements: &[String]) -> String {
    let parts = replacements
        .iter()
        .map(|r| if r.is_empty() { "remove".to_string() } else { format!("`{r}`") });
    format!("→ {}", parts.collect::<Vec<_>>().join(" … "))
}

#[cfg(test)]
mod tests;

//! The colors written in a text.
//!
//! The pointer resting on a swatch opens a picker of its color and opacity, which writes the color back in the form
//! that it was written in. A `color-mix()` has a swatch of its result, whose mixer sets the shares and the space.

mod keywords;
pub(crate) mod mix;

use std::collections::HashMap;
use std::ops::Range;

use egui::ecolor::{Hsva, HsvaGamma};
use egui::epaint::Mesh;
use egui::epaint::text::{LayoutJob, LayoutSection};
use egui::{Color32, Painter, Pos2, Rect, Sense, Stroke, Ui, lerp, pos2, vec2};

use super::Token;
use crate::Theme;
use crate::theme::{self, CODE};

/// The side of a swatch in points.
pub const SIDE: f32 = CODE * 0.75;
/// The room that a swatch takes before the color that it shows.
///
/// That is the side with a point before the swatch and three points after.
pub(super) const ROOM: f32 = SIDE + 4.0;

/// The parts of a language's text that are CSS.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Styles {
    #[default]
    None,
    /// The text is HTML with CSS in its `<style>` elements and `style` attributes.
    Embedded,
    /// The whole text is a style sheet.
    Sheet,
}

/// A color in a text.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Literal {
    pub bytes: Range<usize>,
    pub color: Css,
    pub form: Form,
}

/// A color in CSS's sRGB with an opacity from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Css {
    pub rgb: [u8; 3],
    pub alpha: f32,
}

impl Css {
    pub fn color32(self) -> Color32 {
        let [r, g, b] = self.rgb;
        Color32::from_rgba_unmultiplied(r, g, b, (self.alpha * 255.0).round() as u8)
    }

    /// The color in the hue, saturation and value that a picker moves.
    pub fn hsva(self) -> HsvaGamma {
        let [r, g, b] = self.rgb;
        HsvaGamma::from(Hsva { a: self.alpha, ..Hsva::from_srgb([r, g, b]) })
    }

    pub fn from_hsva(hsva: HsvaGamma) -> Css {
        let [r, g, b, _] = Hsva::from(HsvaGamma { a: 1.0, ..hsva }).to_srgba_unmultiplied();
        Css { rgb: [r, g, b], alpha: hsva.a.clamp(0.0, 1.0) }
    }
}

/// The form that a color was written in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Form {
    /// A hash and 3, 4, 6 or 8 hex digits, in capitals where any of its letters was.
    Hex { digits: usize, upper: bool },
    /// `rgb()` or `rgba()`.
    Rgb { alpha_suffix: bool, commas: bool, percent: bool, alpha: Alpha },
    /// `hsl()` or `hsla()`.
    Hsl { alpha_suffix: bool, commas: bool, alpha: Alpha },
    /// A name such as `black`.
    Keyword,
    /// A `color-mix()`.
    Mix,
}

/// The custom properties of a sheet by name.
pub(super) type Vars = HashMap<String, Option<String>>;

/// The form that a function's opacity was written in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Alpha {
    /// The color was written without an opacity, so one is written as a number only where the color is not opaque.
    Absent,
    /// A number, without the zero before its point where `bare`, such as `.5`.
    Number {
        bare: bool,
    },
    Percent,
}

/// The colors written in `text`.
///
/// A color is one of these:
///
///   - a function such as `rgb()` or `color-mix()` in CSS or HTML outside a comment;
///   - a hex color in a string, which is also how CSS's lexer marks a hex value;
///   - a name such as `black` in a style sheet outside a string, a comment, a property's name or a selector;
///   - a function in a string, in any other language.
///
/// A `color-mix()` is followed by the colors inside it, which have swatches of their own.
pub(super) fn literals(
    text: &str,
    styles: Styles,
    tokens: &[(Range<usize>, Token)],
    vars: &Vars,
) -> Vec<Literal> {
    let within = |bytes: &Range<usize>, kind: Token| {
        tokens.iter().any(|(r, t)| *t == kind && r.start <= bytes.start && bytes.end <= r.end)
    };
    let styled = styles != Styles::None;
    let called = |bytes: &Range<usize>| {
        within(bytes, Token::String) || styled && !within(bytes, Token::Comment)
    };
    let mut found = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let before = text[..at].chars().next_back();
        let joined = before.is_some_and(|c| c.is_alphanumeric() || "_-&.$@#".contains(c));
        let first = text.as_bytes()[at];
        if !joined && first.is_ascii_alphabetic() {
            if let Some(parts) = mix::parts(&text[at..]) {
                let bytes = at..at + parts.end;
                let read = |color: &str| read_color(color, vars, 1);
                if let Some(mixer) = mix::Mixer::read(&text[at..], &parts, &read)
                    && called(&bytes)
                {
                    found.push(Literal { bytes, color: mixer.result(), form: Form::Mix });
                }
                at += "color-mix(".len();
                continue;
            }
            let literal = function(text, at).filter(|l| called(&l.bytes)).or_else(|| {
                let literal = keyword_at(text, at)?;
                let next = text[literal.bytes.end..].trim_start().chars().next();
                let sheet = styles == Styles::Sheet && !next.is_some_and(|c| "({:".contains(c));
                let plain = !within(&literal.bytes, Token::String)
                    && !within(&literal.bytes, Token::Comment);
                (sheet && plain).then_some(literal)
            });
            let word = text[at..].find(|c: char| !word(c)).unwrap_or(text.len() - at);
            at = literal.as_ref().map_or(at + word, |l| l.bytes.end);
            found.extend(literal);
            continue;
        }
        let literal = match first {
            b'#' if !joined => hex(text, at).filter(|l| within(&l.bytes, Token::String)),
            _ => None,
        };
        match literal {
            Some(literal) => {
                at = literal.bytes.end;
                found.push(literal);
            }
            None => at += text[at..].chars().next().map_or(1, char::len_utf8),
        }
    }
    found
}

/// The color named by the word at byte `at` of `text`, such as `black`.
fn keyword_at(text: &str, at: usize) -> Option<Literal> {
    let end = at + text[at..].find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(text.len() - at);
    if text[end..].chars().next().is_some_and(word) {
        return None;
    }
    let color = keywords::color(&text[at..end].to_ascii_lowercase())?;
    Some(Literal { bytes: at..end, color, form: Form::Keyword })
}

/// The color that the whole of `text` writes.
///
/// A `var()` is read through `vars`, or else through its fallback where the property is not defined at all. A chain of
/// them stops after a few.
pub(super) fn read_color(text: &str, vars: &Vars, depth: usize) -> Option<Css> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    if depth > 8 || text.is_empty() {
        return None;
    }
    let whole = |literal: Option<Literal>| literal.filter(|l| l.bytes.end == text.len());
    if text.starts_with('#') {
        return whole(hex(text, 0)).map(|l| l.color);
    }
    if let Some(inner) = lower.strip_prefix("var(").and_then(|_| text[4..].strip_suffix(')')) {
        let (name, fallback) = inner.split_once(',').map_or((inner, None), |(n, f)| (n, Some(f)));
        return match vars.get(name.trim()) {
            Some(value) => read_color(value.as_deref()?, vars, depth + 1),
            None => read_color(fallback?, vars, depth + 1),
        };
    }
    if let Some(parts) = mix::parts(text).filter(|p| p.end == text.len()) {
        let read = |color: &str| read_color(color, vars, depth + 1);
        return mix::Mixer::read(text, &parts, &read).map(|m| m.result());
    }
    if let Some(literal) = whole(function(text, 0)) {
        return Some(literal.color);
    }
    keywords::color(&lower)
}

/// The custom properties that `text` defines, such as `--ink: #1d2433;`.
pub(super) fn definitions(text: &str) -> Vars {
    let mut vars = Vars::new();
    let mut at = 0;
    while let Some(k) = text[at..].find("--") {
        let start = at + k;
        let end = start + text[start..].find(|c: char| !word(c)).unwrap_or(text.len() - start);
        at = end.max(start + 2);
        if end - start <= 2 || text[..start].chars().next_back().is_some_and(word) {
            continue;
        }
        let Some(value) = text[end..].trim_start().strip_prefix(':') else { continue };
        let stop = value.find([';', '}', '\n']).unwrap_or(value.len()).min(200);
        let value = value.get(..stop).unwrap_or_default().trim().to_string();
        let name = text[start..end].to_string();
        vars.entry(name).and_modify(|value| *value = None).or_insert(Some(value));
    }
    vars
}

/// Whether `c` continues a word.
fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// The hex color whose hash is at byte `at` of `text`.
fn hex(text: &str, at: usize) -> Option<Literal> {
    let digits = text[at + 1..].bytes().take_while(u8::is_ascii_hexdigit).count();
    let end = at + 1 + digits;
    if ![3, 4, 6, 8].contains(&digits) || text[end..].chars().next().is_some_and(word) {
        return None;
    }
    let hex = &text[at + 1..end];
    let short = digits <= 4;
    let channel = |k: usize| match short {
        true => u8::from_str_radix(&hex[k..=k], 16).map(|v| v * 17),
        false => u8::from_str_radix(&hex[k * 2..k * 2 + 2], 16),
    };
    let [r, g, b] = [channel(0).ok()?, channel(1).ok()?, channel(2).ok()?];
    let alpha = if digits % 4 == 0 { channel(3).ok()? } else { 255 };
    let upper = hex.bytes().any(|b| b.is_ascii_uppercase());
    let color = Css { rgb: [r, g, b], alpha: f32::from(alpha) / 255.0 };
    Some(Literal { bytes: at..end, color, form: Form::Hex { digits, upper } })
}

/// The `rgb()`, `rgba()`, `hsl()` or `hsla()` color whose name starts at byte `at` of `text`.
fn function(text: &str, at: usize) -> Option<Literal> {
    let rest = &text[at..];
    // The name is at most four letters, and a color's arguments are never longer than a line of them.
    let open = rest.bytes().take(5).position(|b| b == b'(')?;
    let name = rest[..open].to_ascii_lowercase();
    let close = rest.bytes().take(120).skip(open).position(|b| b == b')').map(|k| open + k)?;
    let inner = &rest[open + 1..close];
    if inner.contains(['(', '\n']) {
        return None;
    }
    let commas = inner.contains(',');
    let (parts, alpha): (Vec<&str>, Option<&str>) = match commas {
        true => {
            let mut parts: Vec<&str> = inner.split(',').map(str::trim).collect();
            let alpha = (parts.len() == 4).then(|| parts.remove(3));
            (parts, alpha)
        }
        false => match inner.split_once('/') {
            Some((channels, alpha)) => (channels.split_whitespace().collect(), Some(alpha.trim())),
            None => (inner.split_whitespace().collect(), None),
        },
    };
    if parts.len() != 3 {
        return None;
    }
    let (alpha, written) = match alpha {
        None => (1.0, Alpha::Absent),
        Some(alpha) => match alpha.strip_suffix('%') {
            Some(percent) => (number(percent)? / 100.0, Alpha::Percent),
            None => (number(alpha)?, Alpha::Number { bare: alpha.starts_with('.') }),
        },
    };
    let alpha = alpha.clamp(0.0, 1.0);
    let (rgb, form) = match name.as_str() {
        "rgb" | "rgba" => {
            let percent = parts[0].ends_with('%');
            let channel = |part: &str| match part.strip_suffix('%') {
                Some(percent) => number(percent).map(|v| v * 2.55),
                None => number(part),
            };
            let [r, g, b] = [channel(parts[0])?, channel(parts[1])?, channel(parts[2])?];
            let alpha_suffix = name == "rgba";
            (rgb_bytes([r, g, b]), Form::Rgb { alpha_suffix, commas, percent, alpha: written })
        }
        "hsl" | "hsla" => {
            let hue = degrees(parts[0])?;
            let fraction = |part: &str| number(part.strip_suffix('%').unwrap_or(part));
            let (s, l) = (fraction(parts[1])? / 100.0, fraction(parts[2])? / 100.0);
            let alpha_suffix = name == "hsla";
            let rgb = mix::from_hsl([hue, s, l]).map(|v| v * 255.0);
            (rgb_bytes(rgb), Form::Hsl { alpha_suffix, commas, alpha: written })
        }
        _ => return None,
    };
    let end = at + close + 1;
    Some(Literal { bytes: at..end, color: Css { rgb, alpha }, form })
}

/// The finite number that `text` writes, such as `0.098` or `.5`.
fn number(text: &str) -> Option<f32> {
    let starts = text.starts_with(|c: char| c.is_ascii_digit() || c == '.' || c == '-');
    text.parse::<f32>().ok().filter(|v| starts && v.is_finite())
}

/// Reads the degrees of a hue such as `210`, `210deg`, `0.5turn`, `3.1rad` or `200grad`.
fn degrees(text: &str) -> Option<f32> {
    let units =
        [("deg", 1.0), ("grad", 0.9), ("rad", 180.0 / std::f32::consts::PI), ("turn", 360.0)];
    let (value, scale) = (units.iter())
        .find_map(|(unit, scale)| text.strip_suffix(unit).map(|value| (value, *scale)))
        .unwrap_or((text, 1.0));
    number(value).map(|v| (v * scale).rem_euclid(360.0))
}

fn rgb_bytes(rgb: [f32; 3]) -> [u8; 3] {
    rgb.map(|v| v.round().clamp(0.0, 255.0) as u8)
}

/// `value` rounded to `places` decimal places, without the zeros that end its fraction.
fn decimal(value: f32, places: usize) -> String {
    let written = format!("{value:.places$}");
    match written.contains('.') {
        true => written.trim_end_matches('0').trim_end_matches('.').to_string(),
        false => written,
    }
}

fn percent(share: f32) -> String {
    format!("{}%", decimal(share * 100.0, 0))
}

/// `color` written in `form`.
///
/// It keeps the form's digits, case, separators and opacity style. An opaque color written without an
/// opacity stays without one, and a translucent color gains one.
pub(super) fn written(form: Form, color: Css) -> String {
    let opaque = (color.alpha * 255.0).round() >= 255.0;
    let alpha_byte = (color.alpha * 255.0).round() as u8;
    let alpha = |written: Alpha| match written {
        Alpha::Percent => format!("{}%", decimal(color.alpha * 100.0, 1)),
        Alpha::Number { bare: true } if color.alpha > 0.0 && color.alpha < 1.0 => {
            decimal(color.alpha, 3).trim_start_matches('0').to_string()
        }
        _ => decimal(color.alpha, 3),
    };
    let function =
        |name: &str, alpha_suffix: bool, commas: bool, channels: [String; 3], a: Alpha| {
            let with_alpha = !opaque || a != Alpha::Absent || commas && alpha_suffix;
            let [x, y, z] = channels;
            match (commas, with_alpha) {
                (true, true) => format!("{name}a({x}, {y}, {z}, {})", alpha(a)),
                (true, false) => format!("{name}({x}, {y}, {z})"),
                (false, true) => {
                    let name = if alpha_suffix { format!("{name}a") } else { name.to_string() };
                    format!("{name}({x} {y} {z} / {})", alpha(a))
                }
                (false, false) => {
                    let name = if alpha_suffix { format!("{name}a") } else { name.to_string() };
                    format!("{name}({x} {y} {z})")
                }
            }
        };
    match form {
        Form::Hex { digits, upper } => {
            let [r, g, b] = color.rgb;
            let mut bytes = vec![r, g, b];
            if digits % 4 == 0 || !opaque {
                bytes.push(alpha_byte);
            }
            let short = digits <= 4 && bytes.iter().all(|b| b % 17 == 0);
            let hex: String = match short {
                true => bytes.iter().map(|b| format!("{:x}", b / 17)).collect(),
                false => bytes.iter().map(|b| format!("{b:02x}")).collect(),
            };
            format!("#{}", if upper { hex.to_uppercase() } else { hex })
        }
        Form::Rgb { alpha_suffix, commas, percent, alpha: a } => {
            let channels = color.rgb.map(|v| match percent {
                true => format!("{}%", decimal(f32::from(v) / 2.55, 0)),
                false => v.to_string(),
            });
            function("rgb", alpha_suffix, commas, channels, a)
        }
        Form::Keyword | Form::Mix => {
            written(Form::Hex { digits: if opaque { 6 } else { 8 }, upper: false }, color)
        }
        Form::Hsl { alpha_suffix, commas, alpha: a } => {
            let [h, s, l] = mix::hsl(color.rgb.map(|v| f32::from(v) / 255.0));
            let channels = [decimal(h, 0), percent(s), percent(l)];
            function("hsl", alpha_suffix, commas, channels, a)
        }
    }
}

/// Splits the section of `job` that byte `at` is in, so that a section starts there `space` after the text before it.
pub(super) fn lead(job: &mut LayoutJob, at: usize, space: f32) {
    let mut sections: Vec<LayoutSection> = Vec::with_capacity(job.sections.len() + 1);
    for section in job.sections.drain(..) {
        let (start, end) = (section.byte_range.start.0, section.byte_range.end.0);
        if start < at && at < end {
            let mut after = section.clone();
            let mut before = section;
            before.byte_range.end = egui::text::ByteIndex(at);
            after.byte_range.start = egui::text::ByteIndex(at);
            after.leading_space = space;
            sections.extend([before, after]);
        } else if start == at {
            sections
                .push(LayoutSection { leading_space: section.leading_space + space, ..section });
        } else {
            sections.push(section);
        }
    }
    job.sections = sections;
}

/// Places the swatch of a color whose first char is drawn from `x`.
pub(super) fn swatch_rect(x: f32, middle: f32) -> Rect {
    Rect::from_min_size(pos2(x - ROOM + 1.0, middle - SIDE * 0.5), vec2(SIDE, SIDE))
}

/// Paints a swatch of `color` in `rect`.
///
/// It is ruled in a tone of the text, which is light on a dark ground and dark on a light one. Under the pointer
/// the rule is the text's own color and wider.
pub fn swatch(painter: &Painter, t: &Theme, rect: Rect, color: Color32, hovered: bool) {
    if !color.is_opaque() {
        checkers(painter, t, rect);
    }
    painter.rect_filled(rect, 0.0, color);
    let rule = match hovered {
        true => Stroke::new(1.5, t.text),
        false => Stroke::new(1.0, t.syntax.ground.lerp_to_gamma(t.text, 0.55)),
    };
    painter.rect_stroke(rect, 0.0, rule, egui::StrokeKind::Outside);
}

/// Paints a checker of the code's ground and of a tone toward its text across `rect`.
fn checkers(painter: &Painter, t: &Theme, rect: Rect) {
    let colors = [t.syntax.ground, t.syntax.ground.lerp_to_gamma(t.text, 0.35)];
    crate::image::checkerboard(painter, rect, colors, rect.height() * 0.5);
}

/// Shows a picker of `color` as wide as `ui`, and answers whether `color` changed.
///
/// It is a square of the color's saturation and value, a strip of hue and a strip of opacity.
pub(crate) fn picker(ui: &mut Ui, color: &mut HsvaGamma) -> bool {
    let t = theme::theme(ui);
    let (before, width) = (*color, ui.available_width());
    let opaque = HsvaGamma { a: 1.0, ..*color };
    ui.spacing_mut().item_spacing.y = t.gap;
    let square = control(ui, vec2(width, (width * 0.6).round()), |x, y| {
        (color.s, color.v) = (x, 1.0 - y);
    });
    let hue = control(ui, vec2(width, t.row * 0.6), |x, _| color.h = x);
    let opacity = control(ui, vec2(width, t.row * 0.6), |x, _| color.a = x);
    let painter = ui.painter();
    gradient(painter, square, |x, y| HsvaGamma { s: x, v: 1.0 - y, ..opaque }.into());
    gradient(painter, hue, |x, _| HsvaGamma { h: x, s: 1.0, v: 1.0, a: 1.0 }.into());
    checkers(painter, &t, opacity);
    gradient(painter, opacity, |x, _| HsvaGamma { a: x, ..opaque }.into());
    for rect in [square, hue, opacity] {
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, t.line), egui::StrokeKind::Outside);
    }
    let at = |rect: Rect, x: f32, y: f32| pos2(lerp(rect.x_range(), x), lerp(rect.y_range(), y));
    let current = HsvaGamma { s: color.s, v: color.v, ..opaque };
    marker(painter, at(square, color.s, 1.0 - color.v), current.into());
    marker(painter, at(hue, color.h, 0.5), HsvaGamma { s: 1.0, v: 1.0, ..opaque }.into());
    marker(painter, at(opacity, color.a, 0.5), Color32::from(*color));
    *color != before
}

/// Returns whether to write the color of a picker now.
pub(crate) fn settles(ui: &Ui, pending: &mut bool, changed: Option<bool>) -> bool {
    *pending |= changed == Some(true);
    let dragging = ui.input(|i| i.pointer.primary_down());
    *pending && (!dragging || changed.is_none()) && std::mem::take(pending)
}

/// The picker of a [`picked_swatch`] while it is open.
#[derive(Clone)]
struct PickerState {
    hsva: HsvaGamma,
    pinned: bool,
    /// Whether the color was picked during a drag that has not ended.
    pending: bool,
}

/// Draws a swatch of `color` in `rect` that opens a picker with a click, and returns the color once one is picked.
pub fn picked_swatch(ui: &mut Ui, rect: Rect, color: Color32) -> Option<Color32> {
    let id = ui.next_auto_id().with("swatch");
    let popup = id.with("picker");
    let pressed = ui.interact(rect, id, Sense::click()).on_hover_cursor(theme::key_cursor());
    let mut open = ui.data(|d| d.get_temp::<PickerState>(id));
    let preview = open.as_ref().map(|open| Css::from_hsva(open.hsva).color32());
    let t = theme::theme(ui);
    swatch(ui.painter(), &t, rect, preview.unwrap_or(color), pressed.hovered() || open.is_some());
    if pressed.clicked() && open.is_none() {
        let [r, g, b, a] = color.to_srgba_unmultiplied();
        let hsva = Css { rgb: [r, g, b], alpha: f32::from(a) / 255.0 }.hsva();
        open = Some(PickerState { hsva, pinned: true, pending: false });
        egui::Popup::open_id(ui.ctx(), popup);
    }
    let mut state = open?;
    let changed =
        crate::popover::picker(ui.ctx(), popup, ui.layer_id(), rect, &mut state.pinned, |ui| {
            picker(ui, &mut state.hsva)
        });
    let picked = settles(ui, &mut state.pending, changed);
    let picked = picked.then(|| Css::from_hsva(state.hsva).color32()).filter(|new| *new != color);
    crate::window_memory::put(ui.ctx(), id, changed.map(|_| state));
    picked
}

/// Allocates a rect of `size` in `ui` and calls `moved` with where the pointer presses or drags it.
fn control(ui: &mut Ui, size: egui::Vec2, mut moved: impl FnMut(f32, f32)) -> Rect {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    if let Some(pointer) = response.interact_pointer_pos() {
        let x = ((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let y = ((pointer.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        moved(x, y);
    }
    rect
}

/// Paints `rect` in the colors that `color_at` gives each point of it.
fn gradient(painter: &Painter, rect: Rect, color_at: impl Fn(f32, f32) -> Color32) {
    const STEPS: u32 = 32;
    let mut mesh = Mesh::default();
    for row in 0..=STEPS {
        for column in 0..=STEPS {
            let (x, y) = (column as f32 / STEPS as f32, row as f32 / STEPS as f32);
            let place = pos2(lerp(rect.x_range(), x), lerp(rect.y_range(), y));
            mesh.colored_vertex(place, color_at(x, y));
            if row < STEPS && column < STEPS {
                let k = row * (STEPS + 1) + column;
                mesh.add_triangle(k, k + 1, k + STEPS + 1);
                mesh.add_triangle(k + 1, k + STEPS + 2, k + STEPS + 1);
            }
        }
    }
    painter.add(mesh);
}

/// Paints the ring that marks the place of a picker's color at `at`.
fn marker(painter: &Painter, at: Pos2, color: Color32) {
    painter.circle(at, 6.0, color, Stroke::new(2.0, Color32::WHITE));
    painter.circle_stroke(at, 7.0, Stroke::new(1.0, Color32::from_black_alpha(160)));
}

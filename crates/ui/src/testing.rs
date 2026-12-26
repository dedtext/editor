//! Helpers that draw one frame headlessly and read it back, for tests of these atoms and of apps built on them.
#![allow(
    clippy::panic,
    reason = "a helper fails its test by panicking with the text that was not painted"
)]

use egui::epaint::{ClippedShape, Shape};
use egui::{Color32, Context, Event, Pos2, RawInput, Rect, Ui, Vec2};

use crate::install;

/// Returns a fresh context with the dark and light themes installed.
pub fn context() -> Context {
    let ctx = Context::default();
    // A Mac's, so that a shortcut is the same chord on every host.
    ctx.set_os(egui::os::OperatingSystem::Mac);
    install(&ctx);
    ctx
}

/// Returns one frame's input at `size`, carrying `events`.
pub fn input_at(size: Vec2, events: Vec<Event>) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        events,
        ..Default::default()
    }
}

/// Returns one frame's input for the window that draws in `viewport`.
pub fn input_in(viewport: egui::ViewportId, size: Vec2, events: Vec<Event>) -> RawInput {
    let mut input = RawInput { viewport_id: viewport, ..input_at(size, events) };
    input.viewports.insert(viewport, egui::ViewportInfo::default());
    input
}

type Viewports = std::collections::BTreeMap<egui::ViewportId, egui::ViewportOutput>;

fn run(
    ctx: &Context,
    input: RawInput,
    add: impl FnMut(&mut Ui),
) -> (Vec<ClippedShape>, egui::PlatformOutput, Viewports) {
    let mut output = ctx.run_ui(input, add);
    let mut flat = Vec::new();
    for clipped in std::mem::take(&mut output.shapes) {
        flatten(clipped, &mut flat);
    }
    let platform = std::mem::take(&mut output.platform_output);
    let viewports = std::mem::take(&mut output.viewport_output);
    output.drop_without_applying_deltas();
    (flat, platform, viewports)
}

/// Draws one frame of `input` on `ctx` and returns every painted shape in paint order.
pub fn draw(ctx: &Context, input: RawInput, add: impl FnMut(&mut Ui)) -> Vec<ClippedShape> {
    run(ctx, input, add).0
}

fn flatten(clipped: ClippedShape, out: &mut Vec<ClippedShape>) {
    let ClippedShape { clip_rect, shape, transform_after_tessellation } = clipped;
    match shape {
        Shape::Vec(shapes) => shapes.into_iter().for_each(|shape| {
            flatten(ClippedShape { clip_rect, shape, transform_after_tessellation }, out);
        }),
        shape => out.push(ClippedShape { clip_rect, shape, transform_after_tessellation }),
    }
}

/// Draws one pass of `input` on `ctx`, and returns the paint and the output for each viewport.
pub fn pass(ctx: &Context, input: RawInput, add: impl FnMut(&mut Ui)) -> (Screenshot, Viewports) {
    let (shapes, _, viewports) = run(ctx, input, add);
    (Screenshot::new(shapes), viewports)
}

/// Draws one frame at `size` on a fresh [`context`] with id-clash warnings on, returning the context and its shapes.
pub fn frame(size: Vec2, add: impl FnMut(&mut Ui)) -> (Context, Vec<ClippedShape>) {
    let ctx = context();
    ctx.options_mut(|options| options.warn_on_id_clash = true);
    let shapes = draw(&ctx, input_at(size, Vec::new()), add);
    (ctx, shapes)
}

/// One painted text, with its string, color, galley position, filled rect and clip rect.
#[derive(Debug, Clone)]
pub struct Text {
    pub text: String,
    pub color: Color32,
    pub pos: Pos2,
    pub rect: Rect,
    pub clip: Rect,
}

/// Returns every text painted among `shapes` in paint order.
pub fn texts(shapes: &[ClippedShape]) -> Vec<Text> {
    let found = shapes.iter().filter_map(|clipped| {
        let Shape::Text(text) = &clipped.shape else { return None };
        let section = text.galley.job.sections.first().map(|s| s.format.color);
        let color = section.filter(|c| *c != Color32::PLACEHOLDER);
        Some(Text {
            text: text.galley.text().to_owned(),
            color: color.unwrap_or(text.fallback_color),
            pos: text.pos,
            rect: text.galley.rect.translate(text.pos.to_vec2()),
            clip: clipped.clip_rect,
        })
    });
    found.collect()
}

/// Returns egui's id-clash warnings among `shapes`.
pub fn clashes(shapes: &[ClippedShape]) -> Vec<String> {
    shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Text(text) if text.galley.text().starts_with('🔥') => {
                Some(text.galley.text().to_owned())
            }
            _ => None,
        })
        .collect()
}

/// Returns whether `color` is the danger color of the dark or the light theme.
pub fn is_danger(color: Color32) -> bool {
    [crate::Theme::dark().danger, crate::Theme::light().danger].contains(&color)
}

/// Returns whether `color` is the muted color of the dark or the light theme.
pub fn is_muted(color: Color32) -> bool {
    [crate::Theme::dark().muted, crate::Theme::light().muted].contains(&color)
}

/// Returns whether `color` is the subtle color of the dark or the light theme.
pub fn is_subtle(color: Color32) -> bool {
    [crate::Theme::dark().subtle, crate::Theme::light().subtle].contains(&color)
}

/// Returns whether `color` is the accent color of the dark or the light theme.
pub fn is_accent(color: Color32) -> bool {
    [crate::Theme::dark().accent, crate::Theme::light().accent].contains(&color)
}

/// Returns whether `color` is the warning color of the dark or the light theme.
pub fn is_warn(color: Color32) -> bool {
    [crate::Theme::dark().warn, crate::Theme::light().warn].contains(&color)
}

/// Returns the primary button `pressed` or released at `pos`.
pub fn button(pos: Pos2, pressed: bool) -> Event {
    let (button, modifiers) = (egui::PointerButton::Primary, egui::Modifiers::NONE);
    Event::PointerButton { pos, button, pressed, modifiers }
}

/// Returns a click of the primary button at `pos`.
pub fn click(pos: Pos2) -> Vec<Event> {
    vec![Event::PointerMoved(pos), button(pos, true), button(pos, false)]
}

/// Returns a click at `pos` over three frames.
pub fn click_frames(pos: Pos2) -> [Vec<Event>; 3] {
    [vec![Event::PointerMoved(pos)], vec![button(pos, true)], vec![button(pos, false)]]
}

/// Returns a drag from `from` to `to` over six frames without the release.
pub fn drag_frames(from: Pos2, to: Pos2) -> Vec<Vec<Event>> {
    let moves = (1..=4).map(|n| vec![Event::PointerMoved(from.lerp(to, n as f32 / 4.0))]);
    [vec![Event::PointerMoved(from)], vec![button(from, true)]].into_iter().chain(moves).collect()
}

/// Returns `key` pressed with `modifiers` down.
pub fn key(key: egui::Key, modifiers: egui::Modifiers) -> Event {
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
}

/// Returns a right click at `pos`.
pub fn right_click(pos: Pos2) -> Vec<Event> {
    let (button, modifiers) = (egui::PointerButton::Secondary, egui::Modifiers::NONE);
    let press = |pressed| Event::PointerButton { pos, button, pressed, modifiers };
    vec![Event::PointerMoved(pos), press(true), press(false)]
}

/// Returns a turn of the wheel by `dy` points, up where it is positive.
pub fn wheel(dy: f32) -> Event {
    wheel_by(Vec2::new(0.0, dy))
}

/// Returns a turn of the wheel by `delta` points.
pub fn wheel_by(delta: Vec2) -> Event {
    let (source, unit) = (egui::MouseWheelSource::Unknown, egui::MouseWheelUnit::Point);
    let (phase, modifiers) = (egui::TouchPhase::Move, egui::Modifiers::NONE);
    Event::MouseWheel { source, unit, delta, phase, modifiers }
}

/// Returns `key` pressed with no modifier down.
pub fn press(key: egui::Key) -> Event {
    self::key(key, egui::Modifiers::NONE)
}

/// Draws `text` by `draw` and applies what it typed to `text`.
pub fn typing(
    text: &mut String,
    draw: impl FnOnce(&ropey::Rope) -> crate::code::CodeResponse,
) -> crate::code::CodeResponse {
    let coded = draw(&ropey::Rope::from_str(text));
    if let Some(whole) = &coded.replaced {
        *text = whole.to_string();
    }
    coded.edits.iter().for_each(|(range, put)| text.replace_range(range.clone(), put));
    coded
}

/// Runs the `requests` of a find on this thread and keeps the results for its next frame.
pub fn run_find(requests: &crate::code::FindRequests, results: &mut crate::code::FindResults) {
    use std::sync::Arc;
    let search = results.search.take();
    results.search = requests.search.as_ref().map(|request| match search {
        Some((last, found)) if Arc::ptr_eq(&last, request) => (last, found),
        _ => (request.clone(), request.run(|| false)),
    });
    results.replace_all =
        (requests.replace_all.as_ref()).map(|request| (request.clone(), request.run(|| false)));
}

/// A window of `size` drawn frame after frame on one context, so that egui keeps its memory between frames as an app does.
pub struct Screen {
    pub ctx: Context,
    pub size: Vec2,
}

impl Screen {
    /// Returns a window of `size` on a fresh [`context`].
    pub fn new(size: Vec2) -> Screen {
        Screen { ctx: context(), size }
    }

    /// Draws one frame carrying `events` and returns what it painted.
    pub fn draw(&self, events: Vec<Event>, add: impl FnMut(&mut Ui)) -> Screenshot {
        Screenshot::new(draw(&self.ctx, input_at(self.size, events), add))
    }

    /// Draws one frame at `time` seconds carrying `events` and returns what it painted.
    pub fn draw_at(&self, time: f64, events: Vec<Event>, add: impl FnMut(&mut Ui)) -> Screenshot {
        let input = RawInput { time: Some(time), ..input_at(self.size, events) };
        Screenshot::new(draw(&self.ctx, input, add))
    }

    /// Clicks at `pos` over the frames of [`click_frames`].
    pub fn click(&self, pos: Pos2, mut add: impl FnMut(&mut Ui)) {
        for events in click_frames(pos) {
            self.draw(events, &mut add);
        }
    }

    /// Draws one frame of `input` and returns the shot and the requests to the platform.
    pub fn run(
        &self,
        input: RawInput,
        add: impl FnMut(&mut Ui),
    ) -> (Screenshot, egui::PlatformOutput) {
        let (shapes, platform, _) = run(&self.ctx, input, add);
        (Screenshot::new(shapes), platform)
    }

    /// Draws one frame carrying `events` and returns the output that egui sends to the platform.
    pub fn output(&self, events: Vec<Event>, add: impl FnMut(&mut Ui)) -> egui::PlatformOutput {
        run(&self.ctx, input_at(self.size, events), add).1
    }
}

/// The shapes and the texts that one frame painted.
pub struct Screenshot {
    pub shapes: Vec<ClippedShape>,
    pub texts: Vec<Text>,
}

impl Screenshot {
    /// Returns what `shapes` paint.
    pub fn new(shapes: Vec<ClippedShape>) -> Screenshot {
        Screenshot { texts: texts(&shapes), shapes }
    }

    /// Returns whether `text` was painted.
    pub fn has(&self, text: &str) -> bool {
        self.texts.iter().any(|p| p.text == text)
    }

    /// Returns how many times `text` was painted.
    pub fn count(&self, text: &str) -> usize {
        self.texts.iter().filter(|p| p.text == text).count()
    }

    /// Returns whether a painted text starts with `start`.
    pub fn starts(&self, start: &str) -> bool {
        self.texts.iter().any(|p| p.text.starts_with(start))
    }

    /// Returns the first text reading `text`.
    ///
    /// # Panics
    ///
    /// Panics naming `text` and every painted text when `text` was not painted.
    pub fn find(&self, text: &str) -> &Text {
        let found = self.texts.iter().find(|p| p.text == text);
        found.unwrap_or_else(|| panic!("{text:?} was not painted: {self:?}"))
    }

    /// Returns where `text` comes in paint order, panicking as [`Screenshot::find`] does.
    pub fn position(&self, text: &str) -> usize {
        let found = self.texts.iter().position(|p| p.text == text);
        found.unwrap_or_else(|| panic!("{text:?} was not painted: {self:?}"))
    }

    /// Returns a point just inside the start of the first text reading `text`, panicking as [`Screenshot::find`] does.
    pub fn at(&self, text: &str) -> Pos2 {
        self.find(text).pos + egui::vec2(2.0, 4.0)
    }

    /// Returns a click on the first text reading `text`, panicking as [`Screenshot::find`] does.
    pub fn click(&self, text: &str) -> Vec<Event> {
        click(self.at(text))
    }

    /// Returns a click on the last text reading `text`, drawn over the others, panicking as [`Screenshot::find`] does.
    pub fn click_top(&self, text: &str) -> Vec<Event> {
        let found = self.texts.iter().rev().find(|p| p.text == text);
        let found = found.unwrap_or_else(|| panic!("{text:?} was not painted: {self:?}"));
        click(found.pos + egui::vec2(2.0, 4.0))
    }

    /// Returns every painted text in paint order.
    pub fn texts(&self) -> Vec<&str> {
        self.texts.iter().map(|p| p.text.as_str()).collect()
    }
}

impl std::fmt::Debug for Screenshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.texts.iter().map(|p| &p.text)).finish()
    }
}

impl Screen {
    /// Returns every widget laid out in the last frame drawn, layer by layer.
    pub fn widgets(&self) -> Vec<egui::WidgetRect> {
        self.ctx.viewport(|viewport| {
            let layers = viewport.prev_pass.widgets.layers();
            layers.flat_map(|(_, widgets)| widgets.iter().copied()).collect()
        })
    }

    /// Returns every widget laid out in the last frame drawn that senses a click.
    pub fn clickable(&self) -> Vec<egui::WidgetRect> {
        self.widgets().into_iter().filter(|widget| widget.sense.senses_click()).collect()
    }
}

impl Screenshot {
    /// Returns every painted rect shape in paint order.
    pub fn rects(&self) -> impl Iterator<Item = &egui::epaint::RectShape> {
        self.shapes.iter().filter_map(|clipped| match &clipped.shape {
            Shape::Rect(rect) => Some(rect),
            _ => None,
        })
    }

    /// Returns every painted circle in paint order.
    pub fn circles(&self) -> impl Iterator<Item = &egui::epaint::CircleShape> {
        self.shapes.iter().filter_map(|clipped| match &clipped.shape {
            Shape::Circle(circle) => Some(circle),
            _ => None,
        })
    }

    /// Returns every painted mesh in paint order.
    pub fn meshes(&self) -> impl Iterator<Item = &egui::Mesh> {
        self.shapes.iter().filter_map(|clipped| match &clipped.shape {
            Shape::Mesh(mesh) => Some(mesh.as_ref()),
            _ => None,
        })
    }

    /// Returns the first text shape reading `text`, panicking as [`Screenshot::find`] does.
    pub fn text_shape(&self, text: &str) -> &egui::epaint::TextShape {
        self.text_where(|candidate| candidate == text, text)
    }

    /// Returns the first text shape that starts with `start`, panicking as [`Screenshot::find`] does.
    pub fn text_starting(&self, start: &str) -> &egui::epaint::TextShape {
        self.text_where(|candidate| candidate.starts_with(start), start)
    }

    fn text_where(&self, matches: impl Fn(&str) -> bool, text: &str) -> &egui::epaint::TextShape {
        let found = self.shapes.iter().find_map(|clipped| match &clipped.shape {
            Shape::Text(shape) if matches(shape.galley.text()) => Some(shape),
            _ => None,
        });
        found.unwrap_or_else(|| panic!("{text:?} was not painted: {self:?}"))
    }

    /// Returns every painted path in paint order, such as a squiggle under a finding.
    pub fn paths(&self) -> impl Iterator<Item = &egui::epaint::PathShape> {
        self.shapes.iter().filter_map(|clipped| match &clipped.shape {
            Shape::Path(path) => Some(path),
            _ => None,
        })
    }

    /// Returns the ends and the stroke of every painted line segment in paint order.
    pub fn segments(&self) -> impl Iterator<Item = (&[Pos2; 2], &egui::Stroke)> {
        self.shapes.iter().filter_map(|clipped| match &clipped.shape {
            Shape::LineSegment { points, stroke } => Some((points, stroke)),
            _ => None,
        })
    }
}

/// Returns each section of `job` with its text and format, in order.
pub fn sections(job: &egui::text::LayoutJob) -> impl Iterator<Item = (&str, &egui::TextFormat)> {
    let text = |s: &egui::text::LayoutSection| &job.text[s.byte_range.start.0..s.byte_range.end.0];
    job.sections.iter().map(move |s| (text(s), &s.format))
}

/// Finds the format that `job` sets `byte` in, panicking when no section contains `byte`.
pub fn format_at(job: &egui::text::LayoutJob, byte: usize) -> &egui::TextFormat {
    let index = egui::text::ByteIndex(byte);
    let section = job.sections.iter().find(|s| s.byte_range.contains(&index));
    &section.unwrap_or_else(|| panic!("no section contains byte {byte}: {job:?}")).format
}

/// Why a step of a journey or a spec does not read, said as the player reports it.
#[derive(Debug)]
pub struct Unreadable(pub String);

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unreadable {}

impl From<Unreadable> for String {
    fn from(unreadable: Unreadable) -> String {
        unreadable.0
    }
}

/// The mark before a step's quotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Naming {
    /// No mark: the text whole, trimmed.
    Whole,
    /// `~` presses the middle of the whole text that contains it.
    Within,
    /// `>` presses the middle of the part itself.
    On,
}

/// The text that a step names, and how the step names the text.
#[derive(Debug, Clone)]
pub struct Target {
    pub text: String,
    pub naming: Naming,
}

impl Target {
    /// Whether a text painted as `painted` is the one named.
    pub fn matches(&self, candidate: &str) -> bool {
        match self.naming {
            Naming::Whole => candidate.trim() == self.text,
            Naming::Within | Naming::On => candidate.contains(&self.text),
        }
    }

    /// Returns the place where a press of what `shape` paints lands.
    pub fn at(&self, shape: &egui::epaint::TextShape) -> Pos2 {
        let text = shape.galley.text();
        let Some(byte) = text.find(&self.text).filter(|_| self.naming == Naming::On) else {
            return shape.galley.rect.translate(shape.pos.to_vec2()).center();
        };
        let middle = text[..byte].chars().count() + self.text.chars().count() / 2;
        let cursor = egui::text::CCursor::new(middle);
        shape.pos + shape.galley.pos_from_cursor(cursor).center().to_vec2()
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mark = match self.naming {
            Naming::Whole => "",
            Naming::Within => "~",
            Naming::On => ">",
        };
        write!(f, "{mark}{:?}", self.text)
    }
}

/// The text that a step's `rest` names and what follows it.
pub fn target(rest: &str) -> Result<(Target, &str), Unreadable> {
    let (naming, rest) = match rest.chars().next() {
        Some('~') => (Naming::Within, &rest[1..]),
        Some('>') => (Naming::On, &rest[1..]),
        _ => (Naming::Whole, rest),
    };
    let (text, after) = quoted(rest)?;
    Ok((Target { text, naming }, after))
}

/// Splits the quoted text off the start of a step's `rest`.
///
/// Within the quotes, `\"` is a quote, `\n` a newline and `\u{e13a}` the character of that code point.
pub fn quoted(rest: &str) -> Result<(String, &str), Unreadable> {
    let unreadable = |why: &str| Unreadable(why.to_string());
    let body = rest.strip_prefix('"').ok_or_else(|| unreadable("a quoted text is wanted"))?;
    let end = body.char_indices().find(|&(i, c)| c == '"' && !body[..i].ends_with('\\'));
    let end = end.ok_or_else(|| unreadable("the quoted text must end with a quote"))?.0;
    Ok((unescape(&body[..end])?, &body[end + 1..]))
}

fn unescape(text: &str) -> Result<String, Unreadable> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix('"') {
            out.push('"');
            rest = after;
        } else if let Some(after) = rest.strip_prefix('n') {
            out.push('\n');
            rest = after;
        } else if let Some(after) = rest.strip_prefix("u{") {
            let code = after
                .find('}')
                .and_then(|end| Some((u32::from_str_radix(&after[..end], 16).ok()?, end)));
            let (code, end) =
                code.ok_or_else(|| Unreadable(format!("\\u{{{after} must be a code point")))?;
            out.push(
                char::from_u32(code)
                    .ok_or_else(|| Unreadable(format!("{code:x} is not a character")))?,
            );
            rest = &after[end + 1..];
        } else {
            out.push('\\');
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// The modifier that `name` names, such as `cmd` or `shift`.
fn modifier(name: &str) -> Option<egui::Modifiers> {
    use egui::Modifiers;
    Some(match name {
        "cmd" => Modifiers::MAC_CMD | Modifiers::COMMAND,
        "ctrl" => Modifiers::CTRL,
        "shift" => Modifiers::SHIFT,
        "alt" => Modifiers::ALT,
        _ => return None,
    })
}

/// Reads a key and its modifiers such as `cmd+P` or `shift + Tab`.
pub fn combo(text: &str) -> Result<(egui::Key, egui::Modifiers), Unreadable> {
    let mut modifiers = egui::Modifiers::NONE;
    let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let name = parts.pop().unwrap_or_default();
    for part in parts {
        modifiers |=
            modifier(part).ok_or_else(|| Unreadable(format!("{part:?} is not a modifier")))?;
    }
    let key =
        egui::Key::from_name(name).ok_or_else(|| Unreadable(format!("{name:?} is not a key")))?;
    Ok((key, modifiers))
}

#[cfg(test)]
mod tests {
    use egui::{Id, Pos2, Rect, Sense, vec2};

    use crate::fixtures::frame;

    #[test]
    fn a_deliberate_id_clash_is_detected() {
        let warnings = frame(|ui| {
            let one = Rect::from_min_size(Pos2::new(0.0, 0.0), vec2(60.0, 20.0));
            let two = Rect::from_min_size(Pos2::new(0.0, 200.0), vec2(60.0, 20.0));
            ui.interact(one, Id::unique("on_purpose"), Sense::click());
            ui.interact(two, Id::unique("on_purpose"), Sense::click());
        });
        assert!(!warnings.is_empty(), "a known clash went unnoticed");
    }
}

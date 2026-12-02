//! Prose and math set in a column like a printed article.
//!
//! The caller reads its source into [`Block`]s and typesets its math, and this module sets them. Lines are filled
//! greedily and justified, and a paragraph is indented as TeX indents one. Nothing is paginated.

use std::sync::Arc;

use egui::{Color32, FontFamily, FontId, Galley, Pos2, Rect, Ui, Vec2};

use crate::code::ImageState;
use crate::theme::{self, PAPER, Theme, theme};

/// Gives what the caller has of the graphic that a paper names.
pub type Images<'a> = dyn FnMut(&egui::Context, &str) -> ImageState + 'a;

/// The face that a run of text is set in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Face {
    pub strong: bool,
    pub slanted: bool,
    pub mono: bool,
}

/// A piece of a line of prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    Text(String, Face),
    /// Math in the source's notation, set inline at the size of the text.
    Math(String),
    /// A forced end of a line that is not justified.
    Break,
}

/// The width that the source's options set a graphic at.
///
/// A length is in TeX's points, which the paper scales as it scales a body of ten points to its own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Extent {
    /// A point of the paper for each of its pixels.
    Natural,
    /// This share of the column's width.
    Column(f32),
    Width(f32),
    Height(f32),
    /// This many times its natural size.
    Scale(f32),
}

/// A part of a paper.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Title(Vec<Span>),
    /// A line under the title, such as an author or the date.
    Byline(Vec<Span>),
    /// A heading of `level` 1 for a section, deeper for subsections.
    Heading {
        level: u8,
        number: Option<String>,
        spans: Vec<Span>,
    },
    /// A paragraph whose first line is set in where it is `indent`.
    Paragraph {
        spans: Vec<Span>,
        indent: bool,
    },
    Abstract(Vec<Span>),
    /// A paragraph of a list's item at `depth` from 0.
    Item {
        depth: usize,
        mark: Vec<Span>,
        spans: Vec<Span>,
    },
    Caption(Vec<Span>),
    /// A display equation in the source's notation.
    Display {
        math: String,
        number: Option<String>,
    },
    Verbatim(String),
    /// A footnote, set small at the end.
    Note(Vec<Span>),
    /// An image centered in the column.
    Graphic {
        source: String,
        extent: Extent,
    },
}

/// The image of some math and the share of its height below the baseline.
pub struct Figure {
    pub image: egui::TextureHandle,
    pub depth: f32,
}

/// Typesets `math` in display style where `display` is true.
pub type Typeset<'a> = dyn FnMut(&egui::Context, &str, bool, f32) -> Result<Figure, String> + 'a;

/// The reach of a line of text above and below its baseline, in ems.
///
/// It is the height of the capitals and the depth of the descenders, with a little room.
const TEXT: (f32, f32) = (0.75, 0.25);

/// The widest that a paper's column is set, in ems.
const MEASURE: f32 = 36.0;

/// A paper's blocks and the height of each when last drawn.
///
/// A block out of view is not laid out, and takes the height from when it was last drawn at the same width, or else one
/// estimated from its length.
pub struct Paper {
    blocks: Vec<Block>,
    /// The zero-based source line that each block starts on and the line after the source.
    lines: Option<(Vec<usize>, usize)>,
    /// The hash of the scale and mode that the heights were measured in, the width, and the heights.
    heights: Option<(u64, f32, Vec<Option<f32>>)>,
    /// The height on screen of each block's top as last drawn.
    drawn: crate::source_map::SourceMap,
}

impl Paper {
    pub fn new(blocks: Vec<Block>) -> Paper {
        Paper { blocks, lines: None, heights: None, drawn: Default::default() }
    }

    /// Notes the zero-based line of `source` that each block starts on.
    ///
    /// A paper that knows its lines maps a source line to the height where the line is drawn, as [`Paper::line_at`] does.
    pub fn with_lines(self, lines: Vec<usize>, source: &str) -> Paper {
        let end = source.split('\n').count();
        let lines = (lines.len() == self.blocks.len()).then_some((lines, end));
        Paper { lines, drawn: crate::source_map::SourceMap::from_source(source), ..self }
    }

    /// Finds the source line at the height `y` on screen as the paper was last drawn.
    pub fn line_at(&self, y: f32) -> Option<f32> {
        self.lines.as_ref().and(self.drawn.line_at(y))
    }

    /// Finds the height on screen where the source `line` was last drawn.
    pub fn height_of(&self, line: f32) -> Option<f32> {
        self.lines.as_ref().and(self.drawn.height_of(line))
    }

    /// Lays out the block that the source `line` is in so that [`Paper::height_of`] places the line exactly.
    pub fn measure(&mut self, ui: &Ui, line: f32, typeset: &mut Typeset) {
        let (Some((lines, _)), Some((_, width, heights))) = (&self.lines, &mut self.heights) else {
            return;
        };
        let Some(index) = lines.iter().rposition(|&start| start as f32 <= line) else { return };
        let block = &self.blocks[index];
        if heights[index].is_some() || matches!(block, Block::Graphic { .. }) {
            return;
        }
        let height = layout(ui, &theme(ui), block, *width, typeset).height;
        let grown = height - estimate(block, *width);
        heights[index] = Some(height);
        self.drawn.grow(index, grown);
    }

    /// Draws the blocks that are in view and takes the space of the rest.
    ///
    /// A graphic is requested from `images` only in view, and one that does not show is its name in a frame.
    pub fn show(&mut self, ui: &mut Ui, typeset: &mut Typeset, images: &mut Images<'_>) {
        let across = ui.available_width();
        let width = across.min(MEASURE * PAPER).round();
        let key = egui::util::hash((ui.ctx().pixels_per_point().to_bits(), ui.visuals().dark_mode));
        let count = self.blocks.len();
        let fresh = |heights: &(u64, f32, Vec<_>)| heights.0 == key && heights.1 == width;
        if !self.heights.as_ref().is_some_and(fresh) {
            self.heights = Some((key, width, vec![None; count]));
        }
        let Some((_, _, heights)) = &mut self.heights else { return };
        let t = theme(ui);
        let mut last = None;
        self.drawn.clear();
        let lines = self.lines.as_ref();
        for (k, (block, height)) in self.blocks.iter().zip(heights.iter_mut()).enumerate() {
            ui.add_space(space(last, block) * PAPER);
            last = Some(block);
            if let Some((lines, _)) = lines {
                self.drawn.mark(ui.cursor().min.y, lines[k]);
            }
            let guess = height.unwrap_or_else(|| estimate(block, width));
            let at = ui.cursor().min;
            if !ui.is_rect_visible(Rect::from_min_size(at, Vec2::new(width, guess))) {
                ui.allocate_exact_size(Vec2::new(across, guess), egui::Sense::hover());
                continue;
            }
            let layout = match block {
                Block::Graphic { source, extent } => {
                    graphic(ui, &t, source, *extent, width, images)
                }
                _ => layout(ui, &t, block, width, typeset),
            };
            *height = Some(layout.height);
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(across, layout.height), egui::Sense::hover());
            draw(ui, rect.min, layout);
        }
        if let Some((_, end)) = lines {
            self.drawn.mark(ui.cursor().min.y, *end);
        }
    }
}

/// The pieces that a block draws at their offsets from its top left corner.
struct Layout {
    height: f32,
    inks: Vec<(Vec2, Ink)>,
}

impl Layout {
    fn append(&mut self, other: Layout, offset: Vec2) {
        self.inks.extend(other.inks.into_iter().map(|(at, ink)| (at + offset, ink)));
        self.height = self.height.max(offset.y + other.height);
    }
}

enum Ink {
    Text(Arc<Galley>, Color32),
    Image(egui::TextureId, Vec2, Color32),
    /// A hairline frame that stands for a graphic that does not show.
    Frame(Vec2, Color32),
}

fn draw(ui: &Ui, at: Pos2, layout: Layout) {
    let painter = ui.painter();
    for (offset, ink) in layout.inks {
        match ink {
            Ink::Text(galley, color) => painter.galley(at + offset, galley, color),
            Ink::Image(id, size, tint) => {
                let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                painter.image(id, Rect::from_min_size(at + offset, size), uv, tint);
            }
            Ink::Frame(size, color) => {
                let rect = Rect::from_min_size(at + offset, size);
                let stroke = egui::Stroke::new(1.0, color);
                painter.rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Inside);
            }
        }
    }
}

/// The ems between the block `last` and the block `next` under it.
fn space(last: Option<&Block>, next: &Block) -> f32 {
    use Block::*;
    let Some(last) = last else { return 0.0 };
    match (last, next) {
        (Title(_) | Byline(_), Byline(_)) => 0.5,
        (Title(_) | Byline(_), _) => 1.8,
        (_, Heading { level: 1, .. }) => 1.6,
        (_, Heading { .. }) => 1.2,
        (Heading { .. }, _) => 0.5,
        (Display { .. }, _) | (_, Display { .. }) => 0.6,
        (Abstract(_), _) | (_, Abstract(_)) => 1.2,
        (Verbatim(_), _) | (_, Verbatim(_)) | (_, Caption(_)) => 0.6,
        (Graphic { .. }, _) | (_, Graphic { .. }) => 0.6,
        (Note(_), Note(_)) => 0.2,
        (_, Note(_)) => 2.0,
        (Item { .. }, Item { .. }) => 0.1,
        (Item { .. }, _) | (_, Item { .. }) => 0.5,
        _ => 0.0,
    }
}

/// Guesses the height of `block` at `width` from its length without a layout.
fn estimate(block: &Block, width: f32) -> f32 {
    let chars = |spans: &[Span]| -> usize {
        spans
            .iter()
            .map(|span| match span {
                Span::Text(text, _) => text.chars().count(),
                Span::Math(math) => math.chars().count() / 2,
                Span::Break => 0,
            })
            .sum()
    };
    let rows = |chars: usize| ((chars as f32 * PAPER * 0.45) / width.max(1.0)).ceil().max(1.0);
    let line = PAPER * 1.3;
    match block {
        Block::Display { math, .. } => PAPER * (2.0 + math.matches("\\\\").count() as f32 * 1.5),
        Block::Verbatim(text) => text.lines().count().max(1) as f32 * PAPER * 1.2,
        Block::Title(spans) => rows(chars(spans) * 2) * line * 1.7,
        Block::Heading { spans, .. } => rows(chars(spans)) * line * 1.2,
        Block::Byline(spans) | Block::Paragraph { spans, .. } | Block::Caption(spans) => {
            rows(chars(spans)) * line
        }
        Block::Abstract(spans) | Block::Note(spans) => line + rows(chars(spans)) * line * 0.9,
        Block::Item { spans, .. } => rows(chars(spans)) * line,
        Block::Graphic { .. } => PAPER * 12.0,
    }
}

/// The placement of the lines of a paragraph across its column.
#[derive(Clone, Copy, PartialEq)]
enum Align {
    Justify,
    Center,
    Left,
}

/// The setting of a run of prose.
struct Setting {
    size: f32,
    color: Color32,
    /// Added to the face of every run.
    face: Face,
    /// The inset of its lines from the left and the right of the column.
    inset: f32,
    right: f32,
    /// The indent of its first line past `inset`.
    indent: f32,
    align: Align,
}

impl Setting {
    fn body(t: &Theme, size: f32) -> Setting {
        let face = Face::default();
        Setting {
            size,
            color: t.text,
            face,
            inset: 0.0,
            right: 0.0,
            indent: 0.0,
            align: Align::Justify,
        }
    }
}

fn layout(ui: &Ui, t: &Theme, block: &Block, width: f32, typeset: &mut Typeset) -> Layout {
    let small = PAPER * 0.9;
    let body = Setting::body(t, PAPER);
    let centered = |size: f32| Setting { align: Align::Center, ..Setting::body(t, size) };
    match block {
        Block::Title(spans) => set(ui, spans, &centered(PAPER * 1.7), width, typeset),
        Block::Byline(spans) => set(ui, spans, &centered(PAPER * 1.2), width, typeset),
        Block::Heading { level, number, spans } => {
            let size = match level {
                1 => PAPER * 1.4,
                2 => PAPER * 1.2,
                _ => PAPER,
            };
            let strong = Face { strong: true, ..Face::default() };
            let setting = Setting { face: strong, align: Align::Left, ..Setting::body(t, size) };
            let mut spans = spans.clone();
            if let Some(number) = number {
                spans.insert(0, Span::Text(format!("{number}\u{2003}"), Face::default()));
            }
            set(ui, &spans, &setting, width, typeset)
        }
        Block::Paragraph { spans, indent } => {
            let indent = if *indent { PAPER * 1.5 } else { 0.0 };
            set(ui, spans, &Setting { indent, ..body }, width, typeset)
        }
        Block::Abstract(spans) => {
            let head = [Span::Text("Abstract".into(), Face { strong: true, ..Face::default() })];
            let mut layout = set(ui, &head, &centered(small), width, typeset);
            let inset = PAPER * 2.0;
            let setting =
                Setting { inset, right: inset, indent: PAPER * 1.5, ..Setting::body(t, small) };
            let text = set(ui, spans, &setting, width, typeset);
            let below = layout.height + PAPER * 0.4;
            layout.append(text, Vec2::new(0.0, below));
            layout
        }
        Block::Item { depth, mark, spans } => {
            let inset = PAPER * 1.8 * (*depth + 1) as f32;
            let mut layout = set(ui, spans, &Setting { inset, ..body }, width, typeset);
            if !mark.is_empty() {
                let setting = Setting { align: Align::Left, ..Setting::body(t, PAPER) };
                let hung = set(ui, mark, &setting, f32::INFINITY, typeset);
                let reach =
                    hung.inks.iter().map(|(at, ink)| at.x + ink_width(ink)).fold(0.0, f32::max);
                layout.append(hung, Vec2::new(inset - PAPER * 0.5 - reach, 0.0));
            }
            layout
        }
        Block::Caption(spans) => set(ui, spans, &centered(small), width, typeset),
        Block::Note(spans) => set(ui, spans, &Setting::body(t, PAPER * 0.8), width, typeset),
        Block::Display { math, number } => display(ui, t, math, number.as_deref(), width, typeset),
        // A graphic is laid out by `graphic`, which has the images.
        Block::Graphic { .. } => Layout { height: 0.0, inks: Vec::new() },
        Block::Verbatim(text) => {
            let font = FontId::monospace(PAPER * 0.8);
            let galley = ui.painter().layout(text.clone(), font, t.text, width - PAPER * 1.5);
            let height = galley.size().y;
            Layout { height, inks: vec![(Vec2::new(PAPER * 1.5, 0.0), Ink::Text(galley, t.text))] }
        }
    }
}

fn ink_width(ink: &Ink) -> f32 {
    match ink {
        Ink::Text(galley, _) => galley.size().x,
        Ink::Image(_, size, _) | Ink::Frame(size, _) => size.x,
    }
}

/// The graphic `source` centered in a column `width` wide.
///
/// A graphic that does not show is its name in a frame, such as a PDF, which the paper does not draw.
fn graphic(
    ui: &Ui,
    t: &Theme,
    source: &str,
    extent: Extent,
    width: f32,
    images: &mut Images<'_>,
) -> Layout {
    // A point of TeX at the paper's scale, which sets a body of ten points at `PAPER`.
    let tex = PAPER / 10.0;
    let centered = |size: Vec2| Vec2::new(((width - size.x) / 2.0).max(0.0), 0.0);
    match images(ui.ctx(), source) {
        ImageState::Ready(id, natural) if natural.x > 0.0 && natural.y > 0.0 => {
            let factor = match extent {
                Extent::Natural => tex,
                Extent::Column(share) => share * width / natural.x,
                Extent::Width(points) => points * tex / natural.x,
                Extent::Height(points) => points * tex / natural.y,
                Extent::Scale(scale) => scale * tex,
            };
            let size = natural * factor;
            let size = if size.x > width { size * (width / size.x) } else { size };
            let inks = vec![(centered(size), Ink::Image(id, size, Color32::WHITE))];
            Layout { height: size.y, inks }
        }
        ImageState::Waiting => Layout { height: PAPER * 3.0, inks: Vec::new() },
        ImageState::Ready(..) | ImageState::Unshown | ImageState::Media(_) => {
            let font = FontId::monospace(PAPER * 0.8);
            let galley = ui.painter().layout(source.into(), font, t.muted, width - PAPER * 2.0);
            let size = Vec2::new((galley.size().x + PAPER * 2.0).max(PAPER * 12.0), PAPER * 4.0);
            let size = Vec2::new(size.x.min(width), size.y.max(galley.size().y + PAPER));
            let at = centered(size);
            let text = at + (size - galley.size()) / 2.0;
            let inks = vec![(at, Ink::Frame(size, t.line)), (text, Ink::Text(galley, t.muted))];
            Layout { height: size.y, inks }
        }
    }
}

/// A display equation centered in the column, or why it could not be typeset.
fn display(
    ui: &Ui,
    t: &Theme,
    math: &str,
    number: Option<&str>,
    width: f32,
    typeset: &mut Typeset,
) -> Layout {
    let scale = ui.ctx().pixels_per_point();
    let figure = match typeset(ui.ctx(), math, true, PAPER) {
        Ok(figure) => figure,
        Err(why) => {
            let setting =
                Setting { color: t.danger, align: Align::Left, ..Setting::body(t, PAPER * 0.8) };
            return set(
                ui,
                &[Span::Text(why, Face::default())],
                &setting,
                width,
                &mut |_, _, _, _| Err(String::new()),
            );
        }
    };
    let size = figure.image.resolution_vec2() / scale;
    let x = ((width - size.x) * 0.5).max(0.0);
    let mut inks = vec![(Vec2::new(x, 0.0), Ink::Image(figure.image.id(), size, t.text))];
    if let Some(number) = number {
        let galley = text_galley(ui, &format!("({number})"), Face::default(), PAPER, t.text);
        let at = Vec2::new(width - galley.size().x, (size.y - galley.size().y) * 0.5);
        inks.push((at, Ink::Text(galley, t.text)));
    }
    Layout { height: size.y, inks }
}

/// A word, a piece of math or a forced break in a line.
#[derive(Default)]
struct Unit {
    ink: Option<Ink>,
    width: f32,
    /// The height of its ink above the baseline.
    ascent: f32,
    /// The reach above and below the baseline that it takes in a line.
    reach: (f32, f32),
    spaced: bool,
}

#[derive(Default)]
struct Units {
    list: Vec<Unit>,
    /// Whether white space came since the last unit.
    spaced: bool,
}

impl Units {
    fn push(&mut self, ink: Ink, ascent: f32, reach: (f32, f32)) {
        let (width, spaced) = (ink_width(&ink), std::mem::take(&mut self.spaced));
        self.list.push(Unit { ink: Some(ink), width, ascent, reach, spaced });
    }
}

/// The `spans` set as the lines of a paragraph by `setting` in a column `width` wide.
fn set(ui: &Ui, spans: &[Span], setting: &Setting, width: f32, typeset: &mut Typeset) -> Layout {
    let t = theme(ui);
    let size = setting.size;
    let units = units(ui, &t, spans, setting, typeset);
    let space = ui.fonts_mut(|f| f.glyph_width(&FontId::new(size, theme::serif()), ' '));
    // The leading of a line of text.
    let leading = size * 1.4;
    let (mut lines, mut line) = (Vec::<(Vec<Unit>, bool)>::new(), Vec::<Unit>::new());
    let mut used = 0.0;
    for unit in units {
        let first = lines.is_empty();
        let room = width - setting.inset - setting.right - if first { setting.indent } else { 0.0 };
        if unit.ink.is_none() {
            lines.push((std::mem::take(&mut line), true));
            used = 0.0;
            continue;
        }
        let gap = if line.is_empty() || !unit.spaced { 0.0 } else { space };
        if !line.is_empty() && used + gap + unit.width > room {
            lines.push((std::mem::take(&mut line), false));
            used = unit.width;
        } else {
            used += gap + unit.width;
        }
        line.push(unit);
    }
    if !line.is_empty() {
        lines.push((line, true));
    }
    let (mut inks, mut top) = (Vec::new(), 0.0);
    for (k, (line, last)) in lines.into_iter().enumerate() {
        let indent = if k == 0 { setting.indent } else { 0.0 };
        let room = width - setting.inset - setting.right - indent;
        let ascent = line.iter().map(|u| u.reach.0).fold(TEXT.0 * size, f32::max);
        let descent = line.iter().map(|u| u.reach.1).fold(TEXT.1 * size, f32::max);
        let height = (ascent + descent + size * 0.3).max(leading);
        let baseline = top + (height - ascent - descent) * 0.5 + ascent;
        let gaps = line.iter().skip(1).filter(|u| u.spaced).count();
        let natural: f32 = line
            .iter()
            .enumerate()
            .map(|(i, u)| u.width + if i > 0 && u.spaced { space } else { 0.0 })
            .sum();
        let slack = (room - natural).max(0.0);
        // A last line, and a line with so few spaces that justifying it would gape, keeps its natural spaces.
        let justified = setting.align == Align::Justify
            && !last
            && gaps > 0
            && slack / gaps as f32 <= space * 3.0;
        let stretch = if justified { slack / gaps as f32 } else { 0.0 };
        let mut x =
            setting.inset + indent + if setting.align == Align::Center { slack * 0.5 } else { 0.0 };
        for (i, unit) in line.into_iter().enumerate() {
            if i > 0 && unit.spaced {
                x += space + stretch;
            }
            if let Some(ink) = unit.ink {
                inks.push((Vec2::new(x, baseline - unit.ascent), ink));
            }
            x += unit.width;
        }
        top += height;
    }
    Layout { height: top, inks }
}

/// The words, math and breaks of `spans` that a line does not break inside.
fn units(
    ui: &Ui,
    t: &Theme,
    spans: &[Span],
    setting: &Setting,
    typeset: &mut Typeset,
) -> Vec<Unit> {
    let scale = ui.ctx().pixels_per_point();
    let size = setting.size;
    let mut units = Units::default();
    let letters = (TEXT.0 * size, TEXT.1 * size);
    for span in spans {
        match span {
            Span::Break => {
                // A forced break is a unit that has no ink, no size and no space before it.
                units.list.push(Unit::default());
                units.spaced = false;
            }
            Span::Math(math) => match typeset(ui.ctx(), math, false, size) {
                Ok(figure) => {
                    let image = figure.image.resolution_vec2() / scale;
                    let descent = image.y * figure.depth;
                    let ink = Ink::Image(figure.image.id(), image, setting.color);
                    let ascent = image.y - descent;
                    units.push(ink, ascent, (ascent, descent));
                }
                Err(_) => {
                    let mono = Face { mono: true, ..Face::default() };
                    let galley = text_galley(ui, math, mono, size * 0.85, t.danger);
                    let ascent = baseline(&galley);
                    units.push(Ink::Text(galley, t.danger), ascent, letters);
                }
            },
            Span::Text(text, face) => {
                let face = Face {
                    strong: face.strong || setting.face.strong,
                    slanted: face.slanted || setting.face.slanted,
                    mono: face.mono || setting.face.mono,
                };
                let mut rest = text.as_str();
                while !rest.is_empty() {
                    let word = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
                    units.spaced |= word.len() < rest.len();
                    let end = word.find(|c: char| c.is_ascii_whitespace()).unwrap_or(word.len());
                    if end > 0 {
                        let galley = text_galley(ui, &word[..end], face, size, setting.color);
                        let ascent = baseline(&galley);
                        units.push(Ink::Text(galley, setting.color), ascent, letters);
                    }
                    rest = &word[end..];
                }
            }
        }
    }
    if let Some(first) = units.list.first_mut() {
        first.spaced = false;
    }
    units.list
}

/// Measures how far the baseline of `galley` lies below its top.
fn baseline(galley: &Galley) -> f32 {
    crate::text::baseline(galley).unwrap_or(galley.size().y * 0.78)
}

/// `text` on one line in `face` at `size`.
///
/// A slanted or strong face is set in the matching math alphanumerics, which the serif face carries in place of an
/// italic and a bold.
fn text_galley(ui: &Ui, text: &str, face: Face, size: f32, color: Color32) -> Arc<Galley> {
    let family = match (face.mono, face.strong) {
        (true, true) => theme::mono_semibold(),
        (true, false) => FontFamily::Monospace,
        (false, _) => theme::serif(),
    };
    let text =
        if face.mono { text.to_string() } else { text.chars().map(|c| styled(c, face)).collect() };
    ui.fonts_mut(|f| f.layout_no_wrap(text, FontId::new(size, family), color))
}

/// The letter `c` in the math alphanumerics of `face`, or `c` itself where it has none.
fn styled(c: char, face: Face) -> char {
    let (upper, lower, digit) = match (face.strong, face.slanted) {
        (true, true) => (0x1D468, 0x1D482, Some(0x1D7CE)),
        (true, false) => (0x1D400, 0x1D41A, Some(0x1D7CE)),
        (false, true) => (0x1D434, 0x1D44E, None),
        (false, false) => return c,
    };
    let code = match c {
        // The italic h is Planck's constant, which Unicode encoded before the rest of the alphabet.
        'h' if !face.strong => return '\u{210E}',
        'A'..='Z' => upper + (c as u32 - 'A' as u32),
        'a'..='z' => lower + (c as u32 - 'a' as u32),
        '0'..='9' => match digit {
            Some(digit) => digit + (c as u32 - '0' as u32),
            None => return c,
        },
        _ => return c,
    };
    char::from_u32(code).unwrap_or(c)
}

#[cfg(test)]
mod tests;

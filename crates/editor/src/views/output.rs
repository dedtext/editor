//! The output that a run printed under a gutter key and its menu.
//!
//! The notebook and the runner each describe an output as a [`RunOutput`], which draws it and its menu the same way for
//! both. Each answers a [`RunOutputAction`] by its own runs.

use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use egui::{InnerResponse, Ui};
use ui::menu::Action;
use ui::table::Cell;

use crate::media::images::DocumentImages;

/// Opens the menus of the blocks that `coded` drew of `path`.
///
/// `printed` gives what the block under a band shows. The close key in the band `closed` picks Clear. Copy needs no
/// run, so it gives the text to copy instead.
pub(crate) fn pick<'a>(
    ui: &Ui,
    (path, printed): (&str, &dyn Fn(usize) -> Option<RunOutput<'a>>),
    coded: &ui::code::CodeResponse,
    closed: Option<usize>,
) -> (Option<(usize, RunOutputAction)>, Option<String>) {
    let (mut picked, mut copied) = (None, None);
    for &(band, area) in &coded.blocks {
        let Some(printed) = printed(band) else { continue };
        let close = (closed == Some(band)).then_some(RunOutputAction::Clear);
        match close.or(printed.pick(ui, area, ui::window_id(ui.ctx(), ("block menu", path, band))))
        {
            Some(RunOutputAction::Copy) => copied = Some(printed.copied(ui.ctx())),
            Some(pick) => picked = Some((band, pick)),
            None => {}
        }
    }
    (picked, copied)
}

/// The keys and blocks that `code` pressed.
///
/// A key's press is [`RunOutputAction::Run`], its other action is [`RunOutputAction::Clear`], and the action at a place of its menu is in `menu`.
pub(crate) fn presses<T>(
    code: crate::window::CodePress,
    menu: &[RunOutputAction],
    key: impl Fn(usize) -> Option<T>,
    block: impl Fn(usize) -> Option<T>,
) -> Vec<(T, RunOutputAction)> {
    let Some((coded, picked)) = code else { return Vec::new() };
    let action = coded.key_action.and_then(|(line, at)| Some((line, *menu.get(at)?)));
    let keys = [
        coded.keyed.map(|line| (line, RunOutputAction::Run)),
        coded.alternate.map(|line| (line, RunOutputAction::Clear)),
        action,
    ];
    let keys = keys.into_iter().flatten().filter_map(|(line, pick)| Some((key(line)?, pick)));
    keys.chain(picked.and_then(|(band, pick)| Some((block(band)?, pick)))).collect()
}

/// The time that a run has taken so far, such as `12s` or `3m 05s`.
pub(crate) fn running_label(elapsed: std::time::Duration) -> Option<String> {
    let secs = elapsed.as_secs();
    match secs {
        0 => None,
        1..60 => Some(format!("{secs}s")),
        _ => Some(format!("{}m {:02}s", secs / 60, secs % 60)),
    }
}

/// The time that an ended run took, such as `380ms` or `1.2s`.
pub(crate) fn ended_label(elapsed: std::time::Duration) -> String {
    let ms = elapsed.as_millis();
    if ms < 1000 { format!("{ms}ms") } else { format!("{:.1}s", elapsed.as_secs_f64()) }
}

/// An action on a [`RunOutput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunOutputAction {
    /// Runs, as a press of a key does.
    Run,
    /// Reruns, such as Run Cell, or stops the run that is going.
    RunOrStop,
    /// Runs only a notebook's cell, against the names that its kernel has.
    RunOnly,
    /// Runs every cell above a notebook's cell.
    RunAbove,
    /// Runs a notebook's cell and every cell below it.
    RunBelow,
    /// Forgets it, which its close key does too.
    Clear,
    /// Copies the output's selection, or the whole output where none of it is selected.
    Copy,
    /// Opens the whole of its text in a new untitled tab.
    OpenAll,
}

/// The groups of the menu of an output.
pub(crate) type Menu<'a> = Vec<Vec<Action<'a, RunOutputAction>>>;

/// The most lines of an output that its block shows.
pub(crate) const SHOWN_LINES: usize = 10_000;

/// Finds where the last [`SHOWN_LINES`] lines of `text` start, by byte, or 0 where it has no more lines.
fn tail(text: &str) -> usize {
    text.rmatch_indices('\n').nth(SHOWN_LINES - 1).map_or(0, |(at, _)| at + 1)
}

/// A block of an output with images, tables or math.
enum Block<'a> {
    /// The bytes of its text between two images, tables or math.
    Text(std::ops::Range<usize>),
    Rich(&'a Rich),
}

/// Gives the texture of display math typeset at the scale of the context, or why it could not be typeset.
pub(crate) type MathImages<'a> =
    dyn FnMut(&egui::Context, &str) -> Result<egui::TextureHandle, String> + 'a;

/// The requests that a press on an output makes.
#[derive(Debug, Default)]
pub(crate) struct OutputPress {
    /// Whether its close key was pressed.
    pub(crate) close: bool,
    /// The address of the clip whose card was clicked.
    pub(crate) clip: Option<String>,
}

/// The text that a run printed under one of its keys.
pub(crate) struct RunOutput<'a> {
    /// The id that its scroll and selection are kept under.
    pub(crate) id: egui::Id,
    pub(crate) text: &'a str,
    /// The spans of its text that the program colored.
    pub(crate) runs: &'a [lex::ansi::Run],
    /// The spans of its text that the editor colored as code.
    pub(crate) tokens: &'a [(std::ops::Range<usize>, lex::Token)],
    /// The images that it showed.
    pub(crate) rich: &'a [Rich],
    /// Why its run failed.
    pub(crate) why: Option<&'a str>,
    /// Whether the output is from an older text.
    pub(crate) faded: bool,
    /// Whether its run is going.
    pub(crate) running: bool,
    /// The label of the action that runs it again, such as Run Cell.
    pub(crate) run: String,
    /// Whether it is a notebook cell's output.
    pub(crate) cell: bool,
}

impl RunOutput<'_> {
    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty() && self.rich.is_empty() && self.why.is_none()
    }

    /// Draws its text, images from `images`, then why its run failed.
    ///
    /// The response covers what was drawn, and its inner value says whether the close key was pressed and which clip
    /// was clicked. An empty output draws nothing.
    pub(crate) fn show(
        &self,
        ui: &mut Ui,
        indent: f32,
        mut images: Option<&mut DocumentImages<'_>>,
        math: &mut MathImages<'_>,
    ) -> InnerResponse<OutputPress> {
        if self.is_empty() {
            return InnerResponse::new(
                OutputPress::default(),
                ui.allocate_response(egui::Vec2::ZERO, egui::Sense::hover()),
            );
        }
        let mut clicked = None;
        let t = ui::theme(ui);
        let top = egui::Margin { top: t.gap as i8, ..egui::Margin::ZERO };
        egui::Frame::NONE.inner_margin(top).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = t.gap * 0.5;
            let column = egui::Margin { left: indent as i8, ..egui::Margin::ZERO };
            if self.rich.is_empty() {
                let start = self.tail_note(ui, 0..self.text.len(), indent);
                let (runs, tokens) = self.colors_in(&(start..self.text.len()));
                let (runs, tokens) = match start {
                    0 => (self.runs, self.tokens),
                    _ => (&runs[..], &tokens[..]),
                };
                let text = &self.text[start..];
                let close = !text.is_empty()
                    && ui::output(ui, self.key(ui.ctx()), text, (runs, tokens), self.faded, indent);
                egui::Frame::NONE.inner_margin(column).show(ui, |ui| {
                    if let Some(why) = self.why {
                        ui::failure(ui, why, self.faded);
                    }
                });
                return OutputPress { close, clip: None };
            }
            // The blocks of text and the images lie in the order that they were shown, under one close key.
            let top = ui.cursor().top();
            for (k, block) in self.blocks().into_iter().enumerate() {
                match block {
                    Block::Text(range) => {
                        let range = self.tail_note(ui, range.clone(), indent)..range.end;
                        let (runs, tokens) = self.colors_in(&range);
                        let id = self.key(ui.ctx()).with(("block", k));
                        let text = &self.text[range];
                        ui::output_text(ui, id, text, (&runs, &tokens), self.faded, indent);
                    }
                    // Math that cannot be typeset shows the output's text in its place.
                    Block::Rich(Rich::Math(output_math))
                        if math(ui.ctx(), &output_math.math).is_err() =>
                    {
                        let id = self.key(ui.ctx()).with(("block", k));
                        ui::output_text(ui, id, &output_math.plain, (&[], &[]), self.faded, indent);
                    }
                    Block::Rich(rich) => {
                        _ = egui::Frame::NONE.inner_margin(column).show(ui, |ui| {
                            // A block leaves the room of the close key at its right.
                            let room = ui.available_width() - t.row - t.gap * 2.0;
                            match rich {
                                Rich::Image(image) => {
                                    draw_image(ui, images.as_deref_mut(), image, room, self.faded)
                                }
                                Rich::Media(media) => {
                                    ui.set_max_width(room);
                                    let target = draw_media(ui, images.as_deref_mut(), media);
                                    clicked = target.or(clicked.take());
                                }
                                Rich::Math(output_math) => {
                                    if let Ok(texture) = math(ui.ctx(), &output_math.math) {
                                        ui::equation(ui, &texture);
                                    }
                                }
                                Rich::Table(table) => {
                                    ui.set_max_width(room);
                                    let paths = table
                                        .heads
                                        .iter()
                                        .map(|path| path.iter().map(String::as_str).collect());
                                    let heads = ui::table::Heads::levels(paths.collect());
                                    let rows = &mut TableRows(table);
                                    ui::table::inline(
                                        ui,
                                        self.key(ui.ctx()).with(("table", k)),
                                        &heads,
                                        rows,
                                    );
                                    if let Some(whole) = &table.whole {
                                        ui::hint(ui, whole);
                                    }
                                }
                            }
                        })
                    }
                }
            }
            egui::Frame::NONE.inner_margin(column).show(ui, |ui| {
                if let Some(why) = self.why {
                    ui::failure(ui, why, self.faded);
                }
            });
            let area =
                egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().top());
            OutputPress { close: ui::output_close(ui, area), clip: clicked }
        })
    }

    /// Notes over `range` of the text that only the last [`SHOWN_LINES`] lines show.
    ///
    /// It gives the byte that the lines shown start at. A click on the note's link asks for [`RunOutputAction::OpenAll`], which [`RunOutput::pick`] gives.
    fn tail_note(&self, ui: &mut Ui, range: std::ops::Range<usize>, indent: f32) -> usize {
        let start = range.start + tail(&self.text[range.clone()]);
        if start == range.start {
            return start;
        }
        let column = egui::Margin { left: indent as i8, ..egui::Margin::ZERO };
        let note = format!("Showing the last {} lines", crate::window::thousands(SHOWN_LINES));
        let link = egui::Frame::NONE.inner_margin(column);
        if link.show(ui, |ui| ui::output_tail(ui, &note, "Open Output")).inner {
            let note = self.key(ui.ctx()).with("open all");
            ui.data_mut(|d| d.insert_temp(note, true));
        }
        start
    }

    /// Splits the output into its images and the text between them.
    ///
    /// A block of text leaves out the line break that joined the block to the text before the image above.
    fn blocks(&self) -> Vec<Block<'_>> {
        let (mut blocks, mut start) = (Vec::new(), 0);
        for rich in self.rich {
            let at = rich.at().clamp(start, self.text.len());
            if at > start {
                blocks.push(Block::Text(start..at));
            }
            blocks.push(Block::Rich(rich));
            start = at + usize::from(self.text[at..].starts_with('\n'));
        }
        if start < self.text.len() {
            blocks.push(Block::Text(start..self.text.len()));
        }
        blocks
    }

    /// Collects the spans of the program's colors and the editor's within `range` of its text.
    fn colors_in(
        &self,
        range: &std::ops::Range<usize>,
    ) -> (Vec<lex::ansi::Run>, Vec<(std::ops::Range<usize>, lex::Token)>) {
        let within = |start: usize, end: usize| start >= range.start && end <= range.end;
        let runs = (self.runs.iter()).filter(|run| within(run.start, run.end)).map(|run| {
            lex::ansi::Run { start: run.start - range.start, end: run.end - range.start, ..*run }
        });
        let tokens = (self.tokens.iter()).filter(|(span, _)| within(span.start, span.end));
        let tokens =
            tokens.map(|(span, token)| (span.start - range.start..span.end - range.start, *token));
        (runs.collect(), tokens.collect())
    }

    /// Salts its id with the window that `ctx` draws now, for its scroll and selection.
    ///
    /// The same file may show its output in two windows, which keep apart what they remember.
    fn key(&self, ctx: &egui::Context) -> egui::Id {
        ui::window_id(ctx, self.id)
    }

    pub(crate) fn menu(&self) -> Menu<'_> {
        let run =
            Action::new(RunOutputAction::RunOrStop, if self.running { "Stop" } else { &self.run });
        let copy =
            Action::edit(RunOutputAction::Copy, ui::icon::COPY, "Copy").muted(self.is_empty());
        let open = Action::new(RunOutputAction::OpenAll, "Open Output").muted(self.text.is_empty());
        if self.cell {
            let runs = [
                (RunOutputAction::RunOnly, "Run only this cell"),
                (RunOutputAction::RunAbove, "Run Above"),
                (RunOutputAction::RunBelow, "Run Below"),
            ];
            let runs = runs.map(|(pick, label)| Action::new(pick, label).muted(self.running));
            let clear = Action::new(RunOutputAction::Clear, "Clear Cell")
                .muted(self.running || self.is_empty());
            return vec![[run].into_iter().chain(runs).collect(), vec![clear], vec![copy, open]];
        }
        let clear = Action::new(RunOutputAction::Clear, "Clear Output")
            .muted(self.running || self.is_empty());
        vec![vec![run, clear], vec![copy, open]]
    }

    /// The action picked from the menu that a right click in `area` opens.
    pub(crate) fn pick(&self, ui: &Ui, area: egui::Rect, id: egui::Id) -> Option<RunOutputAction> {
        let note = self.key(ui.ctx()).with("open all");
        if ui.data_mut(|d| d.remove_temp::<bool>(note)).is_some() {
            return Some(RunOutputAction::OpenAll);
        }
        ui::menu::context_in(ui, area, id, &self.menu())
    }

    /// The text that Copy copies.
    pub(crate) fn copied(&self, ctx: &egui::Context) -> String {
        // The selection is of the text that each block shows, which is the end of a long one.
        let drawn_text = |range: std::ops::Range<usize>| {
            &self.text[range.start + tail(&self.text[range.clone()])..range.end]
        };
        let blocks = self.blocks().into_iter().enumerate().filter_map(|(k, block)| match block {
            Block::Text(range) => Some((self.key(ctx).with(("block", k)), drawn_text(range))),
            Block::Rich(_) => None,
        });
        let whole = drawn_text(0..self.text.len());
        let mut texts = std::iter::once((self.key(ctx), whole)).filter(|_| self.rich.is_empty());
        let selection = texts.find_map(|(id, text)| ui::output_selection(ctx, id, text));
        let selection = selection.or_else(|| {
            let mut blocks = blocks.filter(|_| !self.rich.is_empty());
            blocks.find_map(|(id, text)| ui::output_selection(ctx, id, text))
        });
        let whole = || {
            let parts = [Some(self.text).filter(|t| !t.is_empty()), self.why];
            parts.into_iter().flatten().collect::<Vec<_>>().join("\n")
        };
        selection.unwrap_or_else(whole)
    }
}

/// The rich content that an output draws in place of its text.
#[derive(Debug, Clone, PartialEq, Hash)]
pub(crate) enum Rich {
    Image(OutputImage),
    Math(OutputMath),
    Table(Arc<OutputTable>),
    Media(OutputMedia),
}

impl Rich {
    /// Returns the byte offset in the text after which the rich output is shown.
    pub(crate) fn at(&self) -> usize {
        match self {
            Rich::Image(image) => image.at,
            Rich::Math(math) => math.at,
            Rich::Table(table) => table.at,
            Rich::Media(media) => media.at,
        }
    }
}

/// Math that an output showed, such as a sympy expression, typeset as a display.
#[derive(Debug, Clone, PartialEq, Hash)]
pub(crate) struct OutputMath {
    pub(crate) at: usize,
    /// The math without its delimiters.
    pub(crate) math: Arc<str>,
    /// The text that shows where the math cannot be typeset.
    pub(crate) plain: Arc<str>,
}

/// A table that an output showed, such as a pandas data frame.
///
/// Equality and hashing use a hash of the cells taken once, with the place.
#[derive(Debug)]
pub(crate) struct OutputTable {
    pub(crate) at: usize,
    /// The heading of each column as its path of levels.
    pub(crate) heads: Vec<Vec<String>>,
    /// The name of each row, such as a data frame's index.
    pub(crate) labels: Option<Vec<String>>,
    pub(crate) rows: Vec<Vec<Cell<'static>>>,
    /// The size of the whole frame where the table has only some of its rows, such as `1,000 rows × 3 columns`.
    pub(crate) whole: Option<String>,
    pub(crate) hash: u64,
}

impl PartialEq for OutputTable {
    fn eq(&self, other: &Self) -> bool {
        (self.hash, self.at) == (other.hash, other.at)
    }
}

impl Hash for OutputTable {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.hash, self.at).hash(state);
    }
}

/// The rows of an [`OutputTable`] as a table draws them.
pub(crate) struct TableRows<'a>(pub(crate) &'a OutputTable);

impl ui::table::Rows for TableRows<'_> {
    fn len(&self) -> usize {
        self.0.rows.len()
    }

    fn row(&self, r: usize) -> impl Iterator<Item = Cell<'_>> {
        self.0.rows[r].iter().map(Cell::borrowed)
    }

    fn label(&self, r: usize) -> Option<Cow<'_, str>> {
        self.0.labels.as_ref().map(|labels| Cow::Borrowed(labels[r].as_str()))
    }

    fn key(&self) -> Option<u64> {
        Some(self.0.hash)
    }
}

/// An image that an output showed.
#[derive(Clone)]
pub(crate) struct OutputImage {
    /// The byte of the output's text that the image was shown at.
    pub(crate) at: usize,
    /// The width in points that its metadata gives.
    pub(crate) width: Option<f32>,
    /// The size in pixels that the head of the bytes gives.
    pub(crate) pixels: Option<egui::Vec2>,
    /// The hash of its bytes, taken once.
    pub(crate) hash: u64,
    /// Writes the `data:` address of its bytes in base64.
    pub(crate) source: Arc<dyn Fn() -> String + Send + Sync>,
}

impl std::fmt::Debug for OutputImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OutputImage({:x} at {})", self.hash, self.at)
    }
}

impl PartialEq for OutputImage {
    fn eq(&self, other: &Self) -> bool {
        let width = |image: &Self| image.width.map(f32::to_bits);
        (self.hash, self.at, width(self)) == (other.hash, other.at, width(other))
    }
}

impl Hash for OutputImage {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.hash, self.at, self.width.map(f32::to_bits)).hash(state);
    }
}

/// A sound or a video that an output showed, such as IPython's `Audio`.
///
/// Equality and hashing use the hash of its HTML, taken once, with the place.
#[derive(Clone)]
pub(crate) struct OutputMedia {
    pub(crate) at: usize,
    pub(crate) media: ui::Media,
    /// The address of its source, or none where its bytes are in a `data:` address.
    pub(crate) link: Option<String>,
    /// What the head of its bytes in a `data:` address names, such as its codec and length.
    pub(crate) about: Option<Arc<str>>,
    pub(crate) hash: u64,
    /// Writes the `data:` address of its bytes.
    pub(crate) source: Arc<dyn Fn() -> Option<String> + Send + Sync>,
}

impl std::fmt::Debug for OutputMedia {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OutputMedia({:?} {:x} at {})", self.media, self.hash, self.at)
    }
}

impl PartialEq for OutputMedia {
    fn eq(&self, other: &Self) -> bool {
        (self.hash, self.at) == (other.hash, other.at)
    }
}

impl Hash for OutputMedia {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.hash, self.at).hash(state);
    }
}

/// Draws the card of the output's `media` and returns the address to open where it was clicked.
///
/// A source at a web address opens in the browser, as a link of a document does.
fn draw_media(
    ui: &mut Ui,
    images: Option<&mut DocumentImages<'_>>,
    media: &OutputMedia,
) -> Option<String> {
    let (name, about) = match &media.link {
        Some(link) => {
            let state = images.map(|images| images.clip(ui.ctx(), link));
            let about = match state {
                Some(ui::code::ImageState::Media(about)) => about,
                _ => None,
            };
            (ui::code::media_name(link), about)
        }
        None => {
            let name = match media.media {
                ui::Media::Audio => "Embedded audio",
                ui::Media::Video => "Embedded video",
            };
            (name.to_string(), media.about.clone())
        }
    };
    if !ui::media_card(ui, &name, about.as_deref()).clicked() {
        return None;
    }
    let target = media.link.clone().or_else(|| (media.source)())?;
    if ui::code::web(&target) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(target));
        return None;
    }
    Some(target)
}

/// Draws the output's `image` at the width that its metadata gives.
///
/// Until an image shows, it takes only its room. One that cannot be decoded shows a hint instead.
fn draw_image(
    ui: &mut Ui,
    images: Option<&mut DocumentImages<'_>>,
    image: &OutputImage,
    room: f32,
    faded: bool,
) {
    let row = ui::theme(ui).row;
    let fit = |size: egui::Vec2| {
        let size = size * image.width.map_or(1.0, |width| width / size.x);
        size * (room.max(1.0) / size.x).min(1.0)
    };
    let planned = image.pixels.filter(|pixels| pixels.x > 0.0).map(fit);
    if let Some(size) = planned
        && !ui.is_rect_visible(egui::Rect::from_min_size(ui.cursor().min, size))
    {
        _ = ui.allocate_exact_size(size, egui::Sense::hover());
        return;
    }
    let state = images.map_or(ui::code::ImageState::Unshown, |images| {
        images.data(ui.ctx(), image.hash, &*image.source)
    });
    match state {
        ui::code::ImageState::Ready(texture, size) if size.x > 0.0 => {
            let (rect, _) = ui.allocate_exact_size(fit(size), egui::Sense::hover());
            let tint =
                if faded { egui::Color32::from_white_alpha(128) } else { egui::Color32::WHITE };
            let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            ui.painter().image(texture, rect, uv, tint);
        }
        ui::code::ImageState::Waiting => {
            _ = ui
                .allocate_exact_size(planned.unwrap_or(egui::vec2(row, row)), egui::Sense::hover())
        }
        _ => _ = ui::hint(ui, "An image that could not be decoded"),
    }
}

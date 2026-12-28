//! The vector image that a file's text describes.
//!
//! The text is SVG, or a text such as a Mermaid diagram that the row of its kind turns into SVG.

use std::path::Path;
use std::sync::Arc;

use egui::Ui;

use egui::{Key, Modifiers};

use crate::document::{Doc, Text};
use crate::media::images::{Image, ImageSelection, Marking, Svg, ToSvg, inserted};
use crate::system::work::Work;
use crate::views::image::file::ZOOMS;
use crate::views::image::{Markup, ViewState, draw_svg};
use crate::views::{Preview, PreviewCtx, PreviewState, View};
use crate::window::fit::{Fit, fit};
use crate::window::{Command, Effect};
use crate::workspace::FilePath;

/// The vector image of a text.
pub(crate) static PREVIEW: Preview = Preview {
    command: Command::ShowImage,
    glyph: ui::icon::IMAGE,
    name: "Preview",
    offers: |_| true,
    opens: |_| true,
    build: Some(|_, _| Box::<SvgImage>::default()),
};

/// The image, or why it could not be drawn.
pub type DrawnImage = Result<Image, String>;

/// The job that draws an SVG's image, and the latest image that any job drew.
struct Drawing {
    /// The scale in pixels to a point that the job draws at.
    scale: f32,
    /// The colors in which a text that is not SVG was turned into SVG.
    colors: Option<ui::Diagram>,
    /// The job that sends each image with whether it is the quick one and the marks of its SVG.
    work: Work<(DrawnImage, bool, Option<Arc<Marking>>)>,
    /// The version and path of the text that the job draws.
    text: (i32, FilePath),
    drawn: Option<DrawnImage>,
    /// Whether `drawn` is the quick image.
    quick: bool,
    /// The marks that can be written into the text that `drawn` shows, and read from it.
    ///
    /// It is none where marks cannot be written into the text.
    marking: Option<Arc<Marking>>,
    /// When the first drawing started on egui's clock.
    started_at: f64,
    /// Tells the job that the page has taken its quick image.
    #[cfg(test)]
    taken: std::sync::mpsc::Sender<()>,
}

/// The state of an SVG's image.
#[derive(Default)]
pub(crate) struct SvgImage {
    drawing: Option<Drawing>,
    pub(crate) image_view: ViewState,
    markup: Markup,
    /// The marking whose elements the sketch of `markup` lists.
    marks_source: Option<Arc<Marking>>,
    /// Whether the mark written last into the text waits to be selected until the text is drawn again.
    selects_written: bool,
}

/// The keys of an SVG that marks can be written into.
const DRAWABLE_KEYS: &[&[(Command, &str)]] =
    &[ZOOMS, super::file::MARKUP_STYLE, super::file::POINTER_TOOLS];

/// A change of the text marks the image to be drawn again.
///
/// Once drawn, the image zooms and says its facts as an image file does. Its text is drawn, so it never turns or crops.
impl PreviewState for SvgImage {
    fn stale(self: Box<Self>, _: &Doc, _: &egui::Context) -> Option<Box<dyn PreviewState>> {
        Some(self)
    }

    fn selection<'a>(&'a mut self, _: Text<'a>) -> Option<Box<dyn crate::focus::Selection + 'a>> {
        let image = self.drawing.as_mut()?.drawn.as_mut()?.as_mut().ok()?;
        Some(Box::new(ImageSelection { image, selection: &mut self.image_view.selection }))
    }

    /// Draws the image of the text of `path` off the frame.
    ///
    /// A text that is not SVG is turned into SVG in the colors of the theme, as the row of its kind says.
    fn show(&mut self, ui: &mut Ui, ctx: PreviewCtx) -> Vec<Effect> {
        let PreviewCtx { path, doc, shared, views, .. } = ctx;
        let mut markup = std::mem::take(&mut self.markup);
        markup.pickers(ui);
        // Escape lets go of the selected mark and then goes back to selecting, once any picker that it closes is closed.
        let lets_go = markup.draws() || markup.sketch.selected.is_some();
        if lets_go && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            markup.escape();
        }
        let draws = self.draws();
        let to_svg = doc.kind().and_then(|kind| kind.filetype().svg);
        let convert = to_svg.map(|to_svg| (to_svg, ui::theme(ui).diagram()));
        // An SVG zoomed past its size is drawn again at that size.
        let zoom = self.image_view.zoom.drawing_factor();
        // The shapes of the text that a click can select, from the drawing of the text before where it is redrawn.
        let marking = self.drawing.as_ref().and_then(|drawing| drawing.marking.clone());
        let relisted = match (&marking, &self.marks_source) {
            (Some(marking), Some(source)) => !Arc::ptr_eq(marking, source),
            (marking, source) => marking.is_some() != source.is_some(),
        };
        if draws && relisted {
            let elements = marking.iter().flat_map(|marking| &marking.elements);
            markup.sketch.marks = elements.map(|element| element.mark.clone()).collect();
            self.marks_source = marking.clone();
            // The text writes a new mark as the last of its root's children.
            if std::mem::take(&mut self.selects_written) {
                markup.sketch.selected = markup.sketch.marks.len().checked_sub(1);
            }
        }
        let (mut finished, mut edited) = (None, None);
        let refresh = shared.limits.refresh;
        match self.page(doc, ui.ctx(), ui.pixels_per_point() * zoom, convert, refresh) {
            Page::Drawn(Ok(image), image_view) => {
                let room = ui::image_page(ui);
                let page = room.size();
                let view = image_view;
                if let Some(by) = ui::pinch(ui, room) {
                    view.zoom.pinch(by);
                }
                markup.ready(image.size());
                let sketch = draws.then_some(&mut markup.sketch);
                view.zoom.shown_scale =
                    image.show(ui, view.zoom.scale, &mut view.selection, &mut view.start, sketch);
                fit(shared, ui, path, page, Some(Fit::Picture(image.size())));
                (finished, edited) = (markup.finished(), markup.edited());
                // A mark shows until the image of the text that it is written into is drawn.
                let changed = edited.as_ref().and_then(|(_, mark)| mark.as_ref());
                finished.iter().chain(changed).for_each(|mark| image.overlay(mark.clone()));
            }
            Page::Drawn(Err(why), _) => {
                let why = format!("Could not draw the image: {why}");
                ui.centered_and_justified(|ui| ui::hint(ui, &why));
            }
            Page::Opening(since) => super::opening(ui, since, refresh),
        }
        let text = doc.text().to_string();
        // An element is found by where it was in the text that was drawn, so only a text drawn as it is now changes.
        let drawn = self.drawing.as_ref().is_some_and(|drawing| drawing.text.0 == doc.version());
        let rewritten = (edited.zip(marking.as_ref()).filter(|_| drawn))
            .and_then(|((index, mark), marking)| marking.rewritten(&text, index, mark.as_ref()));
        let written = finished.zip(marking.as_ref());
        let inserted = written.and_then(|(mark, marking)| inserted(&text, &mark, marking.units));
        self.selects_written |= rewritten.is_none() && inserted.is_some();
        let splice = rewritten.or(inserted.map(|(at, element)| (at..at, element)));
        if let Some((range, element)) = splice {
            Text { doc, view: &mut views.text }.splice(range, &element);
        }
        self.markup = markup;
        Vec::new()
    }
}

impl View for SvgImage {
    fn status(&mut self, ui: &mut Ui) {
        if let Some(image) = self.image() {
            super::file::status(ui, image);
        }
    }

    /// Lists the keys of zoom, and the keys of drawing where marks can be written into the SVG.
    fn band_actions(&self) -> &'static [&'static [(Command, &'static str)]] {
        match (self.image().is_some(), self.draws()) {
            (false, _) => &[],
            (true, false) => &[ZOOMS],
            (true, true) => DRAWABLE_KEYS,
        }
    }

    fn key_state(&self, command: Command) -> ui::button::KeyState {
        self.markup.key_state(command)
    }

    fn runs(&self, command: Command) -> Option<bool> {
        self.image().filter(|_| command.spec().image)?;
        Some(match command {
            Command::ZoomIn => self.image_view.zoom.steps(true),
            Command::ZoomOut => self.image_view.zoom.steps(false),
            Command::ActualSize | Command::ZoomToFit => true,
            Command::Select | Command::Sketch | Command::Shape => self.draws(),
            Command::LineWidth | Command::LineColor | Command::FillColor => self.draws(),
            _ => false,
        })
    }

    fn run(&mut self, ctx: &egui::Context, command: Command, _: &str, _: &crate::window::Shared) {
        match command {
            _ if self.draws() && self.markup.run(ctx, command) => {}
            _ => super::file::zoom(&mut self.image_view.zoom, command),
        }
    }
}

impl SvgImage {
    /// Returns the drawn image, without starting the job.
    fn image(&self) -> Option<&Image> {
        self.drawing.as_ref()?.drawn.as_ref()?.as_ref().ok()
    }

    /// Whether marks can be written into its text.
    ///
    /// The text has to be SVG with a root that the editor can map points into.
    fn draws(&self) -> bool {
        self.drawing.as_ref().is_some_and(|drawing| drawing.marking.is_some())
    }
}

/// The content that the page of an SVG shows.
pub enum Page<'a> {
    /// The image or why it could not be drawn and the zoom and selection of its view.
    Drawn(&'a mut DrawnImage, &'a mut ViewState),
    /// Nothing yet, for a drawing that started at this time on egui's clock.
    Opening(f64),
}

#[cfg(test)]
thread_local! {
    /// Whether the job that draws an SVG waits after its quick image until the page has taken that image.
    pub(crate) static QUICK_WAITS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The SVG image of `doc` at `scale` pixels to a point.
///
/// It is opening until its job sends an image, and a quick image waits for `delay` in case the full one is
/// drawn by then. An image of another scale or of an older text is drawn again once the job that runs ends, and the
/// one drawn before shows until then.
impl SvgImage {
    pub fn page<'a>(
        &'a mut self,
        doc: &Doc,
        ctx: &egui::Context,
        scale: f32,
        convert: Option<(ToSvg, ui::Diagram)>,
        delay: std::time::Duration,
    ) -> Page<'a> {
        let now = ctx.input(|i| i.time);
        let svg = self;
        if let Some(drawing) = &mut svg.drawing
            && let Some((drawn, quick, marking)) = drawing.work.take().pop()
        {
            #[cfg(test)]
            if quick {
                let _ = drawing.taken.send(());
            }
            (drawing.drawn, drawing.quick, drawing.marking) = (Some(drawn), quick, marking);
        }
        let colors = convert.map(|(_, colors)| colors);
        // The format that the image's facts name is the name of the file's kind, such as "Mermaid".
        let format = doc.kind().map_or("SVG", |kind| kind.filetype().name);
        let redraw = svg.drawing.as_ref().is_none_or(|drawing| {
            let stale = drawing.text.0 != doc.version() || drawing.text.1 != doc.path();
            let changed = stale || drawing.scale != scale || drawing.colors != colors;
            drawing.work.outcome().is_some() && changed
        });
        if redraw {
            let (text, folder) =
                (doc.text().clone(), Path::new(doc.path()).parent().map(Path::to_path_buf));
            let max_side = ctx.input(|i| i.max_texture_side);
            let previous = svg.drawing.take();
            let started = previous.as_ref().map_or(now, |drawing| drawing.started_at);
            let (drawn, quick, marking) = previous.map_or((None, false, None), |drawing| {
                (drawing.drawn, drawing.quick, drawing.marking)
            });
            // Only the first drawing draws a quick image first.
            let first = drawn.is_none();
            #[cfg(test)]
            let (taken, taken_signals) = std::sync::mpsc::channel();
            #[cfg(test)]
            let taken_signals = QUICK_WAITS.get().then_some(taken_signals);
            let work = Work::start(ctx, None, move |job| {
                let folder = folder.filter(|f| f.is_dir());
                let svg = Svg::convert(&String::from(&text), folder.as_deref(), convert);
                let marking = svg.as_ref().ok().and_then(Svg::marking).cloned();
                draw_svg(svg, scale, max_side, first, |mut drawn, quick| {
                    if let Ok(image) = &mut drawn {
                        image.format = format.to_string();
                    }
                    let sent = job.send((drawn, quick, marking.clone()));
                    // A page that dropped the drawing drops its sender too, which ends the wait.
                    #[cfg(test)]
                    if quick && let Some(taken_signals) = &taken_signals {
                        let _ = taken_signals.recv();
                    }
                    sent
                });
                Ok(())
            });
            svg.drawing = Some(Drawing {
                scale,
                colors,
                work,
                text: (doc.version(), doc.path().clone()),
                drawn,
                quick,
                marking,
                started_at: started,
                #[cfg(test)]
                taken,
            });
        }
        // A drawing was started above where there was none, so the time of this one is never used.
        let Some(drawing) = svg.drawing.as_mut() else { return Page::Opening(now) };
        let early_quick = drawing.quick && now - drawing.started_at < delay.as_secs_f64();
        match &mut drawing.drawn {
            Some(drawn) if !early_quick => Page::Drawn(drawn, &mut svg.image_view),
            _ => Page::Opening(drawing.started_at),
        }
    }
}

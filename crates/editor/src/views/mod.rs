//! The state that a tab's views of a text keep.
//!
//! Each view builds its state when first shown. The state is built again once the text's version, kind or path
//! differs from the one that it was built from, so a [`Doc`] never clears a view by hand.

use crate::document::doc::line;
use crate::document::{Doc, Text, TextView};
use crate::filetype::Kind;
use crate::window::{Command, Shared};
use crate::workspace::FilePath;
use egui::Ui;

pub(crate) mod document;
pub(crate) mod file;
pub(crate) mod find;
pub(crate) mod font;
pub(crate) mod goto;
pub(crate) mod hex;
pub(crate) mod image;
#[cfg(feature = "webview")]
pub(crate) mod media;
pub(crate) mod output;
pub(crate) mod paged;
#[cfg(feature = "webview")]
pub(crate) mod pdf;
pub(crate) mod preview;
pub(crate) mod settings;
pub(crate) mod table;
#[cfg(feature = "webview")]
pub(crate) mod web;
#[cfg(not(feature = "webview"))]
#[path = "web_off.rs"]
pub(crate) mod web;

pub(crate) use file::{FileCtx, FileView, Opener};
pub(crate) use goto::{Place, Unit};
pub(crate) use output::RunOutputAction;
pub(crate) use preview::{Preview, PreviewCtx, PreviewState};

/// The view of a PDF file, or of its bytes in a build without the webview.
#[cfg(feature = "webview")]
pub(crate) const PDF: &Opener = &pdf::OPENER;
#[cfg(not(feature = "webview"))]
pub(crate) const PDF: &Opener = &hex::OPENER;

/// The view of an audio or video file, or of its bytes in a build without the webview.
#[cfg(feature = "webview")]
pub(crate) const MEDIA: &Opener = &media::OPENER;
#[cfg(not(feature = "webview"))]
pub(crate) const MEDIA: &Opener = &hex::OPENER;

/// The preview of an HTML file, or none in a build without the webview.
#[cfg(feature = "webview")]
pub(crate) const HTML: Option<&Preview> = Some(&web::html::PREVIEW);
#[cfg(not(feature = "webview"))]
pub(crate) const HTML: Option<&Preview> = None;

impl TextView {
    /// The line that its caret is on in `doc`.
    fn caret_line(&self, doc: &Doc) -> usize {
        line(doc.text(), self.selection.1)
    }

    /// The view that a tab set to `view` shows of `doc`, or none for its code.
    pub(crate) fn shows(&self, doc: &Doc, view: Option<&Preview>) -> Option<&'static Preview> {
        let pending = |shown: &Preview| {
            shown.build.is_none() && self.pending_marker == Some(self.caret_line(doc))
        };
        preview::offered(doc).filter(|shown| preview::same(Some(shown), view) && !pending(shown))
    }

    /// Lets the cells of `doc` show once the caret has left the line of the pending marker.
    pub(crate) fn release(&mut self, doc: &Doc) {
        let caret_line = self.caret_line(doc);
        self.pending_marker.take_if(|line| *line != caret_line);
    }
}

impl Text<'_> {
    /// Lets the cells show once the caret has left the line of the pending marker.
    pub(crate) fn release(&mut self) {
        self.view.release(self.doc);
    }

    /// The view that a tab set to `view` shows.
    #[cfg(test)]
    pub(crate) fn shows(&self, view: Option<&Preview>) -> Option<&'static Preview> {
        self.view.shows(self.doc, view)
    }
}

/// Types that draw a tab's view of a file.
pub(crate) trait View {
    /// Draws what the status line says of the view after the summary of its selection.
    fn status(&mut self, _: &mut Ui) {}

    /// Draws the mode of the view between the file's format and the summary of its selection.
    fn status_mode(&mut self, _: &mut Ui) {}

    /// Counts the places that Go to… moves among, and returns their unit and the caret's place with the count.
    fn places(&self) -> Option<(Unit, u64, u64)> {
        None
    }

    /// Goes to `place`, one of its [`View::places`].
    fn go(&mut self, _place: Place) {}

    /// Lists the groups of the keys that the view puts in the tab band.
    fn band_actions(&self) -> &'static [&'static [(Command, &'static str)]] {
        &[]
    }

    /// How the key of `command` in the tab band shows the state of what it does.
    fn key_state(&self, _act: Command) -> ui::button::KeyState {
        ui::button::KeyState::default()
    }

    /// Whether `command` runs on the view now.
    fn runs(&self, _act: Command) -> Option<bool> {
        None
    }

    /// Runs `command` on the view's file at `path`.
    fn run(&mut self, _ctx: &egui::Context, _act: Command, _path: &str, _shared: &Shared) {}

    /// Whether a save encodes the view's file again with a loss.
    fn reencodes(&self) -> bool {
        false
    }

    /// Whether the menu of its tab offers to copy its selection.
    fn copies(&self) -> bool {
        false
    }

    /// Copies its selection, as that menu asks.
    fn copy_selection(&mut self, _ctx: &egui::Context) {}
}

/// The version, kind and path of a text.
type PreviewKey = (i32, Option<Kind>, FilePath);

/// The state of the views of one tab's text.
#[derive(Default)]
pub(crate) struct Views {
    /// The selection and the other state of its code view.
    pub(crate) text: TextView,
    /// The searches of the find in its code or notebook.
    pub(crate) find: find::FindRuns,
    /// The images that its document, paper or notebook shows.
    pub(crate) images: crate::media::images::Images,
    pub(crate) preview: PreviewSlot,
    /// How far down the tab is scrolled.
    pub(crate) scroll: Scroll,
    /// The regions and names that [`crate::window::Root::code_editor`] last built for its code.
    pub(crate) look_cache: std::cell::RefCell<crate::window::LookCache>,
}

/// A place in a view of a text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Spot {
    /// A zero-based line of the source and a part of the way through it.
    Line(f32),
    /// A part of the way down the view from 0 to 1, for a view that does not know which lines it shows.
    Part(f32),
}

/// A view's scroll as the spot at its top.
#[derive(Default)]
pub(crate) struct Scroll {
    /// The spot at the view's top when last drawn.
    pub(crate) at: Option<Spot>,
    /// The screens, up to one, between the view's top and the view's start and between the view's bottom and end.
    pub(crate) ends: (f32, f32),
    /// The spots that would be at the view's top with the view scrolled to its start and to its end.
    pub(crate) span: Option<(Spot, Spot)>,
    /// Where the view scrolls on its next frame.
    pub(crate) target: Option<Aim>,
    /// The spot at the view's top when the tab's toggle last switched to it.
    entry_spot: Option<Spot>,
    /// Whether the next draw that reaches the target sets [`Scroll::entry_spot`].
    entry_pending: bool,
    /// The points that the view's content could scroll and the place of its top.
    range: f32,
    offset: f32,
    top: f32,
}

impl Scroll {
    /// The aim that brings another view of the text to where this one was last drawn.
    pub(crate) fn aim(&self) -> Option<Aim> {
        Some(Aim { spot: self.at?, ends: self.ends, span: self.span })
    }

    /// Carries the place over to the view that the tab's toggle shows next.
    ///
    /// The next view keeps its own place where this one still stands at its [`Scroll::entry_spot`].
    pub(crate) fn toggle_view(&mut self) {
        let at_entry = self.entry_spot.is_some() && self.entry_spot == self.at;
        self.target = if at_entry { None } else { self.aim().or(self.target) };
        (self.entry_pending, self.entry_spot) = (true, None);
    }

    /// Records where the view stands as drawn.
    pub(crate) fn record(&mut self, at: Spot, ends: (f32, f32), span: (Spot, Spot)) {
        (self.at, self.ends, self.span) = (Some(at), ends, Some(span));
        if self.entry_pending && self.target.is_none() {
            (self.entry_pending, self.entry_spot) = (false, Some(at));
        }
    }

    /// Sets the offset of `area` to bring any [`Scroll::target`] to its top.
    ///
    /// `height` finds the height on screen where a line was last drawn, none for a view that does not know it.
    /// The target of a view that was not drawn yet waits for [`Scroll::note`].
    pub(crate) fn apply(
        &mut self,
        area: egui::ScrollArea,
        height: impl Fn(f32) -> Option<f32>,
    ) -> egui::ScrollArea {
        let Some(aim) = self.target.take() else { return area };
        let (offset, top, range) = (self.offset, self.top, self.range);
        let place = |spot| match spot {
            Spot::Line(line) => height(line).map(|y| offset + y - top),
            Spot::Part(part) => Some(part * range),
        };
        match aim.place(place, (0.0, range)) {
            Some(offset) => area.vertical_scroll_offset(offset),
            None => {
                self.target = Some(aim);
                area
            }
        }
    }

    /// The points that the view was scrolled down when last drawn.
    #[cfg(test)]
    pub(crate) fn offset(&self) -> f32 {
        self.offset
    }

    /// The points that the view's content could scroll when last drawn.
    #[cfg(test)]
    pub(crate) fn range(&self) -> f32 {
        self.range
    }

    /// Notes the spot at the top of the area of `output`.
    ///
    /// A target that waited for the view's first layout draws the frame again to reach it.
    pub(crate) fn note<R>(
        &mut self,
        ctx: &egui::Context,
        output: &egui::scroll_area::ScrollAreaOutput<R>,
        line_at: impl Fn(f32) -> Option<f32>,
    ) {
        self.range = (output.content_size.y - output.inner_rect.height()).max(0.0);
        (self.offset, self.top) = (output.state.clamped_offset().y, output.inner_rect.top());
        let part = if self.range > 0.0 { self.offset / self.range } else { 0.0 };
        let at = line_at(self.top).map_or(Spot::Part(part), Spot::Line);
        let screen = output.inner_rect.height().max(1.0);
        let ends = (
            (self.offset / screen).min(1.0),
            ((self.range - self.offset) / screen).clamp(0.0, 1.0),
        );
        let spot = |y: f32, part| line_at(y).map_or(Spot::Part(part), Spot::Line);
        let start = self.top - self.offset;
        // A view that still does not know its lines never reaches the target.
        self.target.take_if(|_| line_at(self.top).is_none());
        self.record(at, ends, (spot(start, 0.0), spot(start + self.range, 1.0)));
        if self.target.is_some() {
            ctx.request_discard("a view scrolls to a line that it had not laid out");
            // The last pass of a frame is never discarded, so the next frame reaches the target.
            if !ctx.will_discard() {
                ctx.request_repaint();
            }
        }
    }
}

/// The spot that a linked view brings to its top.
///
/// The follower brings the spot to its top with two corrections. One is how far the follower misses its own start
/// with the leader at its start. The other is how far the follower misses its own end with the leader at its end.
/// Each correction fades in over the leader's last screen before that end. The two views reach their ends together,
/// and the follower's speed changes only by the small miss.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Aim {
    pub(crate) spot: Spot,
    /// The screens, up to one, between the leader's top and the leader's start and between the leader's bottom and end.
    pub(crate) ends: (f32, f32),
    /// The spots at the leader's top with the leader scrolled to its start and to its end.
    pub(crate) span: Option<(Spot, Spot)>,
}

impl Aim {
    /// Places the follower between its own `start` and `end`.
    pub(crate) fn place(
        &self,
        place: impl Fn(Spot) -> Option<f32>,
        (start, end): (f32, f32),
    ) -> Option<f32> {
        let now = place(self.spot)?;
        let span = self.span.and_then(|(first, last)| Some((place(first)?, place(last)?)));
        let (first, last) = span.unwrap_or((start, end));
        let (from_start, from_end) = (self.ends.0.clamp(0.0, 1.0), self.ends.1.clamp(0.0, 1.0));
        let placed = now - (first - start) * (1.0 - from_start) + (end - last) * (1.0 - from_end);
        Some(placed.clamp(start.min(end), start.max(end)))
    }
}

/// An aim at only `spot`, without a correction for the ends of the leader.
impl From<Spot> for Aim {
    fn from(spot: Spot) -> Aim {
        Aim { spot, ends: (1.0, 1.0), span: None }
    }
}

/// The state of the view that a text offers besides its code.
#[derive(Default)]
pub(crate) struct PreviewSlot {
    /// The text that the state was built from when the view was last shown.
    preview_key: Option<PreviewKey>,
    /// The view that the state belongs to.
    preview: Option<&'static Preview>,
    /// The state as last drawn.
    pub(crate) state: Option<Box<dyn preview::PreviewState>>,
}

impl PreviewSlot {
    /// Whether the state was built from `doc` as it is now.
    pub(crate) fn current(&self, doc: &Doc) -> bool {
        self.preview_key.as_ref().is_some_and(|(version, kind, path)| {
            *version == doc.version() && *kind == doc.kind() && *path == doc.path()
        })
    }

    /// Moves out the state of `preview` for `doc` to draw.
    ///
    /// A state built from an older `doc` keeps only what [`preview::PreviewState::stale`] keeps, or where its text only
    /// grew since, what [`preview::PreviewState::grown`] keeps.
    pub(crate) fn take(
        &mut self,
        doc: &Doc,
        preview: &'static Preview,
        ctx: &egui::Context,
    ) -> Option<Box<dyn preview::PreviewState>> {
        let same = self.preview.is_some_and(|shown| std::ptr::eq(shown, preview));
        self.preview = Some(preview);
        self.state.take_if(|_| !same);
        if !self.current(doc) {
            let key = (doc.version(), doc.kind(), doc.path().clone());
            let before = self.preview_key.replace(key);
            let grew = before.is_some_and(|(version, kind, path)| {
                kind == doc.kind() && path == doc.path() && doc.only_grew(version)
            });
            self.state = self.state.take().and_then(|state| match grew {
                true => state.grown(doc, ctx),
                false => state.stale(doc, ctx),
            });
        }
        self.state.take().or_else(|| Some(preview.build?(doc, ctx)))
    }

    /// Forgets the files that the state found in a folder whose files changed on disk.
    pub(crate) fn touched(&mut self) {
        self.state.iter_mut().for_each(|state| state.touched());
    }
}

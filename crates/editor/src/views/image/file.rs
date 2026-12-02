//! An image file in a tab, which zooms, turns, flips, crops and pastes, and writes those edits to its file on a save.

use egui::{Key, Modifiers, Ui};

use super::{Markup, ViewState};
use crate::document::doc::Stamp;
use crate::media::images::{Image, ImageSelection, Marquee};
use crate::system::clipboard::{Content, not_pasted};
use crate::views::file::{EditState, dot, downcast};
use crate::views::{FileCtx, FileView, Opener, View};
use crate::window::fit::{Fit, fit};
use crate::window::{Command, Effect, Shared, primary, thousands};

/// The opener of an image file.
pub(crate) const OPENER: Opener = Opener {
    open: |file, ctx| {
        let image = Image::read(file, ctx.max_side)?;
        Ok(Box::new(ImageFile { image, view: ViewState::default(), markup: Markup::default() }))
    },
    verb: "show",
};

/// The keys of zoom, left to right.
pub(crate) const ZOOMS: &[(Command, &str)] = &[
    (Command::ZoomOut, ui::icon::MAGNIFYING_GLASS_MINUS),
    (Command::ActualSize, ui::icon::MAGNIFYING_GLASS_ONE),
    (Command::ZoomIn, ui::icon::MAGNIFYING_GLASS_PLUS),
];

/// An image file with the state of its view.
pub(crate) struct ImageFile {
    pub(crate) image: Image,
    pub(crate) view: ViewState,
    pub(crate) markup: Markup,
}

/// The keys of an image that marks cannot be drawn on.
///
/// The band lists them from its right.
const KEYS: &[&[(Command, &str)]] = &[ZOOMS, &[(Command::RotateLeft, ui::icon::ARROW_ARC_LEFT)]];

/// The keys of an image that marks can be drawn on.
pub(crate) const DRAWABLE_KEYS: &[&[(Command, &str)]] =
    &[ZOOMS, &[(Command::RotateLeft, ui::icon::ARROW_ARC_LEFT)], MARKUP_STYLE, MARKUP_TOOLS];

/// The keys of the style of marks.
pub(crate) const MARKUP_STYLE: &[(Command, &str)] = &[
    (Command::LineWidth, ui::icon::LIST),
    (Command::LineColor, ui::icon::PAINT_BRUSH),
    (Command::FillColor, ui::icon::PAINT_BUCKET),
];

/// The tools of marks on an image that a drag can select a rectangle of. The band shows them as one switch.
pub(crate) const MARKUP_TOOLS: &[(Command, &str)] = &[
    (Command::Select, ui::icon::RECTANGLE_DASHED),
    (Command::Sketch, ui::icon::SCRIBBLE_LOOP),
    (Command::Shape, ui::icon::SHAPES),
];

/// The tools of marks on a page that selects only its marks. A pointer stands for selecting.
pub(crate) const POINTER_TOOLS: &[(Command, &str)] = &[
    (Command::Select, ui::icon::CURSOR),
    (Command::Sketch, ui::icon::SCRIBBLE_LOOP),
    (Command::Shape, ui::icon::SHAPES),
];

impl View for ImageFile {
    fn status(&mut self, ui: &mut Ui) {
        status(ui, &self.image);
    }

    /// Lists the keys of zoom and Rotate Left.
    ///
    /// The tools and the keys of the marks' style show only where marks can be drawn.
    fn band_actions(&self) -> &'static [&'static [(Command, &'static str)]] {
        match self.image.draws() {
            false => KEYS,
            true => DRAWABLE_KEYS,
        }
    }

    fn key_state(&self, command: Command) -> ui::button::KeyState {
        self.markup.key_state(command)
    }

    fn reencodes(&self) -> bool {
        self.image.reencodes()
    }

    fn runs(&self, command: Command) -> Option<bool> {
        let (image, zoom) = (&self.image, &self.view.zoom);
        Some(match command {
            Command::Save => image.dirty() && !image.saving(),
            Command::ZoomIn => zoom.steps(true),
            Command::ZoomOut => zoom.steps(false),
            Command::ActualSize | Command::ZoomToFit => true,
            Command::RotateLeft
            | Command::RotateRight
            | Command::FlipHorizontal
            | Command::FlipVertical => image.orients(),
            Command::CropToSelection => image.crops(self.view.selection.rect),
            Command::Select | Command::Sketch | Command::Shape => image.draws(),
            Command::LineWidth | Command::LineColor | Command::FillColor => image.draws(),
            _ => return None,
        })
    }

    fn run(&mut self, ctx: &egui::Context, command: Command, path: &str, _: &Shared) {
        let (image, view) = (&mut self.image, &mut self.view);
        match command {
            Command::Save => image.save(ctx, path, ctx.input(|i| i.max_texture_side)),
            Command::ActualSize | Command::ZoomToFit | Command::ZoomIn | Command::ZoomOut => {
                zoom(&mut view.zoom, command)
            }
            Command::FlipHorizontal | Command::FlipVertical => {
                view.selection.flip(image, command == Command::FlipVertical);
            }
            Command::RotateLeft | Command::RotateRight => {
                view.selection.turn(image, command == Command::RotateRight);
            }
            Command::CropToSelection => view.selection.crop(image),
            Command::Sketch | Command::Shape if image.draws() => {
                self.markup.run(ctx, command);
                view.selection.rect = None;
            }
            _ if image.draws() => _ = self.markup.run(ctx, command),
            _ => {}
        }
    }
}

impl FileView for ImageFile {
    fn show(&mut self, ui: &mut Ui, ctx: FileCtx) -> Vec<Effect> {
        let room = ui::image_page(ui);
        let page = room.size();
        if let Some(by) = ui::pinch(ui, room) {
            self.view.zoom.pinch(by);
        }
        if ctx.undo {
            undo(ui, &mut self.image, &mut self.view.selection);
        }
        let (view, markup) = (&mut self.view, &mut self.markup);
        markup.pickers(ui);
        // Escape lets go of the selected mark and then goes back to selecting, once any picker that it closes is closed.
        let lets_go = markup.draws() || markup.sketch.selected.is_some();
        if lets_go && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            markup.escape();
        }
        markup.ready(self.image.size());
        let sketch = self.image.draws().then_some(&mut markup.sketch);
        view.zoom.shown_scale =
            self.image.show(ui, view.zoom.scale, &mut view.selection, &mut view.start, sketch);
        if let Some((index, mark)) = markup.edited() {
            self.image.remark(index, mark, view.selection);
        }
        markup.finish(&mut self.image, view.selection);
        fit(ctx.shared, ui, ctx.path, page, Some(Fit::Picture(self.image.size())));
        Vec::new()
    }

    fn format(&self) -> Option<&str> {
        Some(&self.image.format)
    }

    fn selection(&mut self) -> Option<Box<dyn crate::focus::Selection + '_>> {
        let (image, selection) = (&mut self.image, &mut self.view.selection);
        Some(Box::new(ImageSelection { image, selection }))
    }

    fn changes(&self) -> Option<EditState> {
        Some(EditState { unsaved: self.image.dirty(), saving: self.image.saving() })
    }

    /// Keeps the zoom, the selection and the start of the animation of the image before it was read again.
    fn keep(&mut self, old: &dyn FileView) {
        if let Some(old) = downcast::<ImageFile>(old) {
            self.view = old.view;
            // The stroke being drawn was of the image before, so only the mode and the style carry over.
            let sketch = ui::sketch::Sketch::new(old.markup.sketch.style);
            self.markup = Markup { sketch, ..old.markup.clone() };
        }
    }

    /// Puts a copy on the clipboard once the copy is read, and takes a paste or a save once that job ends.
    fn settle(
        &mut self,
        ctx: &egui::Context,
        shared: &mut Shared,
    ) -> Option<Result<Stamp, String>> {
        let image = &mut self.image;
        if let Some(copied) = image.copied() {
            let clipboard = &shared.platform.clipboard;
            let note = copied.and_then(|pixels| {
                let (width, height) = (pixels.width() as usize, pixels.height() as usize);
                let thousands = thousands;
                let note = format!("{} × {} pixels", thousands(width), thousands(height));
                clipboard.put(ctx, Content::Image(pixels.into())).map(|()| note)
            });
            shared.toasts.push(crate::system::clipboard::copied(note));
        }
        if let Some(Err(why)) = self.view.selection.pasted(image) {
            shared.toasts.push(not_pasted(&why));
        }
        // The image read again has none of the edits that its selection's paste or rectangle were of.
        Some(image.saved()?.map(|(mut saved, stamp)| {
            image.carry_history(&mut saved);
            (*image, self.view.selection) = (saved, Marquee::default());
            stamp
        }))
    }
}

/// Runs the zoom command `command` on `zoom`.
pub(crate) fn zoom(zoom: &mut super::Zoom, command: Command) {
    match command {
        Command::ActualSize => zoom.scale = ui::Scale::Factor(1.0),
        Command::ZoomToFit => zoom.scale = ui::Scale::Fit,
        _ => zoom.step(command == Command::ZoomIn),
    }
}

/// Draws the facts of `image` in the status line after the summary of its selection.
pub(crate) fn status(ui: &mut Ui, image: &Image) {
    for fact in image.facts().iter().rev() {
        dot(ui);
        ui::hint(ui, fact);
    }
}

/// Undoes or redoes the newest edit of `image` on ⌘Z or ⇧⌘Z.
fn undo(ui: &Ui, image: &mut Image, selection: &mut Marquee) {
    let pressed =
        |modifiers| ui.input_mut(|i| ui::shortcut::consume(i, &primary(modifiers, Key::Z)));
    let redo = match (pressed(Modifiers::SHIFT), pressed(Modifiers::NONE)) {
        (true, _) => true,
        (false, true) => false,
        (false, false) => return,
    };
    selection.undo(image, redo);
}

//! An image file as decoded.
//!
//! The common raster formats are decoded off the frame by `image`, in safe Rust, and an SVG is drawn by `resvg` with its
//! text set in the system's fonts. A HEIC photo is decoded by ImageIO on macOS, and elsewhere it does not open.
//!
//! An animated GIF, WebP or PNG plays in a loop. Its frames are decoded together, and each is uploaded once it shows.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use egui::{ColorImage, Rect, TextureHandle, TextureOptions, Ui, Vec2};
use image::metadata::Orientation;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat};
use resvg::{tiny_skia, usvg};

use crate::document::History;
use crate::document::doc::{Stamp, stamp};
use crate::document::history::Edit;
use crate::focus::{Focused, Selection};
use crate::media::codecs::exif;
#[cfg(target_os = "macos")]
use crate::media::codecs::imageio;
use crate::media::is_image;
#[cfg(target_os = "macos")]
use crate::media::raster::is_heic;
use crate::system::work::Work;
use crate::system::{Clipboard, ClipboardResult, Clipping, Pixels};
use crate::window::{quantity, thousands};
use crate::workspace::FilePath;
use crate::workspace::paths::extension;

/// The most pixels that an SVG is drawn in.
const MAX_SVG_PIXELS: f32 = 64e6;

/// The most pixels that the frames of an animation may take together for it to play.
const MAX_ANIMATION_PIXELS: usize = 64_000_000;

/// The shortest delay of a frame that plays as the file gives that delay.
const SHORTEST_DELAY: Duration = Duration::from_millis(20);

/// The time that a frame plays when its file gives a delay shorter than [`SHORTEST_DELAY`].
const DEFAULT_DELAY: Duration = Duration::from_millis(100);

/// The pixels of one frame.
enum Texels {
    /// The decoded pixels until the frame that first shows them uploads them.
    Decoded(ColorImage),
    Uploaded(TextureHandle),
}

/// One frame of an image and how long it shows before the next.
struct Frame {
    texels: Texels,
    delay: Duration,
}

/// The rewrite that saves the edits of an image in its file.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Rewrite {
    /// Its pixels are oriented and encoded again in this format without loss.
    Pixels(ImageFormat),
    /// A JPEG whose EXIF takes a turn or a flip.
    ///
    /// A crop, a paste or a mark encodes its pixels again, which loses a little detail.
    Exif,
    /// A photo whose orientation ImageIO changes.
    ///
    /// A crop, a paste or a mark encodes its pixels again through ImageIO, which loses a little detail.
    #[cfg(target_os = "macos")]
    Orientation,
}

/// The source of the whole pixels of a still image.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    /// A file that `image` decodes in this format.
    Raster(ImageFormat),
    /// A HEIC photo, which the system's ImageIO decodes.
    #[cfg(target_os = "macos")]
    Heic,
}

/// The fill that a cut leaves where it takes pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Gap {
    /// Transparent pixels, in an image that has an alpha channel.
    #[default]
    Clear,
    /// Opaque pixels of this color, in an image that has no alpha channel to show a gap with.
    Fill(image::Rgba<u8>),
}

/// An image pasted on top of another.
///
/// A cut lays a paste of no pixels where the cut leaves a transparent rectangle, and a paste of the fill otherwise.
struct Paste {
    /// The pixels at their full size.
    pixels: Option<Arc<image::RgbaImage>>,
    /// The rectangle that the paste covers in the upright stored pixels of the image below.
    rect: Rect,
    /// Its texture, none where it erases.
    texels: Option<Texels>,
}

/// The selection of a view of an image.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Marquee {
    /// The rectangle selected, in the image's pixels as it shows from its top left.
    pub rect: Option<Rect>,
    /// Whether the last of the image's pastes floats.
    pub floats: bool,
}

impl Marquee {
    /// Turns `image` a quarter turn to the left or to the right where `right`.
    pub fn turn(&mut self, image: &mut Image, right: bool) {
        if image.orient(|o| o.turned(right), *self) {
            self.rect = None;
        }
    }

    /// Flips `image` left to right or top to bottom where `vertical`.
    pub fn flip(&mut self, image: &mut Image, vertical: bool) {
        if image.orient(|o| o.flipped(vertical), *self) {
            self.rect = None;
        }
    }

    /// Crops `image` to the rectangle, and then selects nothing, and no paste floats.
    pub fn crop(&mut self, image: &mut Image) {
        if image.crop(*self) {
            *self = Marquee::default();
        }
    }

    /// Floats on `image` the image that its paste read once the paste ends.
    pub fn pasted(&mut self, image: &mut Image) -> Option<Result<(), String>> {
        let pasted = image.pasted(*self);
        if let Some(Ok(())) = pasted {
            *self = Marquee { rect: None, floats: true };
        }
        pasted
    }

    /// Removes the floating paste of `image`.
    pub fn unpaste(&mut self, image: &mut Image) {
        if image.unpaste(*self) {
            self.floats = false;
        }
    }

    /// Undoes the newest edit of `image`, or redoes the newest undone edit where `redo`.
    ///
    /// The marquee becomes the selection that the step restores, where there was a step.
    pub fn undo(&mut self, image: &mut Image, redo: bool) {
        if let Some(restored) = image.undo(redo, *self) {
            *self = restored;
        }
    }
}

/// The selection of a view of `image`.
pub struct ImageSelection<'a> {
    pub image: &'a mut Image,
    pub selection: &'a mut Marquee,
}

/// A copy and a paste of an image each run off the frame.
impl Selection for ImageSelection<'_> {
    fn is_empty(&self) -> bool {
        self.image.selected(self.selection.rect).is_none()
    }

    /// Describes the size of the rectangle on the image.
    fn summary(&self) -> Option<String> {
        let rect = self.image.selected(self.selection.rect)?;
        let [width, height] = [rect.width(), rect.height()].map(|side| side as usize);
        let (width, height) = (thousands(width), thousands(height));
        Some(format!("{width} × {height} selected"))
    }

    /// Selects the whole image.
    fn select_all(&mut self) {
        if self.image.selects() {
            self.selection.rect = Some(Rect::from_min_size(egui::Pos2::ZERO, self.image.size()));
        }
    }

    fn clear(&mut self) {
        self.selection.rect = None;
    }

    fn copy(&mut self, clipping: &Clipping) -> Option<ClipboardResult> {
        if clipping.focused != Focused::Page || !self.image.selects() {
            return None;
        }
        self.image.copy(clipping.ctx, &clipping.path, self.selection.rect);
        Some(ClipboardResult::Handled)
    }

    /// Cuts the selection.
    fn cut(&mut self, clipping: &Clipping) -> Option<ClipboardResult> {
        if clipping.focused != Focused::Page || !self.image.selects() {
            return None;
        }
        let cut = self.image.cut(clipping.ctx, &clipping.path, *self.selection);
        self.selection.floats &= cut.is_err();
        Some(cut.map_or_else(ClipboardResult::Failed, |()| ClipboardResult::Handled))
    }

    /// Pastes the clipboard's image, whatever text the platform pasted.
    fn paste(&mut self, clipping: &Clipping, _: Option<&str>) -> Option<ClipboardResult> {
        if clipping.focused != Focused::Page || !self.image.pastes() {
            return None;
        }
        let max_side = clipping.ctx.input(|i| i.max_texture_side);
        self.image.paste(clipping.ctx, clipping.clipboard.clone(), max_side);
        Some(ClipboardResult::Handled)
    }
}

/// An edit of an image beyond what its file has.
enum Change {
    Orientation(ui::Orientation),
    Crop(Option<Rect>),
    /// Adds a paste on top of the others.
    Paste(Paste),
    /// Takes away the paste on top.
    Unpaste,
    /// Adds a mark on top of the others.
    Mark(ui::sketch::Mark),
    /// Takes away the mark on top.
    Unmark,
    /// Puts these marks in place of all of them, as a move, a restyle or a delete of one does.
    Marks(Vec<ui::sketch::Mark>),
}

impl Edit<Image> for Change {
    fn apply(self, image: &mut Image) -> Result<Change, Change> {
        Ok(match self {
            Change::Orientation(orientation) => {
                Change::Orientation(std::mem::replace(&mut image.orientation, orientation))
            }
            Change::Crop(crop) => Change::Crop(std::mem::replace(&mut image.crop, crop)),
            Change::Paste(paste) => {
                image.pastes.push(paste);
                Change::Unpaste
            }
            // Taking away a paste from an image of none leaves it as it is, so the edit back sets the same crop.
            Change::Unpaste => image.pastes.pop().map_or(Change::Crop(image.crop), Change::Paste),
            Change::Mark(mark) => {
                image.marks.push(mark);
                Change::Unmark
            }
            Change::Unmark => image.marks.pop().map_or(Change::Crop(image.crop), Change::Mark),
            Change::Marks(marks) => Change::Marks(std::mem::replace(&mut image.marks, marks)),
        })
    }
}

/// The changes that an image shows beyond what its file has.
///
/// The pastes and then the marks go on the image as stored once upright, and then it is cropped and oriented.
#[derive(Clone, Default)]
struct ImageEdit {
    /// The rectangle of the image's pixels as stored once upright that the image is cropped to.
    crop: Option<Rect>,
    orientation: ui::Orientation,
    /// The images pasted on the image.
    pastes: Vec<(Option<Arc<image::RgbaImage>>, Rect)>,
    /// The marks drawn over its pastes, in the upright stored pixels.
    marks: Vec<ui::sketch::Mark>,
}

impl ImageEdit {
    /// Whether it changes the pixels and not only the orientation.
    fn repaints(&self) -> bool {
        self.crop.is_some() || !self.pastes.is_empty() || !self.marks.is_empty()
    }
}

/// The orientation that shows an image as `orientation` does once the image is stored oriented by `written`.
fn relative(orientation: ui::Orientation, written: ui::Orientation) -> ui::Orientation {
    let all = (0..8).map(|n| ui::Orientation { mirrored: n >= 4, turns: n % 4 });
    all.into_iter().find(|r| r.after(written) == orientation).unwrap_or(orientation)
}

#[derive(Default)]
pub struct Image {
    /// Its frames in the order that they play.
    frames: Vec<Frame>,
    /// Its size in points.
    size: Vec2,
    /// The name of its format, such as "PNG".
    pub format: String,
    /// The size in pixels before any turn, the count of frames and the size on disk.
    facts: Vec<String>,
    /// The rewrite that saves a turn or a flip of it in its file.
    rewrite: Option<Rewrite>,
    /// The crop in the upright stored pixels until a save.
    crop: Option<Rect>,
    /// The turn and the mirroring that the image shows beyond what the file has.
    orientation: ui::Orientation,
    /// The job that writes its orientation to its file and reads the file again.
    saving: Option<Work<Result<(Image, Stamp), String>>>,
    /// The source of its whole pixels.
    source: Option<Source>,
    /// The job that decodes the pixels that it copies.
    copying: Option<Work<Result<image::RgbaImage, String>>>,
    /// The images pasted on the image.
    pastes: Vec<Paste>,
    /// What a cut leaves in its place.
    gap: Gap,
    /// The marks drawn over it and its pastes, in the upright stored pixels.
    marks: Vec<ui::sketch::Mark>,
    /// Its turns, flips, crops, pastes and marks.
    history: History<Change, Marquee>,
    /// The job that reads the image that it pastes.
    pasting: Option<(Work<Result<image::RgbaImage, String>>, usize)>,
}

impl Image {
    /// Decodes the raster image at `path`.
    ///
    /// An image with a side longer than `max_side` pixels is scaled down to it, which is the longest that egui can upload.
    pub fn read(path: &Path, max_side: usize) -> Result<Image, String> {
        let bytes = std::fs::read(path).map_err(|why| why.to_string())?;
        #[cfg(target_os = "macos")]
        if is_heic(&FilePath::from(path)) {
            return heic(&bytes, max_side);
        }
        // A decoder that panics on a malformed file ends only this read.
        std::panic::catch_unwind(|| decode(&bytes, max_side, MAX_ANIMATION_PIXELS))
            .unwrap_or_else(|_| Err("the decoder crashed".into()))
    }

    /// Reads the image at `path`.
    pub fn read_any(path: &Path, scale: f32, max_side: usize) -> Result<Image, String> {
        let name = FilePath::from(path);
        if extension(&name).is_some_and(|e| e == "svg") {
            let text = std::fs::read_to_string(path).map_err(|why| why.to_string())?;
            return Svg::parse(&text, path.parent())?.draw(scale, max_side);
        }
        match is_image(&name) {
            true => Image::read(path, max_side),
            false => Err("it is not an image that the editor shows".into()),
        }
    }

    /// Decodes the image `bytes`.
    pub fn from_bytes(bytes: &[u8], scale: f32, max_side: usize) -> Result<Image, String> {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
        if head.contains("<svg") {
            let text = std::str::from_utf8(bytes).map_err(|why| why.to_string())?;
            return Svg::parse(text, None)?.draw(scale, max_side);
        }
        // A decoder that panics on malformed bytes ends only this read.
        std::panic::catch_unwind(|| decode(bytes, max_side, MAX_ANIMATION_PIXELS))
            .unwrap_or_else(|_| Err("the decoder crashed".into()))
    }

    /// Builds an image of one frame.
    fn still(image: ColorImage, size: Vec2, format: String, facts: Vec<String>) -> Image {
        let frame = Frame { texels: Texels::Decoded(image), delay: Duration::ZERO };
        Image { frames: vec![frame], size, format, facts, gap: Gap::Clear, ..Image::default() }
    }

    /// Its size in pixels until the image is uploaded.
    #[cfg(test)]
    pub fn pixels(&self) -> Option<[usize; 2]> {
        match &self.frames[0].texels {
            Texels::Decoded(image) => Some(image.resolution()),
            Texels::Uploaded(_) => None,
        }
    }

    /// The size in points as the image shows.
    pub fn size(&self) -> Vec2 {
        let size = self.cropped_size();
        if self.orientation.sideways() { Vec2::new(size.y, size.x) } else { size }
    }

    /// Its size in points once cropped.
    fn cropped_size(&self) -> Vec2 {
        self.bounds().size()
    }

    /// Measures the rectangle of the upright stored pixels that shows.
    fn bounds(&self) -> Rect {
        self.crop.unwrap_or(Rect::from_min_size(egui::Pos2::ZERO, self.size))
    }

    /// Returns what it shows beyond what its file has.
    fn changes(&self) -> ImageEdit {
        let pastes = self.pastes.iter().map(|paste| (paste.pixels.clone(), paste.rect));
        let (crop, orientation, marks) = (self.crop, self.orientation, self.marks.clone());
        ImageEdit { crop, orientation, pastes: pastes.collect(), marks }
    }

    /// The facts that the status line shows of it.
    ///
    /// They are the size in pixels as shown, cropped and turned, then the count of frames and the size on disk.
    /// The size of its selection is the summary of [`ImageSelection`].
    ///
    /// Its first fact is always its size in pixels.
    pub fn facts(&self) -> Vec<String> {
        let mut facts = self.facts.clone();
        let changed = self.orientation.sideways() || self.crop.is_some();
        if let (true, Some(first)) = (changed, facts.first_mut()) {
            let [width, height] = [self.size().x, self.size().y].map(|side| side as usize);
            *first = format!("{} × {}", thousands(width), thousands(height));
        }
        facts
    }

    /// Clips `selection` to the image, in the pixels as shown.
    fn selected(&self, selection: Option<Rect>) -> Option<Rect> {
        let on_it = selection?.intersect(Rect::from_min_size(egui::Pos2::ZERO, self.size()));
        on_it.is_positive().then_some(on_it)
    }

    /// Whether a rectangle of it can be selected and copied.
    pub fn selects(&self) -> bool {
        self.source.is_some()
    }

    /// Copies `selection` of the image as shown, or the whole image where none.
    ///
    /// The file is decoded again at its full size. A copy that is already being decoded is not started again.
    pub fn copy(&mut self, ctx: &egui::Context, path: &str, selection: Option<Rect>) {
        let (Some(source), None) = (self.source, &self.copying) else { return };
        let (path, changes) = (PathBuf::from(path), self.changes());
        self.copying = Some(Work::start(ctx, None, move |job| {
            let read = std::fs::read(&path).map_err(|why| why.to_string()).and_then(|bytes| {
                let copy =
                    std::panic::AssertUnwindSafe(|| copied(&bytes, source, &changes, selection));
                std::panic::catch_unwind(copy).unwrap_or_else(|_| Err("the decoder crashed".into()))
            });
            job.send(read);
            Ok(())
        }));
    }

    /// The pixels that its copy decoded, or why it could not.
    pub fn copied(&mut self) -> Option<Result<image::RgbaImage, String>> {
        let ended = self.copying.as_mut()?.result("the copy ended without its pixels")?;
        self.copying = None;
        Some(ended)
    }

    /// Whether it can be turned and flipped.
    pub fn orients(&self) -> bool {
        self.rewrite.is_some() && self.saving.is_none()
    }

    /// Makes `change` as one step of its history.
    fn change(&mut self, change: Change, before: Marquee) {
        // An edit of an image always applies, so either side is the edit back.
        let back = change.apply(self).unwrap_or_else(|change| change);
        self.history.record(vec![back], before, None);
    }

    /// Turns or flips the image by `change`.
    ///
    /// Returns whether the image changed. The view drops its selection, which is of the image as it showed.
    fn orient(
        &mut self,
        change: impl FnOnce(ui::Orientation) -> ui::Orientation,
        before: Marquee,
    ) -> bool {
        let orients = self.orients();
        if orients {
            self.change(Change::Orientation(change(self.orientation)), before);
        }
        orients
    }

    /// Whether it can be cropped to `selection`.
    pub fn crops(&self, selection: Option<Rect>) -> bool {
        self.draws() && self.selected(selection).is_some() && self.saving.is_none()
    }

    /// Crops the image to the rectangle of `before`.
    ///
    /// Returns whether the image was cropped, after which the view drops the selection and the paste no longer floats.
    pub fn crop(&mut self, before: Marquee) -> bool {
        let selected = self.selected(before.rect).filter(|_| self.crops(before.rect));
        let Some(selected) = selected else { return false };
        let part = self.orientation.stored(selected, self.cropped_size());
        let origin = self.crop.map_or(Vec2::ZERO, |crop| crop.min.to_vec2());
        self.change(Change::Crop(Some(part.translate(origin))), before);
        true
    }

    /// Undoes its newest edit or redoes the newest undone edit where `redo`.
    ///
    /// `now` is the view's selection, which the step keeps to restore when it is redone or undone again. Nothing is
    /// undone while it is saved.
    pub fn undo(&mut self, redo: bool, now: Marquee) -> Option<Marquee> {
        if self.saving.is_some() {
            return None;
        }
        // The history is taken out while its edits apply to the rest of the image.
        let mut history = std::mem::take(&mut self.history);
        let restored = history.step(redo, self, now);
        self.history = history;
        restored
    }

    /// Removes its paste on top where that paste floats in `before`.
    pub fn unpaste(&mut self, before: Marquee) -> bool {
        let floats = before.floats && !self.pastes.is_empty();
        if floats {
            self.change(Change::Unpaste, before);
        }
        floats
    }

    /// Whether an image can be pasted on it.
    pub fn pastes(&self) -> bool {
        self.draws() && self.saving.is_none()
    }

    /// Pastes the image that is read from `clipboard` off the frame.
    ///
    /// The texture of the image pasted is at most `max_side` pixels on a side. A paste that is already being read is
    /// not started again.
    pub fn paste(&mut self, ctx: &egui::Context, clipboard: Clipboard, max_side: usize) {
        if !self.pastes() || self.pasting.is_some() {
            return;
        }
        let work = Work::start(ctx, None, move |job| {
            job.send(clipboard.image().and_then(image::RgbaImage::try_from));
            Ok(())
        });
        self.pasting = Some((work, max_side));
    }

    /// Places the image that its paste read once the paste ends.
    ///
    /// The image lies with its top left at the rectangle of `before`, the view's selection, or else at the center.
    /// After it is placed, the view drops its selection and the paste floats.
    pub fn pasted(&mut self, before: Marquee) -> Option<Result<(), String>> {
        let (work, max_side) = self.pasting.as_mut()?;
        let max_side = *max_side;
        let ended = work.result("the paste ended without an image")?;
        self.pasting = None;
        Some(ended.map(|pixels| self.place(pixels, max_side, before)))
    }

    /// Places `pixels` on it, as [`Image::pasted`] says.
    fn place(&mut self, pixels: image::RgbaImage, max_side: usize, before: Marquee) {
        let size = Vec2::new(pixels.width() as f32, pixels.height() as f32);
        let center = ((self.size() - size) / 2.0).round().to_pos2();
        let at = self.selected(before.rect).map_or(center, |selection| selection.min);
        let bounds = self.bounds();
        let rect = Rect::from_min_size(at, size);
        let rect = self.orientation.stored(rect, bounds.size()).translate(bounds.min.to_vec2());
        let pixels =
            unoriented_image(DynamicImage::ImageRgba8(pixels), self.orientation).into_rgba8();
        let image = DynamicImage::ImageRgba8(pixels.clone());
        let texels = Texels::Decoded(texels(image, Orientation::NoTransforms, max_side));
        let texels = Some(texels);
        self.change(Change::Paste(Paste { pixels: Some(Arc::new(pixels)), rect, texels }), before);
    }

    /// Whether a copy of it is being decoded.
    #[cfg(test)]
    pub fn copying(&self) -> bool {
        self.copying.is_some()
    }

    /// Copies the rectangle of `before` off the frame and leaves its [`Gap`] there.
    ///
    /// The copy is of the image before the cut, and an undo takes the cut back. Returns why the cut failed, where:
    ///
    ///   - nothing is selected;
    ///   - the image cannot be written without a loss;
    ///   - an earlier copy is still running.
    pub fn cut(&mut self, ctx: &egui::Context, path: &str, before: Marquee) -> Result<(), String> {
        let selected = self.selected(before.rect).ok_or("nothing is selected")?;
        if !self.pastes() {
            return Err("the editor cannot save this kind of image".into());
        }
        if self.copying.is_some() {
            return Err("an earlier copy is still running".into());
        }
        self.copy(ctx, path, Some(selected));
        let bounds = self.bounds();
        let rect = self.orientation.stored(selected, bounds.size()).translate(bounds.min.to_vec2());
        let paste = match self.gap {
            Gap::Clear => Paste { pixels: None, rect, texels: None },
            Gap::Fill(color) => {
                let [width, height] = [rect.width(), rect.height()].map(|side| side.round() as u32);
                let pixels = image::RgbaImage::from_pixel(width.max(1), height.max(1), color);
                let image = DynamicImage::ImageRgba8(pixels.clone());
                let max_side = ctx.input(|i| i.max_texture_side);
                let texels = Texels::Decoded(texels(image, Orientation::NoTransforms, max_side));
                Paste { pixels: Some(Arc::new(pixels)), rect, texels: Some(texels) }
            }
        };
        self.change(Change::Paste(paste), before);
        Ok(())
    }

    /// Whether a paste on it is being read.
    #[cfg(test)]
    pub fn pasting(&self) -> bool {
        self.pasting.is_some()
    }

    /// Returns where the floating paste on top lies in the pixels as shown.
    #[cfg(test)]
    pub fn floating(&self, floats: bool) -> Option<Rect> {
        let paste = self.pastes.last().filter(|_| floats)?;
        let bounds = self.bounds();
        Some(self.orientation.oriented(paste.rect.translate(-bounds.min.to_vec2()), bounds.size()))
    }

    /// Whether it shows a crop, turns, flips, pastes or marks that its file does not have.
    pub fn dirty(&self) -> bool {
        self.crop.is_some()
            || self.orientation != ui::Orientation::default()
            || !self.pastes.is_empty()
            || !self.marks.is_empty()
    }

    /// Whether a save can write a crop, a paste or a mark into the image's pixels.
    pub fn draws(&self) -> bool {
        self.rewrite.is_some() && self.source.is_some()
    }

    /// Whether a save encodes its pixels again with a loss.
    pub fn reencodes(&self) -> bool {
        let lossless = matches!(self.rewrite, Some(Rewrite::Pixels(_)) | None);
        !lossless && self.changes().repaints()
    }

    /// Draws `shape` on the image in `style`.
    ///
    /// The points of `shape` are in the pixels of the image as the image shows.
    pub fn mark(&mut self, shape: &ui::sketch::Shape, style: ui::sketch::Style, before: Marquee) {
        if !self.draws() || self.saving() {
            return;
        }
        let (orientation, bounds) = (self.orientation, self.bounds());
        let stored =
            |p: egui::Pos2| orientation.stored_point(p, bounds.size()) + bounds.min.to_vec2();
        self.change(Change::Mark(ui::sketch::Mark { shape: shape.map(stored), style }), before);
    }

    /// Puts `mark` in place of the mark at `index` of those not yet saved, or deletes that mark where `mark` is none.
    ///
    /// The mark is in the points that the image shows.
    pub fn remark(&mut self, index: usize, mark: Option<ui::sketch::Mark>, before: Marquee) {
        if !self.draws() || self.saving() || index >= self.marks.len() {
            return;
        }
        let (orientation, bounds) = (self.orientation, self.bounds());
        let stored =
            |p: egui::Pos2| orientation.stored_point(p, bounds.size()) + bounds.min.to_vec2();
        let mut marks = self.marks.clone();
        match mark {
            Some(mark) => marks[index] = ui::sketch::Mark { shape: mark.shape.map(stored), ..mark },
            None => _ = marks.remove(index),
        }
        self.change(Change::Marks(marks), before);
    }

    /// Shows `mark` over the image until the image is drawn again.
    ///
    /// The mark is in the points that the image shows, and a save never writes it.
    pub fn overlay(&mut self, mark: ui::sketch::Mark) {
        self.marks.push(mark);
    }

    /// Counts the marks drawn on the image since the file was read.
    #[cfg(test)]
    pub fn marks(&self) -> usize {
        self.marks.len()
    }

    /// Whether its orientation is being written to its file.
    pub fn saving(&self) -> bool {
        self.saving.is_some()
    }

    /// Writes the edits of the image to `path` off the frame and reads the file again.
    pub fn save(&mut self, ctx: &egui::Context, path: &str, max_side: usize) {
        let (Some(rewrite), false) = (self.rewrite, self.saving()) else { return };
        let (path, changes) = (PathBuf::from(path), self.changes());
        self.saving = Some(Work::start(ctx, None, move |job| {
            let read = write_oriented(&path, rewrite, &changes).and_then(|()| {
                let stamp = stamp(&path);
                Image::read(&path, max_side).map(|image| (image, stamp))
            });
            job.send(read);
            Ok(())
        }));
    }

    /// Moves its history to `saved` where every edit of the history is a turn or a flip.
    pub fn carry_history(&mut self, saved: &mut Image) {
        let orients = |change: &mut Change| matches!(change, Change::Orientation(_));
        if self.changes().repaints() || !self.history.edits_mut().all(orients) {
            return;
        }
        let written = self.orientation;
        for change in self.history.edits_mut() {
            if let Change::Orientation(orientation) = change {
                *orientation = relative(*orientation, written);
            }
        }
        saved.history = std::mem::take(&mut self.history);
    }

    /// The image that its save read again with the stamp of its file, or why the save failed.
    pub fn saved(&mut self) -> Option<Result<(Image, Stamp), String>> {
        let ended = self.saving.as_mut()?.result("the save ended without writing the file")?;
        self.saving = None;
        Some(ended)
    }

    /// Counts the bytes of its decoded and uploaded pixels.
    pub fn bytes(&self) -> usize {
        let pixels = |frame: &Frame| match &frame.texels {
            Texels::Decoded(image) => image.resolution()[0] * image.resolution()[1],
            Texels::Uploaded(texture) => texture.resolution()[0] * texture.resolution()[1],
        };
        self.frames.iter().map(pixels).sum::<usize>() * 4
    }

    /// Uploads the frame that shows now, once, and returns its texture.
    ///
    /// An animation plays from `start`, which the first frame shown sets, and asks for a frame when the next is due.
    pub fn texture(
        &mut self,
        ctx: &egui::Context,
        start: &mut Option<f64>,
    ) -> Option<&TextureHandle> {
        let now = ctx.input(|input| input.time);
        let start = *start.get_or_insert(now);
        let (index, left) = playing(self.frames.iter().map(|frame| frame.delay), now - start);
        if let Some(left) = left {
            ctx.request_repaint_after(left);
        }
        let frame = &mut self.frames[index];
        if let Texels::Decoded(image) = &mut frame.texels {
            let image = std::mem::take(image);
            let texture = ctx.load_texture("image", image, TextureOptions::LINEAR);
            frame.texels = Texels::Uploaded(texture);
        }
        match &frame.texels {
            Texels::Uploaded(texture) => Some(texture),
            Texels::Decoded(_) => None,
        }
    }

    /// Shows the image in the page and returns the scale of the drawing.
    ///
    /// An animation shows the frame that is due, timed from `start`, which the first frame shown sets. It asks for a
    /// repaint when the next frame is due. A frame is uploaded the first time that it shows.
    ///
    /// A drag across a still raster image selects a rectangle of it, which Escape drops. A drag that starts on its
    /// paste that floats moves the paste, which Delete takes away. A drag draws a stroke of `sketch` where given.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        scale: ui::Scale,
        selection: &mut Marquee,
        start: &mut Option<f64>,
        sketch: Option<&mut ui::sketch::Sketch>,
    ) -> f32 {
        if selection.rect.is_some()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            selection.rect = None;
        }
        let deletes = |i: &mut egui::InputState| {
            [egui::Key::Backspace, egui::Key::Delete]
                .into_iter()
                .any(|key| i.consume_key(egui::Modifiers::NONE, key))
        };
        if selection.floats && ui.input_mut(deletes) {
            selection.unpaste(self);
        }
        let (size, orientation, bounds) = (self.size(), self.orientation, self.bounds());
        // Each paste shows only where it lies on the part of the image that shows.
        let mut layers = Vec::new();
        for paste in &mut self.pastes {
            if let Some(Texels::Decoded(image)) = &mut paste.texels {
                let image = std::mem::take(image);
                let texture = ui.ctx().load_texture("pasted", image, TextureOptions::LINEAR);
                paste.texels = Some(Texels::Uploaded(texture));
            }
            let texture = match &paste.texels {
                Some(Texels::Uploaded(texture)) => Some(texture.id()),
                Some(Texels::Decoded(_)) => continue,
                None => None,
            };
            let visible = paste.rect.intersect(bounds);
            if !visible.is_positive() {
                continue;
            }
            let fraction = |p: egui::Pos2| ((p - paste.rect.min) / paste.rect.size()).to_pos2();
            let part = Rect::from_min_max(fraction(visible.min), fraction(visible.max));
            let rect =
                orientation.oriented(visible.translate(-bounds.min.to_vec2()), bounds.size());
            layers.push(ui::Layer { texture, rect, part });
        }
        let to_view =
            |rect: Rect| orientation.oriented(rect.translate(-bounds.min.to_vec2()), bounds.size());
        let mut floating =
            self.pastes.last().filter(|_| selection.floats).map(|paste| to_view(paste.rect));
        let before = floating;
        let texture = self.texture(ui.ctx(), start).cloned();
        let whole = Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(1.0));
        let part = self.crop.map_or(whole, |crop| {
            Rect::from_min_max(
                (crop.min.to_vec2() / self.size).to_pos2(),
                (crop.max.to_vec2() / self.size).to_pos2(),
            )
        });
        let shown =
            |p: egui::Pos2| orientation.oriented_point(p - bounds.min.to_vec2(), bounds.size());
        let mut marks: Vec<ui::sketch::Mark> = (self.marks.iter())
            .map(|mark| ui::sketch::Mark { shape: mark.shape.map(shown), style: mark.style })
            .collect();
        // The marks of an image with a source are its own, so a click selects among them.
        let mut sketch = sketch;
        if let Some(sketch) = sketch.as_deref_mut().filter(|_| self.source.is_some()) {
            sketch.marks = marks.clone();
            if let Some(grabbed) = sketch.grabbed() {
                // The sketch draws the mark that a drag holds where the drag takes it.
                marks.remove(grabbed);
            }
        }
        let layers = &layers;
        let raster = ui::Raster {
            texture: texture.as_ref(),
            size,
            part,
            orientation,
            layers,
            marks: &marks,
        };
        // An image without a source of its own, such as an SVG's, takes only a sketch, whose marks its text keeps.
        let edits = match (self.source.is_some(), sketch) {
            (true, sketch) => Some(ui::Edits {
                selection: &mut selection.rect,
                floating: floating.as_mut(),
                sketch,
                marquee: true,
            }),
            (false, Some(sketch)) => Some(ui::Edits {
                selection: &mut selection.rect,
                floating: None,
                sketch: Some(sketch),
                marquee: false,
            }),
            (false, None) => None,
        };
        let shown_scale = ui::image(ui, &raster, scale, edits);
        if let (Some(moved), Some(paste)) =
            (floating.filter(|_| floating != before), self.pastes.last_mut())
        {
            paste.rect = orientation.stored(moved, bounds.size()).translate(bounds.min.to_vec2());
        }
        shown_scale
    }
}

/// Turns a text that describes a vector image into SVG, in the colors of a diagram.
pub type ToSvg = fn(&str, &ui::Diagram) -> Result<String, String>;

/// An SVG as parsed.
pub struct Svg {
    tree: usvg::Tree,
    /// The marks that can be written into the SVG, and read from it.
    marking: Option<Arc<marks::Marking>>,
}

impl Svg {
    /// Parses the SVG `text`, finding the files that it names in `folder`.
    pub fn parse(text: &str, folder: Option<&Path>) -> Result<Svg, String> {
        let options = usvg::Options {
            resources_dir: folder.map(Path::to_path_buf),
            ..usvg::Options::default()
        };
        let resolvers = usvg::Resolvers { font: &*FONTS, ..usvg::Resolvers::default() };
        // Each child of the root that can move has an id, so that the tree finds the child's outline.
        let text_with_ids = marks::with_ids(text);
        let tree =
            usvg::Tree::from_str(text_with_ids.as_deref().unwrap_or(text), &options, &resolvers)
                .map_err(|why| why.to_string())?;
        let marking = marks::Marking::read(text, &tree).map(Arc::new);
        Ok(Svg { tree, marking })
    }

    /// The marks that can be written into the SVG, and read from it.
    ///
    /// An SVG turned from another text has none, since a mark can only be written into the file's own SVG.
    pub fn marking(&self) -> Option<&Arc<Marking>> {
        self.marking.as_ref()
    }

    /// Parses `text` as SVG.
    pub fn convert(
        text: &str,
        folder: Option<&Path>,
        convert: Option<(ToSvg, ui::Diagram)>,
    ) -> Result<Svg, String> {
        match convert {
            Some((to_svg, colors)) => {
                let svg = Svg::parse(&to_svg(text, &colors)?, folder)?;
                Ok(Svg { marking: None, ..svg })
            }
            None => Svg::parse(text, folder),
        }
    }

    /// Draws it at `scale` pixels to a point, and no longer on a side than `max_side` pixels.
    pub fn draw(&self, scale: f32, max_side: usize) -> Result<Image, String> {
        let size = Vec2::new(self.tree.size().width(), self.tree.size().height());
        let longest = size.max_elem().max(1.0);
        let scale =
            scale.min(max_side as f32 / longest).min((MAX_SVG_PIXELS / size.x / size.y).sqrt());
        let [width, height] = [size.x, size.y].map(|side| (side * scale).ceil().max(1.0) as u32);
        let mut pixmap = tiny_skia::Pixmap::new(width, height)
            .ok_or_else(|| format!("it is {width} × {height} pixels, too large to draw"))?;
        let transform = tiny_skia::Transform::from_scale(
            width as f32 / size.x.max(f32::MIN_POSITIVE),
            height as f32 / size.y.max(f32::MIN_POSITIVE),
        );
        resvg::render(&self.tree, transform, &mut pixmap.as_mut());
        let pixels = [width as usize, height as usize];
        let image = ColorImage::from_rgba_premultiplied(pixels, pixmap.data());
        let [across, down] = [size.x, size.y].map(|side| thousands(side.round() as usize));
        let facts = vec![format!("{across} × {down}")];
        Ok(Image::still(image, size, "SVG".into(), facts))
    }
}

/// Finds the frame that shows `elapsed` seconds into a loop of `delays`.
///
/// An image of one frame always shows it and has no time left to wait.
fn playing(
    delays: impl ExactSizeIterator<Item = Duration> + Clone,
    elapsed: f64,
) -> (usize, Option<Duration>) {
    let period: f64 = delays.clone().map(|delay| delay.as_secs_f64()).sum();
    if delays.len() < 2 || period <= 0.0 {
        return (0, None);
    }
    let mut into = elapsed.max(0.0) % period;
    let mut last = 0;
    for (index, delay) in delays.enumerate() {
        let delay = delay.as_secs_f64();
        if into < delay {
            return (index, Some(Duration::from_secs_f64(delay - into)));
        }
        into -= delay;
        last = index;
    }
    // Rounding can leave `into` a hair past the sum of the delays, which is the end of the last frame.
    (last, Some(Duration::ZERO))
}

/// Decodes the raster image `bytes`.
fn decode(bytes: &[u8], max_side: usize, max_pixels: usize) -> Result<Image, String> {
    let reader = image::ImageReader::new(Cursor::new(bytes));
    let reader = reader.with_guessed_format().map_err(|why| why.to_string())?;
    let format = reader.format().ok_or("its format is not one that the editor decodes")?;
    let mut decoder = reader.into_decoder().map_err(|why| why.to_string())?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let (width, height) = decoder.dimensions();
    let gap = match decoder.color_type().has_alpha() {
        true => Gap::Clear,
        false => Gap::Fill(background(bytes).unwrap_or(image::Rgba([255; 4]))),
    };
    let mut frames = match animation(bytes, format).map_err(|why| why.to_string())? {
        Some(animation) => playable(animation, orientation, max_side, max_pixels)?,
        None => Vec::new(),
    };
    if frames.is_empty() {
        let image = DynamicImage::from_decoder(decoder).map_err(|why| why.to_string())?;
        frames.push(Frame {
            texels: Texels::Decoded(texels(image, orientation, max_side)),
            delay: Duration::ZERO,
        });
    }
    let (width, height) = match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (height, width),
        _ => (width, height),
    };
    let size = Vec2::new(width as f32, height as f32);
    let mut facts = vec![format!("{} × {}", thousands(width as usize), thousands(height as usize))];
    if frames.len() > 1 {
        facts.push(format!("{} frames", thousands(frames.len())));
    }
    facts.push(on_disk(bytes.len()));
    // An animated GIF or PNG would be written again as only its first frame, so only a still one is rewritten.
    let rewrite = match format {
        ImageFormat::Png | ImageFormat::Bmp | ImageFormat::Tiff | ImageFormat::Gif
            if frames.len() == 1 =>
        {
            Some(Rewrite::Pixels(format))
        }
        ImageFormat::Jpeg => Some(Rewrite::Exif),
        _ => None,
    };
    let source = (frames.len() == 1).then_some(Source::Raster(format));
    let format = name(format);
    Ok(Image { frames, size, format, facts, rewrite, source, gap, ..Image::default() })
}

/// The background color that the bKGD chunk of the PNG `bytes` names.
///
/// A sample deeper than 8 bits keeps its high byte, and a shallower gray is scaled up to 8 bits.
fn background(bytes: &[u8]) -> Option<image::Rgba<u8>> {
    let mut rest = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let (mut header, mut palette) = (None, None);
    while rest.len() >= 12 {
        let length = u32::from_be_bytes(rest[..4].try_into().ok()?) as usize;
        let (kind, data) = (&rest[4..8], rest.get(8..8 + length)?);
        match kind {
            b"IHDR" => header = Some((*data.get(8)?, *data.get(9)?)),
            b"PLTE" => palette = Some(data),
            b"bKGD" => {
                let (depth, color) = header?;
                let sample = |k: usize| -> Option<u8> {
                    let value = u16::from_be_bytes([*data.get(2 * k)?, *data.get(2 * k + 1)?]);
                    match depth {
                        16 => Some((value >> 8) as u8),
                        8 => u8::try_from(value).ok(),
                        _ => Some((u32::from(value) * 255 / ((1u32 << depth) - 1)) as u8),
                    }
                };
                let rgb: [u8; 3] = match color {
                    0 => [sample(0)?; 3],
                    2 => [sample(0)?, sample(1)?, sample(2)?],
                    3 => {
                        let at = 3 * usize::from(*data.first()?);
                        palette?.get(at..at + 3)?.try_into().ok()?
                    }
                    _ => return None,
                };
                return Some(image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
            }
            b"IDAT" | b"IEND" => return None,
            _ => {}
        }
        rest = rest.get(12 + length..)?;
    }
    None
}

/// Writes `changes` to the file at `path` by `rewrite`.
///
/// A JPEG or a photo that only turns or flips keeps its pixels, and only its orientation changes.
///
/// The oriented file is first written to a temporary file in the same folder and renamed over the file, so a failed
/// write leaves the file as it was.
fn write_oriented(path: &Path, rewrite: Rewrite, changes: &ImageEdit) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|why| why.to_string())?;
    let orientation = changes.orientation;
    let turned = match rewrite {
        Rewrite::Pixels(format) => {
            let encode = std::panic::AssertUnwindSafe(|| oriented_pixels(&bytes, format, changes));
            std::panic::catch_unwind(encode)
                .unwrap_or_else(|_| Err("the decoder or encoder crashed".into()))?
        }
        Rewrite::Exif if changes.repaints() => {
            let encode = std::panic::AssertUnwindSafe(|| reencoded(&bytes, changes));
            std::panic::catch_unwind(encode)
                .unwrap_or_else(|_| Err("the decoder or encoder crashed".into()))?
        }
        Rewrite::Exif => exif::oriented(&bytes, orientation)?,
        #[cfg(target_os = "macos")]
        Rewrite::Orientation if changes.repaints() => {
            imageio::encoded(&bytes, &changed(heic_pixels(&bytes)?, changes)?.into_rgba8())?
        }
        #[cfg(target_os = "macos")]
        Rewrite::Orientation => imageio::oriented(&bytes, orientation)?,
    };
    crate::media::replace(path, &turned)
}

/// Turns the image `bytes` of `format` upright by its EXIF orientation, applies `changes` and encodes the result again.
fn oriented_pixels(
    bytes: &[u8],
    format: ImageFormat,
    changes: &ImageEdit,
) -> Result<Vec<u8>, String> {
    let image = changed(upright(bytes, format)?, changes)?;
    // PNG and TIFF keep a depth of 16 bits, and the other formats are written in 8.
    let image = match format {
        ImageFormat::Png | ImageFormat::Tiff => image,
        _ => DynamicImage::ImageRgba8(image.to_rgba8()),
    };
    let mut encoded = Cursor::new(Vec::new());
    image.write_to(&mut encoded, format).map_err(|why| why.to_string())?;
    Ok(encoded.into_inner())
}

/// The quality from 1 to 100 that a JPEG is encoded again at.
const JPEG_QUALITY: u8 = 92;

/// Turns the JPEG `bytes` upright, applies `changes` and encodes the result again with the photo's metadata.
fn reencoded(bytes: &[u8], changes: &ImageEdit) -> Result<Vec<u8>, String> {
    let image = changed(upright(bytes, ImageFormat::Jpeg)?, changes)?.into_rgb8();
    let mut encoded = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, JPEG_QUALITY);
    image.write_with_encoder(encoder).map_err(|why| why.to_string())?;
    exif::carried(&encoded, bytes)
}

/// Decodes the image `bytes` of `format` at its full size.
fn upright(bytes: &[u8], format: ImageFormat) -> Result<DynamicImage, String> {
    let reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut decoder = reader.into_decoder().map_err(|why| why.to_string())?;
    let stored = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(|why| why.to_string())?;
    image.apply_orientation(stored);
    Ok(image)
}

/// `image` with `changes` pasted on it.
fn changed(image: DynamicImage, changes: &ImageEdit) -> Result<DynamicImage, String> {
    let image = pasted_on(image, &changes.pastes);
    let image = match marks::drawn(&changes.marks, image.width(), image.height())? {
        Some(drawn) => {
            let whole = Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(image.width() as f32, image.height() as f32),
            );
            pasted_on(image, &[(Some(Arc::new(drawn)), whole)])
        }
        None => image,
    };
    Ok(oriented_image(cropped(image, changes.crop)?, changes.orientation))
}

/// `image` with each of `pastes` laid on it in place.
///
/// A paste of no pixels makes its rectangle transparent. An image of 16 bits a channel keeps them, and any other is
/// pasted on in 8.
fn pasted_on(
    image: DynamicImage,
    pastes: &[(Option<Arc<image::RgbaImage>>, Rect)],
) -> DynamicImage {
    if pastes.is_empty() {
        return image;
    }
    let at = |rect: &Rect| (rect.min.x.round() as i64, rect.min.y.round() as i64);
    let color = image.color();
    if color.bytes_per_pixel() > color.channel_count() {
        let mut base = image.into_rgba16();
        for (pixels, rect) in pastes {
            let Some(pixels) = pixels else {
                erase(&mut base, rect);
                continue;
            };
            let pixels = DynamicImage::ImageRgba8(pixels.as_ref().clone()).into_rgba16();
            let (x, y) = at(rect);
            image::imageops::overlay(&mut base, &pixels, x, y);
        }
        return DynamicImage::ImageRgba16(base);
    }
    let mut base = image.into_rgba8();
    for (pixels, rect) in pastes {
        let Some(pixels) = pixels else {
            erase(&mut base, rect);
            continue;
        };
        let (x, y) = at(rect);
        image::imageops::overlay(&mut base, pixels.as_ref(), x, y);
    }
    DynamicImage::ImageRgba8(base)
}

/// Clears `image` to transparent within `rect`, leaving out the part of `rect` past its edges.
fn erase<P: image::Pixel>(image: &mut image::ImageBuffer<P, Vec<P::Subpixel>>, rect: &Rect) {
    let side = |at: f32, limit: u32| (at.round().max(0.0) as u32).min(limit);
    let (width, height) = image.dimensions();
    let (left, right) = (side(rect.min.x, width), side(rect.max.x, width));
    let (top, bottom) = (side(rect.min.y, height), side(rect.max.y, height));
    for y in top..bottom {
        for x in left..right {
            image
                .get_pixel_mut(x, y)
                .channels_mut()
                .fill(<P::Subpixel as image::Primitive>::DEFAULT_MIN_VALUE);
        }
    }
}

/// Crops `image` to `crop`, or keeps all of it where none.
///
/// The part of the crop past the image's edge is left out, and a crop wholly past it is an error.
fn cropped(image: DynamicImage, crop: Option<Rect>) -> Result<DynamicImage, String> {
    let Some(crop) = crop else { return Ok(image) };
    let size = Vec2::new(image.width() as f32, image.height() as f32);
    let part = crop.intersect(Rect::from_min_size(egui::Pos2::ZERO, size));
    if !part.is_positive() {
        return Err("its selection is past its edge".into());
    }
    let [x, y, width, height] =
        [part.min.x, part.min.y, part.width(), part.height()].map(|side| side.round() as u32);
    Ok(image.crop_imm(x, y, width, height))
}

/// `image` as stored before `orientation`.
fn unoriented_image(mut image: DynamicImage, orientation: ui::Orientation) -> DynamicImage {
    for _ in 0..orientation.turns % 4 {
        image = image.rotate90();
    }
    if orientation.mirrored {
        image = image.fliph();
    }
    image
}

/// `image` mirrored and turned as `orientation` says.
fn oriented_image(mut image: DynamicImage, orientation: ui::Orientation) -> DynamicImage {
    if orientation.mirrored {
        image = image.fliph();
    }
    for _ in 0..orientation.turns % 4 {
        image = image.rotate270();
    }
    image
}

/// Copies the pixels of `selection` from the image `bytes`.
///
/// The image is turned upright and changed by `changes` before the selection is taken.
/// The selection is in the pixels of the image as shown, and any part past the image's edge is left out.
fn copied(
    bytes: &[u8],
    source: Source,
    changes: &ImageEdit,
    selection: Option<Rect>,
) -> Result<image::RgbaImage, String> {
    let image = match source {
        Source::Raster(format) => upright(bytes, format)?,
        #[cfg(target_os = "macos")]
        Source::Heic => heic_pixels(bytes)?,
    };
    Ok(cropped(changed(image, changes)?, selection)?.into_rgba8())
}

/// Decodes the HEIC photo `bytes` upright at its full size through the system.
#[cfg(target_os = "macos")]
fn heic_pixels(bytes: &[u8]) -> Result<DynamicImage, String> {
    let (pixels, _) = imageio::decode(bytes, usize::MAX)?;
    let [width, height] = pixels.resolution().map(|side| side as u32);
    let rgba = pixels.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    let image = image::RgbaImage::from_raw(width, height, rgba);
    Ok(DynamicImage::ImageRgba8(image.ok_or("the pixels do not match the size of the image")?))
}

/// Decodes the HEIC photo `bytes` through the system.
#[cfg(target_os = "macos")]
fn heic(bytes: &[u8], max_side: usize) -> Result<Image, String> {
    let (image, [width, height]) = imageio::decode(bytes, max_side)?;
    let size = Vec2::new(width as f32, height as f32);
    let facts = vec![format!("{} × {}", thousands(width), thousands(height)), on_disk(bytes.len())];
    let image = Image::still(image, size, "HEIC".into(), facts);
    Ok(Image { rewrite: Some(Rewrite::Orientation), source: Some(Source::Heic), ..image })
}

/// Reads the frames of `bytes` if the image is a GIF or animated.
fn animation(bytes: &[u8], format: ImageFormat) -> image::ImageResult<Option<image::Frames<'_>>> {
    Ok(match format {
        ImageFormat::Gif => {
            Some(image::codecs::gif::GifDecoder::new(Cursor::new(bytes))?.into_frames())
        }
        ImageFormat::WebP => {
            let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))?;
            decoder.has_animation().then(|| decoder.into_frames())
        }
        ImageFormat::Png => {
            let decoder = image::codecs::png::PngDecoder::new(Cursor::new(bytes))?;
            if decoder.is_apng()? { Some(decoder.apng()?.into_frames()) } else { None }
        }
        _ => None,
    })
}

/// Decodes the frames of `animation`, turned by `orientation`, or none if they take more than `max_pixels` together.
fn playable(
    animation: image::Frames<'_>,
    orientation: Orientation,
    max_side: usize,
    max_pixels: usize,
) -> Result<Vec<Frame>, String> {
    let mut frames = Vec::new();
    let mut pixels = 0;
    for frame in animation {
        let frame = frame.map_err(|why| why.to_string())?;
        let delay = Duration::from(frame.delay());
        let delay = if delay < SHORTEST_DELAY { DEFAULT_DELAY } else { delay };
        let image = texels(DynamicImage::ImageRgba8(frame.into_buffer()), orientation, max_side);
        pixels += image.pixels().len();
        if pixels > max_pixels {
            return Ok(Vec::new());
        }
        frames.push(Frame { texels: Texels::Decoded(image), delay });
    }
    Ok(frames)
}

/// `image` turned by `orientation` and scaled down to `max_side` pixels on its longer side.
fn texels(mut image: DynamicImage, orientation: Orientation, max_side: usize) -> ColorImage {
    image.apply_orientation(orientation);
    let (width, height) = (image.width(), image.height());
    let longest = width.max(height) as usize;
    if longest > max_side {
        let scale = max_side as f64 / longest as f64;
        let side = |s: u32| ((f64::from(s) * scale).floor() as u32).max(1);
        image =
            image.resize_exact(side(width), side(height), image::imageops::FilterType::Triangle);
    }
    let rgba = image.into_rgba8();
    let pixels = [rgba.width() as usize, rgba.height() as usize];
    ColorImage::from_rgba_unmultiplied(pixels, rgba.as_raw())
}

/// Names `format` as its files are known.
fn name(format: ImageFormat) -> String {
    match format {
        ImageFormat::Png => "PNG".into(),
        ImageFormat::Jpeg => "JPEG".into(),
        ImageFormat::Gif => "GIF".into(),
        ImageFormat::WebP => "WebP".into(),
        ImageFormat::Bmp => "BMP".into(),
        ImageFormat::Ico => "ICO".into(),
        ImageFormat::Tiff => "TIFF".into(),
        other => format!("{other:?}").to_uppercase(),
    }
}

/// `bytes` as a size on disk, such as "245 KB" or "2.1 MB".
fn on_disk(bytes: usize) -> String {
    match bytes {
        0..1_000 => quantity(bytes, "byte"),
        1_000..1_000_000 => format!("{} KB", bytes / 1_000),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

/// The system's fonts.
static FONTS: LazyLock<usvg::FontdbResolver> =
    LazyLock::new(|| usvg::FontdbResolver::new(system_fonts));

/// Loads the system's fonts and sets each generic family to the first of its usual fonts that is installed.
///
/// fontdb sets them to fonts of Windows, such as Arial, which Linux rarely has.
fn system_fonts() -> usvg::fontdb::Database {
    let mut db = usvg::fontdb::Database::new();
    db.load_system_fonts();
    let installed = |names: &[&'static str]| {
        let has = |name: &&str| db.faces().any(|face| face.families.iter().any(|f| f.0 == *name));
        names.iter().copied().find(has)
    };
    let sans = installed(&["Arial", "Helvetica", "DejaVu Sans", "Liberation Sans", "Noto Sans"]);
    let serif =
        installed(&["Times New Roman", "Times", "DejaVu Serif", "Liberation Serif", "Noto Serif"]);
    let mono = installed(&[
        "Courier New",
        "Courier",
        "DejaVu Sans Mono",
        "Liberation Mono",
        "Noto Sans Mono",
    ]);
    if let Some(family) = sans {
        db.set_sans_serif_family(family);
    }
    if let Some(family) = serif {
        db.set_serif_family(family);
    }
    if let Some(family) = mono {
        db.set_monospace_family(family);
    }
    db
}

/// The image as the clipboard keeps it.
impl From<image::RgbaImage> for Pixels {
    fn from(image: image::RgbaImage) -> Pixels {
        let (width, height) = (image.width() as usize, image.height() as usize);
        Pixels { width, height, bytes: image.into_raw() }
    }
}

/// The clipboard's image.
impl TryFrom<Pixels> for image::RgbaImage {
    type Error = String;

    fn try_from(pixels: Pixels) -> Result<image::RgbaImage, String> {
        let [width, height] = [pixels.width, pixels.height].map(|side| side as u32);
        image::RgbaImage::from_raw(width, height, pixels.bytes)
            .ok_or_else(|| "the clipboard's image does not fill its size".to_string())
    }
}
mod marks;
pub(crate) use marks::{Marking, inserted};
#[cfg(test)]
mod tests;

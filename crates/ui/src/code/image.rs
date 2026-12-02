//! The images of a document, drawn from the textures that its caller decodes.
//!
//! The images of a paragraph lie on rows of their own, side by side where they fit, such as a line of badges. Each is
//! scaled down to fit the width of the row and is never scaled up.

use egui::text::LayoutJob;
use egui::{Color32, Rect, Sense, Ui, Vec2, pos2, vec2};
use lex::Lang;

use super::Part;
use super::html::Length;
use crate::media::{Media, MediaCard};
use crate::theme::{self, Diagram};

/// The state of an image that the caller of a document has.
#[derive(Clone, Debug, PartialEq)]
pub enum ImageState {
    /// The texture and its size in points.
    Ready(egui::TextureId, Vec2),
    /// It is still being read or decoded.
    Waiting,
    /// It does not show, such as a missing file or an untrusted remote one, and its alt text stands in.
    Unshown,
    /// A sound or a video, and the words that the head of its bytes gives.
    Media(Option<std::sync::Arc<str>>),
}

/// A document's request to its caller in each frame that the document is in view.
#[derive(Clone, Copy, Debug)]
pub enum Request<'a> {
    /// The image at the address that the document names.
    Image(&'a str),
    /// The sound or the video at the address that an `<audio>` or a `<video>` names.
    Media(&'a str, Media),
    /// A fenced block of code that draws as its code until the caller has its image.
    Fence(CodeFence<'a>),
}

/// A fenced block of code in a language that the caller may draw as an image in the shown theme.
#[derive(Clone, Copy, Debug)]
pub struct CodeFence<'a> {
    pub lang: Lang,
    pub text: &'a str,
    /// A hash of the language and the text.
    pub hash: u64,
    pub colors: Diagram,
}

/// Gives what the caller has of what a document asks for.
pub type Images<'a> = dyn FnMut(&egui::Context, Request<'_>) -> ImageState + 'a;

/// An image of a document as parsed.
pub(super) struct DocImage {
    /// The address that the document gives for it.
    pub(super) source: String,
    /// Its alt text.
    pub(super) alt: LayoutJob,
    /// The target of the link around it.
    pub(super) target: Option<String>,
    /// The width and height that an `<img>` gives.
    pub(super) width: Option<Length>,
    pub(super) height: Option<Length>,
    /// Whether a hard break before it, such as `<br>`, starts a new line of the row.
    pub(super) new_line: bool,
    /// The kind of medium that an `<audio>` or a `<video>` names.
    pub(super) media: Option<Media>,
}

impl DocImage {
    /// Sizes the image from its `natural` size in a row `room` points wide.
    ///
    /// A height given as a share of the row means nothing, so that side keeps the proportions.
    fn sized(&self, natural: Vec2, room: f32) -> Vec2 {
        let width = self.width.map(|width| width.points(room));
        let height = self.height.and_then(|height| match height {
            Length::Points(points) => Some(points),
            Length::Share(_) => None,
        });
        match (width, height) {
            (Some(width), Some(height)) => vec2(width, height),
            (Some(width), None) => vec2(width, natural.y * width / natural.x),
            (None, Some(height)) => vec2(natural.x * height / natural.y, height),
            (None, None) => natural,
        }
    }

    /// Sizes the space of the image while the image loads.
    fn waiting(&self, row: f32) -> Vec2 {
        match (self.width, self.height) {
            (Some(Length::Points(width)), Some(Length::Points(height))) => vec2(width, height),
            _ => vec2(row, row),
        }
    }
}

/// The height that a row of images is estimated at before it is drawn.
pub(super) fn estimate(part: &Part, width: f32) -> Vec2 {
    vec2(width, part.row * 8.0)
}

/// The content that one image takes on its row.
enum ImageSlot {
    Texture(egui::TextureId),
    Waiting,
    Alt(std::sync::Arc<egui::Galley>),
    Media(MediaCard),
}

/// Draws the images of `part` in a pane `width` wide.
pub(super) fn row(
    ui: &mut Ui,
    part: &Part,
    index: usize,
    width: f32,
    images: &mut Images<'_>,
) -> (Vec2, Option<String>) {
    let t = theme::theme(ui);
    let room = (width - part.lead).max(1.0);
    let ctx = ui.ctx().clone();
    let placed: Vec<(ImageSlot, Vec2)> = (part.images.iter())
        .map(|image| {
            let request = match image.media {
                Some(media) => Request::Media(&image.source, media),
                None => Request::Image(&image.source),
            };
            (image, images(&ctx, request))
        })
        .map(|(image, state)| match state {
            ImageState::Ready(texture, size) if size.x > 0.0 && size.y > 0.0 => {
                let size = image.sized(size, room);
                (ImageSlot::Texture(texture), size * (room / size.x.max(1.0)).min(1.0))
            }
            ImageState::Ready(..) | ImageState::Unshown => {
                let mut alt = image.alt.clone();
                if alt.is_empty() {
                    let format = alt.sections.first().map(|s| s.format.clone()).unwrap_or_default();
                    alt.append(&image.source, 0.0, format);
                }
                alt.wrap.max_width = room;
                let galley = ui.fonts_mut(|f| f.layout_job(alt));
                let size = galley.size();
                (ImageSlot::Alt(galley), size)
            }
            ImageState::Waiting => {
                let size = image.waiting(part.row);
                (ImageSlot::Waiting, size * (room / size.x.max(1.0)).min(1.0))
            }
            ImageState::Media(about) => {
                let name = media_name(&image.source);
                let card = crate::media::media_card_layout(ui, &name, about.as_deref(), room);
                let size = card.size;
                (ImageSlot::Media(card), size)
            }
        })
        .collect();
    // Each image goes on the current line where it fits and starts a new line where it does not.
    let (mut x, mut y, mut tallest, mut at) = (0.0f32, 0.0f32, 0.0f32, Vec::new());
    for ((_, size), image) in placed.iter().zip(&part.images) {
        if x > 0.0 && (x + size.x > room || image.new_line) {
            (x, y, tallest) = (0.0, y + tallest + t.gap, 0.0);
        }
        at.push(vec2(x, y));
        x += size.x + t.gap;
        tallest = tallest.max(size.y);
    }
    // The images of each line are moved together within the row as the part is aligned.
    let share = super::align_share(part.align);
    let mut start = 0;
    while share > 0.0 && start < at.len() {
        let end = (start..at.len()).find(|&i| at[i].y != at[start].y).unwrap_or(at.len());
        let right = at[end - 1].x + placed[end - 1].1.x;
        let shift = (room - right).max(0.0) * share;
        at[start..end].iter_mut().for_each(|at| at.x += shift);
        start = end;
    }
    let height = (y + tallest).max(part.row);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    if let Some(bullet) = part.bullet.clone() {
        let galley = ui.fonts_mut(|f| f.layout_job(bullet));
        let at = rect.min + vec2(part.indent, part.drop);
        ui.painter().galley(at, galley, t.muted);
    }
    let mut clicked = None;
    for (i, ((placed, size), offset)) in placed.into_iter().zip(at).enumerate() {
        let area = Rect::from_min_size(rect.min + vec2(part.lead, 0.0) + offset, size);
        let image = &part.images[i];
        let target = image.target.as_ref();
        match &placed {
            ImageSlot::Texture(texture) => {
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().image(*texture, area, uv, Color32::WHITE);
            }
            ImageSlot::Alt(galley) => ui.painter().galley(area.min, galley.clone(), t.muted),
            ImageSlot::Media(_) => {}
            ImageSlot::Waiting => continue,
        }
        let response = ui.interact(area, ui.scope_id().with(("image", index, i)), Sense::click());
        if let ImageSlot::Media(card) = &placed {
            crate::media::paint_media_card(ui, area, card, response.hovered());
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.clicked() {
            clicked = Some(target.unwrap_or(&image.source).clone());
        }
    }
    (vec2(width, height), clicked)
}

/// Names the medium at `source` by the last part of its path, or by `Embedded` where its bytes are in the address.
pub fn media_name(source: &str) -> String {
    if source.starts_with("data:") {
        return "Embedded".to_string();
    }
    let path = source.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/');
    let name = path.rsplit('/').next().unwrap_or_default();
    if name.is_empty() { source.to_string() } else { name.to_string() }
}

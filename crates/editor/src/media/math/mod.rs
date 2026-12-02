//! The typesetter of math.
//!
//! The typesetter is a capability that [`install`] puts in a context, where [`figure`], [`image`] and [`find_equations`]
//! find it. A context without one answers that math is not available, and its callers draw the math's source instead.
//! A command that latex-rust does not know, such as one from a package, gives an error in place of the image.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use latex_rust::{Dim, MathFont, MathStyle, PngBackground, PngOptions};

use crate::document::DocId;

/// The size of an equation's em in points.
const EM: i64 = 17;

/// Why math is not typeset in a context that has no typesetter.
const UNAVAILABLE: &str = "Math is not available";

/// A display equation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Equation {
    pub(crate) lines: Range<usize>,
    /// The math for latex-rust or the error from expanding the preamble's macros.
    pub(crate) math: Result<String, String>,
}

/// The count of images and of documents' equations that are kept before the cache starts again.
const IMAGES: usize = 512;

/// The display equations of each TeX document by version, and the images of math by source, style, size and scale.
#[derive(Default)]
struct Typesetter {
    font: Option<MathFont>,
    images: HashMap<Source, Result<Image, String>>,
    equations: HashMap<DocId, (i32, Vec<Equation>)>,
}

/// Puts a typesetter in `ctx`.
///
/// It also sets a paper's text in the math font. It runs after [`ui::install`].
pub(crate) fn install(ctx: &egui::Context) {
    ui::install_serif(ctx, latex_rust::STIX_TWO_MATH_OTF);
    let typesetter = Arc::new(Mutex::new(Typesetter::default()));
    ctx.data_mut(|data| data.insert_temp(id(), typesetter));
}

/// Returns the id that a context keeps its typesetter under.
fn id() -> egui::Id {
    egui::Id::unique("math typesetter")
}

/// Runs `f` on the typesetter of `ctx`, or gives `unavailable` where the context has none.
fn with<T>(ctx: &egui::Context, unavailable: T, f: impl FnOnce(&mut Typesetter) -> T) -> T {
    let typesetter: Option<Arc<Mutex<Typesetter>>> = ctx.data(|data| data.get_temp(id()));
    let Some(typesetter) = typesetter else { return unavailable };
    let mut typesetter = typesetter.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut typesetter)
}

/// Returns the equations that `find` finds in `text`.
pub(crate) fn find_equations(
    ctx: &egui::Context,
    doc: DocId,
    version: i32,
    text: &ropey::Rope,
    find: fn(&str) -> Vec<Equation>,
) -> Vec<Equation> {
    with(ctx, Vec::new(), |typesetter| {
        if let Some((seen, equations)) = typesetter.equations.get(&doc)
            && *seen == version
        {
            return equations.clone();
        }
        let equations = find(&String::from(text));
        if typesetter.equations.len() >= IMAGES {
            typesetter.equations.clear();
        }
        typesetter.equations.insert(doc, (version, equations.clone()));
        equations
    })
}

/// Typesets `math` in display style where `display` is true.
pub(crate) fn figure(
    ctx: &egui::Context,
    math: &str,
    display: bool,
    em: f32,
) -> Result<ui::paper::Figure, String> {
    with(ctx, Err(UNAVAILABLE.into()), |typesetter| {
        let scale = ctx.pixels_per_point();
        let hundredths = |n: f32| (n * 100.0).round() as u32;
        let key = Source {
            math: math.to_string(),
            display,
            em: hundredths(em),
            scale: hundredths(scale),
        };
        let image = match typesetter.images.get(&key).cloned() {
            Some(image) => image,
            None => {
                let image = typesetter.typeset(ctx, math, display, em, scale);
                if typesetter.images.len() >= IMAGES {
                    typesetter.images.clear();
                }
                typesetter.images.insert(key, image.clone());
                image
            }
        };
        image.map(|image| ui::paper::Figure { image: image.texture, depth: image.depth })
    })
}

/// Returns whether latex-rust reads `math`.
pub(crate) fn reads(math: &str) -> bool {
    latex_rust::parse(math).is_ok()
}

/// Typesets the display `math` white on a clear ground at the scale of `ctx`.
pub(crate) fn image(ctx: &egui::Context, math: &str) -> Result<egui::TextureHandle, String> {
    figure(ctx, math, true, EM as f32).map(|figure| figure.image)
}

/// Stands in for [`image`] and typesets nothing.
pub(crate) fn unavailable(_: &egui::Context, _: &str) -> Result<egui::TextureHandle, String> {
    Err(UNAVAILABLE.into())
}

/// The math of an image.
#[derive(PartialEq, Eq, Hash)]
struct Source {
    math: String,
    display: bool,
    em: u32,
    scale: u32,
}

/// A typeset image.
#[derive(Clone)]
struct Image {
    texture: egui::TextureHandle,
    depth: f32,
}

impl Typesetter {
    fn typeset(
        &mut self,
        ctx: &egui::Context,
        math: &str,
        display: bool,
        em: f32,
        scale: f32,
    ) -> Result<Image, String> {
        if self.font.is_none() {
            self.font = Some(MathFont::stix_two_math().map_err(|e| e.to_string())?);
        }
        let font = self.font.as_ref().ok_or("The math font did not load")?;
        let mut options = PngOptions::new();
        options.font_size_pt = Dim::ratio((em * 100.0).round() as i64, 100);
        options.dpi = Dim::from_i64((72.0 * scale).round() as i64);
        options.color = latex_rust::Color::rgb(255, 255, 255);
        options.background = PngBackground::Transparent;
        let style = if display { MathStyle::Display } else { MathStyle::Text };
        let ast = latex_rust::parse(math).map_err(|e| e.to_string())?;
        let tree = latex_rust::layout_with_em_size_pt(&ast, font, style, &options.font_size_pt)
            .map_err(|e| e.to_string())?;
        let png = latex_rust::render_png(&tree, font, &options).map_err(|e| e.to_string())?;
        let pixmap = tiny_skia::Pixmap::decode_png(&png).map_err(|e| e.to_string())?;
        let size = [pixmap.width() as usize, pixmap.height() as usize];
        // The renderer panics on a texture longer on a side than it supports.
        if size[0].max(size[1]) > ctx.input(|i| i.max_texture_side) {
            return Err("The math is too large to draw".into());
        }
        let image = egui::ColorImage::from_rgba_premultiplied(size, pixmap.data());
        let name = format!("math {math}");
        let texture = ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
        // The image runs from the top of the box to its bottom, so its baseline is as far down as the box is high.
        let [height, depth] =
            [&tree.height, &tree.depth].map(|d| f32::from_bits(d.to_ieee32_bits()));
        let depth = if height + depth > 0.0 { depth / (height + depth) } else { 0.0 };
        Ok(Image { texture, depth })
    }
}

#[cfg(test)]
mod tests;

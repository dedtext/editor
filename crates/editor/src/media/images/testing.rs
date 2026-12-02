//! The helpers of the tests that check the images that a document or an output shows.

use crate::window::Root;

/// Counts the images that the document at `path` keeps decoded.
pub(crate) fn decoded(app: &mut Root, path: &str) -> usize {
    let path = app.at(path);
    app.tabs.tab(&path).map_or(0, |tab| tab.views.images.decoded().count())
}

/// Encodes a PNG of `width` by `height` pixels.
pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    let pixels = image::RgbaImage::from_pixel(width, height, image::Rgba([40, 120, 200, 255]));
    pixels.write_with_encoder(image::codecs::png::PngEncoder::new(&mut bytes)).unwrap();
    bytes
}

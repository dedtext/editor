//! The kinds of image file by their names.

use crate::workspace::paths::extension;

/// The extensions of the raster formats that `image` decodes here, in lower case.
pub(crate) const RASTER: [&str; 12] =
    ["png", "apng", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "bmp", "ico", "tif", "tiff"];

/// The extensions of a HEIF photo, in lower case.
const HEIC: [&str; 3] = ["heic", "heif", "hif"];

/// The extensions of a HEIF photo where this platform decodes it.
pub(crate) const DECODED_HEIC: &[&str] = if cfg!(target_os = "macos") { &HEIC } else { &[] };

/// Whether the file at `path` is a HEIF photo by its extension, whether or not this platform can show it.
pub(crate) fn is_heic(path: &str) -> bool {
    extension(path).is_some_and(|e| HEIC.contains(&e.as_str()))
}

/// Whether a tab shows the file at `path` as an image.
///
/// An SVG is text with an image as its other view, so it is not one of these. A HEIC photo is one only where this
/// platform decodes it.
pub(crate) fn is_image(path: &str) -> bool {
    let extension = extension(path);
    extension.is_some_and(|e| RASTER.contains(&e.as_str()) || DECODED_HEIC.contains(&e.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_is_known_by_its_extension_in_either_case() {
        for path in ["a.png", "b/c.JPG", "d.jpeg", "e.gif", "f.webp", "g.bmp", "h.ico", "i.tiff"] {
            assert!(is_image(path), "{path}");
        }
        for path in ["a.svg", "png", "a.png.txt", "a.pdf"] {
            assert!(!is_image(path), "{path}");
        }
        assert!(is_heic("IMG_0001.HEIC") && is_heic("a.heif"));
        assert_eq!(is_image("IMG_0001.HEIC"), cfg!(target_os = "macos"));
    }
}

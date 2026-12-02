//! Codecs of images, EXIF orientations and WOFF fonts.

pub(crate) mod exif;
#[cfg(target_os = "macos")]
pub(crate) mod imageio;
pub(crate) mod woff;

/// The EXIF orientation of each count of quarter turns to the right, for an image as stored and for one mirrored.
const ORIENTATIONS: [[u8; 4]; 2] = [[1, 6, 3, 8], [2, 7, 4, 5]];

/// The orientation that the EXIF orientation `exif` names.
///
/// An image of an EXIF orientation is mirrored first and then turned to the right, which is how `image` reads it.
fn from_exif(exif: u8) -> ui::Orientation {
    let place = ORIENTATIONS.iter().enumerate().find_map(|(mirrored, row)| {
        row.iter().position(|&o| o == exif).map(|right| (mirrored == 1, right as u8))
    });
    let (mirrored, right) = place.unwrap_or((false, 0));
    ui::Orientation { mirrored, turns: (4 - right) % 4 }
}

/// The EXIF orientation that names `orientation`.
fn to_exif(orientation: ui::Orientation) -> u8 {
    ORIENTATIONS[usize::from(orientation.mirrored)][usize::from((4 - orientation.turns % 4) % 4)]
}

/// Combines the EXIF orientation `exif` with `orientation`.
fn oriented(exif: u8, orientation: ui::Orientation) -> u8 {
    to_exif(orientation.after(from_exif(exif)))
}

#[cfg(test)]
mod tests;

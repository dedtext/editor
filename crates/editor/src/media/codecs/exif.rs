//! The orientation of a JPEG photo.
//!
//! A JPEG is a run of segments, and its EXIF is the segment APP1 that starts with `Exif\0\0`. That segment carries a
//! TIFF header and a first directory of tags, one of which may be the orientation, which is changed in these ways.
//!
//! - A tag of orientation is written over in place.
//! - A directory without one is copied, with the tag added, to the end of the segment, and the header points at the
//!   copy. Nothing that other tags point at moves.
//! - A photo without EXIF is given a segment whose only tag is the orientation.

use dissect::magic::Order;

/// The tag of the orientation in a TIFF directory.
const ORIENTATION: u16 = 0x0112;

/// The type of a TIFF value of one unsigned 16-bit number.
const SHORT: u16 = 3;

/// The start of the payload of a segment of EXIF.
const EXIF: &[u8] = b"Exif\0\0";

/// The longest that a segment can be, counting the two bytes of its length.
const MAX_SEGMENT: usize = 0xFFFF;

/// A segment of a JPEG before the scan.
struct Segment {
    marker: u8,
    payload: std::ops::Range<usize>,
}

/// Reads the segments of the JPEG `bytes` that come before its first scan.
fn segments(bytes: &[u8]) -> Result<Vec<Segment>, String> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return Err("it is not a JPEG".into());
    }
    let mut segments = Vec::new();
    let mut at = 2;
    loop {
        if bytes.get(at) != Some(&0xFF) {
            return Err("its segments are malformed".into());
        }
        // A marker may be padded with more bytes of 0xFF.
        while bytes.get(at + 1) == Some(&0xFF) {
            at += 1;
        }
        let marker = *bytes.get(at + 1).ok_or("it ends before its image")?;
        match marker {
            // The scan or the end of the image, after which no segment of metadata comes.
            0xDA | 0xD9 => return Ok(segments),
            // A marker that has no length.
            0x01 | 0xD0..=0xD7 => at += 2,
            _ => {
                let length = Order::Big.u16(bytes, at + 2).ok_or("it is cut short")?;
                let end = at + 2 + usize::from(length);
                if length < 2 || end > bytes.len() {
                    return Err("its segments are malformed".into());
                }
                segments.push(Segment { marker, payload: at + 4..end });
                at = end;
            }
        }
    }
}

/// The JPEG `bytes` oriented by `orientation` too.
pub(crate) fn oriented(bytes: &[u8], orientation: ui::Orientation) -> Result<Vec<u8>, String> {
    rewritten(bytes, |stored| super::oriented(stored, orientation))
}

/// Copies the EXIF and the color profile of the JPEG `original` into the JPEG `encoded`.
///
/// The pixels of `encoded` are upright, so its orientation is set upright too.
pub(crate) fn carried(encoded: &[u8], original: &[u8]) -> Result<Vec<u8>, String> {
    // A segment's marker and length are the four bytes before its payload.
    let metadata: Vec<u8> = (segments(original)?.iter())
        .filter(|s| matches!(s.marker, 0xE1 | 0xE2))
        .flat_map(|s| original[s.payload.start - 4..s.payload.end].iter().copied())
        .collect();
    let after = match segments(encoded)?.first() {
        Some(first) if first.marker == 0xE0 => first.payload.end,
        _ => 2,
    };
    rewritten(&[&encoded[..after], &metadata, &encoded[after..]].concat(), |_| 1)
}

/// The JPEG `bytes` with the EXIF orientation that `orientation` gives for the one stored.
fn rewritten(bytes: &[u8], orientation: impl Fn(u8) -> u8) -> Result<Vec<u8>, String> {
    let segments = segments(bytes)?;
    let exif =
        segments.iter().find(|s| s.marker == 0xE1 && bytes[s.payload.clone()].starts_with(EXIF));
    let Some(exif) = exif else {
        // A new segment goes after the JFIF header where the photo has one, which readers expect first.
        let after = match segments.first() {
            Some(first) if first.marker == 0xE0 => first.payload.end,
            _ => 2,
        };
        let segment = segment(&only_orientation(orientation(1)))?;
        return Ok([&bytes[..after], &segment, &bytes[after..]].concat());
    };
    let tiff_start = exif.payload.start + EXIF.len();
    let tiff = &bytes[tiff_start..exif.payload.end];
    let malformed = || "its EXIF is malformed".to_string();
    let order = match tiff.get(..2) {
        Some(b"II") => Order::Little,
        Some(b"MM") => Order::Big,
        _ => return Err(malformed()),
    };
    let directory = order.u32(tiff, 4).ok_or_else(malformed)? as usize;
    let count = usize::from(order.u16(tiff, directory).ok_or_else(malformed)?);
    let entries = directory + 2;
    let next = order.u32(tiff, entries + 12 * count).ok_or_else(malformed)?;
    let found =
        (0..count).map(|k| entries + 12 * k).find(|&at| order.u16(tiff, at) == Some(ORIENTATION));
    if let Some(at) = found {
        let stored = order.u16(tiff, at + 8).ok_or_else(malformed)?;
        let stored = u8::try_from(stored).unwrap_or(1);
        let mut turned = bytes.to_vec();
        let value = order.u16_bytes(u16::from(orientation(stored)));
        // The tag may be of another type than SHORT, so it is written as one again.
        let entry = tiff_start + at;
        turned[entry + 2..entry + 4].copy_from_slice(&order.u16_bytes(SHORT));
        turned[entry + 4..entry + 8].copy_from_slice(&order.u32_bytes(1));
        turned[entry + 8..entry + 12].copy_from_slice(&[value[0], value[1], 0, 0]);
        return Ok(turned);
    }
    // The directory is copied with the tag added to the end of the TIFF, on a word, as TIFF asks.
    let mut copied: Vec<[u8; 12]> = (0..count)
        .map(|k| tiff[entries + 12 * k..entries + 12 * k + 12].try_into().unwrap_or([0; 12]))
        .collect();
    copied.push(entry(order, orientation(1)));
    copied.sort_by_key(|entry| order.u16(entry, 0));
    let mut payload = bytes[exif.payload.clone()].to_vec();
    if payload.len() % 2 == 1 {
        payload.push(0);
    }
    let start = u32::try_from(payload.len() - EXIF.len()).map_err(|_| malformed())?;
    let count = u16::try_from(copied.len()).map_err(|_| malformed())?;
    payload.extend(order.u16_bytes(count));
    copied.iter().for_each(|entry| payload.extend(entry));
    payload.extend(order.u32_bytes(next));
    payload[EXIF.len() + 4..EXIF.len() + 8].copy_from_slice(&order.u32_bytes(start));
    let segment_start = exif.payload.start - 4;
    let rest = &bytes[exif.payload.end..];
    Ok([&bytes[..segment_start], &segment(&payload)?, rest].concat())
}

/// Builds a directory entry of the orientation `orientation`, in `order`.
fn entry(order: Order, orientation: u8) -> [u8; 12] {
    let mut entry = [0; 12];
    entry[..2].copy_from_slice(&order.u16_bytes(ORIENTATION));
    entry[2..4].copy_from_slice(&order.u16_bytes(SHORT));
    entry[4..8].copy_from_slice(&order.u32_bytes(1));
    entry[8..10].copy_from_slice(&order.u16_bytes(u16::from(orientation)));
    entry
}

/// Builds an EXIF segment payload whose only tag is the orientation `orientation`.
fn only_orientation(orientation: u8) -> Vec<u8> {
    let order = Order::Big;
    let header = [b'M', b'M', 0, 42, 0, 0, 0, 8];
    let count = order.u16_bytes(1);
    [EXIF, &header[..], &count, &entry(order, orientation), &[0; 4]].concat()
}

/// Wraps `payload` in an APP1 segment with its marker and length.
fn segment(payload: &[u8]) -> Result<Vec<u8>, String> {
    let length = u16::try_from(payload.len() + 2)
        .ok()
        .filter(|&length| usize::from(length) <= MAX_SEGMENT)
        .ok_or("its EXIF is too large to add an orientation to")?;
    Ok([&[0xFF, 0xE1], &length.to_be_bytes()[..], payload].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quarter turn to the left.
    const LEFT: ui::Orientation = ui::Orientation { mirrored: false, turns: 1 };

    /// Three quarter turns to the left.
    const RIGHT: ui::Orientation = ui::Orientation { mirrored: false, turns: 3 };

    /// Encodes a JPEG of 3 by 2 pixels without EXIF, red at its top left.
    fn jpeg() -> Vec<u8> {
        let mut image = image::RgbImage::from_pixel(3, 2, image::Rgb([0, 0, 255]));
        image.put_pixel(0, 0, image::Rgb([255, 0, 0]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Jpeg).unwrap();
        bytes.into_inner()
    }

    /// `jpeg` with a segment of EXIF in `order` after its start.
    fn with_exif(jpeg: &[u8], order: Order, orientation: Option<u8>) -> Vec<u8> {
        let mut make = [0; 12];
        make[..2].copy_from_slice(&order.u16_bytes(0x010F));
        make[2..4].copy_from_slice(&order.u16_bytes(2));
        make[4..8].copy_from_slice(&order.u32_bytes(4));
        make[8..12].copy_from_slice(b"Ded\0");
        let mut entries = vec![make];
        entries.extend(orientation.map(|o| entry(order, o)));
        let header = if order == Order::Little { *b"II\x2a\0" } else { *b"MM\0\x2a" };
        let mut payload = [EXIF, &header[..], &order.u32_bytes(8)].concat();
        payload.extend(order.u16_bytes(entries.len() as u16));
        entries.iter().for_each(|entry| payload.extend(entry));
        payload.extend([0; 4]);
        [&jpeg[..2], &segment(&payload).unwrap(), &jpeg[2..]].concat()
    }

    /// Measures the JPEG `bytes` once `image` decodes the JPEG and turns the image as the EXIF says.
    fn upright_size(bytes: &[u8]) -> (u32, u32) {
        use image::ImageDecoder;
        let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format();
        let mut decoder = reader.unwrap().into_decoder().unwrap();
        let orientation = decoder.orientation().unwrap();
        let mut image = image::DynamicImage::from_decoder(decoder).unwrap();
        image.apply_orientation(orientation);
        (image.width(), image.height())
    }

    /// Slices the bytes of the JPEG `bytes` from the scan to the end.
    fn scan(bytes: &[u8]) -> &[u8] {
        &bytes[bytes.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap()..]
    }

    #[test]
    fn a_jpeg_without_exif_is_given_an_orientation_and_keeps_its_pixels() {
        let bytes = jpeg();
        let turned = oriented(&bytes, LEFT).unwrap();
        assert_eq!((upright_size(&bytes), upright_size(&turned)), ((3, 2), (2, 3)));
        assert_eq!(scan(&turned), scan(&bytes));
        assert_eq!(upright_size(&oriented(&turned, LEFT).unwrap()), (3, 2));
    }

    #[test]
    fn an_orientation_in_either_order_of_bytes_is_written_over_in_place() {
        for little in [true, false] {
            let bytes =
                with_exif(&jpeg(), if little { Order::Little } else { Order::Big }, Some(6));
            assert_eq!(upright_size(&bytes), (2, 3));
            let turned = oriented(&bytes, LEFT).unwrap();
            assert_eq!((turned.len(), upright_size(&turned)), (bytes.len(), (3, 2)));
            assert_eq!(scan(&turned), scan(&bytes));
        }
    }

    #[test]
    fn an_exif_without_an_orientation_gains_one_and_keeps_its_other_tags() {
        for little in [true, false] {
            let order = if little { Order::Little } else { Order::Big };
            let turned = oriented(&with_exif(&jpeg(), order, None), RIGHT).unwrap();
            assert_eq!(upright_size(&turned), (2, 3));
            let exif = segments(&turned).unwrap().into_iter().find(|s| s.marker == 0xE1).unwrap();
            let tiff = &turned[exif.payload.start + EXIF.len()..exif.payload.end];
            let directory = order.u32(tiff, 4).unwrap() as usize;
            let tags: Vec<_> = (0..order.u16(tiff, directory).unwrap() as usize)
                .map(|k| order.u16(tiff, directory + 2 + 12 * k).unwrap())
                .collect();
            assert_eq!(tags, [0x010F, ORIENTATION]);
            assert_eq!(&tiff[directory + 2 + 8..directory + 2 + 12], b"Ded\0");
        }
    }

    #[test]
    fn bytes_that_are_not_a_jpeg_say_so() {
        assert_eq!(oriented(b"PNG", LEFT), Err("it is not a JPEG".into()));
        assert!(oriented(&[0xFF, 0xD8, 0xFF, 0xE1, 0x00], LEFT).is_err());
    }
}

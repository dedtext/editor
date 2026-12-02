//! The fields of a PNG image's signature and chunks.

use super::{Encoding, MAX_FIELDS, MAX_READ, Order, Record, Source, blob, hex, in_bytes, text};
use crate::Field;
use crate::numbers::quantity;

/// The first bytes of every PNG.
pub(crate) const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Reads the fields of a PNG's signature and chunks.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    if !source.has(0, &SIGNATURE) {
        return None;
    }
    let len = source.len;
    let mut children = vec![blob("Signature", 0..8)];
    let mut at = 8;
    let mut size = None;
    while at < len && children.len() < MAX_FIELDS && source.room() {
        let Some(chunk) = chunk(source, at) else { break };
        if chunk.name == "IHDR" {
            size = size.or_else(|| image_size(&chunk));
        }
        at = chunk.range.end;
        let end = chunk.name == "IEND";
        children.push(chunk);
        if end {
            break;
        }
    }
    let children = source.finish(children, 0..len, "Trailing bytes");
    Some(Field::new("PNG image", size.unwrap_or_default(), 0..len).with(children))
}

/// Reads the chunk at `at`, or none where no chunk starts there.
///
/// A chunk that runs past the end of the file ends there.
fn chunk(source: &mut Source, at: u64) -> Option<Field> {
    let head = source.read(at..at + 8)?;
    let kind = &head[4..8];
    if !kind.iter().all(u8::is_ascii_alphabetic) {
        return None;
    }
    let name = text(kind, Encoding::Ascii);
    let mut record = Record::new(&head, at, Order::Big);
    let size = record.count("Length", 4)?;
    record.raw("Type", 4, format!("“{name}”"));
    let mut children = record.fields;
    let data = source.clip(at + 8..at + 8 + size);
    let end = source.clip(data.end..data.end + 4).end;
    let split = size <= MAX_READ && matches!(name.as_str(), "IHDR" | "tEXt");
    let bytes = split.then(|| source.read(data.clone())).flatten();
    let (value, members) = match (name.as_str(), bytes.as_deref()) {
        ("IHDR", Some(bytes)) if bytes.len() == 13 => {
            (quantity(13, "byte"), header(bytes, data.start))
        }
        ("tEXt", Some(bytes)) => words(bytes, data.start),
        _ => (in_bytes(size), Vec::new()),
    };
    match members.is_empty() {
        true if !data.is_empty() => children.push(blob("Data", data.clone())),
        _ => children.extend(members),
    }
    if data.end < end {
        let crc = source.read(data.end..end).filter(|crc| crc.len() == 4);
        let crc = crc.map_or(String::new(), |crc| {
            hex(u64::from(u32::from_be_bytes([crc[0], crc[1], crc[2], crc[3]])), 4)
        });
        children.push(Field::new("CRC", crc, data.end..end));
    }
    let children = source.finish(children, at..end, "Data");
    Some(Field::new(name, value, at..end).with(children))
}

/// Splits the 13 bytes of an `IHDR` chunk's data at `at` into fields.
fn header(bytes: &[u8], at: u64) -> Vec<Field> {
    let mut record = Record::new(bytes, at, Order::Big);
    record.count("Width", 4);
    record.count("Height", 4);
    record.count("Bit depth", 1);
    record.code("Color type", 1, color_type);
    record.count("Compression method", 1);
    record.count("Filter method", 1);
    record.code("Interlace method", 1, |n| match n {
        0 => Some("none"),
        1 => Some("Adam7"),
        _ => None,
    });
    record.fields
}

/// Reads `color_type` as words such as `RGBA`.
fn color_type(color_type: u64) -> Option<&'static str> {
    Some(match color_type {
        0 => "Gray",
        2 => "RGB",
        3 => "Indexed",
        4 => "Gray + alpha",
        6 => "RGBA",
        _ => return None,
    })
}

/// Reads the size and the colors of an image from its `IHDR` chunk, such as `640 × 480 RGBA`.
fn image_size(chunk: &Field) -> Option<String> {
    let value =
        |name: &str| chunk.children.iter().find(|f| f.name == name).map(|f| f.value.clone());
    let colors = value("Color type")?;
    let colors = colors.split(" · ").nth(1).unwrap_or_default();
    Some(format!("{} × {} {colors}", value("Width")?, value("Height")?).trim_end().to_string())
}

/// Names the keyword and the text of a `tEXt` chunk's data, which start at `at`, and sums them as `keyword = text`.
///
/// Both are Latin-1, as the spec names.
fn words(bytes: &[u8], at: u64) -> (String, Vec<Field>) {
    let Some(nul) = bytes.iter().position(|&b| b == 0) else {
        return (quantity(bytes.len(), "byte"), Vec::new());
    };
    let (keyword, words) =
        (text(&bytes[..nul], Encoding::Latin1), text(&bytes[nul + 1..], Encoding::Latin1));
    let separator = at + nul as u64;
    let mut members = vec![
        Field::new("Keyword", keyword.clone(), at..separator),
        Field::new("Null separator", hex(0, 1), separator..separator + 1),
    ];
    members.push(Field::new("Text", words.clone(), separator + 1..at + bytes.len() as u64));
    (format!("{keyword} = {words}"), members)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{child, names, read, read_tiled};
    use super::*;
    use crate::testing::{chunk, png};

    #[test]
    fn a_png_reads_as_its_signature_and_chunks_with_the_header_and_text_named() {
        let root = read_tiled(fields, &png(100));
        assert_eq!(root.value, "640 × 480 RGBA");
        assert_eq!(names(&root), ["Signature", "IHDR", "tEXt", "IDAT", "IEND"]);
        let header = &root.children[1];
        assert_eq!((header.range.clone(), header.value.as_str()), (0x08..0x21, "13 bytes"));
        let width = child(header, "Width");
        assert_eq!((width.range.clone(), width.value.as_str()), (0x10..0x14, "640"));
        let color = child(header, "Color type");
        assert_eq!(color.value, "6 · RGBA");
        assert_eq!(header.children.last().unwrap().value, "0x35D1DCE4");
        let words = &root.children[2];
        assert_eq!(words.value, "Software = ded 0.9");
        assert_eq!(names(words)[2..5], ["Keyword", "Null separator", "Text"]);
        let keyword = child(words, "Keyword");
        assert_eq!((keyword.range.clone(), keyword.value.as_str()), (0x29..0x31, "Software"));
        assert_eq!(child(words, "Null separator").range, 0x31..0x32);
        assert_eq!(names(&root.children[3]), ["Length", "Type", "Data", "CRC"]);
        assert_eq!(root.children[4].range.end, root.range.end);
    }

    #[test]
    fn a_png_cut_short_ends_its_last_chunk_at_the_end_of_the_file_and_other_files_have_no_fields() {
        let mut bytes = png(100);
        bytes.truncate(0x80);
        let root = read(fields, &bytes).unwrap();
        let last = root.children.last().unwrap();
        assert_eq!((last.name.as_str(), last.range.end), ("IDAT", 0x80));
        assert!(read(fields, b"GIF89a").is_none());
    }

    #[test]
    fn a_png_of_more_chunks_than_the_field_limit_stops_at_the_limit() {
        let mut bytes = SIGNATURE.to_vec();
        for _ in 0..MAX_FIELDS + 10 {
            bytes.extend(chunk(b"teSt", &[]));
        }
        let root = read(fields, &bytes).unwrap();
        assert_eq!(root.children.len(), MAX_FIELDS + 1);
        assert_eq!(root.children.last().unwrap().name, "Unread");
    }

    #[test]
    fn a_png_that_sips_wrote_matches_the_offsets_of_an_independent_walk_and_of_file() {
        let bytes = include_bytes!("samples/png-exif-xmp-sips.png");
        let root = read_tiled(fields, bytes);
        // `file` says "PNG image data, 30 x 20, 8-bit/color RGB, non-interlaced".
        assert_eq!(root.value, "30 × 20 RGB");
        let chunks: Vec<(&str, std::ops::Range<u64>)> =
            root.children.iter().map(|f| (f.name.as_str(), f.range.clone())).collect();
        assert_eq!(
            chunks,
            [
                ("Signature", 0..8),
                ("IHDR", 8..33),
                ("sRGB", 33..46),
                ("eXIf", 46..178),
                ("pHYs", 178..199),
                ("iTXt", 199..875),
                ("IDAT", 875..936),
                ("IEND", 936..948)
            ]
        );
        assert_eq!(
            crate::magic::name(bytes, bytes.len() as u64).as_deref(),
            Some("PNG, 30 × 20, 8-bit RGB")
        );
    }

    #[test]
    fn a_png_cut_anywhere_tiles_its_bytes() {
        let mut bytes = png(10);
        bytes.extend(b"tail");
        for cut in 8..=bytes.len() {
            read_tiled(fields, &bytes[..cut]);
        }
    }
}

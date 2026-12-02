//! The fields of a GIF image's header, color tables, extensions and images.

use std::ops::Range;

use super::{
    Encoding, MAX_FIELDS, MAX_READ, Order, Record, Source, dimensions, hex, in_bytes, text,
};
use crate::Field;
use crate::numbers::{quantity, thousands};

/// The introducer of an extension block.
const EXTENSION: u8 = 0x21;

/// The separator of an image block.
const IMAGE: u8 = 0x2C;

/// The trailer that ends a GIF.
const TRAILER: u8 = 0x3B;

/// Reads the fields of a GIF's header, screen, color table and blocks.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    let head = source.head(0, 13);
    if !(head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a")) {
        return None;
    }
    let len = source.len;
    let mut children = vec![Field::new("Header", text(&head[..6], Encoding::Ascii), 0..6)];
    let mut record = Record::new(&head[6..], 6, Order::Little);
    let width = record.count("Width", 2);
    let height = record.count("Height", 2);
    let flags = record.number("Flags", 1, |n| {
        let table = match n & 0x80 {
            0 => "no global colors".to_string(),
            _ => format!("{} global colors", 2 << (n & 7)),
        };
        let sorted = if n & 0x08 != 0 { ", sorted" } else { "" };
        let depth = (n >> 4 & 7) + 1;
        format!("{} · {table}{sorted}, {depth}-bit color resolution", hex(n, 1))
    });
    record.count("Background color", 1);
    record.number("Pixel aspect ratio", 1, |n| match n {
        0 => "0 · square".to_string(),
        n => format!("{n} · {:.2}", (n as f64 + 15.0) / 64.0),
    });
    let size = width.zip(height).map(|(width, height)| dimensions(width, height));
    let mut at = record.offset();
    if at > 6 {
        let screen =
            Field::new("Logical screen descriptor", size.clone().unwrap_or_default(), 6..at);
        children.push(screen.with(record.fields));
    }
    if let Some(table) =
        flags.and_then(|flags| color_table(source, "Global color table", flags, at))
    {
        at = table.range.end;
        children.push(table);
    }
    let mut images = 0;
    while at < len && children.len() < MAX_FIELDS && source.room() {
        let introducer = source.head(at, 1).first().copied();
        let block = match introducer {
            Some(EXTENSION) => extension(source, at),
            Some(IMAGE) => {
                images += 1;
                image(source, at, images)
            }
            Some(TRAILER) => Some(Field::new("Trailer", hex(u64::from(TRAILER), 1), at..at + 1)),
            _ => None,
        };
        let Some(block) = block else { break };
        at = block.range.end;
        children.push(block);
        if introducer == Some(TRAILER) {
            break;
        }
    }
    let children = source.finish(children, 0..len, "Trailing bytes");
    Some(Field::new("GIF image", size.unwrap_or_default(), 0..len).with(children))
}

/// Reads the color table at `at` if `flags` says that one follows.
///
/// The low bits of `flags` give the size of the table.
fn color_table(source: &Source, name: &str, flags: u64, at: u64) -> Option<Field> {
    let colors = 2u64 << (flags & 7);
    let range = source.clip(at..at + 3 * colors);
    (flags & 0x80 != 0 && !range.is_empty())
        .then(|| Field::new(name, quantity(colors as usize, "color"), range))
}

/// The data sub-blocks of a GIF.
///
/// Each sub-block is a byte of its size and up to 255 bytes. A sub-block of size 0 ends them.
struct SubBlocks {
    /// The bytes of the sub-blocks, without their terminator.
    range: Range<u64>,
    /// The data of the sub-blocks, up to [`MAX_READ`] bytes of it.
    data: Vec<u8>,
    /// The offset of the terminator if the file reaches it.
    terminator: Option<u64>,
}

impl SubBlocks {
    /// Walks the sub-blocks at `at` to their terminator or to the end of the file.
    ///
    /// Where the budget stops the walk, the sub-blocks end where the walk stopped.
    fn read(source: &mut Source, at: u64) -> SubBlocks {
        let mut data = Vec::new();
        let mut chunk_start = at;
        // Most runs of sub-blocks are short, so the reads start small and grow.
        let mut chunk_len = 512;
        loop {
            let chunk = source.head(chunk_start, chunk_len);
            chunk_len = (chunk_len * 2).min(MAX_READ);
            let mut k = 0;
            while let Some(&size) = chunk.get(k) {
                if size == 0 {
                    let end = chunk_start + k as u64;
                    return SubBlocks { range: at..end, data, terminator: Some(end) };
                }
                let Some(block) = chunk.get(k + 1..k + 1 + usize::from(size)) else { break };
                if (data.len() as u64) < MAX_READ {
                    data.extend(block);
                }
                k += 1 + usize::from(size);
            }
            if k == 0 {
                let end = if source.spent() { chunk_start } else { source.len.max(at) };
                return SubBlocks { range: at..end, data, terminator: None };
            }
            chunk_start += k as u64;
        }
    }

    /// Adds a field of the sub-blocks and a field of their terminator.
    fn push(&self, fields: &mut Vec<Field>, name: &str, value: String) {
        fields.push(Field::new(name, value, self.range.clone()));
        if let Some(at) = self.terminator {
            fields.push(Field::new("Terminator", hex(0, 1), at..at + 1));
        }
    }

    fn end(&self) -> u64 {
        self.terminator.map_or(self.range.end, |at| at + 1)
    }
}

/// Maps `label` to a kind of extension, such as `Comment`.
fn label(label: u64) -> Option<&'static str> {
    Some(match label {
        0xF9 => "Graphics control",
        0xFF => "Application",
        0xFE => "Comment",
        0x01 => "Plain text",
        _ => return None,
    })
}

/// Reads the extension block at `at`.
fn extension(source: &mut Source, at: u64) -> Option<Field> {
    // The longest fixed block is the 12 bytes of plain text after the introducer, label and block size.
    let head = source.head(at, 15);
    let kind = u64::from(*head.get(1)?);
    let mut record = Record::new(&head, at, Order::Little);
    record.raw("Introducer", 1, hex(u64::from(EXTENSION), 1));
    record.code("Label", 1, label);
    let mut value = String::new();
    // The first sub-block of a known extension has fields of fixed widths.
    let fixed =
        matches!((kind, head.get(2)), (0xF9, Some(4)) | (0xFF, Some(11)) | (0x01, Some(12)));
    if fixed {
        record.count("Block size", 1);
        match kind {
            0xF9 => {
                let flags = record.number("Flags", 1, graphics_flags).unwrap_or_default();
                let delay = |n: u64| format!("{} ms", thousands(n as usize * 10));
                value = record.number("Delay", 2, delay).map(delay).unwrap_or_default();
                record.number("Transparent color", 1, |n| match flags & 1 {
                    0 => format!("{n} · unused"),
                    _ => n.to_string(),
                });
            }
            0xFF => {
                let id = record.text("Identifier", 8, Encoding::Ascii).unwrap_or_default();
                let code =
                    record.text("Authentication code", 3, Encoding::Ascii).unwrap_or_default();
                value = format!("{id}{code}");
            }
            _ => {
                record.count("Text grid left", 2);
                record.count("Text grid top", 2);
                record.count("Text grid width", 2);
                record.count("Text grid height", 2);
                record.count("Character cell width", 1);
                record.count("Character cell height", 1);
                record.count("Foreground color", 1);
                record.count("Background color", 1);
            }
        }
    }
    let start = record.offset();
    let mut fields = record.fields;
    let blocks = SubBlocks::read(source, start);
    let data = match kind {
        0xFE | 0x01 => {
            let text = text(&blocks.data, Encoding::Ascii);
            if kind == 0xFE || value.is_empty() {
                value = text.clone();
            }
            text
        }
        0xFF if value == "NETSCAPE2.0" => match blocks.data.as_slice() {
            [1, 0, 0] => "loops forever".to_string(),
            [1, lo, hi] => quantity(usize::from(u16::from_le_bytes([*lo, *hi])), "loop"),
            _ => quantity(blocks.data.len(), "byte"),
        },
        _ => quantity(blocks.data.len(), "byte"),
    };
    let name = if kind == 0xFE || kind == 0x01 { "Text" } else { "Data" };
    blocks.push(&mut fields, name, data);
    let name = label(kind).unwrap_or("Extension");
    let fields = source.finish(fields, at..blocks.end(), "Data");
    Some(Field::new(name, value, at..blocks.end()).with(fields))
}

/// Writes the packed byte of a graphics control extension, such as `0x09 · keep, transparent`.
fn graphics_flags(n: u64) -> String {
    let mut words = vec![
        disposal(n >> 2 & 7).map_or_else(|| format!("disposal {}", n >> 2 & 7), str::to_string),
    ];
    if n & 0x02 != 0 {
        words.push("waits for input".to_string());
    }
    if n & 0x01 != 0 {
        words.push("transparent".to_string());
    }
    format!("{} · {}", hex(n, 1), words.join(", "))
}

/// Looks up the way that a frame is cleared before the next one.
fn disposal(method: u64) -> Option<&'static str> {
    Some(match method {
        0 => "unspecified disposal",
        1 => "keep",
        2 => "restore to background",
        3 => "restore to previous",
        _ => return None,
    })
}

/// Reads the image block at `at` as image `number`.
fn image(source: &mut Source, at: u64, number: usize) -> Option<Field> {
    let head = source.head(at, 10);
    let mut record = Record::new(&head, at, Order::Little);
    record.raw("Separator", 1, hex(u64::from(IMAGE), 1));
    record.count("Left", 2);
    record.count("Top", 2);
    let width = record.count("Width", 2);
    let height = record.count("Height", 2);
    let flags = record.number("Flags", 1, |n| {
        let table = match n & 0x80 {
            0 => "no local colors".to_string(),
            _ => format!("{} local colors", 2 << (n & 7)),
        };
        let interlace = if n & 0x40 != 0 { ", interlaced" } else { "" };
        let sorted = if n & 0x20 != 0 { ", sorted" } else { "" };
        format!("{} · {table}{interlace}{sorted}", hex(n, 1))
    });
    let mut end = record.offset();
    let mut fields = record.fields;
    let value =
        width.zip(height).map(|(width, height)| dimensions(width, height)).unwrap_or_default();
    let name = format!("Image {number}");
    let Some(flags) = flags else {
        return Some(Field::new(name, value, at..end).with(fields));
    };
    if let Some(table) = color_table(source, "Local color table", flags, end) {
        end = table.range.end;
        fields.push(table);
    }
    if let Some(&code) = source.head(end, 1).first() {
        fields.push(Field::new("LZW minimum code size", code.to_string(), end..end + 1));
        let blocks = SubBlocks::read(source, end + 1);
        blocks.push(&mut fields, "Image data", in_bytes(blocks.range.end - blocks.range.start));
        end = blocks.end();
    }
    let fields = source.finish(fields, at..end, "Data");
    Some(Field::new(name, value, at..end).with(fields))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{child, names, read, read_tiled};
    use super::*;

    /// Writes a looping GIF of 320 × 240 pixels that has a comment and two frames.
    fn gif() -> Vec<u8> {
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend([0x40, 0x01, 0xF0, 0x00, 0x80, 0, 0]);
        bytes.extend([0, 0, 0, 0xFF, 0xFF, 0xFF]);
        bytes.extend(b"\x21\xFF\x0BNETSCAPE2.0\x03\x01\x00\x00\x00");
        bytes.extend(b"\x21\xFE\x03ded\x00");
        for _ in 0..2 {
            bytes.extend([0x21, 0xF9, 4, 0x08, 10, 0, 0, 0]);
            bytes.extend([0x2C, 0, 0, 0, 0, 0x40, 0x01, 0xF0, 0x00, 0x00]);
            bytes.extend([2, 3, 0x44, 0x01, 0x05, 0]);
        }
        bytes.push(0x3B);
        bytes
    }

    #[test]
    fn a_gif_reads_as_its_header_screen_colors_extensions_and_frames() {
        let root = read_tiled(fields, &gif());
        assert_eq!(root.value, "320 × 240");
        assert_eq!(
            names(&root),
            [
                "Header",
                "Logical screen descriptor",
                "Global color table",
                "Application",
                "Comment",
                "Graphics control",
                "Image 1",
                "Graphics control",
                "Image 2",
                "Trailer"
            ]
        );
        assert_eq!(child(&root, "Header").value, "GIF89a");
        assert_eq!(
            child(child(&root, "Logical screen descriptor"), "Flags").value,
            "0x80 · 2 global colors, 1-bit color resolution"
        );
        let application = child(&root, "Application");
        assert_eq!(application.value, "NETSCAPE2.0");
        assert_eq!(child(application, "Data").value, "loops forever");
        assert_eq!(child(&root, "Comment").value, "ded");
        let control = child(&root, "Graphics control");
        assert_eq!(control.value, "100 ms");
        assert_eq!(child(control, "Flags").value, "0x08 · restore to background");
        assert_eq!(child(control, "Transparent color").value, "0 · unused");
        let image = child(&root, "Image 1");
        assert_eq!(image.value, "320 × 240");
        assert_eq!(
            names(image),
            [
                "Separator",
                "Left",
                "Top",
                "Width",
                "Height",
                "Flags",
                "LZW minimum code size",
                "Image data",
                "Terminator"
            ]
        );
        assert_eq!(child(image, "Image data").value, "4 bytes");
    }

    #[test]
    fn a_gif_plain_text_extension_names_its_twelve_bytes_and_the_frame_after_it_still_reads() {
        let mut bytes = b"GIF89a\x01\x00\x01\x00\xF7\x00\x00".to_vec();
        bytes.extend([0; 3 * 256]);
        bytes.extend([0x21, 0x01, 12, 0, 0, 0, 0, 0x40, 0, 0x10, 0, 8, 16, 1, 0]);
        bytes.extend(b"\x02hi\x00");
        bytes.extend([0x21, 0xF9, 4, 0x0B, 0, 0, 7, 0]);
        bytes.extend([0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0x20, 2, 1, 0x44, 0]);
        bytes.push(0x3B);
        let root = read_tiled(fields, &bytes);
        assert_eq!(
            child(child(&root, "Logical screen descriptor"), "Flags").value,
            "0xF7 · 256 global colors, 8-bit color resolution"
        );
        let text = child(&root, "Plain text");
        assert_eq!(text.range, 0x30D..0x320);
        assert_eq!(text.value, "hi");
        assert_eq!(
            names(text),
            [
                "Introducer",
                "Label",
                "Block size",
                "Text grid left",
                "Text grid top",
                "Text grid width",
                "Text grid height",
                "Character cell width",
                "Character cell height",
                "Foreground color",
                "Background color",
                "Text",
                "Terminator"
            ]
        );
        assert_eq!(child(text, "Text grid width").value, "64");
        assert_eq!(child(text, "Character cell height").value, "16");
        let control = child(&root, "Graphics control");
        assert_eq!(
            child(control, "Flags").value,
            "0x0B · restore to background, waits for input, transparent"
        );
        assert_eq!(child(control, "Transparent color").value, "7");
        assert_eq!(child(child(&root, "Image 1"), "Flags").value, "0x20 · no local colors, sorted");
        assert_eq!(root.children.last().unwrap().name, "Trailer");
    }

    #[test]
    fn a_gif_that_sips_wrote_matches_the_offsets_of_an_independent_walk_and_of_file() {
        let bytes = include_bytes!("samples/gif-xmp-sips.gif");
        let root = read_tiled(fields, bytes);
        // `file` says "GIF image data, version 87a, 60 x 40".
        assert_eq!(root.value, "60 × 40");
        assert_eq!(child(&root, "Header").value, "GIF87a");
        assert_eq!(child(&root, "Global color table").range, 13..25);
        assert_eq!(child(&root, "Graphics control").range, 25..33);
        let application = child(&root, "Application");
        assert_eq!(
            (application.range.clone(), application.value.as_str()),
            (33..693, "XMP DataXMP")
        );
        assert_eq!(child(&root, "Image 1").range, 693..756);
        assert_eq!(child(&root, "Trailer").range, 756..757);
        assert_eq!(
            crate::magic::name(bytes, bytes.len() as u64).as_deref(),
            Some("GIF87a, 60 × 40")
        );
    }

    #[test]
    fn a_gif_cut_anywhere_or_with_garbage_after_its_header_gives_fields_that_nest() {
        let bytes = gif();
        for end in 6..bytes.len() {
            let root = read_tiled(fields, &bytes[..end]);
            assert_eq!(root.range.end, end as u64);
        }
        let root = read(fields, b"GIF87a\x01\x00\x01\x00\x00\x00\x00\x99\x99").unwrap();
        assert_eq!(names(&root), ["Header", "Logical screen descriptor", "Trailing bytes"]);
        assert!(read(fields, b"\xFF\xD8\xFF").is_none());
    }

    #[test]
    fn a_gif_of_many_small_frames_reads_to_its_end() {
        let mut bytes = b"GIF89a\x01\0\x01\0\0\0\0".to_vec();
        for _ in 0..2000 {
            bytes.extend(b"\x21\xF9\x04\0\x0A\0\0\0");
            bytes.extend(b"\x2C\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0");
        }
        bytes.push(0x3B);
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.children.last().unwrap().name, "Trailer");
    }
}

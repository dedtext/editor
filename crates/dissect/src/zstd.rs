//! The fields of Zstandard frames after RFC 8878.

use std::ops::Range;

use super::{
    MAX_FIELDS, Order, Record, Source, binary_size, blob, coded, finish, hex, in_bytes, size,
};
use crate::Field;
use crate::numbers::quantity;

/// The magic number of a Zstandard frame, in the order of its bytes.
const MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

/// The magic number of a skippable frame with its low 4 bits clear.
const SKIPPABLE: u32 = 0x184D_2A50;

/// Reads the fields of each frame of a Zstandard file.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    let head = source.head(0, 4);
    let skips = Order::Little.u32(&head, 0).is_some_and(|magic| magic & !0xF == SKIPPABLE);
    if head != MAGIC && !skips {
        return None;
    }
    let len = source.len;
    let mut children = Vec::new();
    let mut frames = 0;
    let mut content = Some(0u64);
    let mut at = 0;
    let mut zstandard = false;
    while at < len && children.len() < MAX_FIELDS && source.room() {
        let magic = source.head(at, 4);
        let frame = match Order::Little.u32(&magic, 0) {
            Some(0xFD2F_B528) => {
                zstandard = true;
                let (frame, size) = frame(source, at);
                content = content.zip(size).map(|(sum, size)| sum.saturating_add(size));
                frame
            }
            Some(magic) if magic & !0xF == SKIPPABLE => skippable(source, at),
            // LZ4 shares the skippable frames, so data of another format after them is not Zstandard.
            _ if !zstandard => return None,
            _ => break,
        };
        frames += 1;
        at = frame.range.end;
        children.push(frame);
    }
    let children = source.finish(children, 0..len, "Trailing bytes");
    let value = match content {
        Some(content) => {
            format!("{}, {}", quantity(frames, "frame"), in_bytes(content))
        }
        None => quantity(frames, "frame"),
    };
    Some(Field::new("Zstandard data", value, 0..len).with(children))
}

/// Reads the frame at `at` and the size of its content where its header gives one.
fn frame(source: &mut Source, at: u64) -> (Field, Option<u64>) {
    let mut children = vec![Field::new("Magic_Number", "0xFD2FB528", at..at + 4)];
    let (header, content) = frame_header(source, at + 4);
    let mut end = header.range.end;
    let complete = header.range.end - header.range.start == header_size(source, at + 4);
    children.push(header);
    let descriptor = source.head(at + 4, 1).first().copied().unwrap_or_default();
    let mut blocks = 0;
    let mut last = !complete;
    while !last && end < source.len && children.len() < MAX_FIELDS && source.room() {
        let Some((field, final_block)) = block(source, end) else { break };
        last = final_block;
        end = field.range.end;
        blocks += 1;
        children.push(field);
    }
    if last && complete && descriptor & 0x04 != 0 && end < source.len {
        let checksum = source.clip(end..end + 4);
        let bytes = source.head(end, 4);
        let value = Order::Little.u32(&bytes, 0).map_or(String::new(), |n| hex(u64::from(n), 4));
        children.push(Field::new("Content_Checksum", value, checksum.clone()).labeled("Checksum"));
        end = checksum.end;
    }
    let children = source.finish(children, at..end, "Data");
    (Field::new("Frame", quantity(blocks, "block"), at..end).with(children), content)
}

/// Measures the frame header at `at` from its descriptor.
fn header_size(source: &mut Source, at: u64) -> u64 {
    let descriptor = source.head(at, 1).first().copied().unwrap_or_default();
    let single = descriptor & 0x20 != 0;
    1 + u64::from(!single) + dictionary_size(descriptor) + content_size_size(descriptor)
}

/// Reads from `descriptor` how many bytes the Dictionary_ID field spans.
fn dictionary_size(descriptor: u8) -> u64 {
    [0, 1, 2, 4][usize::from(descriptor & 3)]
}

/// Reads from `descriptor` how many bytes the Frame_Content_Size field spans.
fn content_size_size(descriptor: u8) -> u64 {
    match descriptor >> 6 {
        0 => u64::from(descriptor & 0x20 != 0),
        flag => [0, 2, 4, 8][usize::from(flag)],
    }
}

/// Reads the frame header at `at` and the size of the frame's content where it gives one.
fn frame_header(source: &mut Source, at: u64) -> (Field, Option<u64>) {
    let size = header_size(source, at);
    let bytes = source.head(at, size);
    let mut record = Record::new(&bytes, at, Order::Little);
    let descriptor = record.number(("Frame_Header_Descriptor", "Descriptor"), 1, |n| {
        let n = n as u8;
        let mut parts = Vec::new();
        if content_size_size(n) > 0 {
            parts.push(format!("{}-byte size", content_size_size(n)));
        }
        if n & 0x20 != 0 {
            parts.push("single segment".into());
        }
        if n & 0x04 != 0 {
            parts.push("checksum".into());
        }
        if dictionary_size(n) > 0 {
            parts.push(format!("{}-byte dictionary", dictionary_size(n)));
        }
        if n & 0x08 != 0 {
            parts.push("reserved bit set".into());
        }
        match parts.is_empty() {
            true => hex(u64::from(n), 1),
            false => format!("{} · {}", hex(u64::from(n), 1), parts.join(", ")),
        }
    });
    let descriptor = descriptor.unwrap_or_default() as u8;
    if descriptor & 0x20 == 0 {
        record.number(("Window_Descriptor", "Window"), 1, |n| {
            format!("{} · {}", hex(n, 1), binary_size(window(n as u8)))
        });
    }
    let width = dictionary_size(descriptor) as usize;
    if width > 0 {
        record.number(("Dictionary_ID", "Dictionary"), width, |n| n.to_string());
    }
    let width = content_size_size(descriptor) as usize;
    let content = match width {
        0 => None,
        2 => {
            record.number(("Frame_Content_Size", "Size"), 2, |n| quantity(n as usize + 256, "byte"))
        }
        width => record.number(("Frame_Content_Size", "Size"), width, in_bytes),
    };
    let content = if width == 2 { content.map(|n| n + 256) } else { content };
    let end = record.offset().min(at + bytes.len() as u64);
    let header = Field::new("Frame_Header", in_bytes(end - at), at..end);
    (header.labeled("Header").with(record.fields), content)
}

/// Decodes a Window_Descriptor byte into a size in bytes.
fn window(descriptor: u8) -> u64 {
    let base = 1u64 << (10 + (descriptor >> 3));
    base + base / 8 * u64::from(descriptor & 7)
}

/// Names a Block_Type.
fn block_type(kind: u64) -> &'static str {
    ["Raw", "RLE", "Compressed", "Reserved"][(kind & 3) as usize]
}

/// Reads the block at `at`, and whether it is the last of its frame.
///
/// A block of the reserved type is last because nothing after it can be read. The block is none without its header.
fn block(source: &mut Source, at: u64) -> Option<(Field, bool)> {
    let header = source.head(at, 3);
    if header.is_empty() {
        return None;
    }
    let mut word = [0; 4];
    word[..header.len()].copy_from_slice(&header);
    let word = u32::from_le_bytes(word);
    let (last, kind, size) = (word & 1 != 0, u64::from(word >> 1 & 3), u64::from(word >> 3));
    let header_range = at..at + header.len() as u64;
    // The Block_Size of an RLE block counts the bytes that its one byte repeats to.
    let value = format!(
        "{} · {}{}{} {}",
        hex(u64::from(word), 3),
        if last { "last, " } else { "" },
        block_type(kind).to_lowercase(),
        if kind == 1 { " of" } else { "," },
        in_bytes(size)
    );
    let mut children = vec![Field::new("Block_Header", value, header_range).labeled("Header")];
    if header.len() < 3 {
        let children = finish(children, at..source.len, "Data");
        return Some((Field::new("Block", block_type(kind), at..source.len).with(children), true));
    }
    let width = if kind == 1 { 1 } else { size };
    let content = source.clip(at + 3..at + 3 + width);
    if !content.is_empty() {
        let mut field = blob("Block_Content", content.clone()).labeled("Content");
        if kind == 2 {
            field =
                field.with(finish(compressed(source, content.clone()), content.clone(), "Data"));
        }
        children.push(field);
    }
    let field = Field::new("Block", block_type(kind), at..content.end).with(children);
    Some((field, last || kind == 3 || content.end < at + 3 + width))
}

/// The fields of a block's content in order, up to the end of the content.
struct Sections {
    fields: Vec<Field>,
    /// The offset of the next field.
    at: u64,
    end: u64,
}

impl Sections {
    /// Adds `field` unless it is empty or ends past the content, and tells whether the field was added.
    fn push(&mut self, field: Field) -> bool {
        if field.range.end > self.end || field.range.is_empty() {
            return false;
        }
        self.at = field.range.end;
        self.fields.push(field);
        true
    }

    /// Adds a blob of the bytes from the next field to `end`, and whether it did.
    fn blob(&mut self, name: &str, end: u64) -> bool {
        let field = blob(name, self.at..end.max(self.at));
        self.push(field)
    }
}

/// Reads the sections of a compressed block whose content is the bytes of `content`.
///
/// The fields stop where a section runs past the end of the content.
fn compressed(source: &mut Source, content: Range<u64>) -> Vec<Field> {
    let mut sections = Sections { fields: Vec::new(), at: content.start, end: content.end };
    if literals(source, &mut sections) {
        sequences(source, &mut sections);
    }
    sections.fields
}

/// Reads the literals section, and whether it ends where its header says.
fn literals(source: &mut Source, sections: &mut Sections) -> bool {
    let at = sections.at;
    let head = source.head(at, 5);
    let Some(&first) = head.first() else { return false };
    let kind = first & 3;
    let (header_width, streams, bits) = match (kind, first >> 2 & 3) {
        (0 | 1, 0 | 2) => (1, 0, 5),
        (0 | 1, 1) => (2, 0, 12),
        (0 | 1, _) => (3, 0, 20),
        (_, 0) => (3, 1, 10),
        (_, 1) => (3, 4, 10),
        (_, 2) => (4, 4, 14),
        (_, _) => (5, 4, 18),
    };
    let Some(header) = head.get(..header_width) else { return false };
    let mut word = [0; 8];
    word[..header_width].copy_from_slice(header);
    let word = u64::from_le_bytes(word);
    let mask = (1 << bits) - 1;
    let shift = if header_width == 1 { 3 } else { 4 };
    let regenerated = word >> shift & mask;
    let compressed_size = word >> (4 + bits) & mask;
    let kind_name =
        coded(u64::from(kind), Some(["raw", "RLE", "Huffman", "treeless"][usize::from(kind)]));
    let value = match streams {
        0 => format!("{kind_name} · {}", in_bytes(regenerated)),
        _ => format!(
            "{kind_name} · {}, {} → {}",
            quantity(streams, "stream"),
            size(compressed_size),
            in_bytes(regenerated)
        ),
    };
    let header = Field::new("Literals_Section_Header", value, at..at + header_width as u64);
    if !sections.push(header.labeled("Literals")) {
        return false;
    }
    let width = match kind {
        0 => regenerated,
        1 => 1,
        _ => compressed_size,
    };
    let end = sections.at.saturating_add(width);
    if kind < 2 {
        return width == 0 || sections.blob("Literals", end);
    }
    if kind == 2 {
        let tree = source.head(sections.at, 1).first().copied().unwrap_or_default();
        let (width, value) = match tree {
            0..128 => {
                (1 + u64::from(tree), format!("FSE · {}", quantity(usize::from(tree) + 1, "byte")))
            }
            _ => (
                1 + (u64::from(tree) - 127).div_ceil(2),
                format!("direct · {} weights", tree - 127),
            ),
        };
        let at = sections.at;
        let field = Field::new("Huffman_Tree_Description", value, at..at + width);
        if !sections.push(field.labeled("Tree")) {
            return false;
        }
    }
    if streams == 1 {
        return sections.blob("Stream1", end);
    }
    let at = sections.at;
    let table = source.head(at, 6);
    let mut record = Record::new(&table, at, Order::Little);
    let sizes: Vec<u64> = ["Stream1_Size", "Stream2_Size", "Stream3_Size"]
        .into_iter()
        .filter_map(|name| record.count(name, 2))
        .collect();
    let value = sizes.iter().map(|&n| size(n)).collect::<Vec<_>>().join(", ");
    let field = Field::new("Jump_Table", value, at..at + 6).labeled("Jumps").with(record.fields);
    if sizes.len() < 3 || !sections.push(field) {
        return false;
    }
    for (name, width) in ["Stream1", "Stream2", "Stream3"].into_iter().zip(sizes) {
        if !sections.blob(name, sections.at.saturating_add(width)) {
            return false;
        }
    }
    sections.at < end && sections.blob("Stream4", end)
}

/// The tables of the sequences section in order.
///
/// Each has the shift of its mode, its largest code and the largest accuracy log that RFC 8878 allows.
const TABLES: [(&str, &str, u8, u32, u32); 3] = [
    ("Literals_Length_Table", "Literal lengths", 6, 35, 9),
    ("Offset_Table", "Offsets", 4, 31, 8),
    ("Match_Length_Table", "Match lengths", 2, 52, 9),
];

/// The most bytes that an FSE table description spans.
const FSE_TABLE: u64 = 256;

/// Reads the header of the sequences section, the tables that its modes call for and the bitstream.
fn sequences(source: &mut Source, sections: &mut Sections) {
    let at = sections.at;
    let head = source.head(at, 4);
    let Some(&first) = head.first() else { return };
    let (count, count_width) = match first {
        0..128 => (u64::from(first), 1),
        128..255 => (head.get(1).map_or(0, |&b| (u64::from(first) - 128) << 8 | u64::from(b)), 2),
        255 => (head.get(1..3).map_or(0, |b| u64::from(b[0]) + (u64::from(b[1]) << 8) + 0x7F00), 3),
    };
    let modes_width = usize::from(count > 0);
    let Some(bytes) = head.get(..count_width + modes_width) else { return };
    let mut record = Record::new(bytes, at, Order::Little);
    record.raw(("Number_of_Sequences", "Count"), count_width, size(count));
    let modes = match modes_width {
        0 => None,
        _ => record.number(("Symbol_Compression_Modes", "Modes"), 1, |n| {
            let names = ["predefined", "RLE", "FSE", "repeat"];
            let mode = |shift: u64| names[(n >> shift & 3) as usize];
            let reserved = if n & 3 != 0 { ", reserved bits set" } else { "" };
            format!("{} · LL {}, OF {}, ML {}{reserved}", hex(n, 1), mode(6), mode(4), mode(2))
        }),
    };
    let range = at..at + bytes.len() as u64;
    let header =
        Field::new("Sequences_Section_Header", quantity(count as usize, "sequence"), range);
    if !sections.push(header.labeled("Sequences").with(record.fields)) {
        return;
    }
    let Some(modes) = modes else { return };
    for (name, label, shift, largest, log) in TABLES {
        let at = sections.at;
        let (width, value) = match modes >> shift & 3 {
            1 => {
                let code = source.head(at, 1).first().copied().unwrap_or_default();
                (1, format!("RLE · code {code}"))
            }
            2 => {
                let bytes = source.head(at, FSE_TABLE.min(sections.end.saturating_sub(at)));
                let Some((width, log)) = fse_table(&bytes, largest, log) else { return };
                (width, format!("FSE · accuracy log {log}"))
            }
            _ => continue,
        };
        if !sections.push(Field::new(name, value, at..at + width).labeled(label)) {
            return;
        }
    }
    let field = blob("bitStream", sections.at..sections.end.max(sections.at));
    sections.push(field.labeled("Bitstream"));
}

/// Measures the FSE table description at the start of `bytes` as RFC 8878 section 4.1.1 describes.
///
/// It gives the width in bytes and the accuracy log. The table is none where it does not end inside `bytes`. It is
/// also none where its accuracy log is past `log` or a code past `largest` has a probability.
fn fse_table(bytes: &[u8], largest: u32, log: u32) -> Option<(u64, u32)> {
    let bits = |at: usize, count: u32| -> Option<i64> {
        (0..count).try_fold(0i64, |value, k| {
            let at = at + k as usize;
            let byte = *bytes.get(at / 8)?;
            Some(value | i64::from(byte >> (at % 8) & 1) << k)
        })
    };
    let accuracy = u32::try_from(bits(0, 4)?).ok()? + 5;
    if accuracy > log {
        return None;
    }
    let mut at = 4;
    let mut remaining = (1i64 << accuracy) + 1;
    let mut threshold = 1i64 << accuracy;
    let mut width = accuracy + 1;
    let mut symbol = 0;
    let mut zero = false;
    while remaining > 1 {
        if zero {
            loop {
                let repeat = bits(at, 2)?;
                at += 2;
                symbol += repeat as u32;
                if repeat < 3 {
                    break;
                }
            }
        }
        if symbol > largest {
            return None;
        }
        let max = 2 * threshold - 1 - remaining;
        let low = bits(at, width - 1)?;
        let value = match low < max {
            true => {
                at += width as usize - 1;
                low
            }
            false => {
                let full = bits(at, width)?;
                at += width as usize;
                if full >= threshold { full - max } else { full }
            }
        };
        // A value of 0 is the probability of "less than 1", which counts as 1.
        let probability = value - 1;
        remaining -= probability.abs();
        if remaining < 1 {
            return None;
        }
        zero = probability == 0;
        symbol += 1;
        while remaining < threshold {
            width -= 1;
            threshold >>= 1;
        }
    }
    Some(((at as u64).div_ceil(8), accuracy))
}

/// Reads the skippable frame at `at`.
fn skippable(source: &mut Source, at: u64) -> Field {
    let head = source.head(at, 8);
    let mut record = Record::new(&head, at, Order::Little);
    record.address("Magic_Number", 4);
    let size = record.number(("Frame_Size", "Size"), 4, in_bytes);
    let mut children = record.fields;
    let data = source.clip(at + 8..at + 8 + size.unwrap_or_default());
    children.push(blob("User_Data", data.clone()).labeled("Data"));
    let end = data.end.max(at + head.len() as u64);
    let value = quantity(size.unwrap_or_default() as usize, "byte");
    let children = finish(children, at..end, "Data");
    Field::new("Skippable frame", value, at..end).with(children)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        assert_cuts_tile, assert_tiled, child, names, read, read_tiled, unhex,
    };
    use super::*;

    /// `printf 'hello hello hello hello world\n' | zstd`
    fn hello() -> Vec<u8> {
        unhex("28b52ffd241e9500006068656c6c6f20776f726c640a0100f14a11a26c0632")
    }

    fn letters() -> Vec<u8> {
        unhex(concat!(
            "28b52ffd6491004d050032c70906f039691ec92328abdb3ffb9b313dabebc453d1a4e54df2ea9da8",
            "a6665229258bb96bed76d5073a20200243186b1ede11da01c501ae05d0eefc2d740d28f401c9325a",
            "06e01030e05d30249755d27ae1631b3481405081cbee69c1d6005a9c61f8e9992a1668a01d2f6763",
            "b88032802368cd0104c41ca0f108693bf803a23174c37e2ef0b9e086a346f48d6cef6471f2a24b81",
            "16f018803970d1a33cc25c206322577115b83ac8fb08ed"
        ))
    }

    #[test]
    fn a_zstandard_frame_reads_as_its_header_blocks_and_checksum() {
        let root = read_tiled(fields, &hello());
        assert_eq!(root.value, "1 frame, 30 bytes");
        let frame = child(&root, "Frame");
        assert_eq!(names(frame), ["Magic_Number", "Frame_Header", "Block", "Content_Checksum"]);
        let header = child(frame, "Frame_Header");
        assert_eq!(names(header), ["Frame_Header_Descriptor", "Frame_Content_Size"]);
        let descriptor = child(header, "Frame_Header_Descriptor");
        assert_eq!(descriptor.value, "0x24 · 1-byte size, single segment, checksum");
        assert_eq!(descriptor.label, "Descriptor");
        assert_eq!(child(header, "Frame_Content_Size").value, "30 bytes");
        let block = child(frame, "Block");
        assert_eq!(block.value, "Compressed");
        assert_eq!(child(block, "Block_Header").value, "0x000095 · last, compressed, 18 bytes");
        let content = child(block, "Block_Content");
        assert_eq!(
            names(content),
            ["Literals_Section_Header", "Literals", "Sequences_Section_Header", "bitStream"]
        );
        assert_eq!(child(content, "Literals_Section_Header").value, "0 · raw · 12 bytes");
        let sequences = child(content, "Sequences_Section_Header");
        assert_eq!(sequences.value, "1 sequence");
        let modes = child(sequences, "Symbol_Compression_Modes");
        assert_eq!(modes.value, "0x00 · LL predefined, OF predefined, ML predefined");
        assert_eq!(child(frame, "Content_Checksum").value, "0x32066CA2");
    }

    #[test]
    fn a_zstandard_block_with_huffman_literals_shows_its_tree_and_stream() {
        let root = read_tiled(fields, &letters());
        let frame = child(&root, "Frame");
        let header = child(frame, "Frame_Header");
        assert_eq!(child(header, "Frame_Content_Size").value, "401 bytes");
        let content = child(child(frame, "Block"), "Block_Content");
        assert_eq!(
            names(content),
            [
                "Literals_Section_Header",
                "Huffman_Tree_Description",
                "Stream1",
                "Sequences_Section_Header",
                "Offset_Table",
                "bitStream"
            ]
        );
        // A port of `FSE_readNCount` from zstd's `entropy_common.c` reads the table as 6 bytes.
        assert_eq!(child(content, "Offset_Table").range, 54..60);
        let literals = child(content, "Literals_Section_Header");
        assert_eq!(literals.value, "2 · Huffman · 1 stream, 39 → 115 bytes");
        assert_eq!(child(content, "Huffman_Tree_Description").value, "FSE · 7 bytes");
    }

    #[test]
    fn a_zstandard_file_reads_skippable_frames_raw_and_rle_blocks_and_a_window() {
        let mut bytes = vec![0x50, 0x2A, 0x4D, 0x18, 3, 0, 0, 0, 1, 2, 3];
        bytes.extend(MAGIC);
        bytes.extend([0x00, 0x58]);
        bytes.extend([(2 << 3) as u8, 0, 0]);
        bytes.extend(b"hi");
        bytes.extend([(5 << 3 | 1 << 1 | 1) as u8, 0, 0, b'z']);
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "2 frames");
        assert_eq!(names(&root), ["Skippable frame", "Frame"]);
        let skip = child(&root, "Skippable frame");
        assert_eq!(names(skip), ["Magic_Number", "Frame_Size", "User_Data"]);
        assert_eq!(child(skip, "Magic_Number").value, "0x184D2A50");
        let frame = child(&root, "Frame");
        assert_eq!(frame.value, "2 blocks");
        let header = child(frame, "Frame_Header");
        assert_eq!(child(header, "Window_Descriptor").value, "0x58 · 2 MiB");
        let blocks: Vec<_> = frame.children.iter().filter(|f| f.name == "Block").collect();
        assert_eq!(blocks[0].value, "Raw");
        assert_eq!(blocks[1].value, "RLE");
        assert_eq!(child(blocks[1], "Block_Content").range.clone().count(), 1);
        assert_eq!(frame.range.end, bytes.len() as u64);
    }

    #[test]
    fn a_zstandard_block_with_four_literal_streams_shows_its_jump_table_and_each_stream() {
        let header = 3 | 1 << 2 | 40 << 4 | 17 << 14;
        let mut content = u32::to_le_bytes(header)[..3].to_vec();
        content.extend([3, 0, 3, 0, 3, 0]);
        content.extend([0xAA; 11]);
        content.push(0);
        let mut bytes = MAGIC.to_vec();
        bytes.extend([0x20, 40]);
        bytes.extend(u32::to_le_bytes((content.len() as u32) << 3 | 2 << 1 | 1)[..3].to_vec());
        bytes.extend(&content);
        let root = read_tiled(fields, &bytes);
        let content = child(child(child(&root, "Frame"), "Block"), "Block_Content");
        assert_eq!(
            names(content),
            [
                "Literals_Section_Header",
                "Jump_Table",
                "Stream1",
                "Stream2",
                "Stream3",
                "Stream4",
                "Sequences_Section_Header"
            ]
        );
        let literals = child(content, "Literals_Section_Header");
        assert_eq!(literals.value, "3 · treeless · 4 streams, 17 → 40 bytes");
        assert_eq!(child(content, "Jump_Table").value, "3, 3, 3");
        assert_eq!(child(content, "Stream4").value, "2 bytes");
        assert_eq!(child(content, "Sequences_Section_Header").value, "0 sequences");
    }

    /// `zstd -19` of 900 random words.
    ///
    /// `zstd -lv` reads it as 1 frame of 6,780 bytes with the check 1d6fdffd.
    const FSE_TABLES: &[u8] = include_bytes!("samples/zstd-fse-tables.zst");

    #[test]
    fn a_zstandard_sequences_section_splits_its_fse_tables_from_its_bitstream() {
        let root = read_tiled(fields, FSE_TABLES);
        assert_eq!(root.value, "1 frame, 6,780 bytes");
        let frame = child(&root, "Frame");
        assert_eq!(child(frame, "Content_Checksum").value, "0x1D6FDFFD");
        let content = child(child(frame, "Block"), "Block_Content");
        let tail: Vec<_> = names(content).into_iter().rev().take(5).collect();
        assert_eq!(
            tail,
            [
                "bitStream",
                "Match_Length_Table",
                "Offset_Table",
                "Literals_Length_Table",
                "Sequences_Section_Header"
            ]
        );
        assert_eq!(child(content, "Sequences_Section_Header").value, "862 sequences");
        // A port of `FSE_readNCount` from zstd's `entropy_common.c` reads the tables as 7, 9 and 10 bytes.
        assert_eq!(child(content, "Literals_Length_Table").range, 512..519);
        assert_eq!(child(content, "Offset_Table").range, 519..528);
        assert_eq!(child(content, "Match_Length_Table").range, 528..538);
        assert_eq!(child(content, "Offset_Table").value, "FSE · accuracy log 7");
        assert_eq!(child(content, "bitStream").range, 538..1973);
    }

    #[test]
    fn a_zstandard_sequences_section_in_rle_mode_has_a_table_of_one_byte() {
        let mut content = vec![1 << 3, b'a'];
        content.extend([0x02, 0b0101_0100, 0x03, 0x01, 0x07, 0xAA, 0x80]);
        let mut bytes = MAGIC.to_vec();
        bytes.extend([0x20, 40]);
        bytes.extend(u32::to_le_bytes((content.len() as u32) << 3 | 2 << 1 | 1)[..3].to_vec());
        bytes.extend(&content);
        let root = read_tiled(fields, &bytes);
        let content = child(child(child(&root, "Frame"), "Block"), "Block_Content");
        assert_eq!(
            names(content),
            [
                "Literals_Section_Header",
                "Literals",
                "Sequences_Section_Header",
                "Literals_Length_Table",
                "Offset_Table",
                "Match_Length_Table",
                "bitStream"
            ]
        );
        let modes = child(child(content, "Sequences_Section_Header"), "Symbol_Compression_Modes");
        assert_eq!(modes.value, "0x54 · LL RLE, OF RLE, ML RLE");
        assert_eq!(child(content, "Offset_Table").value, "RLE · code 1");
        assert_eq!(child(content, "bitStream").range.clone().count(), 2);
    }

    #[test]
    fn zstandard_reserved_bits_and_rle_sizes_say_what_they_are() {
        let mut bytes = MAGIC.to_vec();
        bytes.extend([0x08, 0x58]);
        bytes.extend([(5 << 3 | 1 << 1 | 1) as u8, 0, 0, b'z']);
        let root = read_tiled(fields, &bytes);
        let frame = child(&root, "Frame");
        let descriptor = child(child(frame, "Frame_Header"), "Frame_Header_Descriptor");
        assert_eq!(descriptor.value, "0x08 · reserved bit set");
        assert_eq!(
            child(child(frame, "Block"), "Block_Header").value,
            "0x00002B · last, rle of 5 bytes"
        );
    }

    #[test]
    fn skippable_frames_before_another_format_are_not_zstandard() {
        // `printf hi | pzstd`, which `zstd -lv` reads as 1 Zstandard frame after 1 skippable frame.
        let bytes = unhex("502a4d18040000000f00000028b52ffd04581100006869fa3826ea");
        let root = read_tiled(fields, &bytes);
        assert_eq!(names(&root), ["Skippable frame", "Frame"]);
        assert_eq!(child(&root, "Frame").range, 12..27);
        let lz4 = unhex("502a4d180000000004224d186440a700000000");
        assert!(read(fields, &lz4).is_none());
    }

    #[test]
    fn a_cut_or_garbled_zstandard_file_gives_a_partial_tree_without_a_panic() {
        assert!(read(fields, b"\x28\xb5\x2f").is_none());
        assert!(read(fields, b"BZh9").is_none());
        for bytes in [hello(), letters()] {
            assert_cuts_tile(fields, &bytes);
            for flip in 4..bytes.len() {
                let mut garbled = bytes.clone();
                garbled[flip] ^= 0xFF;
                assert_tiled(&read(fields, &garbled).unwrap());
            }
        }
        let mut huge = MAGIC.to_vec();
        huge.extend([0xC4, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        assert_tiled(&read(fields, &huge).unwrap());
    }
}

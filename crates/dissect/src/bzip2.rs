//! The fields of bzip2 streams.
//!
//! Only the first block of a stream starts on a byte, so a field of bits stands for the bytes that contain them. A byte
//! that two fields share belongs to the first of them, so a field of one bit inside such a byte has no field.

use std::ops::Range;

use super::{MAX_FIELDS, MAX_READ, Source, blob, finish, hex, in_bytes, size};
use crate::Field;
use crate::numbers::quantity;

/// The 48 bits of π that start each block.
const BLOCK_MAGIC: u64 = 0x3141_5926_5359;

/// The 48 bits of √π that end a stream.
const END_MAGIC: u64 = 0x1772_4538_5090;

/// The bits of a block's header past its magic: the CRC, the randomized bit and the origin pointer.
const BLOCK_HEADER_BITS: u64 = 32 + 1 + 24;

/// A magic that marks a place in the stream.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    Block,
    End,
}

/// Reads the fields of each stream of a bzip2 file.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    if !is_header(&source.head(0, 4)) {
        return None;
    }
    let len = source.len;
    let mut children = Vec::new();
    let mut streams = 0;
    let mut blocks = 0;
    let mut level = 0;
    let mut at = 0;
    while at < len && children.len() < MAX_FIELDS && source.room() {
        let head = source.head(at, 4);
        if !is_header(&head) {
            break;
        }
        level = level.max(head[3] - b'0');
        streams += 1;
        at = stream(source, at, head[3], &mut children, &mut blocks);
    }
    let children = source.finish(children, 0..len, "Trailing bytes");
    let mut value = format!("{} of {}", source.total(blocks, "block"), block_size(level));
    if streams > 1 {
        value = format!("{}, {value}", quantity(streams, "stream"));
    }
    Some(Field::new("bzip2 data", value, 0..len).with(children))
}

/// Whether `head` is a stream header: `BZh` and a level from 1 to 9.
fn is_header(head: &[u8]) -> bool {
    head.len() == 4 && head.starts_with(b"BZh") && (b'1'..=b'9').contains(&head[3])
}

/// Writes the block size of a level, such as `900 kB`.
fn block_size(level: u8) -> String {
    format!("{} kB", u32::from(level) * 100)
}

/// Adds the fields of the stream at `at` to `fields`, and gives the offset past it.
///
/// The `level` is the digit of the stream's header.
///
/// A block whose end the budget keeps the scan from reaching has no field, so its bytes are unread.
fn stream(
    source: &mut Source,
    at: u64,
    level: u8,
    fields: &mut Vec<Field>,
    blocks: &mut usize,
) -> u64 {
    let header = vec![
        Field::new("HeaderMagic", "“BZ”", at..at + 2),
        Field::new("Version", "“h” · Huffman", at + 2..at + 3),
        Field::new("Level", coded_level(level), at + 3..at + 4),
    ];
    fields.push(Field::new("Stream header", block_size(level - b'0'), at..at + 4).with(header));
    let mut scanner = Scanner::default();
    let mut start = (at + 4) * 8;
    let mut block: Option<u64> = None;
    let limit = source.len;
    loop {
        let room = fields.len() < MAX_FIELDS && source.room();
        let found = room.then(|| scanner.find(source, start, limit));
        let Some(Some((bit, mark))) = found else {
            let Some(block) = block else { return at + 4 };
            if !room || scanner.cut {
                return block.div_ceil(8);
            }
            fields.push(self::block(source, block, limit * 8));
            return limit;
        };
        if let Some(block) = block.take() {
            fields.push(self::block(source, block, bit));
        }
        match mark {
            Mark::Block => {
                *blocks += 1;
                block = Some(bit);
                start = bit + 48;
            }
            Mark::End => {
                let footer = footer(source, bit);
                let end = footer.range.end;
                fields.push(footer);
                return end;
            }
        }
    }
}

/// Writes a stream's level digit with its block size, such as `“9” · 900 kB`.
fn coded_level(level: u8) -> String {
    format!("“{}” · {}", level as char, block_size(level.saturating_sub(b'0')))
}

/// The bytes that contain the bits of `bits`, less a first byte that the field before them shares.
fn bytes(bits: Range<u64>) -> Range<u64> {
    bits.start.div_ceil(8)..bits.end.div_ceil(8)
}

/// Reads the block whose magic starts at bit `start` and whose bits end at bit `end`.
fn block(source: &mut Source, start: u64, end: u64) -> Field {
    let range = bytes(start..end);
    let head = source.head(start / 8, 15);
    let mut bits = Bits { bytes: &head, base: start / 8 * 8, at: start, end, fields: Vec::new() };
    bits.field("BlockMagic", "", 48, |_| hex(BLOCK_MAGIC, 6));
    bits.field("BlockCRC", "Checksum", 32, |n| hex(n, 4));
    let randomized = bits.read(start + 80..start + 81) == Some(1);
    bits.field("Randomized", "", 1, |n| if n == 0 { "no".into() } else { "yes".into() });
    bits.field("OrigPtr", "Origin", 24, size);
    let mut children = bits.fields;
    let data = bytes(start + 48 + BLOCK_HEADER_BITS..end);
    let data = data.start.min(range.end)..range.end;
    if !data.is_empty() && children.len() == 4 {
        children.push(blob("Data", data));
    }
    let mut value = in_bytes(range.end - range.start);
    if randomized {
        value.push_str(", randomized");
    }
    let children = finish(children, range.clone(), "Data");
    Field::new("Block", value, range).with(children)
}

/// Reads the stream footer whose magic starts at bit `start`.
fn footer(source: &mut Source, start: u64) -> Field {
    let end = (start + 48 + 32).min(source.len * 8);
    let head = source.head(start / 8, 11);
    let mut bits = Bits { bytes: &head, base: start / 8 * 8, at: start, end, fields: Vec::new() };
    bits.field("FooterMagic", "", 48, |_| hex(END_MAGIC, 6));
    bits.field("StreamCRC", "Checksum", 32, |n| hex(n, 4));
    let range = bytes(start..end);
    let children = finish(bits.fields, range.clone(), "Data");
    Field::new("Stream footer", "", range).with(children)
}

/// The fields of a run of bits that read most significant bit first.
struct Bits<'a> {
    bytes: &'a [u8],
    /// The offset in bits of the first of `bytes`.
    base: u64,
    /// The offset in bits of the next field.
    at: u64,
    /// The offset in bits that each field ends before.
    end: u64,
    fields: Vec<Field>,
}

impl Bits<'_> {
    /// Reads the next `width` bits, up to 57, and adds a field of the bytes that contain them.
    fn field(&mut self, name: &str, label: &str, width: u64, show: impl FnOnce(u64) -> String) {
        let bits = self.at..self.at + width;
        self.at = bits.end;
        let Some(value) = self.read(bits.clone()) else { return };
        let range = bytes(bits);
        if !range.is_empty() {
            self.fields.push(Field::new(name, show(value), range).labeled(label));
        }
    }

    fn read(&self, bits: Range<u64>) -> Option<u64> {
        if bits.end > self.end {
            return None;
        }
        let first = usize::try_from((bits.start - self.base) / 8).ok()?;
        let last = usize::try_from((bits.end - self.base).div_ceil(8)).ok()?;
        let word =
            self.bytes.get(first..last)?.iter().fold(0u64, |word, &b| word << 8 | u64::from(b));
        let tail = (last as u64 * 8 + self.base) - bits.end;
        Some(word >> tail & ((1 << (bits.end - bits.start)) - 1))
    }
}

/// Finds the magics of blocks and stream ends at any bit.
#[derive(Default)]
struct Scanner {
    /// The bytes read last and the offset of the first of them.
    buffer: Vec<u8>,
    at: u64,
    /// Whether the budget stopped the scan before its limit.
    cut: bool,
}

impl Scanner {
    /// Finds the first magic that starts at bit `start` or later, in the bytes before `limit`.
    fn find(&mut self, source: &mut Source, start: u64, limit: u64) -> Option<(u64, Mark)> {
        let mut window = 0u64;
        let mut offset = start / 8;
        while offset < limit {
            let byte = self.byte(source, offset)?;
            window = window << 8 | u64::from(byte);
            offset += 1;
            for shift in (0..8).rev() {
                let Some(bit) = (offset * 8).checked_sub(48 + shift) else { continue };
                if bit < start {
                    continue;
                }
                match window >> shift & 0xFFFF_FFFF_FFFF {
                    BLOCK_MAGIC => return Some((bit, Mark::Block)),
                    END_MAGIC => return Some((bit, Mark::End)),
                    _ => {}
                }
            }
        }
        None
    }

    /// Reads the byte at `offset` from the buffer, and fills the buffer from the file when the byte is outside it.
    fn byte(&mut self, source: &mut Source, offset: u64) -> Option<u8> {
        let index = offset.checked_sub(self.at).and_then(|k| usize::try_from(k).ok());
        if let Some(&byte) = index.and_then(|k| self.buffer.get(k)) {
            return Some(byte);
        }
        self.buffer = source.head(offset, MAX_READ);
        self.at = offset;
        self.cut = self.buffer.is_empty();
        self.buffer.first().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_tiled, child, names, read, read_tiled, unhex};
    use super::*;

    /// `printf 'hello hello hello hello world\n' | bzip2`
    fn hello() -> Vec<u8> {
        unhex(concat!(
            "425a6839314159265359faeb410b000005518000104000064490802000212a6998820c988fb06c31",
            "7a40406c5c2ee48a70a121f5d68216"
        ))
    }

    /// Writes bits most significant first.
    #[derive(Default)]
    struct Writer {
        bytes: Vec<u8>,
        bits: u64,
    }

    impl Writer {
        fn put(&mut self, value: u64, width: u64) {
            for k in (0..width).rev() {
                if self.bits.is_multiple_of(8) {
                    self.bytes.push(0);
                }
                let bit = (value >> k & 1) as u8;
                *self.bytes.last_mut().unwrap() |= bit << (7 - self.bits % 8);
                self.bits += 1;
            }
        }
    }

    fn two_blocks() -> Vec<u8> {
        let mut writer = Writer::default();
        writer.bytes.extend(b"BZh1");
        writer.bits = 32;
        writer.put(BLOCK_MAGIC, 48);
        writer.put(0xAABB_CCDD, 32);
        writer.put(0, 1);
        writer.put(7, 24);
        writer.put(0x15, 5);
        writer.put(BLOCK_MAGIC, 48);
        writer.put(0x1122_3344, 32);
        writer.put(1, 1);
        writer.put(300, 24);
        writer.put(0, 64);
        writer.put(END_MAGIC, 48);
        writer.put(0xDEAD_BEEF, 32);
        writer.bytes
    }

    #[test]
    fn a_bzip2_stream_reads_as_its_header_blocks_and_footer() {
        let root = read_tiled(fields, &hello());
        assert_eq!(root.value, "1 block of 900 kB");
        assert_eq!(names(&root), ["Stream header", "Block", "Stream footer"]);
        let header = child(&root, "Stream header");
        assert_eq!(names(header), ["HeaderMagic", "Version", "Level"]);
        assert_eq!(child(header, "Level").value, "“9” · 900 kB");
        let block = child(&root, "Block");
        assert_eq!(names(block), ["BlockMagic", "BlockCRC", "Randomized", "OrigPtr", "Data"]);
        assert_eq!(child(block, "BlockMagic").range, 4..10);
        assert_eq!(child(block, "BlockCRC").value, "0xFAEB410B");
        assert_eq!(child(block, "Randomized").range, 14..15);
        assert_eq!(child(block, "OrigPtr").range, 15..18);
        assert_eq!(child(block, "OrigPtr").value, "10");
        let footer = child(&root, "Stream footer");
        assert_eq!(names(footer), ["FooterMagic", "StreamCRC"]);
        assert_eq!(child(footer, "StreamCRC").value, "0xFAEB410B");
        assert_eq!(footer.range.end, hello().len() as u64);
    }

    #[test]
    fn bzip2_blocks_and_footers_that_start_inside_a_byte_are_found_and_kept_apart() {
        let bytes = two_blocks();
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "2 blocks of 100 kB");
        assert_eq!(names(&root), ["Stream header", "Block", "Block", "Stream footer"]);
        let second = &root.children[2];
        assert_eq!(child(second, "BlockCRC").value, "0x11223344");
        assert_eq!(second.value, "21 bytes, randomized");
        assert_eq!(child(second, "OrigPtr").value, "300");
        let footer = child(&root, "Stream footer");
        assert_eq!(child(footer, "StreamCRC").value, "0xDEADBEEF");
        assert_eq!(footer.range.end, bytes.len() as u64);
    }

    #[test]
    fn concatenated_bzip2_streams_each_read_as_their_own_header_and_footer() {
        let mut bytes = hello();
        bytes.extend(two_blocks());
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "2 streams, 3 blocks of 900 kB");
        assert_eq!(root.children.iter().filter(|f| f.name == "Stream header").count(), 2);
    }

    #[test]
    fn a_cut_or_garbled_bzip2_file_gives_a_partial_tree_without_a_panic() {
        assert!(read(fields, b"BZh0").is_none());
        assert!(read(fields, b"BZ").is_none());
        for bytes in [hello(), two_blocks()] {
            for cut in 4..bytes.len() {
                assert_tiled(&read(fields, &bytes[..cut]).unwrap());
            }
            for flip in 4..bytes.len() {
                let mut garbled = bytes.clone();
                garbled[flip] ^= 0xFF;
                assert_tiled(&read(fields, &garbled).unwrap());
            }
        }
        let root = read(fields, &hello()[..12]).unwrap();
        assert_eq!(names(&root), ["Stream header", "Block"]);
    }
}

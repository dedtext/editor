//! The fields of an XZ stream.

use std::ops::Range;

use super::{
    MAX_FIELDS, MAX_READ, Order, Record, Source, UNREAD, binary_size, blob, coded, finish, hex,
    in_bytes, leb128,
};
use crate::Field;
use crate::numbers::quantity;

/// The first bytes of every stream.
const HEADER_MAGIC: &[u8] = b"\xfd7zXZ\0";

/// The last bytes of every stream.
const FOOTER_MAGIC: &[u8] = b"YZ";

/// The bytes of a stream header or a stream footer.
const FRAME: u64 = 12;

/// The bit of a block's flags that marks its compressed size.
const COMPRESSED_SIZE: u64 = 0x40;

/// The bit of a block's flags that marks its uncompressed size.
const UNCOMPRESSED_SIZE: u64 = 0x80;

/// The bits of a block's flags that the format reserves.
const RESERVED_FLAGS: u64 = 0x3C;

/// The ID of the LZMA2 filter.
const LZMA2: u64 = 0x21;

/// The bytes that a walk over LZMA2 chunks reads at once.
const CHUNK_WINDOW: u64 = 64;

/// A stream that its footer and index locate.
struct Stream {
    range: Range<u64>,
    /// The offset of its index.
    index: u64,
    walk: Walk,
}

/// The bounds and sums that a walk over every record of an index finds.
struct Walk {
    records: u64,
    /// The padded bytes of the blocks that the records count.
    blocks: u64,
    /// The offset past the last record.
    list_end: u64,
    /// The offset past the index's CRC32.
    end: u64,
}

/// The fields of one stream.
struct Part {
    range: Range<u64>,
    fields: Vec<Field>,
    blocks: u64,
    /// Whether the stream ends with its footer.
    complete: bool,
}

/// Reads the fields of the streams of an XZ file.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    if !source.has(0, HEADER_MAGIC) {
        return None;
    }
    let len = source.len;
    let mut summary = Summary::default();
    let streams = streams(source);
    let parts: Vec<Part> = match streams.first() {
        Some(first) if first.range.start == 0 => {
            streams.iter().map(|stream| self::stream(source, stream, &mut summary)).collect()
        }
        _ => partial(source, &mut summary),
    };
    let several = parts.len() > 1;
    let complete = parts.last().is_some_and(|part| part.complete);
    let mut children = Vec::new();
    let mut at = 0;
    for (k, part) in parts.into_iter().enumerate() {
        children.push(blob("Stream Padding", at..part.range.start));
        at = part.range.end;
        summary.blocks = summary.blocks.saturating_add(part.blocks);
        match several {
            true => {
                let name = format!("Stream {}", k + 1);
                let value = quantity(part.blocks as usize, "block");
                let fields = source.finish(part.fields, part.range.clone(), "Data");
                children.push(Field::new(name, value, part.range).with(fields));
            }
            false => children.extend(part.fields),
        }
    }
    let padding = if complete { zeros(source, at) } else { at };
    children.push(blob("Stream Padding", at..padding));
    let children = source.finish(children, 0..len, "Trailing bytes");
    Some(Field::new("XZ stream", summary.value(), 0..len).with(children))
}

/// The filters, check and blocks that the root of the tree shows.
#[derive(Default)]
struct Summary {
    filters: String,
    check: Option<&'static str>,
    blocks: u64,
}

impl Summary {
    fn value(&self) -> String {
        let parts = [self.filters.clone(), self.check.unwrap_or_default().into()];
        let mut parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
        if self.blocks > 0 {
            parts.push(quantity(self.blocks as usize, "block"));
        }
        parts.join(" · ")
    }
}

/// Walks back from the end of the file to find its streams.
///
/// A footer's backward size locates the index, and the records of the index locate the stream's header.
fn streams(source: &mut Source) -> Vec<Stream> {
    let mut streams = Vec::new();
    let mut end = padding_start(source, source.len);
    while end >= 2 * FRAME && streams.len() < MAX_FIELDS {
        let Some(stream) = stream_before(source, end) else { break };
        end = padding_start(source, stream.range.start);
        streams.push(stream);
    }
    streams.reverse();
    streams
}

/// Locates the stream that ends at `end`.
fn stream_before(source: &mut Source, end: u64) -> Option<Stream> {
    let footer = end.checked_sub(FRAME)?;
    if !source.has(footer + 10, FOOTER_MAGIC) {
        return None;
    }
    let backward = Order::Little.u32(&source.head(footer + 4, 4), 0)?;
    let index = footer.checked_sub((u64::from(backward) + 1) * 4)?;
    let walk = walk_index(source, index, footer)?;
    if walk.end != footer {
        return None;
    }
    let start = index.checked_sub(walk.blocks)?.checked_sub(FRAME)?;
    source.has(start, HEADER_MAGIC).then_some(Stream { range: start..end, index, walk })
}

/// Walks back from `end` over the zero words of stream padding.
///
/// The walk reads through the budget, so it stops where the budget does.
fn padding_start(source: &mut Source, end: u64) -> u64 {
    let mut end = end - end % 4;
    while end > 0 {
        let start = end.saturating_sub(MAX_READ);
        let bytes = source.head(start, end - start);
        let zeros = bytes.rchunks_exact(4).take_while(|word| word == &[0; 4]).count() as u64;
        end -= zeros * 4;
        if end > start || zeros == 0 {
            break;
        }
    }
    end
}

/// Walks forward from `at` over the zero words of stream padding.
fn zeros(source: &mut Source, at: u64) -> u64 {
    let mut words = Cursor::new(at, source.len, MAX_READ);
    while words.peek(source, 4) == Some(&[0; 4][..]) {
        words.at += 4;
    }
    words.at
}

/// Reads the fields of the stream that its footer and index locate.
fn stream(source: &mut Source, stream: &Stream, summary: &mut Summary) -> Part {
    let start = stream.range.start;
    let (header, check) = header(source, start);
    summary.check = summary.check.or(check.and_then(check_name));
    let check_size = check.map_or(0, check_size);
    let mut fields = vec![header];
    let mut records = Cursor::new(stream.index + 1, stream.walk.list_end, MAX_READ);
    records.number(source);
    let mut at = start + FRAME;
    let mut block_count = 0;
    while block_count < stream.walk.records && block_count < MAX_FIELDS as u64 && source.room() {
        let (Some(unpadded), Some(uncompressed)) = (records.number(source), records.number(source))
        else {
            break;
        };
        let end = at.saturating_add(padded(unpadded)).min(stream.index);
        let (block, filters) = block(source, at..end, unpadded, Some(uncompressed), check_size);
        if summary.filters.is_empty() {
            summary.filters = filters;
        }
        fields.push(block);
        block_count += 1;
        at = end;
    }
    if at < stream.index && source.room() {
        let rest = quantity((stream.walk.records - block_count) as usize, "block");
        fields.push(Field::new("Blocks", rest, at..stream.index));
    }
    let footer_at = stream.range.end - FRAME;
    fields.push(index(source, stream.index..footer_at, &stream.walk));
    fields.push(footer(source, footer_at));
    Part { range: stream.range.clone(), fields, blocks: stream.walk.records, complete: true }
}

/// Walks the streams of a file forward from its first header, for a file whose end does not locate them.
fn partial(source: &mut Source, summary: &mut Summary) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    let mut at = 0;
    while parts.len() < MAX_FIELDS && source.room() {
        let part = forward(source, at, summary);
        let (complete, end) = (part.complete, part.range.end);
        parts.push(part);
        if !complete {
            break;
        }
        at = zeros(source, end);
        if !source.has(at, HEADER_MAGIC) {
            break;
        }
    }
    parts
}

/// Walks the stream at `start` forward from its header.
///
/// A block ends where the Compressed Size in its header says, or else where its LZMA2 chunks end. The walk stops at a
/// block whose end it cannot find, and the stream is complete where the walk reaches its footer.
fn forward(source: &mut Source, start: u64, summary: &mut Summary) -> Part {
    let len = source.len;
    let (header, check) = header(source, start);
    summary.check = summary.check.or(check.and_then(check_name));
    let check_size = check.map_or(0, check_size);
    let mut fields = vec![header];
    let mut at = start.saturating_add(FRAME).min(len);
    let mut blocks = 0;
    let mut complete = false;
    while at < len && blocks < MAX_FIELDS as u64 && source.room() {
        let Some(&first) = source.head(at, 1).first() else { break };
        if first == 0 {
            if let Some(walk) = walk_index(source, at, len) {
                fields.push(index(source, at..walk.end, &walk));
                at = walk.end;
                if source.has(at + 10, FOOTER_MAGIC) {
                    fields.push(footer(source, at));
                    at += FRAME;
                    complete = true;
                }
            }
            break;
        }
        let header_end = at + (u64::from(first) + 1) * 4;
        if header_end > len {
            break;
        }
        let bytes = source.head(at, header_end - at);
        let header = block_header(&bytes, at);
        if summary.filters.is_empty() {
            summary.filters = header.filters.clone();
        }
        let data_end = match header.compressed {
            Some(size) => header_end.checked_add(size),
            None if header.last == Some(LZMA2) => lzma2_end(source, header_end, len),
            None => None,
        };
        let unpadded = data_end.and_then(|end| (end - at).checked_add(check_size));
        match unpadded.map(|unpadded| (unpadded, at.saturating_add(padded(unpadded)))) {
            Some((unpadded, end)) if end <= len => {
                let (block, _) = block(source, at..end, unpadded, header.uncompressed, check_size);
                fields.push(block);
                blocks += 1;
                at = end;
            }
            _ => {
                // The block runs past the end of the file, or its end is not known.
                let data_end = data_end.filter(|&end| end <= len).unwrap_or(len);
                let mut parts = vec![header.field];
                parts.push(blob("Compressed Data", header_end..data_end));
                let parts = source.finish(parts, at..len, "Data");
                fields.push(Field::new("Block", header.filters, at..len).with(parts));
                at = len;
            }
        }
    }
    Part { range: start..at, fields, blocks, complete }
}

/// Finds where the LZMA2 chunks that start at `start` end.
///
/// The xz format does not describe LZMA2, so the layout of a chunk is that of liblzma's `lzma2_decoder.c`.
fn lzma2_end(source: &mut Source, start: u64, limit: u64) -> Option<u64> {
    let mut chunks = Cursor::new(start, limit, CHUNK_WINDOW);
    while !source.spent() {
        let head = chunks.peek(source, 6)?;
        let control = *head.first()?;
        let width = match control {
            0x00 => return Some(chunks.at + 1),
            0x01 | 0x02 => 4 + u64::from(u16::from_be_bytes([*head.get(1)?, *head.get(2)?])),
            0x80.. => {
                let packed = u64::from(u16::from_be_bytes([*head.get(3)?, *head.get(4)?])) + 1;
                5 + u64::from(control >= 0xC0) + packed
            }
            _ => return None,
        };
        chunks.at += width;
    }
    None
}

/// Reads a run of a file forward in windows.
struct Cursor {
    /// The offset of the next byte.
    at: u64,
    end: u64,
    /// The most bytes that one read takes.
    reach: u64,
    window: Vec<u8>,
    /// The offset of the first byte of `window`.
    start: u64,
}

impl Cursor {
    fn new(at: u64, end: u64, reach: u64) -> Cursor {
        Cursor { at, end, reach, window: Vec::new(), start: at }
    }

    /// Looks at the next `count` bytes without passing over them, or fewer where the run ends first.
    ///
    /// It is none where the budget refuses a read.
    fn peek(&mut self, source: &mut Source, count: u64) -> Option<&[u8]> {
        let count = count.min(self.end.saturating_sub(self.at));
        let window_end = self.start + self.window.len() as u64;
        if self.at < self.start || window_end < self.at.saturating_add(count) {
            let stop = self.at.saturating_add(self.reach.max(count)).min(self.end);
            self.window = source.read(self.at..stop)?;
            self.start = self.at;
        }
        let from = usize::try_from(self.at - self.start).ok()?;
        self.window.get(from..from.checked_add(usize::try_from(count).ok()?)?)
    }

    /// Reads the next multibyte integer and passes over it.
    fn number(&mut self, source: &mut Source) -> Option<u64> {
        let (value, width) = multibyte(self.peek(source, 9)?)?;
        self.at += width as u64;
        Some(value)
    }
}

/// Reads a multibyte integer of at most 9 bytes that does not end with a zero byte.
fn multibyte(bytes: &[u8]) -> Option<(u64, usize)> {
    let (value, width) = leb128(bytes.get(..bytes.len().min(9))?)?;
    (width == 1 || bytes.get(width - 1) != Some(&0)).then_some((value, width))
}

/// Walks every record of the index at `start`, or gives none where the index does not end by `limit`.
///
/// The walk reads the index a window at a time, so the read budget bounds it rather than [`MAX_READ`].
fn walk_index(source: &mut Source, start: u64, limit: u64) -> Option<Walk> {
    let mut cursor = Cursor::new(start, limit, MAX_READ);
    if cursor.peek(source, 1)?.first() != Some(&0) {
        return None;
    }
    cursor.at += 1;
    let records = cursor.number(source)?;
    // Each record spans at least 2 bytes.
    if records > limit.saturating_sub(cursor.at) / 2 {
        return None;
    }
    let mut blocks = 0u64;
    for _ in 0..records {
        let unpadded = cursor.number(source)?;
        cursor.number(source)?;
        blocks = blocks.checked_add(padded(unpadded))?;
    }
    let list_end = cursor.at;
    let end = list_end + (4 - (list_end - start) % 4) % 4 + 4;
    (end <= limit).then_some(Walk { records, blocks, list_end, end })
}

/// Reads the stream header at `at`, and the check type of its flags.
fn header(source: &mut Source, at: u64) -> (Field, Option<u64>) {
    let bytes = source.head(at, FRAME);
    let mut record = Record::new(&bytes, at, Order::Little);
    record.raw("Header Magic Bytes", 6, "FD 37 7A 58 5A 00");
    let check = stream_flags(&mut record);
    record.address("CRC32", 4);
    let range = source.clip(at..at + FRAME);
    let fields = finish(record.fields, range.clone(), "Data");
    (Field::new("Stream Header", "", range).with(fields), check)
}

/// Reads the stream footer at `at`.
fn footer(source: &mut Source, at: u64) -> Field {
    let bytes = source.head(at, FRAME);
    let mut record = Record::new(&bytes, at, Order::Little);
    record.address("CRC32", 4);
    record.number("Backward Size", 4, |n| quantity(((n + 1) * 4) as usize, "byte"));
    stream_flags(&mut record);
    record.raw("Footer Magic Bytes", 2, "“YZ”");
    let range = source.clip(at..at + FRAME);
    let fields = finish(record.fields, range.clone(), "Data");
    Field::new("Stream Footer", "", range).with(fields)
}

/// Reads the stream flags and gives the check type in their second byte.
fn stream_flags(record: &mut Record) -> Option<u64> {
    let bytes = record.raw("Stream Flags", 2, "")?;
    let (&version, &bits) = (bytes.first()?, bytes.get(1)?);
    let check = u64::from(bits & 0x0F);
    if let Some(field) = record.fields.last_mut() {
        field.value = coded(check, check_name(check));
        if version != 0 || bits & 0xF0 != 0 {
            field.value.push_str(", reserved bits set");
        }
    }
    Some(check)
}

/// Reads the fields of the index in `range` up to the end of the records that `walk` found.
///
/// It lists the records in its first read, and the rest of the list is one span.
fn index(source: &mut Source, range: Range<u64>, walk: &Walk) -> Field {
    let value = quantity(walk.records as usize, "record");
    let bytes = source.head(range.start, walk.list_end - range.start);
    let mut record = Record::new(&bytes, range.start, Order::Little);
    record.raw("Index Indicator", 1, "00");
    if record.varint("Number of Records", multibyte, super::size).is_none() {
        let fields = source.finish(record.fields, range.clone(), UNREAD);
        return Field::new("Index", value, range).with(fields);
    }
    let list = record.offset()..walk.list_end;
    let mark = record.fields.len();
    let mut record_count = 0;
    while record_count < walk.records && record_count < MAX_FIELDS as u64 {
        let start = record.fields.len();
        let unpadded = record.varint("Unpadded Size", multibyte, in_bytes);
        let uncompressed = record.varint("Uncompressed Size", multibyte, in_bytes);
        let (Some(_), Some(uncompressed)) = (unpadded, uncompressed) else {
            record.fields.truncate(start);
            break;
        };
        record.group(start, "Record", in_bytes(uncompressed));
        record_count += 1;
    }
    let records = record.fields.split_off(mark);
    let mut children = record.fields;
    if !list.is_empty() {
        let rest = if record_count < walk.records { UNREAD } else { "Data" };
        let records = source.finish(records, list.clone(), rest);
        children.push(Field::new("List of Records", value.clone(), list).with(records));
    }
    let crc = walk.end - 4;
    children.push(blob("Index Padding", walk.list_end..crc));
    let bytes = source.head(crc, 4);
    let checksum = Order::Little.u32(&bytes, 0).map_or(String::new(), |n| hex(u64::from(n), 4));
    children.push(Field::new("CRC32", checksum, crc..walk.end));
    let children = source.finish(children, range.clone(), "Data");
    Field::new("Index", value, range).with(children)
}

/// Reads the block in `range` and gives the names of its filters.
fn block(
    source: &mut Source,
    range: Range<u64>,
    unpadded: u64,
    uncompressed: Option<u64>,
    check_size: u64,
) -> (Field, String) {
    let first = source.head(range.start, 1);
    let header_size = first.first().map_or(0, |&n| (u64::from(n) + 1) * 4);
    let check_start = range.end.saturating_sub(check_size).max(range.start);
    let data_end = range.start.saturating_add(unpadded).saturating_sub(check_size);
    if first == [0] || range.start + header_size > data_end || data_end > check_start {
        return (blob("Block", range), String::new());
    }
    let header_end = range.start + header_size;
    let bytes = source.head(range.start, header_size);
    let header = block_header(&bytes, range.start);
    let filters = header.filters;
    let mut children = vec![header.field];
    children.push(blob("Compressed Data", header_end..data_end));
    children.push(blob("Block Padding", data_end..check_start));
    if check_start < range.end {
        let check = source.head(check_start, range.end - check_start);
        children.push(Field::new("Check", digest(&check), check_start..range.end));
    }
    let value = match uncompressed {
        Some(uncompressed) => format!("{filters} · {}", in_bytes(uncompressed)),
        None => filters.clone(),
    };
    let children = source.finish(children, range.clone(), "Data");
    (Field::new("Block", value, range).with(children), filters)
}

/// The fields of a block header and the sizes and filters that they give.
struct BlockHeader {
    field: Field,
    filters: String,
    compressed: Option<u64>,
    uncompressed: Option<u64>,
    /// The ID of the last filter.
    last: Option<u64>,
}

/// Reads the block header in `bytes` at `at`.
fn block_header(bytes: &[u8], at: u64) -> BlockHeader {
    let mut record = Record::new(bytes, at, Order::Little);
    record.number("Block Header Size", 1, |n| in_bytes((n + 1) * 4));
    let flags = record.number("Block Flags", 1, |n| {
        let mut parts = vec![quantity((n & 3) as usize + 1, "filter")];
        if n & COMPRESSED_SIZE != 0 {
            parts.push("compressed size".into());
        }
        if n & UNCOMPRESSED_SIZE != 0 {
            parts.push("uncompressed size".into());
        }
        if n & RESERVED_FLAGS != 0 {
            parts.push("reserved bits set".into());
        }
        format!("{} · {}", hex(n, 1), parts.join(", "))
    });
    let flags = flags.unwrap_or_default();
    let compressed = match flags & COMPRESSED_SIZE {
        0 => None,
        _ => record.varint("Compressed Size", multibyte, in_bytes),
    };
    let uncompressed = match flags & UNCOMPRESSED_SIZE {
        0 => None,
        _ => record.varint("Uncompressed Size", multibyte, in_bytes),
    };
    let mut filters = Vec::new();
    let mut last = None;
    let mark = record.fields.len();
    for _ in 0..(flags & 3) + 1 {
        let start = record.fields.len();
        let Some(id) = record.varint("Filter ID", multibyte, |n| coded(n, filter_name(n))) else {
            break;
        };
        let Some(size) = record.varint("Size of Properties", multibyte, in_bytes) else { break };
        let width = usize::try_from(size).unwrap_or(usize::MAX);
        let properties = match width {
            0 => None,
            _ => record.raw("Filter Properties", width, ""),
        };
        if let (Some(properties), Some(field)) = (properties, record.fields.last_mut()) {
            field.value = filter_properties(id, properties);
        }
        let name = filter_name(id).map_or_else(|| hex(id, 1), String::from);
        record.group(start, "Filter Flags", name.clone());
        filters.push(name);
        last = Some(id);
    }
    record.group(mark, "List of Filter Flags", filters.join(", "));
    let end = (bytes.len() as u64).saturating_sub(4);
    let pad = end.saturating_sub(record.offset() - at);
    if pad > 0 && record.offset() > at {
        record.raw("Header Padding", pad as usize, in_bytes(pad));
    }
    record.address("CRC32", 4);
    let range = at..at + bytes.len() as u64;
    let fields = finish(record.fields, range.clone(), "Data");
    let field = Field::new("Block Header", "", range).with(fields);
    BlockHeader { field, filters: filters.join(", "), compressed, uncompressed, last }
}

/// Writes the properties of the filter `id`, such as `8 MiB dictionary`.
fn filter_properties(id: u64, properties: &[u8]) -> String {
    match (id, properties) {
        (LZMA2, &[byte]) => match lzma2_dictionary(byte) {
            Some(size) => format!("{} dictionary", binary_size(size)),
            None => hex(u64::from(byte), 1),
        },
        (0x03, &[byte]) => format!("distance {}", u16::from(byte) + 1),
        (0x04..=0x0B, &[a, b, c, d]) => {
            format!("start {}", hex(u64::from(u32::from_le_bytes([a, b, c, d])), 4))
        }
        _ => quantity(properties.len(), "byte"),
    }
}

/// Decodes the dictionary size of an LZMA2 filter's property byte.
///
/// It is none where the byte is past 40, which includes each byte whose reserved bits 6 and 7 are set.
pub(super) fn lzma2_dictionary(byte: u8) -> Option<u64> {
    match byte {
        40 => Some(u64::from(u32::MAX)),
        bits @ 0..40 => Some((2 | u64::from(bits & 1)) << (bits / 2 + 11)),
        _ => None,
    }
}
/// Names a filter of the xz format and of 7z.
pub(super) fn filter_name(id: u64) -> Option<&'static str> {
    Some(match id {
        0x03 => "Delta",
        0x04 => "x86",
        0x05 => "PowerPC",
        0x06 => "IA-64",
        0x07 => "ARM",
        0x08 => "ARM-Thumb",
        0x09 => "SPARC",
        0x0A => "ARM64",
        0x0B => "RISC-V",
        0x21 => "LZMA2",
        _ => return None,
    })
}

fn check_name(check: u64) -> Option<&'static str> {
    Some(match check {
        0x00 => "None",
        0x01 => "CRC32",
        0x04 => "CRC64",
        0x0A => "SHA-256",
        _ => return None,
    })
}

/// Counts the bytes in a check of the type `check`.
fn check_size(check: u64) -> u64 {
    match check {
        0 => 0,
        _ => 4 << ((check - 1) / 3),
    }
}

/// Writes a check as a number where it is a CRC and in hex digits otherwise.
fn digest(bytes: &[u8]) -> String {
    match *bytes {
        [a, b, c, d] => hex(u64::from(u32::from_le_bytes([a, b, c, d])), 4),
        [a, b, c, d, e, f, g, h] => hex(u64::from_le_bytes([a, b, c, d, e, f, g, h]), 8),
        _ => bytes.iter().map(|b| format!("{b:02x}")).collect(),
    }
}

/// Rounds a block's unpadded size up to the multiple of four that it fills.
fn padded(unpadded: u64) -> u64 {
    unpadded.saturating_add(3) & !3
}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        assert_cuts_tile, assert_tiled, child, names, read, read_tiled, unhex,
    };
    use super::*;

    /// `printf 'hello hello hello\n' | xz --check=crc64`
    fn one_block() -> Vec<u8> {
        unhex(concat!(
            "fd377a585a000004e6d6b44604c014122101160000000000000000000a95197fe0001100",
            "0c5d00341949ee8de94f7e2121b000001f01d9c887c143c80001301290f2790c1fb6f37d",
            "010000000004595a",
        ))
    }

    /// `printf 'abcdefghij' | xz --check=none --block-size=6 -T1`
    fn two_blocks() -> Vec<u8> {
        unhex(concat!(
            "fd377a585a000000ff12d9410200210116000000742fe5a30100056162636465660000",
            "000200210116000000742fe5a30100036768696a00000216061404000072b20070a800",
            "0afc020000000000595a",
        ))
    }

    #[test]
    fn an_xz_stream_reads_as_its_header_blocks_index_and_footer() {
        let root = read_tiled(fields, &one_block());
        assert_eq!(root.value, "LZMA2 · CRC64 · 1 block");
        assert_eq!(names(&root), ["Stream Header", "Block", "Index", "Stream Footer"]);
        let header = child(&root, "Stream Header");
        assert_eq!(names(header), ["Header Magic Bytes", "Stream Flags", "CRC32"]);
        assert_eq!(child(header, "Stream Flags").value, "4 · CRC64");
        let block = child(&root, "Block");
        assert_eq!(names(block), ["Block Header", "Compressed Data", "Check"]);
        assert_eq!(block.value, "LZMA2 · 18 bytes");
        let block_header = child(block, "Block Header");
        assert_eq!(
            names(block_header),
            [
                "Block Header Size",
                "Block Flags",
                "Compressed Size",
                "Uncompressed Size",
                "List of Filter Flags",
                "Header Padding",
                "CRC32"
            ]
        );
        assert_eq!(
            child(block_header, "Block Flags").value,
            "0xC0 · 1 filter, compressed size, uncompressed size"
        );
        let filter = &child(block_header, "List of Filter Flags").children[0];
        assert_eq!(names(filter), ["Filter ID", "Size of Properties", "Filter Properties"]);
        assert_eq!(child(filter, "Filter ID").value, "33 · LZMA2");
        assert_eq!(child(filter, "Filter Properties").value, "8 MiB dictionary");
        let index = child(&root, "Index");
        assert_eq!(
            names(index),
            ["Index Indicator", "Number of Records", "List of Records", "CRC32"]
        );
        assert_eq!(child(index, "List of Records").children[0].value, "18 bytes");
        let footer = child(&root, "Stream Footer");
        assert_eq!(child(footer, "Backward Size").value, "8 bytes");
        assert_eq!(footer.range.end, root.range.end);
    }

    #[test]
    fn an_xz_stream_walks_each_block_of_its_index_and_each_stream_after_padding() {
        let root = read_tiled(fields, &two_blocks());
        assert_eq!(names(&root), ["Stream Header", "Block", "Block", "Index", "Stream Footer"]);
        assert_eq!(names(&root.children[1]), ["Block Header", "Compressed Data", "Block Padding"]);
        assert_eq!(root.children[2].range, 36..56);
        assert_eq!(child(&root, "Index").children[3].name, "Index Padding");
        assert_eq!(root.children[2].value, "LZMA2 · 4 bytes");
        let mut bytes = two_blocks();
        bytes.extend([0; 8]);
        bytes.extend(one_block());
        let root = read_tiled(fields, &bytes);
        assert_eq!(names(&root), ["Stream 1", "Stream Padding", "Stream 2"]);
        assert_eq!(root.children[0].value, "2 blocks");
        assert_eq!(root.value, "LZMA2 · None · 3 blocks");
    }

    /// Writes a stream of `count` blocks of one stored byte each.
    ///
    /// Each record of its index spans 10 bytes.
    fn stream_with_blocks(count: usize) -> Vec<u8> {
        let mut bytes = HEADER_MAGIC.to_vec();
        bytes.extend([0, 0, 0, 0, 0, 0]);
        let block = [2, 0, 0x21, 1, 0x16, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, b'x', 0, 0, 0, 0];
        let mut index = vec![0];
        index.extend(leb(count as u64));
        for _ in 0..count {
            bytes.extend(block);
            index.extend(leb(17));
            index.extend(leb(1 << 62));
        }
        while index.len() % 4 != 0 {
            index.push(0);
        }
        index.extend([0; 4]);
        let backward = (index.len() / 4 - 1) as u32;
        bytes.extend(index);
        bytes.extend([0; 4]);
        bytes.extend(backward.to_le_bytes());
        bytes.extend([0, 0, b'Y', b'Z']);
        bytes
    }

    fn leb(mut n: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            let byte = (n & 0x7F) as u8;
            n >>= 7;
            if n == 0 {
                bytes.push(byte);
                return bytes;
            }
            bytes.push(byte | 0x80);
        }
    }

    #[test]
    fn an_xz_index_longer_than_one_read_still_locates_every_block() {
        let bytes = stream_with_blocks(6600);
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "LZMA2 · None · 6,600 blocks");
        let tail: Vec<_> = names(&root).into_iter().rev().take(3).collect();
        assert_eq!(tail, ["Stream Footer", "Index", "Block"]);
        assert_eq!(root.children.iter().filter(|f| f.name == "Block").count(), 6600);
        let index = child(&root, "Index");
        assert_eq!(index.range, 12 + 6600 * 20..bytes.len() as u64 - 12);
        assert!(index.range.end - index.range.start > MAX_READ);
        let list = child(index, "List of Records");
        assert_eq!(list.value, "6,600 records");
        assert_eq!(list.children.last().unwrap().name, UNREAD);
        assert_eq!(child(index, "CRC32").range.end, index.range.end);
    }

    #[test]
    fn an_xz_stream_with_a_trailing_byte_walks_its_blocks_forward_from_its_header() {
        let clean = read(fields, &two_blocks()).unwrap();
        let mut bytes = two_blocks();
        bytes.push(b'\n');
        let root = read_tiled(fields, &bytes);
        assert_eq!(
            names(&root),
            ["Stream Header", "Block", "Block", "Index", "Stream Footer", "Trailing bytes"]
        );
        // `xz --robot -lvv` puts the blocks at 12 and 36, of 24 and 20 bytes with 10 and 8 bytes of data.
        assert_eq!(
            (root.children[1].range.clone(), root.children[2].range.clone()),
            (12..36, 36..56)
        );
        let data = child(&root.children[1], "Compressed Data");
        assert_eq!(data.range, 24..34);
        assert_eq!(child(&root.children[2], "Compressed Data").range, 48..56);
        for k in 0..5 {
            assert_eq!(root.children[k].range, clean.children[k].range);
        }
        assert_eq!(root.children[5].range, 80..81);
        let mut bytes = one_block();
        bytes.extend([0, 0, 0, 0, b'\n']);
        let root = read_tiled(fields, &bytes);
        assert_eq!(
            names(&root),
            [
                "Stream Header", "Block", "Index", "Stream Footer", "Stream Padding",
                "Trailing bytes"
            ]
        );
        // `xz --robot -lvv` puts the block at 12, of 48 bytes, with a header of 20 bytes and 20 bytes of data.
        assert_eq!(root.children[1].range, 12..60);
        assert_eq!(child(&root.children[1], "Compressed Data").range, 32..52);
    }

    #[test]
    fn xz_flags_and_properties_with_reserved_bits_say_so() {
        let mut bytes = one_block();
        bytes[7] |= 0x10;
        bytes[13] |= 0x04;
        bytes[18] |= 0x40;
        let root = read_tiled(fields, &bytes);
        let flags = child(child(&root, "Stream Header"), "Stream Flags");
        assert_eq!(flags.value, "4 · CRC64, reserved bits set");
        let header = child(&root.children[1], "Block Header");
        assert_eq!(
            child(header, "Block Flags").value,
            "0xC4 · 1 filter, compressed size, uncompressed size, reserved bits set"
        );
        let filter = &child(header, "List of Filter Flags").children[0];
        assert_eq!(child(filter, "Filter Properties").value, "0x56");
        assert_eq!(lzma2_dictionary(40), Some(u64::from(u32::MAX)));
        assert_eq!(lzma2_dictionary(41), None);
    }

    #[test]
    fn an_xz_multibyte_integer_spans_at_most_nine_bytes_and_does_not_end_with_zero() {
        assert_eq!(multibyte(&[0x80, 0x01]), Some((128, 2)));
        assert_eq!(multibyte(&[0x80, 0x00]), None);
        assert_eq!(multibyte(&[0xFF; 10]), None);
    }

    #[test]
    fn a_cut_or_garbled_xz_stream_reads_as_a_partial_tree_without_panic() {
        let bytes = one_block();
        let root = read_tiled(fields, &bytes[..40]);
        assert_eq!(names(&root), ["Stream Header", "Block"]);
        assert_eq!(root.value, "LZMA2 · CRC64");
        assert_cuts_tile(fields, &bytes);
        for k in 6..bytes.len() {
            let mut garbled = bytes.clone();
            garbled[k] = 0xFF;
            assert_tiled(&read(fields, &garbled).unwrap());
        }
        assert!(read(fields, b"\x1f\x8b\x08").is_none());
    }
}

//! The fields of a zip archive's entries, central directory and end records.

use std::ops::Range;

use super::{
    Encoding, MAX_FIELDS, MAX_READ, Order, Record, Source, blob, finish, flagged, hex, in_bytes,
    record_end,
};
use crate::Field;
use crate::numbers::quantity;

const LOCAL: &[u8] = b"PK\x03\x04";
const CENTRAL: &[u8] = b"PK\x01\x02";
const END: &[u8] = b"PK\x05\x06";
const ZIP64_END: &[u8] = b"PK\x06\x06";
const ZIP64_LOCATOR: &[u8] = b"PK\x06\x07";
const DESCRIPTOR: &[u8] = b"PK\x07\x08";

/// The size of the end of central directory record without its comment.
const END_SIZE: u64 = 22;

/// The value of a 32-bit size or offset whose true value is in the ZIP64 extra field.
const ZIP64_MARK: u64 = 0xFFFF_FFFF;

/// The flag of an entry whose sizes and CRC follow its data in a data descriptor.
const DESCRIBED: u64 = 1 << 3;

/// The flag of an entry whose name and comment are UTF-8 rather than code page 437.
const UTF8: u64 = 1 << 11;

/// The facts of an entry in the central directory that its local header needs.
struct Entry {
    name: String,
    local: u64,
    sizes: Sizes,
}

/// The sizes of an entry that the central directory gives.
#[derive(Clone, Copy)]
struct Sizes {
    compressed: u64,
    uncompressed: u64,
    /// Whether the sizes are in a ZIP64 block.
    zip64: bool,
}

/// The place and the size of the central directory that an end record gives.
struct Directory {
    offset: u64,
    size: u64,
}

/// Reads the fields of a zip archive that starts with a zip record or ends with an end record after a stub.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    let len = source.len;
    let head = source.head(0, 4);
    let plain = [LOCAL, END, DESCRIPTOR].contains(&head.as_slice());
    // After a stub, the end record and its comment end the file, so that a zip inside another archive is not taken.
    let end_at = find_end(source).filter(|&at| plain || ends_file(source, at));
    if !plain && end_at.is_none() {
        return None;
    }
    let mut children = Vec::new();
    let mut entries = Vec::new();
    if let Some(end_at) = end_at {
        let (end, mut directory) = end_record(source, end_at);
        children.push(end);
        // The central directory ends where the ZIP64 end record starts, or else at the end record.
        let mut directory_end = end_at;
        if let Some((locator, offset)) = zip64_locator(source, end_at) {
            children.push(locator);
            let record = zip64_end_at(source, offset, end_at - 20)
                .and_then(|at| Some((at, zip64_end(source, at)?)));
            if let Some((at, (record, zip64))) = record {
                children.push(record);
                directory = Some(zip64);
                directory_end = at;
            }
        }
        let start = directory.and_then(|directory| {
            let base =
                directory_end.saturating_sub(directory.size).saturating_sub(directory.offset);
            [directory.offset, directory.offset.saturating_add(base)]
                .into_iter()
                .find(|&at| source.has(at, CENTRAL))
                .map(|at| (at, at - directory.offset))
        });
        if let Some((start, base)) = start {
            let (field, list) = central_directory(source, start);
            children.push(field);
            for entry in &list {
                if !source.room() {
                    break;
                }
                let at = entry.local.saturating_add(base);
                children.extend(local(source, at, Some(entry)).map(|(field, _)| field));
            }
            entries = list;
        }
    }
    if !plain && entries.is_empty() {
        return None;
    }
    let count = match entries.is_empty() {
        true => walk(source, &mut children),
        false => entries.len(),
    };
    if !plain {
        let first = children.iter().map(|field| field.range.start).min().unwrap_or(len);
        children.push(blob("Prefix", 0..first));
    }
    let value = source.total(count, "file");
    let children = source.finish(children, 0..len, "Trailing bytes");
    Some(Field::new("Zip archive", value, 0..len).with(children))
}

/// Searches the last 64 KiB of the file for the end of central directory record.
///
/// A record whose comment reaches the end of the file wins over one whose comment does not.
fn find_end(source: &mut Source) -> Option<u64> {
    let span = (0xFFFF + END_SIZE).min(source.len);
    let start = source.len - span;
    // The span is longer than one read, so it takes two.
    let mut tail = source.head(start, MAX_READ);
    let more = span.checked_sub(tail.len() as u64).filter(|_| !tail.is_empty())?;
    tail.extend(source.head(start + tail.len() as u64, more));
    if tail.len() as u64 != span {
        return None;
    }
    let records: Vec<usize> = (0..tail.len().saturating_sub(END_SIZE as usize - 1))
        .rev()
        .filter(|&k| tail[k..].starts_with(END))
        .take(16)
        .collect();
    let whole = |&&k: &&usize| {
        let comment = Order::Little.u16(&tail, k + 20).map_or(0, usize::from);
        k + END_SIZE as usize + comment == tail.len()
    };
    let k = records.iter().find(whole).or(records.first())?;
    Some(start + *k as u64)
}

/// Whether the end record at `at` and its comment end the file.
fn ends_file(source: &mut Source, at: u64) -> bool {
    let comment = Order::Little.u16(&source.head(at + 20, 2), 0).map_or(0, u64::from);
    at + END_SIZE + comment == source.len
}

/// Reads the end of central directory record at `at` and the directory that it points to.
fn end_record(source: &mut Source, at: u64) -> (Field, Option<Directory>) {
    let bytes = source.head(at, END_SIZE);
    let mut record = Record::new(&bytes, at, Order::Little);
    record.address("Signature", 4);
    record.count("Disk number", 2);
    record.count("Central directory disk", 2);
    record.count("Entries on disk", 2);
    record.count("Total entries", 2);
    let size = record.number("Central directory size", 4, sized);
    let offset = record.address("Central directory offset", 4);
    let comment_len = record.count("Comment length", 2).unwrap_or(0);
    let mut children = record.fields;
    let comment = source.clip(at + END_SIZE..at + END_SIZE + comment_len);
    let text =
        super::text(&source.head(comment.start, comment.end - comment.start), Encoding::Cp437);
    children.push(Field::new("Comment", format!("“{text}”"), comment.clone()));
    let directory = offset
        .zip(size)
        .map(|(offset, size)| Directory { offset, size })
        .filter(|d| d.offset != ZIP64_MARK && d.size != ZIP64_MARK);
    let range = at..comment.end.max(at + 4);
    let children = finish(children, range.clone(), "Data");
    let field = Field::new("End of central directory", text, range);
    (field.with(children), directory)
}

/// Reads the ZIP64 end of central directory locator before the end record at `end_at`, and the offset that it gives.
fn zip64_locator(source: &mut Source, end_at: u64) -> Option<(Field, u64)> {
    let at = end_at.checked_sub(20)?;
    if !source.has(at, ZIP64_LOCATOR) {
        return None;
    }
    let bytes = source.head(at, 20);
    let mut record = Record::new(&bytes, at, Order::Little);
    record.address("Signature", 4);
    record.count("ZIP64 end disk", 4);
    let offset = record.address("ZIP64 end offset", 8)?;
    record.count("Total disks", 4);
    let field = Field::new("ZIP64 end of central directory locator", "", at..at + 20);
    Some((field.with(record.fields), offset))
}

/// Searches for the ZIP64 end record that the locator at `locator_at` points to at `offset`.
///
/// The record ends where the locator starts. Where a stub comes before the archive, the record is past `offset` by
/// the length of the stub.
fn zip64_end_at(source: &mut Source, offset: u64, locator_at: u64) -> Option<u64> {
    let ends_at = |source: &mut Source, at: u64| {
        let size = le64(&source.head(at.saturating_add(4), 8), 0);
        size.and_then(|size| at.checked_add(12)?.checked_add(size)) == Some(locator_at)
    };
    if source.has(offset, ZIP64_END) && ends_at(source, offset) {
        return Some(offset);
    }
    let start = locator_at.saturating_sub(MAX_READ);
    let tail = source.head(start, locator_at - start);
    let found = (0..tail.len().saturating_sub(55)).rev().find(|&k| {
        let size = le64(&tail, k + 4);
        tail[k..].starts_with(ZIP64_END) && size == Some((tail.len() - k - 12) as u64)
    });
    match found {
        Some(k) => Some(start + k as u64),
        None => Some(offset).filter(|&offset| source.has(offset, ZIP64_END)),
    }
}

/// Reads the ZIP64 end of central directory record at `at`.
fn zip64_end(source: &mut Source, at: u64) -> Option<(Field, Directory)> {
    if !source.has(at, ZIP64_END) {
        return None;
    }
    let bytes = source.head(at, 56);
    let mut record = Record::new(&bytes, at, Order::Little);
    record.address("Signature", 4);
    let size = record.count("Record size", 8).unwrap_or(0);
    record.number("Version made by", 2, made_by);
    record.number("Version needed", 2, version);
    record.count("Disk number", 4);
    record.count("Central directory disk", 4);
    record.count("Entries on disk", 8);
    record.count("Total entries", 8);
    let directory_size = record.number("Central directory size", 8, in_bytes);
    let offset = record.address("Central directory offset", 8);
    let mut children = record.fields;
    let end = source.clip(at..at.saturating_add(12).saturating_add(size)).end;
    let data = source.clip(at + 56..end);
    if !data.is_empty() {
        children.push(blob("Extensible data", data));
    }
    let range = at..end.max(record_end(&children, at));
    let children = finish(children, range.clone(), "Data");
    let field = Field::new("ZIP64 end of central directory", "", range).with(children);
    Some((field, Directory { offset: offset?, size: directory_size? }))
}

/// Reads the entries of the central directory from `start` until one does not start with its signature.
fn central_directory(source: &mut Source, start: u64) -> (Field, Vec<Entry>) {
    let (mut entries, mut children) = (Vec::new(), Vec::new());
    let mut at = start;
    while entries.len() < MAX_FIELDS && source.room() {
        let Some((members, entry)) = central(source, at) else { break };
        let range = at..record_end(&members, at);
        at = range.end;
        let value = size_or_kind(&entry.name, entry.sizes.uncompressed);
        children.push(Field::new(title(&entry.name), value, range).lazy(|source, range| {
            let members = central(source, range.start).map(|(members, _)| members);
            source.finish(members.unwrap_or_default(), range, "Data")
        }));
        entries.push(entry);
    }
    let field = Field::new("Central directory", source.total(children.len(), "file"), start..at);
    let children = source.finish(children, start..at, "Data");
    (field.with(children), entries)
}

/// Reads the fields of the central directory entry at `at`, or none where none starts there.
fn central(source: &mut Source, at: u64) -> Option<(Vec<Field>, Entry)> {
    let bytes = source.read(at..at + 46).filter(|bytes| bytes.starts_with(CENTRAL))?;
    let mut record = Record::new(&bytes, at, Order::Little);
    record.address("Signature", 4);
    record.number("Version made by", 2, made_by);
    let header = shared(&mut record)?;
    let comment_len = record.count("File comment length", 2)?;
    let disk = record.count("Disk number start", 2)?;
    record.address("Internal attributes", 2);
    record.address("External attributes", 4);
    let local = record.address("Local header offset", 4)?;
    let mut children = record.fields;
    let mut layout = Vec::new();
    for (value, name) in [
        (header.uncompressed, "Uncompressed size"),
        (header.compressed, "Compressed size"),
        (local, "Local header offset"),
    ] {
        if value == ZIP64_MARK {
            layout.push((name, 8));
        }
    }
    if disk == 0xFFFF {
        layout.push(("Disk number start", 4));
    }
    let (name, wide) = names(source, at + 46, &header, comment_len, &layout, &mut children);
    let uncompressed = wide.uncompressed.unwrap_or(header.uncompressed);
    let compressed = wide.compressed.unwrap_or(header.compressed);
    let local = wide.offset.unwrap_or(local);
    let zip64 = header.compressed == ZIP64_MARK || header.uncompressed == ZIP64_MARK;
    Some((children, Entry { name, local, sizes: Sizes { compressed, uncompressed, zip64 } }))
}

/// Reads the local header at `at` with its data and data descriptor.
///
/// The name and the sizes of `entry` from the central directory win over those of the local header. Gives the entry's
/// field, and whether the entry has its data.
fn local(source: &mut Source, at: u64, entry: Option<&Entry>) -> Option<(Field, bool)> {
    let sizes = entry.map(|entry| entry.sizes);
    let members = local_members(source, at, sizes)?;
    let name = entry.map_or(&members.name, |entry| &entry.name);
    let value = size_or_kind(name, members.uncompressed);
    let field = match members.whole_header {
        true => Field::new(title(name), value, at..record_end(&members.fields, at)),
        false => Field::new("Local file header", "", at..source.clip(at..at + 30).end),
    };
    let field = field.lazy(move |source, range| {
        let members = local_members(source, range.start, sizes).map(|members| members.fields);
        source.finish(members.unwrap_or_default(), range, "Data")
    });
    Some((field, members.has_data))
}

/// The fields from a local header to the data descriptor.
#[derive(Default)]
struct LocalMembers {
    fields: Vec<Field>,
    name: String,
    uncompressed: u64,
    /// Whether the file has all of the header.
    whole_header: bool,
    /// Whether the size of the data is known.
    has_data: bool,
}

fn local_members(source: &mut Source, at: u64, sizes: Option<Sizes>) -> Option<LocalMembers> {
    let bytes = source.head(at, 30);
    if !bytes.starts_with(LOCAL) {
        return None;
    }
    let mut record = Record::new(&bytes, at, Order::Little);
    record.address("Signature", 4);
    let header = shared(&mut record);
    let mut children = record.fields;
    let Some(header) = header else {
        return Some(LocalMembers { fields: children, ..Default::default() });
    };
    // A local header's ZIP64 block holds both sizes, though only one of them is 0xFFFFFFFF.
    let layout = [("Uncompressed size", 8), ("Compressed size", 8)];
    let (name, wide) = names(source, at + 30, &header, 0, &layout, &mut children);
    let uncompressed = wide.uncompressed.unwrap_or(header.uncompressed);
    let compressed = wide.compressed.unwrap_or(header.compressed);
    let present = wide.present;
    let (compressed, uncompressed) = match sizes {
        Some(sizes) => (Some(sizes.compressed), sizes.uncompressed),
        None if header.flags & DESCRIBED != 0 && compressed == 0 => (None, uncompressed),
        None => (Some(compressed), uncompressed),
    };
    let data_at = record_end(&children, at);
    if let Some(compressed) = compressed {
        let data = source.clip(data_at..data_at.saturating_add(compressed));
        children.push(blob("Data", data.clone()));
        if header.flags & DESCRIBED != 0 && data.end == data_at.saturating_add(compressed) {
            let central = sizes.is_some_and(|sizes| {
                sizes.zip64 || sizes.compressed > ZIP64_MARK || sizes.uncompressed > ZIP64_MARK
            });
            let long = central || present || header.compressed == ZIP64_MARK;
            let sizes = sizes.map(|sizes| (sizes.compressed, sizes.uncompressed));
            children.extend(descriptor(source, data.end, sizes, long));
        }
    }
    // An entry of no bytes has no field for its data.
    let has_data = compressed.is_some_and(|size| size == 0 || data_at < source.len);
    Some(LocalMembers { fields: children, name, uncompressed, whole_header: true, has_data })
}

/// Walks the local headers from the start of the file, for an archive whose central directory is missing.
///
/// Returns the number of entries that it adds to `fields`.
fn walk(source: &mut Source, fields: &mut Vec<Field>) -> usize {
    let mut at = 0;
    let mut count = 0;
    while count < MAX_FIELDS && source.room() {
        let Some((entry, has_data)) = local(source, at, None) else { break };
        at = entry.range.end;
        fields.push(entry);
        count += 1;
        if !has_data {
            break;
        }
    }
    count
}

/// Reads the data descriptor at `at`.
///
/// The sizes are as wide as the width at which they match `sizes` from the central directory. Where neither width
/// or both match, they are 8 bytes wide if `long`.
fn descriptor(
    source: &mut Source,
    at: u64,
    sizes: Option<(u64, u64)>,
    long: bool,
) -> Option<Field> {
    let signed = source.has(at, DESCRIPTOR);
    let skip = if signed { 8 } else { 4 };
    let bytes = source.head(at, skip as u64 + 16);
    let le32 = |k: usize| Order::Little.u32(&bytes, k).map(u64::from);
    let wide = (le64(&bytes, skip), le64(&bytes, skip + 8));
    let narrow = (le32(skip), le32(skip + 4));
    let long = match sizes.map(|(c, u)| (Some(c), Some(u))) {
        // Sizes of zero match either width, so the signature of the next record decides.
        Some(sizes) if wide == sizes && narrow == sizes => {
            long || source.has(at + skip as u64 + 16, b"PK")
        }
        Some(sizes) if wide == sizes => true,
        Some(sizes) if narrow == sizes => false,
        _ => long,
    };
    let width = if long { 8 } else { 4 };
    let size = skip as u64 + 2 * width as u64;
    let bytes = source.head(at, size);
    let mut record = Record::new(&bytes, at, Order::Little);
    if signed {
        record.address("Signature", 4);
    }
    record.address("CRC-32", 4);
    record.number("Compressed size", width, in_bytes);
    record.number("Uncompressed size", width, in_bytes);
    let end = record.offset();
    (end > at).then(|| Field::new("Data descriptor", "", at..end).with(record.fields))
}

/// The fields of a header that a local header and a central directory entry share.
struct Header {
    flags: u64,
    compressed: u64,
    uncompressed: u64,
    name_len: u64,
    extra_len: u64,
}

/// Reads the fields from the version needed to the extra field's length.
fn shared(record: &mut Record) -> Option<Header> {
    record.number("Version needed", 2, version)?;
    let flags = record.number("Flags", 2, |n| flagged(n, 2, &FLAGS))?;
    record.code("Method", 2, method)?;
    record.number("Modified time", 2, dos_time)?;
    record.number("Modified date", 2, dos_date)?;
    record.address("CRC-32", 4)?;
    let compressed = record.number("Compressed size", 4, sized)?;
    let uncompressed = record.number("Uncompressed size", 4, sized)?;
    let name_len = record.count("File name length", 2)?;
    let extra_len = record.count("Extra field length", 2)?;
    Some(Header { flags, compressed, uncompressed, name_len, extra_len })
}

/// The values of the ZIP64 block of an extra field.
#[derive(Default)]
struct Wide {
    /// Whether the extra field has a ZIP64 block.
    present: bool,
    uncompressed: Option<u64>,
    compressed: Option<u64>,
    offset: Option<u64>,
}

/// The facts that the blocks of an extra field give.
#[derive(Default)]
struct Extras {
    wide: Wide,
    /// The CRC-32 of the file name in the header and the name in UTF-8 in the block 0x7075.
    unicode_path: Option<(u32, Vec<u8>)>,
}

/// Adds the fields of the file name, the extra field and the comment at `at` to `children`.
///
/// The ZIP64 block of the extra field has the fields of `layout` in order, each a name and a width. Gives the ZIP64
/// values and the file name. The name is that of the Unicode Path block where its CRC-32 matches.
fn names(
    source: &mut Source,
    at: u64,
    header: &Header,
    comment_len: u64,
    layout: &[(&'static str, usize)],
    children: &mut Vec<Field>,
) -> (String, Wide) {
    let bytes = source.head(at, header.name_len + header.extra_len + comment_len);
    let span = |start: u64, len: u64| {
        let start = (start as usize).min(bytes.len());
        start..(start + len as usize).min(bytes.len())
    };
    let (name_span, extra_span) =
        (span(0, header.name_len), span(header.name_len, header.extra_len));
    let comment_span = span(header.name_len + header.extra_len, comment_len);
    let place = |span: &Range<usize>| at + span.start as u64..at + span.end as u64;
    let raw_name = &bytes[name_span.clone()];
    let unflagged = header.flags & UTF8 == 0 && !raw_name.is_ascii();
    let unflagged = unflagged && std::str::from_utf8(raw_name).is_ok();
    let encoding = match header.flags & UTF8 != 0 || unflagged {
        true => Encoding::Utf8,
        false => Encoding::Cp437,
    };
    let mut name = super::text(raw_name, encoding);
    if !name_span.is_empty() {
        let value = match unflagged {
            true => format!("“{name}” · UTF-8 without its flag"),
            false => format!("“{name}”"),
        };
        children.push(Field::new("File name", value, place(&name_span)));
    }
    let mut facts = Extras::default();
    if !extra_span.is_empty() {
        let extra = &bytes[extra_span.clone()];
        let field = Field::new("Extra field", quantity(extra.len(), "byte"), place(&extra_span));
        let blocks;
        (blocks, facts) = extras(extra, at + extra_span.start as u64, layout);
        children.push(field.with(finish(blocks, place(&extra_span), "Data")));
    }
    if let Some((crc, unicode)) = &facts.unicode_path {
        let mut check = flate2::Crc::new();
        check.update(raw_name);
        if check.sum() == *crc {
            name = super::text(unicode, Encoding::Utf8);
        }
    }
    if !comment_span.is_empty() {
        let comment = super::text(&bytes[comment_span.clone()], encoding);
        children.push(Field::new("File comment", format!("“{comment}”"), place(&comment_span)));
    }
    (name, facts.wide)
}

/// Splits an extra field at `at` into its blocks, each a header ID, a size and data.
///
/// The ZIP64 block has the fields of `layout` in order.
fn extras(bytes: &[u8], at: u64, layout: &[(&'static str, usize)]) -> (Vec<Field>, Extras) {
    let mut fields = Vec::new();
    let mut facts = Extras::default();
    let mut k = 0;
    while k + 4 <= bytes.len() && fields.len() < MAX_FIELDS {
        let id = Order::Little.u16(bytes, k).unwrap_or_default();
        let size = Order::Little.u16(bytes, k + 2).map_or(0, usize::from);
        let end = (k + 4 + size).min(bytes.len());
        let mut record = Record::new(&bytes[k..end], at + k as u64, Order::Little);
        record.code("Header ID", 2, extra_name);
        record.count("Size", 2);
        match id {
            0x0001 => {
                facts.wide.present = true;
                for &(name, width) in layout {
                    let show = |n| match name {
                        "Local header offset" => hex(n, width),
                        "Disk number start" => super::size(n),
                        _ => in_bytes(n),
                    };
                    let Some(value) = record.number(name, width, show) else { break };
                    match name {
                        "Uncompressed size" => facts.wide.uncompressed = Some(value),
                        "Compressed size" => facts.wide.compressed = Some(value),
                        "Local header offset" => facts.wide.offset = Some(value),
                        _ => {}
                    }
                }
            }
            0x7075 | 0x6375 if record.ahead(0, 1) == Some(&[1]) => {
                let what = if id == 0x7075 { "name" } else { "comment" };
                record.count("Version", 1);
                let crc = record.address(format!("{} CRC-32", capital(what)).as_str(), 4);
                let text = record.ahead(0, (end - k).saturating_sub(9)).unwrap_or_default();
                let value = format!("“{}”", super::text(text, Encoding::Utf8));
                record.raw(format!("Unicode {what}").as_str(), text.len(), value);
                if let (0x7075, Some(crc)) = (id, crc) {
                    facts.unicode_path = Some((crc as u32, text.to_vec()));
                }
            }
            _ => {}
        }
        let range = at + k as u64..at + end as u64;
        let children = finish(record.fields, range.clone(), "Data");
        let name = extra_name(u64::from(id)).map_or_else(|| hex(u64::from(id), 2), str::to_string);
        fields.push(Field::new(name, quantity(size, "byte"), range).with(children));
        k = end;
    }
    (fields, facts)
}

/// Writes `word` with a capital first letter.
fn capital(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

/// Reads the little-endian 64-bit number at `at` in `bytes`.
fn le64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

/// Labels an entry by its file name or else as `Local file header`.
fn title(name: &str) -> String {
    if name.is_empty() { "Local file header".into() } else { name.into() }
}

/// Writes the size of a file, or `directory` for a name that ends in a slash.
fn size_or_kind(name: &str, size: u64) -> String {
    match name.ends_with('/') {
        true => "directory".into(),
        false => in_bytes(size),
    }
}

/// Writes a size, or `ZIP64` where the true size is in the ZIP64 extra field.
fn sized(n: u64) -> String {
    match n {
        ZIP64_MARK => "ZIP64".into(),
        n => in_bytes(n),
    }
}

/// Writes a version of the zip format, such as `2.0`.
fn version(n: u64) -> String {
    let n = n & 0xFF;
    format!("{}.{}", n / 10, n % 10)
}

/// Writes the version and the system that wrote an entry, such as `3.0 · Unix`.
fn made_by(n: u64) -> String {
    match host(n >> 8) {
        Some(host) => format!("{} · {host}", version(n)),
        None => version(n),
    }
}

fn host(host: u64) -> Option<&'static str> {
    Some(match host {
        0 => "MS-DOS",
        1 => "Amiga",
        2 => "OpenVMS",
        3 => "Unix",
        4 => "VM/CMS",
        5 => "Atari ST",
        6 => "OS/2 HPFS",
        7 => "Macintosh",
        8 => "Z-System",
        9 => "CP/M",
        10 => "Windows NTFS",
        11 => "MVS",
        12 => "VSE",
        13 => "Acorn RISC OS",
        14 => "VFAT",
        15 => "alternate MVS",
        16 => "BeOS",
        17 => "Tandem",
        18 => "OS/400",
        19 => "macOS",
        _ => return None,
    })
}

/// The bits of an entry's flags and their names.
const FLAGS: [(u64, &str); 3] = [(1, "encrypted"), (DESCRIBED, "data descriptor"), (UTF8, "UTF-8")];

/// Names the method that compresses an entry.
fn method(method: u64) -> Option<&'static str> {
    Some(match method {
        0 => "stored",
        1 => "shrunk",
        6 => "imploded",
        8 => "deflate",
        9 => "deflate64",
        12 => "bzip2",
        14 => "LZMA",
        93 => "Zstandard",
        95 => "XZ",
        98 => "PPMd",
        99 => "AES",
        _ => return None,
    })
}

/// Writes an MS-DOS time, such as `14:05:32`.
fn dos_time(n: u64) -> String {
    format!("{:02}:{:02}:{:02}", n >> 11, (n >> 5) & 0x3F, (n & 0x1F) * 2)
}

/// Writes an MS-DOS date, such as `2024-03-09`.
fn dos_date(n: u64) -> String {
    format!("{:04}-{:02}-{:02}", 1980 + (n >> 9), (n >> 5) & 0xF, n & 0x1F)
}

/// Looks up a word for the header ID of a block of an extra field.
fn extra_name(id: u64) -> Option<&'static str> {
    Some(match id {
        0x0001 => "ZIP64",
        0x000A => "NTFS times",
        0x5455 => "Extended timestamp",
        0x5855 => "Info-ZIP Unix",
        0x7075 => "Unicode path",
        0x7875 => "Unix UID/GID",
        0x9901 => "AES encryption",
        0xCAFE => "JAR marker",
        0xD935 => "Android alignment",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        assert_cuts_tile, assert_tiled, child, names, read, read_any, read_tiled,
    };
    use super::*;

    /// Writes a zip of stored `files` and `comment` after the end record.
    fn zip(files: &[(&str, &[u8])], comment: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut directory = Vec::new();
        for (name, data) in files {
            let offset = bytes.len() as u32;
            let mut shared = Vec::new();
            shared.extend(20u16.to_le_bytes());
            shared.extend(0u16.to_le_bytes());
            shared.extend(0u16.to_le_bytes());
            shared.extend(0x7000u16.to_le_bytes());
            shared.extend(0x5869u16.to_le_bytes());
            shared.extend(0xDEAD_BEEFu32.to_le_bytes());
            shared.extend((data.len() as u32).to_le_bytes());
            shared.extend((data.len() as u32).to_le_bytes());
            shared.extend((name.len() as u16).to_le_bytes());
            shared.extend(0u16.to_le_bytes());
            bytes.extend(LOCAL);
            bytes.extend(&shared);
            bytes.extend(name.as_bytes());
            bytes.extend(*data);
            directory.extend(CENTRAL);
            directory.extend(0x031Eu16.to_le_bytes());
            directory.extend(&shared);
            directory.extend([0; 10]);
            directory.extend(offset.to_le_bytes());
            directory.extend(name.as_bytes());
        }
        let start = bytes.len() as u32;
        bytes.extend(&directory);
        bytes.extend(END);
        bytes.extend([0; 4]);
        bytes.extend((files.len() as u16).to_le_bytes());
        bytes.extend((files.len() as u16).to_le_bytes());
        bytes.extend((directory.len() as u32).to_le_bytes());
        bytes.extend(start.to_le_bytes());
        bytes.extend((comment.len() as u16).to_le_bytes());
        bytes.extend(comment.as_bytes());
        bytes
    }

    #[test]
    fn a_zip_reads_as_its_entries_then_the_central_directory_and_the_end_record() {
        let bytes = zip(&[("a.txt", b"hello"), ("docs/", b"")], "made by ded");
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "2 files");
        assert_eq!(
            names(&root),
            ["a.txt", "docs/", "Central directory", "End of central directory"]
        );
        let entry = &root.children[0];
        assert_eq!(entry.value, "5 bytes");
        assert_eq!(child(entry, "Method").value, "0 · stored");
        assert_eq!(child(entry, "Modified time").value, "14:00:00");
        assert_eq!(child(entry, "Modified date").value, "2024-03-09");
        assert_eq!(child(entry, "Data").range, 35..40);
        assert_eq!(root.children[1].value, "directory");
        let directory = child(&root, "Central directory");
        assert_eq!(names(directory), ["a.txt", "docs/"]);
        assert_eq!(child(&directory.children[0], "Version made by").value, "3.0 · Unix");
        let end = child(&root, "End of central directory");
        assert_eq!(end.value, "made by ded");
        assert_eq!(end.range.end, bytes.len() as u64);
    }

    #[test]
    fn a_zip64_reads_its_central_directory_through_the_zip64_end_record_and_locator() {
        let mut bytes = zip(&[("a.txt", b"hello")], "");
        let end = bytes.len() - 22;
        let (size, offset) = (end as u64 - 40, 40u64);
        bytes.truncate(end);
        bytes.extend(ZIP64_END);
        bytes.extend(44u64.to_le_bytes());
        bytes.extend(0x032Du16.to_le_bytes());
        bytes.extend(45u16.to_le_bytes());
        bytes.extend([0; 8]);
        bytes.extend(1u64.to_le_bytes());
        bytes.extend(1u64.to_le_bytes());
        bytes.extend(size.to_le_bytes());
        bytes.extend(offset.to_le_bytes());
        bytes.extend(ZIP64_LOCATOR);
        bytes.extend(0u32.to_le_bytes());
        bytes.extend((end as u64).to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(END);
        bytes.extend([0xFF; 18]);
        let root = read_tiled(fields, &bytes);
        assert_eq!(
            names(&root),
            [
                "a.txt",
                "Central directory",
                "ZIP64 end of central directory",
                "ZIP64 end of central directory locator",
                "End of central directory"
            ]
        );
        let record = child(&root, "ZIP64 end of central directory");
        assert_eq!(child(record, "Central directory offset").value, "0x0000000000000028");
        assert_eq!(child(&root, "End of central directory").children.len(), 8);
    }

    #[test]
    fn a_zip_after_a_stub_reads_its_stub_as_a_prefix() {
        let mut bytes = b"MZ stub".to_vec();
        bytes.extend(zip(&[("a.txt", b"hello")], ""));
        let root = read(fields, &bytes).unwrap();
        assert_eq!(
            names(&root),
            ["Prefix", "a.txt", "Central directory", "End of central directory"]
        );
        assert_eq!(root.children[1].range.start, 7);
        assert!(read(fields, b"MZ stub and nothing else").is_none());
        let mut inner = b"tar header".to_vec();
        inner.extend(zip(&[("a.txt", b"hello")], ""));
        inner.extend([0; 1024]);
        assert!(read(fields, &inner).is_none());
    }

    #[test]
    fn a_zip_cut_before_its_central_directory_walks_its_local_headers() {
        let bytes = zip(&[("a.txt", b"hello"), ("b.txt", b"world")], "");
        let root = read(fields, &bytes[..78]).unwrap();
        assert_eq!(names(&root), ["a.txt", "b.txt"]);
        assert_eq!(child(&root.children[1], "Data").range, 75..78);
        assert_cuts_tile(fields, &bytes);
        let mut noise = 0x2545_F491_4F6C_DD1Du64;
        for _ in 0..50 {
            let mut bytes = zip(&[("a.txt", b"hello"), ("b.txt", b"world")], "");
            for _ in 0..8 {
                noise ^= noise << 13;
                noise ^= noise >> 7;
                noise ^= noise << 17;
                let at = 4 + (noise as usize % (bytes.len() - 4));
                bytes[at] = (noise >> 32) as u8;
            }
            if let Some(root) = read_any(fields, &bytes) {
                assert_tiled(&root);
            }
        }
    }

    #[test]
    fn a_zip_after_a_stub_with_an_archive_comment_reads_its_entries() {
        // `python3 -c 'import zipfile; z = zipfile.ZipFile("zip-stub-comment.zip"); print(z.start_dir, z.comment,
        // [i.header_offset for i in z.infolist()])'` prints `116 b'an archive comment' [32, 73]`.
        let bytes = include_bytes!("samples/zip-stub-comment.zip");
        let root = read_tiled(fields, bytes);
        assert_eq!(names(&root)[0], "Prefix");
        assert_eq!(root.children[1].range.start, 32);
        assert_eq!(root.children[2].range.start, 73);
        assert_eq!(child(&root, "Central directory").range.start, 116);
        assert_eq!(child(&root, "End of central directory").value, "an archive comment");
        // Info-ZIP writes the UTF-8 bytes of `café.txt` without bit 11. Names that are valid UTF-8 read as UTF-8.
        assert_eq!(root.children[2].name, "café.txt");
    }

    #[test]
    fn a_zip64_after_a_stub_finds_its_end_record_and_directory_past_the_stub() {
        // `python3 -c 'import zipfile; z = zipfile.ZipFile("zip64-after-stub.zip"); print(z.start_dir,
        // z.infolist()[0].header_offset)'` prints `93 32`, and the ZIP64 end record is at 164.
        let bytes = include_bytes!("samples/zip64-after-stub.zip");
        let root = read_tiled(fields, bytes);
        assert_eq!(
            names(&root),
            [
                "Prefix",
                "a.txt",
                "Central directory",
                "ZIP64 end of central directory",
                "ZIP64 end of central directory locator",
                "End of central directory"
            ]
        );
        let entry = &root.children[1];
        assert_eq!((entry.range.clone(), entry.value.as_str()), (32..93, "6 bytes"));
        assert_eq!(child(entry, "Data").range, 87..93);
        let block = child(child(entry, "Extra field"), "ZIP64");
        assert_eq!(names(block), ["Header ID", "Size", "Uncompressed size", "Compressed size"]);
        assert_eq!(child(&root, "Central directory").range.start, 93);
        assert_eq!(child(&root, "ZIP64 end of central directory").range, 164..220);
    }

    /// Writes a zip of one stored entry whose name is `name` and whose extra field is `extra`.
    fn one_entry(name: &[u8], extra: &[u8]) -> Vec<u8> {
        let mut shared = Vec::new();
        shared.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        shared.extend([0; 12]);
        shared.extend((name.len() as u16).to_le_bytes());
        shared.extend((extra.len() as u16).to_le_bytes());
        let mut bytes = LOCAL.to_vec();
        bytes.extend(&shared);
        bytes.extend(name);
        bytes.extend(extra);
        let start = bytes.len() as u32;
        bytes.extend(CENTRAL);
        bytes.extend([20, 0]);
        bytes.extend(&shared);
        bytes.extend([0; 14]);
        bytes.extend(name);
        bytes.extend(extra);
        let size = bytes.len() as u32 - start;
        bytes.extend(END);
        bytes.extend([0, 0, 0, 0, 1, 0, 1, 0]);
        bytes.extend(size.to_le_bytes());
        bytes.extend(start.to_le_bytes());
        bytes.extend([0, 0]);
        bytes
    }

    #[test]
    fn a_zip_name_without_the_utf8_flag_is_cp437_utf8_or_its_unicode_path() {
        assert_eq!(
            read(fields, &one_entry(b"caf\x82.txt", b"")).unwrap().children[0].name,
            "café.txt"
        );
        let root = read(fields, &one_entry("café.txt".as_bytes(), b"")).unwrap();
        assert_eq!(root.children[0].name, "café.txt");
        let name = child(&root.children[0], "File name");
        assert_eq!(name.value, "“café.txt” · UTF-8 without its flag");
        // `python3 -c 'import zlib; print(hex(zlib.crc32(b"caf\x82.txt")))'` prints `0xa0976e8f`.
        let unicode = |crc: u32| {
            let mut extra = 0x7075u16.to_le_bytes().to_vec();
            extra.extend(15u16.to_le_bytes());
            extra.push(1);
            extra.extend(crc.to_le_bytes());
            extra.extend("über.txt".as_bytes());
            extra
        };
        let root = read_tiled(fields, &one_entry(b"caf\x82.txt", &unicode(0xA097_6E8F)));
        assert_eq!(root.children[0].name, "über.txt");
        let block = child(child(&root.children[0], "Extra field"), "Unicode path");
        assert_eq!(names(block), ["Header ID", "Size", "Version", "Name CRC-32", "Unicode name"]);
        assert_eq!(child(block, "Unicode name").value, "“über.txt”");
        let root = read(fields, &one_entry(b"caf\x82.txt", &unicode(0x1234_5678))).unwrap();
        assert_eq!(root.children[0].name, "café.txt");
    }

    #[test]
    fn a_data_descriptor_has_8_byte_sizes_where_only_the_central_directory_has_zip64_sizes() {
        let mut shared = vec![45, 0, 8, 0, 0, 0, 0, 0, 0, 0];
        shared.extend([0; 4]);
        let mut bytes = LOCAL.to_vec();
        bytes.extend(&shared);
        bytes.extend([0; 8]);
        bytes.extend([3, 0, 0, 0]);
        bytes.extend(b"big");
        bytes.extend(b"hello");
        bytes.extend(DESCRIPTOR);
        bytes.extend([0; 4]);
        bytes.extend(5u64.to_le_bytes());
        bytes.extend(5u64.to_le_bytes());
        let start = bytes.len() as u32;
        bytes.extend(CENTRAL);
        bytes.extend([45, 3]);
        bytes.extend(&shared);
        bytes.extend([0xFF; 8]);
        bytes.extend([3, 0, 20, 0]);
        bytes.extend([0; 14]);
        bytes.extend(b"big");
        bytes.extend([1, 0, 16, 0]);
        bytes.extend(5u64.to_le_bytes());
        bytes.extend(5u64.to_le_bytes());
        let size = bytes.len() as u32 - start;
        bytes.extend(END);
        bytes.extend([0, 0, 0, 0, 1, 0, 1, 0]);
        bytes.extend(size.to_le_bytes());
        bytes.extend(start.to_le_bytes());
        bytes.extend([0, 0]);
        let root = read_tiled(fields, &bytes);
        let entry = &root.children[0];
        assert_eq!(
            names(entry),
            [
                "Signature",
                "Version needed",
                "Flags",
                "Method",
                "Modified time",
                "Modified date",
                "CRC-32",
                "Compressed size",
                "Uncompressed size",
                "File name length",
                "Extra field length",
                "File name",
                "Data",
                "Data descriptor"
            ]
        );
        let descriptor = child(entry, "Data descriptor");
        assert_eq!(descriptor.range, 38..62);
        assert_eq!(child(descriptor, "Uncompressed size").range, 54..62);
        assert_eq!(child(descriptor, "Uncompressed size").value, "5 bytes");
    }

    #[test]
    fn a_streamed_zip_reads_the_sizes_of_its_local_zip64_block_or_its_data_descriptor() {
        // `printf 'hello hello hello\n' | zip - -` writes both sizes in the local ZIP64 block, and zipfile reads a
        // compressed size of 11 and a central directory at 62.
        let root = read_tiled(fields, include_bytes!("samples/zip-info-zip-stream.zip"));
        let entry = &root.children[0];
        assert_eq!(entry.value, "18 bytes");
        let block = child(child(entry, "Extra field"), "ZIP64");
        assert_eq!(child(block, "Uncompressed size").value, "18 bytes");
        assert_eq!(child(block, "Compressed size").value, "11 bytes");
        assert_eq!(child(entry, "Data").range, 51..62);
        assert_eq!(child(&root, "Central directory").range.start, 62);
        // zipfile writing to a stream that cannot seek sets bit 3, and reads a compressed size of 19 and a central
        // directory at 70.
        let root = read_tiled(fields, include_bytes!("samples/zip-python-stream.zip"));
        let entry = &root.children[0];
        assert_eq!(child(entry, "Data").range, 35..54);
        let descriptor = child(entry, "Data descriptor");
        assert_eq!(descriptor.range, 54..70);
        assert_eq!(child(descriptor, "Compressed size").value, "19 bytes");
        assert_eq!(child(&root, "Central directory").range.start, 70);
    }

    #[test]
    fn a_unicode_path_block_too_short_for_its_checksum_has_no_name() {
        let (fields, facts) = extras(&[0x75, 0x70, 1, 0, 1], 0, &[]);
        assert_eq!(names(&fields[0]), ["Header ID", "Size", "Version"]);
        assert!(facts.unicode_path.is_none());
    }

    #[test]
    fn a_wide_descriptor_of_an_empty_file_ends_at_the_next_record() {
        let end = |tail: &[u8]| {
            let bytes = [DESCRIPTOR, &[0; 4], tail].concat();
            let reader = |source: &mut Source| descriptor(source, 0, Some((0, 0)), false);
            read(reader, &bytes).unwrap().range.end
        };
        assert_eq!(end(&[&[0; 16], LOCAL].concat()), 24);
        assert_eq!(end(&[&[0; 8], LOCAL, &[0; 8]].concat()), 16);
    }
}

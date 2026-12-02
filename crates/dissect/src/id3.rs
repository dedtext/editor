//! The fields of the ID3 tags around the frames of MP3 and AAC files.

use super::{Encoding, MAX_FIELDS, Order, Record, Source, UNREAD, blob, in_bytes, text};
use crate::Field;
use crate::numbers::quantity;

/// The most bytes of a frame that a reader reads to show its text.
const MAX_TEXT: u64 = 1024;

/// Reads a size of ID3v2 from four bytes of seven bits each.
fn synchsafe(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |sum, &byte| sum << 7 | u64::from(byte & 0x7F))
}

/// Reads the size in the header of an ID3v2 tag, or none where a byte of it uses its high bit.
pub(crate) fn tag_size(bytes: &[u8]) -> Option<u64> {
    bytes.iter().all(|byte| byte & 0x80 == 0).then(|| synchsafe(bytes))
}

/// The bytes of a run of a tag as its frames give them.
struct Run {
    bytes: Vec<u8>,
    /// The offset in the file of each of `bytes`, and then of the byte that follows the last of them.
    offsets: Vec<u64>,
    /// The offset in the file past the whole run.
    end: u64,
    /// Whether the run has more bytes than it keeps.
    more: bool,
}

impl Run {
    /// Moves `field` and the fields below it from offsets in `bytes` to offsets in the file.
    fn place(&self, mut field: Field) -> Field {
        let offset = |at: u64| {
            let at = usize::try_from(at).unwrap_or(usize::MAX);
            self.offsets.get(at).copied().unwrap_or(self.end)
        };
        field.range = offset(field.range.start)..offset(field.range.end);
        field.children = field.children.into_iter().map(|child| self.place(child)).collect();
        field
    }
}

/// Reads `count` bytes of a tag from `at` and keeps the first `keep`.
///
/// The run stops early at `end`. Where `unsync` is set, the run drops the NUL after each byte of 0xFF, which undoes unsynchronisation. A NUL that
/// follows the last byte of the run belongs to the run.
fn walk(source: &mut Source, at: u64, end: u64, count: u64, keep: u64, unsync: bool) -> Run {
    if !unsync {
        let stop = at.saturating_add(count).min(end).max(at);
        let bytes = source.head(at, keep.min(stop - at));
        let offsets = (at..=at + bytes.len() as u64).collect();
        let more = (bytes.len() as u64) < stop - at;
        return Run { bytes, offsets, end: stop, more };
    }
    let (mut bytes, mut offsets) = (Vec::new(), Vec::new());
    let (mut disk, mut seen, mut after_ff) = (at, 0, false);
    'chunks: while disk < end && source.room() {
        // Each byte of the run may have a NUL after it.
        let chunk_len = (count - seen).saturating_mul(2).saturating_add(1);
        let chunk = source.head(disk, chunk_len.min(end - disk));
        if chunk.is_empty() {
            break;
        }
        for byte in chunk {
            if after_ff && byte == 0 {
                after_ff = false;
                disk += 1;
                continue;
            }
            if seen == count {
                break 'chunks;
            }
            if seen < keep {
                bytes.push(byte);
                offsets.push(disk);
            } else if seen == keep {
                offsets.push(disk);
            }
            (seen, disk, after_ff) = (seen + 1, disk + 1, byte == 0xFF);
            if seen == count && !after_ff {
                break 'chunks;
            }
        }
    }
    if offsets.len() == bytes.len() {
        offsets.push(disk);
    }
    Run { bytes, offsets, end: disk, more: seen > keep }
}

/// Reads the ID3v2 tag at `at`, or none where no tag starts there.
pub(super) fn tag(source: &mut Source, at: u64) -> Option<Field> {
    let head = source.read(at..at + 10)?;
    let [b'I', b'D', b'3', major @ 2..=4, revision, flags, ref size @ ..] = head[..] else {
        return None;
    };
    let size = tag_size(size)?;
    let mut record = Record::new(&head, at, Order::Big);
    record.raw("Identifier", 3, "“ID3”");
    record.raw("Version", 2, format!("2.{major}.{revision}"));
    let names: &[(u64, &str)] = match major {
        2 => &[(0x80, "unsynchronized"), (0x40, "compression")],
        3 => &[(0x80, "unsynchronized"), (0x40, "extended header"), (0x20, "experimental")],
        _ => &[
            (0x80, "unsynchronized"),
            (0x40, "extended header"),
            (0x20, "experimental"),
            (0x10, "footer"),
        ],
    };
    record.flags("Flags", 1, names);
    record.raw("Size", 4, in_bytes(size));
    let mut children = record.fields;
    let footer = if major == 4 && flags & 0x10 != 0 { 10 } else { 0 };
    let end = source.clip(at..at + 10 + size).end;
    let unsync = flags & 0x80 != 0;
    // Versions 2.2 and 2.3 unsynchronize the whole tag after its header, and version 2.4 the data of each frame.
    let whole = unsync && major <= 3;
    let mut inner = at + 10;
    let mut frames = Vec::new();
    if major == 2 && flags & 0x40 != 0 {
        // Version 2.2 names no scheme of compression, so its frames cannot be read.
        children.push(blob("Compressed frames", inner..end));
        inner = end;
    }
    if flags & 0x40 != 0 && major >= 3 {
        let run = walk(source, inner, end, 4, 4, whole);
        if run.bytes.len() == 4 {
            // The size excludes its own 4 bytes in version 2.3, and counts them in version 2.4.
            let length = match major {
                3 => 4 + u64::from(Order::Big.u32(&run.bytes, 0).unwrap_or_default()),
                _ => synchsafe(&run.bytes).max(4),
            };
            let range = inner..walk(source, inner, end, length, 0, whole).end;
            inner = range.end;
            children.push(blob("Extended header", range));
        }
    }
    while inner < end && frames.len() < MAX_FIELDS && source.room() {
        let Some(frame) = frame(source, inner, end, major, unsync) else { break };
        inner = frame.range.end;
        frames.push(frame);
    }
    let title = summary(&frames);
    let count = frames.len();
    children.extend(frames);
    if inner < end {
        let name = if source.has(inner, &[0]) { "Padding" } else { "Data" };
        children.push(blob(if source.spent() { UNREAD } else { name }, inner..end));
    }
    let footer = source.clip(end..end + footer);
    children.push(blob("Footer", footer.clone()));
    let end = footer.end;
    let value = title.unwrap_or_else(|| quantity(count, "frame"));
    let children = source.finish(children, at..end, "Padding");
    Some(Field::new(format!("ID3v2.{major} tag"), value, at..end).with(children))
}

/// Writes the artist and the title of a tag, such as `Artist – Title`.
fn summary(frames: &[Field]) -> Option<String> {
    let find = |ids: [&str; 2]| {
        frames.iter().find(|frame| ids.contains(&frame.name.as_str())).map(|f| f.value.clone())
    };
    match (find(["TPE1", "TP1"]), find(["TIT2", "TT2"])) {
        (Some(artist), Some(title)) => Some(format!("{artist} – {title}")),
        (None, Some(title)) => Some(title),
        _ => None,
    }
}

/// Names each bit that a frame header in version 2.`major` may set.
fn frame_flags(major: u8) -> &'static [(u64, &'static str)] {
    match major {
        3 => &[
            (0x8000, "tag alter preservation"),
            (0x4000, "file alter preservation"),
            (0x2000, "read only"),
            (0x0080, "compression"),
            (0x0040, "encryption"),
            (0x0020, "grouping"),
        ],
        _ => &[
            (0x4000, "tag alter preservation"),
            (0x2000, "file alter preservation"),
            (0x1000, "read only"),
            (0x0040, "grouping"),
            (0x0008, "compression"),
            (0x0004, "encryption"),
            (0x0002, "unsynchronized"),
            (0x0001, "data length indicator"),
        ],
    }
}

/// Lists the bytes that the flags of a frame of version 2.`major` add before its data, in the order of the file.
fn extensions(major: u8, flags: u64) -> Vec<(&'static str, usize)> {
    let all: &[(u64, &str, usize)] = match major {
        3 => &[
            (0x0080, "Decompressed size", 4),
            (0x0040, "Encryption method", 1),
            (0x0020, "Group", 1),
        ],
        _ => &[(0x0040, "Group", 1), (0x0004, "Encryption method", 1), (0x0001, "Data length", 4)],
    };
    all.iter().filter(|(bit, ..)| flags & bit != 0).map(|&(_, name, width)| (name, width)).collect()
}

/// Reads the size of a frame of version 2.4 whose data starts at `data`, and whether the size is plain.
///
/// Version 2.4 stores a synchsafe size, but iTunes wrote plain ones. A size is plain where a byte has its top bit set.
/// It is also plain where only the plain size ends at `end`, at padding or at the ID of another frame.
fn frame_size(source: &mut Source, bytes: &[u8], data: u64, end: u64) -> (u64, bool) {
    let safe = synchsafe(bytes);
    let plain = u64::from(u32::from_be_bytes(bytes.try_into().unwrap_or_default()));
    if bytes.iter().any(|byte| byte & 0x80 != 0) {
        return (plain, true);
    }
    if plain == safe {
        return (safe, false);
    }
    let mut fits = |size: u64| {
        let next = data.saturating_add(size);
        if next == end {
            return true;
        }
        let id = source.head(next, 4);
        next < end
            && (id.first() == Some(&0)
                || id.len() == 4 && id.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
    };
    match !fits(safe) && fits(plain) {
        true => (plain, true),
        false => (safe, false),
    }
}

/// Reads the frame at `at` of a tag of version 2.`major` that ends at `end`, or none at padding.
fn frame(source: &mut Source, at: u64, end: u64, major: u8, unsync: bool) -> Option<Field> {
    let whole = unsync && major <= 3;
    let (width, header) = if major == 2 { (3, 6) } else { (4, 10) };
    let head = walk(source, at, end, header, header, whole);
    if head.bytes.len() < header as usize {
        return None;
    }
    let id = &head.bytes[..width];
    if !id.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
        return None;
    }
    let id = text(id, Encoding::Ascii);
    let mut record = Record::new(&head.bytes, 0, Order::Big);
    record.raw("Frame ID", width, format!("“{id}”"));
    let size = match major {
        2 => record.number("Size", 3, in_bytes)?,
        3 => record.number("Size", 4, in_bytes)?,
        _ => {
            let (size, plain) = frame_size(source, &head.bytes[4..8], head.end, end);
            let value = match plain {
                true => format!("{} · not synchsafe, as iTunes writes", in_bytes(size)),
                false => in_bytes(size),
            };
            record.raw("Size", 4, value);
            size
        }
    };
    let flags = match major {
        2 => 0,
        _ => record.flags("Flags", 2, frame_flags(major)).unwrap_or_default(),
    };
    let mut children: Vec<Field> = record.fields.into_iter().map(|f| head.place(f)).collect();
    // Version 2.4 counts the bytes of a frame in the file, and earlier versions after resynchronisation.
    let limit = match major {
        4 => head.end.saturating_add(size).min(end),
        _ => end,
    };
    let extensions = extensions(major, flags);
    let width: usize = extensions.iter().map(|(_, width)| width).sum();
    let extra = walk(source, head.end, limit, size.min(width as u64), width as u64, whole);
    let mut record = Record::new(&extra.bytes, 0, Order::Big);
    for (name, width) in extensions {
        match name {
            "Data length" => record.number(("Data length indicator", "Data length"), 4, |n| {
                in_bytes(synchsafe(&(n as u32).to_be_bytes()))
            }),
            "Decompressed size" => record.number(name, width, in_bytes),
            _ => record.count(name, width),
        };
    }
    children.extend(record.fields.into_iter().map(|f| extra.place(f)));
    let (count, unsync_data) = match major {
        4 => (MAX_TEXT, unsync || flags & 0x0002 != 0),
        _ => (size.saturating_sub(width as u64), whole),
    };
    let data = walk(source, extra.end, limit, count, MAX_TEXT, unsync_data);
    let end = if major == 4 { limit } else { data.end };
    let hidden = match major {
        3 => [(0x0080, "Compressed data"), (0x0040, "Encrypted data")],
        _ => [(0x0008, "Compressed data"), (0x0004, "Encrypted data")],
    };
    let hidden = hidden.into_iter().find(|(bit, _)| flags & bit != 0);
    let value = match hidden {
        Some((_, name)) => {
            children.push(blob(name, extra.end..end));
            in_bytes(end - extra.end)
        }
        None => {
            let truncated = data.more || data.end < end;
            let (value, fields, open) = contents(&id, &data.bytes, end - extra.end, truncated);
            let mut fields: Vec<Field> = fields.into_iter().map(|f| data.place(f)).collect();
            if let Some(last) = fields.last_mut().filter(|_| open) {
                last.range.end = end;
                if last.name == "Picture data" {
                    last.value = in_bytes(end - last.range.start);
                }
            }
            children.extend(fields);
            value
        }
    };
    let children = source.finish(children, at..end, "Data");
    let label = frame_label(&id);
    Some(Field::new(id, value, at..end).labeled(label).with(children))
}

/// Reads the value and the fields of the data of a frame of `id` from the first `bytes`.
///
/// The data has `size` bytes in the file, and `truncated` is set where `bytes` stop before its end. The fields
/// start at 0, and the last of them runs to the end of the data where the flag that comes with them is set.
fn contents(id: &str, bytes: &[u8], size: u64, truncated: bool) -> (String, Vec<Field>, bool) {
    let more = if truncated { "…" } else { "" };
    let opaque = (in_bytes(size), Vec::new(), false);
    let mut record = Record::new(bytes, 0, Order::Big);
    // Reads the rest of the bytes as one field, and gives whether there was any.
    let rest = |record: &mut Record, name: &str, value: &str| {
        let width =
            bytes.len().saturating_sub(usize::try_from(record.offset()).unwrap_or_default());
        width > 0 && record.raw(name, width, format!("“{value}{more}”")).is_some()
    };
    let url = || {
        bytes.split(|&b| b == 0).next().map(|url| text(url, Encoding::Latin1)).unwrap_or_default()
    };
    let id = id.as_bytes();
    if id.first() == Some(&b'W') && !matches!(id, b"WXXX" | b"WXX" | b"WFED") {
        let url = url();
        let open = rest(&mut record, "URL", &url);
        return (url + more, record.fields, open);
    }
    let Some(&encoding @ 0..=3) = bytes.first() else { return opaque };
    let tail = &bytes[1..];
    record.code("Encoding", 1, encoding_name);
    match id {
        b"TXXX" | b"TXX" | b"WXXX" | b"WXX" => {
            let (words, width) = terminated(encoding, tail);
            let description = decode(encoding, words);
            record.raw("Description", width, format!("“{description}”"));
            let after = &tail[width..];
            let value = match id[0] {
                b'W' => text(after.split(|&b| b == 0).next().unwrap_or_default(), Encoding::Latin1),
                _ => decode(encoding, after),
            };
            let open = rest(&mut record, if id[0] == b'W' { "URL" } else { "Value" }, &value);
            let value = match description.is_empty() {
                true => value,
                false => format!("{description}: {value}"),
            };
            (value + more, record.fields, open)
        }
        // iTunes writes the address of a podcast as a text.
        [b'T', ..] | b"WFED" => {
            let value = decode(encoding, tail);
            let open = rest(&mut record, "Text", &value);
            (value + more, record.fields, open)
        }
        b"COMM" | b"COM" | b"USLT" | b"ULT" if tail.len() >= 3 => {
            record.raw("Language", 3, format!("“{}”", text(&tail[..3], Encoding::Latin1)));
            let (words, width) = terminated(encoding, &tail[3..]);
            record.raw("Description", width, format!("“{}”", decode(encoding, words)));
            let (words, _) = terminated(encoding, &tail[3 + width..]);
            let value = decode(encoding, words);
            let open = rest(&mut record, "Text", &value);
            (value + more, record.fields, open)
        }
        b"APIC" | b"PIC" => {
            // Version 2.2 gives a format of three letters, and later versions a MIME type that ends at a NUL.
            let (mime, width) = match id {
                b"PIC" => {
                    (text(tail.get(..3).unwrap_or(tail), Encoding::Latin1), tail.len().min(3))
                }
                _ => super::zero_ended(tail, Encoding::Latin1),
            };
            record.raw(
                if id == b"PIC" { "Format" } else { "MIME type" },
                width,
                format!("“{mime}”"),
            );
            let kind = record.code("Picture type", 1, super::flac::picture_type);
            let tail = &tail[(width + 1).min(tail.len())..];
            let (words, width) = terminated(encoding, tail);
            if kind.is_some() {
                record.raw("Description", width, format!("“{}”", decode(encoding, words)));
            }
            let size =
                bytes.len().saturating_sub(usize::try_from(record.offset()).unwrap_or_default());
            // The frame writes the size of the data once it knows where the data ends.
            let open = size > 0 && record.raw("Picture data", size, "").is_some();
            let kind = kind.and_then(super::flac::picture_type);
            let value = [Some(mime.as_str()), kind].into_iter().flatten().collect::<Vec<_>>();
            (value.join(" · "), record.fields, open)
        }
        _ => opaque,
    }
}

/// Splits `bytes` at the first terminator of `encoding`.
///
/// The terminator of UTF-16 is a NUL of two bytes at an even offset. The split gives the bytes before the terminator
/// and the width with the terminator.
fn terminated(encoding: u8, bytes: &[u8]) -> (&[u8], usize) {
    let end = match encoding {
        1 | 2 => {
            bytes.as_chunks::<2>().0.iter().position(|unit| unit == &[0, 0]).map(|k| (2 * k, 2))
        }
        _ => bytes.iter().position(|&b| b == 0).map(|k| (k, 1)),
    };
    match end {
        Some((k, width)) => (&bytes[..k], k + width),
        None => (bytes, bytes.len()),
    }
}

/// Looks up the words for the text encoding of a frame.
fn encoding_name(encoding: u64) -> Option<&'static str> {
    Some(match encoding {
        0 => "Latin-1",
        1 => "UTF-16 with byte order mark",
        2 => "UTF-16BE",
        3 => "UTF-8",
        _ => return None,
    })
}

/// Decodes the values of text in `encoding` and joins them by slashes.
///
/// In UTF-16 with a byte order mark, a value without its own mark takes the order of the value before, or big endian
/// as RFC 2781 says.
fn decode(encoding: u8, mut bytes: &[u8]) -> String {
    let mut values = Vec::new();
    let mut order = Encoding::Utf16Be;
    while !bytes.is_empty() {
        let (value, width) = terminated(encoding, bytes);
        bytes = &bytes[width..];
        let value = match (encoding, value) {
            (0, _) => text(value, Encoding::Latin1),
            (3, _) => text(value, Encoding::Utf8),
            (2, _) => text(value, Encoding::Utf16Be),
            (_, [0xFF, 0xFE, rest @ ..]) => {
                order = Encoding::Utf16Le;
                text(rest, order)
            }
            (_, [0xFE, 0xFF, rest @ ..]) => {
                order = Encoding::Utf16Be;
                text(rest, order)
            }
            (_, value) => text(value, order),
        };
        if !value.is_empty() {
            values.push(value);
        }
    }
    values.join(" / ")
}

/// Names a frame in words, such as `Title` for `TIT2`.
fn frame_label(id: &str) -> &'static str {
    match id {
        "TIT2" | "TT2" => "Title",
        "TPE1" | "TP1" => "Artist",
        "TPE2" | "TP2" => "Album artist",
        "TALB" | "TAL" => "Album",
        "TRCK" | "TRK" => "Track",
        "TPOS" | "TPA" => "Disc",
        "TYER" | "TYE" | "TDRC" => "Year",
        "TCON" | "TCO" => "Genre",
        "TCOM" | "TCM" => "Composer",
        "TBPM" | "TBP" => "Tempo",
        "TLEN" | "TLE" => "Length",
        "TENC" | "TEN" => "Encoded by",
        "TSSE" | "TSS" => "Encoder",
        "TCOP" | "TCR" => "Copyright",
        "TXXX" | "TXX" => "User text",
        "COMM" | "COM" => "Comment",
        "USLT" | "ULT" => "Lyrics",
        "APIC" | "PIC" => "Picture",
        "PRIV" => "Private",
        "GEOB" | "GEO" => "Object",
        "PCNT" | "CNT" => "Play count",
        "POPM" | "POP" => "Rating",
        "UFID" | "UFI" => "File ID",
        "WXXX" | "WXX" => "User URL",
        "CHAP" => "Chapter",
        "CTOC" => "Table of contents",
        _ => "",
    }
}

/// Reads the ID3v1 tag in the last 128 bytes of the file, or none where the file has none.
pub(super) fn v1(source: &mut Source) -> Option<Field> {
    let at = source.len.checked_sub(128)?;
    let bytes = source.read(at..source.len)?;
    if !bytes.starts_with(b"TAG") {
        return None;
    }
    let mut record = Record::new(&bytes, at, Order::Big);
    record.raw("Identifier", 3, "“TAG”");
    let title = record.text("Title", 30, Encoding::Latin1);
    let artist = record.text("Artist", 30, Encoding::Latin1);
    record.text("Album", 30, Encoding::Latin1);
    record.text("Year", 4, Encoding::Latin1);
    // Version 1.1 gives the track in the last byte of the comment after a NUL.
    match (bytes[125], bytes[126]) {
        (0, track @ 1..) => {
            record.text("Comment", 28, Encoding::Latin1);
            record.raw("Zero", 1, "0");
            record.raw("Track", 1, track.to_string());
        }
        _ => {
            record.text("Comment", 30, Encoding::Latin1);
        }
    }
    record.count("Genre", 1);
    let value = match (artist.filter(|a| !a.trim().is_empty()), title) {
        (Some(artist), Some(title)) => format!("{} – {}", artist.trim(), title.trim()),
        (None, Some(title)) => title.trim().to_string(),
        _ => String::new(),
    };
    Some(Field::new("ID3v1 tag", value, at..source.len).with(record.fields))
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) fn tag(padding: usize) -> Vec<u8> {
        let mut frames = Vec::new();
        for (id, text) in [(b"TIT2", &b"Hum"[..]), (b"TPE1", b"Band")] {
            frames.extend(id);
            frames.extend((text.len() as u32 + 1).to_be_bytes());
            frames.extend([0, 0, 3]);
            frames.extend(text);
        }
        frames.extend(vec![0; padding]);
        let mut bytes = b"ID3\x04\0\0".to_vec();
        let size = frames.len() as u32;
        bytes.extend([size >> 21, size >> 14, size >> 7, size].map(|n| (n & 0x7F) as u8));
        bytes.extend(frames);
        bytes
    }

    pub(crate) fn v1() -> Vec<u8> {
        let mut bytes = b"TAG".to_vec();
        for (text, width) in [(&b"Hum"[..], 30), (b"Band", 30), (b"", 30), (b"1999", 4)] {
            bytes.extend(text);
            bytes.extend(vec![0; width - text.len()]);
        }
        bytes.extend([0; 28]);
        bytes.extend([0, 7, 255]);
        bytes
    }
    use super::super::tests::{child, names, read, read_tiled};
    use super::*;

    /// Reads a tag at the start of a file as the only field of the file.
    fn file(source: &mut Source) -> Option<Field> {
        super::tag(source, 0)
    }

    /// Writes a frame of version 2.3 or 2.2 whose size is that of `data`.
    fn frame(id: &[u8], flags: [u8; 2], data: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        match id.len() {
            3 => bytes.extend(&(data.len() as u32).to_be_bytes()[1..]),
            _ => {
                bytes.extend((data.len() as u32).to_be_bytes());
                bytes.extend(flags);
            }
        }
        bytes.extend(data);
        bytes
    }

    /// Writes a tag of version 2.`major` around the bytes `body` on disk.
    fn wrap(major: u8, flags: u8, body: &[u8]) -> Vec<u8> {
        let mut bytes = vec![b'I', b'D', b'3', major, 0, flags];
        let size = body.len() as u32;
        bytes.extend([size >> 21, size >> 14, size >> 7, size].map(|n| (n & 0x7F) as u8));
        bytes.extend(body);
        bytes
    }

    /// Unsynchronizes `bytes` by putting a NUL after each byte of 0xFF.
    fn unsynchronize(bytes: &[u8]) -> Vec<u8> {
        bytes.iter().flat_map(|&b| if b == 0xFF { vec![0xFF, 0] } else { vec![b] }).collect()
    }

    #[test]
    fn an_unsynchronized_tag_of_version_2_3_places_each_frame_where_it_is_on_disk() {
        let picture =
            [b"\x00image/jpeg\x00\x03\x00".as_slice(), &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2]].concat();
        let mut body = frame(b"APIC", [0, 0], &picture);
        // A size whose last byte is 0xFF puts a NUL inside the header of the frame.
        let title = [b"\x00".as_slice(), &[b'a'; 254]].concat();
        body.extend(frame(b"TIT2", [0, 0], &title));
        body.extend([0; 4]);
        let body = unsynchronize(&body);
        let bytes = wrap(3, 0x80, &body);
        let root = read_tiled(file, &bytes);
        assert_eq!(
            names(&root),
            ["Identifier", "Version", "Flags", "Size", "APIC", "TIT2", "Padding"]
        );
        assert_eq!(child(&root, "Flags").value, "0x80 · unsynchronized");
        let apic = child(&root, "APIC");
        // The picture has 2 bytes of 0xFF, so the frame has 2 NULs more on disk than its size counts.
        assert_eq!(apic.range, 10..10 + 10 + picture.len() as u64 + 2);
        assert_eq!(child(apic, "Picture data").value, "8 bytes");
        assert_eq!(apic.value, "image/jpeg · front cover");
        let tit2 = child(&root, "TIT2");
        assert_eq!(tit2.range.start, apic.range.end);
        assert_eq!(tit2.range.end - tit2.range.start, 10 + 255 + 1);
        assert_eq!(child(tit2, "Size").range, tit2.range.start + 4..tit2.range.start + 9);
        assert_eq!(child(tit2, "Text").range.end, tit2.range.end);
        assert_eq!(tit2.value, "a".repeat(254));
        assert_eq!(child(&root, "Padding").range.end, bytes.len() as u64);
    }

    #[test]
    fn a_wxxx_frame_reads_its_description_and_then_its_url() {
        let body = frame(b"WXXX", [0, 0], b"\x00\x00http://x");
        let root = read_tiled(file, &wrap(3, 0, &body));
        let wxxx = child(&root, "WXXX");
        assert_eq!(names(wxxx), ["Frame ID", "Size", "Flags", "Encoding", "Description", "URL"]);
        assert_eq!(wxxx.value, "http://x");
        assert_eq!(child(wxxx, "URL").range, 22..30);
        let v22 = frame(b"WXX", [0, 0], b"\x01\xFF\xFEh\x00i\x00\x00\x00http://y");
        let root = read_tiled(file, &wrap(2, 0, &v22));
        let wxx = child(&root, "WXX");
        assert_eq!(wxx.value, "hi: http://y");
        assert_eq!(child(wxx, "Description").range, 17..25);
    }

    #[test]
    fn the_bytes_that_frame_flags_add_are_fields_before_the_text() {
        // Version 2.4 with grouping, unsynchronisation and a data length indicator.
        let text = b"\x01\xFF\xFEa\x00";
        let data = [&[7][..], &[0, 0, 0, 4], &unsynchronize(text)].concat();
        let mut body = b"TIT2".to_vec();
        body.extend([0, 0, 0, data.len() as u8, 0x00, 0x43]);
        body.extend(&data);
        let root = read_tiled(file, &wrap(4, 0, &body));
        let tit2 = child(&root, "TIT2");
        let expected =
            ["Frame ID", "Size", "Flags", "Group", "Data length indicator", "Encoding", "Text"];
        assert_eq!(names(tit2), expected);
        assert_eq!(
            child(tit2, "Flags").value,
            "0x0043 · grouping, unsynchronized, data length indicator"
        );
        assert_eq!(child(tit2, "Data length indicator").value, "4 bytes");
        assert_eq!(child(tit2, "Text").range, 26..31);
        assert_eq!(tit2.value, "a");
        // Version 2.3 with compression, whose data is not read.
        let body = frame(b"TIT2", [0, 0x80], &[0, 0, 0, 9, 0x78, 0x9C, 1, 2]);
        let root = read_tiled(file, &wrap(3, 0, &body));
        let tit2 = child(&root, "TIT2");
        assert_eq!(
            names(tit2),
            ["Frame ID", "Size", "Flags", "Decompressed size", "Compressed data"]
        );
        assert_eq!(child(tit2, "Compressed data").range, 24..28);
    }

    #[test]
    fn text_in_utf_16_takes_its_order_from_each_byte_order_mark_and_escapes_a_lone_surrogate() {
        let data = b"\x01\xFF\xFEa\x00\x00\x00\xFE\xFF\x00b\x00\x00\xFF\xFE\x00\xD8";
        let root = read(file, &wrap(4, 0, &frame_v4(b"TPE1", data))).unwrap();
        assert_eq!(child(&root, "TPE1").value, "a / b / \\u{D800}");
        let comment = b"\x03eng\x00one / two";
        let root = read_tiled(file, &wrap(4, 0, &frame_v4(b"COMM", comment)));
        let comm = child(&root, "COMM");
        assert_eq!(comm.value, "one / two");
        assert_eq!(names(comm)[3..], ["Encoding", "Language", "Description", "Text"]);
    }

    #[test]
    fn the_flags_of_a_tag_are_named_for_its_version_and_only_version_2_4_has_a_footer() {
        let root = read_tiled(file, &wrap(2, 0x40, b"TT2\0\0\x02\0a"));
        assert_eq!(child(&root, "Flags").value, "0x40 · compression");
        assert_eq!(names(&root)[4..], ["Compressed frames"]);
        let mut bytes = wrap(3, 0x10, &frame(b"TIT2", [0, 0], b"\0a"));
        bytes.extend(b"3DI\x03\0\x10\0\0\0\x0B");
        let root = read(file, &bytes).unwrap();
        assert_eq!(root.range, 0..22);
        assert_eq!(child(&root, "Flags").value, "0x10");
    }

    fn frame_v4(id: &[u8], data: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        let size = data.len() as u32;
        bytes.extend([size >> 21, size >> 14, size >> 7, size].map(|n| (n & 0x7F) as u8));
        bytes.extend([0, 0]);
        bytes.extend(data);
        bytes
    }

    #[test]
    fn a_frame_of_version_2_4_with_a_plain_size_as_itunes_writes_ends_where_the_plain_size_says() {
        let plain = |id: &[u8], data: &[u8]| {
            [id, &(data.len() as u32).to_be_bytes(), &[0, 0], data].concat()
        };
        let mut long = vec![0];
        long.extend(vec![b'a'; 255]);
        let mut high = vec![0];
        high.extend(vec![b'b'; 199]);
        let body =
            [plain(b"TIT2", &long), plain(b"TALB", &high), plain(b"TPE1", b"\0Band")].concat();
        let root = read_tiled(file, &wrap(4, 0, &body));
        let title = child(&root, "TIT2");
        assert_eq!(title.range, 10..10 + 10 + 256);
        assert!(child(title, "Size").value.contains("not synchsafe"));
        let album = child(&root, "TALB");
        assert_eq!(album.range, 276..276 + 10 + 200);
        assert_eq!(child(&root, "TPE1").value, "Band");
        let safe = [b"TIT2".as_slice(), &[0, 0, 2, 0], &[0, 0], &[b'c'; 256]].concat();
        let root = read(file, &wrap(4, 0, &safe)).unwrap();
        assert_eq!(child(&root, "TIT2").range, 10..10 + 10 + 256);
        assert!(!child(child(&root, "TIT2"), "Size").value.contains("not synchsafe"));
    }

    #[test]
    fn an_unsynchronized_tag_of_many_frames_reads_to_its_end() {
        let mut body = frame(b"TXXX", [0, 0], b"\0key\0value").repeat(1000);
        body.extend(frame(b"TIT2", [0, 0], b"\0Title"));
        body.extend(vec![0; 300_000]);
        let root = read_tiled(file, &wrap(3, 0x80, &body));
        assert_eq!(child(&root, "TIT2").value, "Title");
        assert_eq!(root.children.last().unwrap().name, "Padding");
    }

    #[test]
    fn a_podcast_address_is_a_text_and_bytes_past_the_frames_are_padding_only_where_zero() {
        let mut body = frame(b"WFED", [0, 0], b"\0http://a.example/feed\0");
        body.extend(b"\x01junk");
        let root = read_tiled(file, &wrap(3, 0, &body));
        assert!(child(&root, "WFED").value.contains("http://a.example/feed"));
        assert_eq!(root.children.last().unwrap().name, "Data");
    }
}

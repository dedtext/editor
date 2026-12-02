//! The fields of a FLAC file's marker and metadata blocks.

use super::{
    Encoding, MAX_FIELDS, MAX_READ, Order, Record, Source, coded, hertz, id3, in_bytes, size, text,
};
use crate::Field;
use crate::magic::{channels, clock};
use crate::numbers::quantity;

/// Reads the fields of a FLAC file's marker, metadata blocks and frames.
///
/// RFC 9639 does not allow an ID3v2 tag before the marker, but taggers write one, so the reader passes over it.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    let start = marker(source)?;
    let tag = if start > 0 { Some(id3::tag(source, 0)?) } else { None };
    let len = source.len;
    let mut children: Vec<Field> = tag.into_iter().collect();
    children.push(Field::new("fLaC", "“fLaC”", start..start + 4).labeled("Marker"));
    let mut at = start + 4;
    let mut summary = String::new();
    while at + 4 <= len && children.len() < MAX_FIELDS && source.room() {
        let Some((field, last)) = block(source, at) else { break };
        if field.name == "STREAMINFO" && summary.is_empty() {
            summary = field.value.clone();
        }
        at = field.range.end;
        children.push(field);
        if last {
            break;
        }
    }
    let children = source.finish(children, 0..len, "Frames");
    Some(Field::new("FLAC audio", summary, 0..len).with(children))
}

/// Locates the `fLaC` marker at the start of the file or right after an ID3v2 tag.
fn marker(source: &mut Source) -> Option<u64> {
    if source.has(0, b"fLaC") {
        return Some(0);
    }
    let head = source.head(0, 10);
    let [b'I', b'D', b'3', major @ 2..=4, _, flags, ref size @ ..] = head[..] else { return None };
    let size = id3::tag_size(size)?;
    // Only version 2.4 has a footer.
    let footer = if major == 4 && flags & 0x10 != 0 { 10 } else { 0 };
    let start = 10 + size + footer;
    source.has(start, b"fLaC").then_some(start)
}

/// Reads the metadata block at `at` and whether it is the last.
///
/// The block is none where its first byte is not read.
fn block(source: &mut Source, at: u64) -> Option<(Field, bool)> {
    let head = source.head(at, 4);
    let kind = head.first()? & 0x7F;
    let last = head.first()? & 0x80 != 0;
    let (name, label) = block_name(kind);
    let mut record = Record::new(&head, at, Order::Big);
    record.number("Type", 1, |_| {
        let kind = coded(u64::from(kind), Some(name));
        if last { format!("{kind}, last") } else { kind }
    });
    let length = record.count("Length", 3).unwrap_or_default();
    let mut children = record.fields;
    let data = source.clip(at + 4..at + 4 + length);
    let bytes = source.head(data.start, (data.end - data.start).min(MAX_READ));
    let (value, members) = match kind {
        0 => stream_info(&bytes, data.start),
        2 => application(&bytes, data.start),
        3 => (quantity(length as usize / 18, "seek point"), seek_table(&bytes, data.start)),
        5 => cue_sheet(&bytes, data.start),
        4 => {
            let fields = comments(&bytes, data.start);
            // The block may have more comments than its first bytes.
            let count = fields.get(1).map_or("0", |count| count.value.as_str());
            (format!("{count} comment{}", if count == "1" { "" } else { "s" }), fields)
        }
        6 => picture(&bytes, data.start),
        _ => (in_bytes(length), Vec::new()),
    };
    children.extend(members);
    let rest = match kind {
        1 => "Padding",
        2 => "Application data",
        6 => "Picture data",
        _ => "Data",
    };
    let children = source.finish(children, at..data.end, rest);
    Some((Field::new(name, value, at..data.end).labeled(label).with(children), last))
}

/// Looks up the spec name and the label of a type of metadata block.
fn block_name(kind: u8) -> (&'static str, &'static str) {
    match kind {
        0 => ("STREAMINFO", "Stream info"),
        1 => ("PADDING", "Padding"),
        2 => ("APPLICATION", "Application"),
        3 => ("SEEKTABLE", "Seek table"),
        4 => ("VORBIS_COMMENT", "Comments"),
        5 => ("CUESHEET", "Cue sheet"),
        6 => ("PICTURE", "Picture"),
        127 => ("Forbidden", ""),
        _ => ("Reserved", ""),
    }
}

/// Splits the 34 bytes of a STREAMINFO block into fields, and sums them as `16-bit, stereo, 44,100 Hz, 3:12`.
fn stream_info(bytes: &[u8], at: u64) -> (String, Vec<Field>) {
    let mut record = Record::new(bytes, at, Order::Big);
    record.count("Minimum block size", 2);
    record.count("Maximum block size", 2);
    // A frame size of 0 means that the size is not known.
    let frame_size = |n| if n == 0 { "unknown".to_string() } else { in_bytes(n) };
    record.number("Minimum frame size", 3, frame_size);
    record.number("Maximum frame size", 3, frame_size);
    let mut summary = String::new();
    record.number("Stream format", 8, |packed| {
        let rate = packed >> 44;
        let count = (packed >> 41 & 0x07) + 1;
        let bits = (packed >> 36 & 0x1F) + 1;
        let samples = packed & 0xF_FFFF_FFFF;
        let channels = channels(count);
        summary = format!("{bits}-bit, {channels}, {}", hertz(rate));
        if rate > 0 && samples > 0 {
            summary.push_str(&format!(", {}", clock(samples as f64 / rate as f64)));
        }
        match samples {
            0 => format!("{summary}, samples unknown"),
            samples => format!("{summary}, {} samples", size(samples)),
        }
    });
    record.raw("MD5 signature", 16, {
        let md5 = bytes.get(18..34).unwrap_or_default();
        md5.iter().map(|b| format!("{b:02x}")).collect::<String>()
    });
    (summary, record.fields)
}

/// Splits a list of Vorbis comments of FLAC or Ogg into fields.
///
/// The fields are the vendor, the count and each comment, named by its key.
pub(super) fn comments(bytes: &[u8], at: u64) -> Vec<Field> {
    let mut record = Record::new(bytes, at, Order::Little);
    let Some((vendor, width)) = sized(&record, Order::Little, Encoding::Utf8) else {
        return record.fields;
    };
    record.raw("Vendor", width, format!("“{vendor}”"));
    let count = record.count("Comments", 4).unwrap_or_default();
    for _ in 0..count.min(MAX_FIELDS as u64) {
        let Some((text, width)) = sized(&record, Order::Little, Encoding::Utf8) else { break };
        let (key, value) = text.split_once('=').unwrap_or(("Comment", &text));
        record.raw(key, width, value);
    }
    record.fields
}

/// Reads the text at the next field of `record` after its 32-bit length, and the width of both.
fn sized(record: &Record, order: Order, encoding: Encoding) -> Option<(String, usize)> {
    let length = order.u32(record.ahead(0, 4)?, 0)?;
    let length = usize::try_from(length).ok()?;
    let text = text(record.ahead(4, length)?, encoding);
    Some((text, 4 + length))
}

/// Splits a PICTURE block into fields, and names it by its type and size, such as `image/jpeg, 500 × 500`.
fn picture(bytes: &[u8], at: u64) -> (String, Vec<Field>) {
    let mut record = Record::new(bytes, at, Order::Big);
    record.code("Picture type", 4, picture_type);
    let mut texts = Vec::new();
    // The MIME type is printable ASCII, and the description is UTF-8.
    for (name, encoding) in [("MIME type", Encoding::Ascii), ("Description", Encoding::Utf8)] {
        let Some((text, width)) = sized(&record, Order::Big, encoding) else { break };
        record.raw(name, width, format!("“{text}”"));
        texts.push(text);
    }
    let width = record.count("Width", 4);
    let height = record.count("Height", 4);
    record.count("Color depth", 4);
    record.count("Indexed colors", 4);
    record.number("Picture length", 4, in_bytes);
    let mime = texts.first().cloned().unwrap_or_default();
    let value = match width.zip(height) {
        Some((width, height)) => format!("{mime}, {}", super::dimensions(width, height)),
        None => mime,
    };
    (value, record.fields)
}

/// Splits an APPLICATION block into its application ID, and names it by the ID, such as `“ATCH”`.
fn application(bytes: &[u8], at: u64) -> (String, Vec<Field>) {
    let mut record = Record::new(bytes, at, Order::Big);
    let id = bytes.get(..4).map(|id| format!("“{}”", text(id, Encoding::Ascii)));
    record.raw("Application ID", 4, id.clone().unwrap_or_default());
    (id.unwrap_or_default(), record.fields)
}

/// Splits a SEEKTABLE block into its seek points of 18 bytes each.
fn seek_table(bytes: &[u8], at: u64) -> Vec<Field> {
    let mut record = Record::new(bytes, at, Order::Big);
    let mut count = 0;
    while record.ahead(0, 18).is_some() && count < MAX_FIELDS {
        let mark = record.fields.len();
        // A seek point whose sample number is all ones holds a place for a point that is not set.
        let sample = record.number("Sample number", 8, |n| match n {
            u64::MAX => "placeholder".into(),
            n => size(n),
        });
        record.number("Offset", 8, in_bytes);
        record.count("Samples", 2);
        let value = match sample {
            Some(u64::MAX) => "placeholder".into(),
            sample => format!("sample {}", size(sample.unwrap_or_default())),
        };
        record.group(mark, "Seek point", value);
        count += 1;
    }
    record.fields
}

/// Splits a CUESHEET block into fields and groups each track with its index points.
fn cue_sheet(bytes: &[u8], at: u64) -> (String, Vec<Field>) {
    let mut record = Record::new(bytes, at, Order::Big);
    record.text("Media catalog number", 128, Encoding::Ascii);
    record.count("Lead-in samples", 8);
    record.number("CD-DA", 1, |n| (n & 0x80 != 0).to_string());
    record.raw("Reserved", 258, "");
    let tracks = record.count("Tracks", 1).unwrap_or_default();
    for _ in 0..tracks {
        if record.ahead(0, 36).is_none() {
            break;
        }
        let mark = record.fields.len();
        record.count("Track offset", 8);
        let number = record.count("Track number", 1).unwrap_or_default();
        record.text("ISRC", 12, Encoding::Ascii);
        record.number("Type", 1, |n| {
            let kind = if n & 0x80 == 0 { "audio" } else { "non-audio" };
            if n & 0x40 == 0 { kind.into() } else { format!("{kind}, pre-emphasis") }
        });
        record.raw("Reserved", 13, "");
        let points = record.count("Index points", 1).unwrap_or_default();
        for _ in 0..points {
            if record.ahead(0, 12).is_none() {
                break;
            }
            let mark = record.fields.len();
            record.count("Offset", 8);
            let index = record.count("Index point number", 1).unwrap_or_default();
            record.raw("Reserved", 3, "");
            record.group(mark, "Index point", format!("index {index}"));
        }
        record.group(mark, "Track", format!("track {number}"));
    }
    (quantity(usize::try_from(tracks).unwrap_or_default(), "track"), record.fields)
}

/// Looks up the words for a picture type of an ID3 tag or a FLAC file.
pub(super) fn picture_type(kind: u64) -> Option<&'static str> {
    Some(match kind {
        0 => "other",
        1 => "file icon",
        2 => "other file icon",
        3 => "front cover",
        4 => "back cover",
        5 => "leaflet page",
        6 => "media",
        7 => "lead artist",
        8 => "artist",
        9 => "conductor",
        10 => "band",
        11 => "composer",
        12 => "lyricist",
        13 => "recording location",
        14 => "during recording",
        15 => "during performance",
        16 => "screen capture",
        17 => "a bright colored fish",
        18 => "illustration",
        19 => "band logo",
        20 => "publisher logo",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_cuts_tile, child, names, read, read_tiled};
    use super::*;

    /// Writes a metadata block of `kind` with `data`.
    fn block(kind: u8, data: &[u8]) -> Vec<u8> {
        let mut bytes = vec![kind];
        bytes.extend(&(data.len() as u32).to_be_bytes()[1..]);
        bytes.extend(data);
        bytes
    }

    /// Writes a FLAC file of 16-bit stereo at 44,100 Hz with 132,300 samples and a comment.
    fn flac() -> Vec<u8> {
        let mut info = vec![0x10, 0, 0x10, 0, 0, 0, 0, 0, 0, 0];
        let packed: u64 = 44_100 << 44 | 1 << 41 | 15 << 36 | 132_300;
        info.extend(packed.to_be_bytes());
        info.extend([0xAB; 16]);
        let mut bytes = b"fLaC".to_vec();
        bytes.extend(block(0, &info));
        let mut comments = 3u32.to_le_bytes().to_vec();
        comments.extend(b"ded");
        comments.extend(1u32.to_le_bytes());
        comments.extend(9u32.to_le_bytes());
        comments.extend(b"TITLE=Hum");
        bytes.extend(block(4, &comments));
        bytes.extend(block(0x81, &[0; 8]));
        bytes.extend([0xFF, 0xF8, 0x69, 0x18]);
        bytes
    }

    #[test]
    fn a_flac_reads_as_its_blocks_with_the_stream_info_and_comments_named() {
        let root = read_tiled(fields, &flac());
        assert_eq!(root.value, "16-bit, stereo, 44,100 Hz, 0:03");
        assert_eq!(names(&root), ["fLaC", "STREAMINFO", "VORBIS_COMMENT", "PADDING", "Frames"]);
        let info = child(&root, "STREAMINFO");
        assert_eq!(info.label, "Stream info");
        assert_eq!(child(info, "Type").value, "0 · STREAMINFO");
        let format = child(info, "Stream format");
        assert_eq!(format.value, "16-bit, stereo, 44,100 Hz, 0:03, 132,300 samples");
        assert_eq!(format.range, 18..26);
        let comments = child(&root, "VORBIS_COMMENT");
        assert_eq!(names(comments), ["Type", "Length", "Vendor", "Comments", "TITLE"]);
        assert_eq!(child(comments, "TITLE").value, "Hum");
        assert_eq!(child(child(&root, "PADDING"), "Type").value, "1 · PADDING, last");
    }

    #[test]
    fn a_flac_cut_anywhere_reads_its_fields_in_order() {
        let bytes = flac();
        assert_cuts_tile(fields, &bytes);
        assert!(read(fields, b"OggS").is_none());
    }

    #[test]
    fn a_flac_after_an_id3_tag_of_version_2_3_ignores_the_footer_flag_of_version_2_4() {
        let mut bytes = super::super::id3::tests::tag(4);
        (bytes[3], bytes[5]) = (3, 0x10);
        let start = bytes.len() as u64;
        bytes.extend(flac());
        let root = read_tiled(fields, &bytes);
        assert_eq!(child(&root, "fLaC").range, start..start + 4);
    }

    #[test]
    fn a_flac_after_an_id3_tag_reads_the_tag_and_then_its_blocks() {
        let mut bytes = super::super::id3::tests::tag(4);
        let start = bytes.len() as u64;
        bytes.extend(flac());
        let root = read_tiled(fields, &bytes);
        assert_eq!(names(&root)[..3], ["ID3v2.4 tag", "fLaC", "STREAMINFO"]);
        assert_eq!(child(&root, "fLaC").range, start..start + 4);
        assert_eq!(root.value, "16-bit, stereo, 44,100 Hz, 0:03");
        let mut mp3 = super::super::id3::tests::tag(4);
        mp3.extend([0xFF, 0xFB, 0x90, 0x64]);
        assert!(read(fields, &mp3).is_none());
    }

    #[test]
    fn a_seek_table_splits_into_points_of_18_bytes_and_names_a_placeholder() {
        let mut table = Vec::new();
        for (sample, offset, count) in [(0u64, 0u64, 4096u16), (u64::MAX, 0, 0)] {
            table.extend(sample.to_be_bytes());
            table.extend(offset.to_be_bytes());
            table.extend(count.to_be_bytes());
        }
        let mut bytes = b"fLaC".to_vec();
        bytes.extend(block(3, &table));
        bytes.extend(block(2, b"ATCHabc"));
        bytes.extend(block(0x7F, &[]));
        let root = read_tiled(fields, &bytes);
        let seek = child(&root, "SEEKTABLE");
        assert_eq!(seek.value, "2 seek points");
        assert_eq!(names(seek), ["Type", "Length", "Seek point", "Seek point"]);
        assert_eq!(seek.children[3].range, 26..44);
        assert_eq!(seek.children[3].value, "placeholder");
        let application = child(&root, "APPLICATION");
        assert_eq!(names(application), ["Type", "Length", "Application ID", "Application data"]);
        assert_eq!(application.value, "“ATCH”");
        assert_eq!(child(child(&root, "Forbidden"), "Type").value, "127 · Forbidden");
    }

    #[test]
    fn a_cue_sheet_splits_into_its_tracks_and_their_index_points() {
        let mut sheet = vec![0; 128];
        sheet.extend(88_200u64.to_be_bytes());
        sheet.push(0x80);
        sheet.extend([0; 258]);
        sheet.push(1);
        sheet.extend(0u64.to_be_bytes());
        sheet.push(1);
        sheet.extend(b"USRC17607839");
        sheet.push(0x40);
        sheet.extend([0; 13]);
        sheet.push(1);
        sheet.extend(0u64.to_be_bytes());
        sheet.extend([1, 0, 0, 0]);
        let mut bytes = b"fLaC".to_vec();
        bytes.extend(block(0x85, &sheet));
        let root = read_tiled(fields, &bytes);
        let cue = child(&root, "CUESHEET");
        assert_eq!(cue.value, "1 track");
        let track = child(cue, "Track");
        assert_eq!(track.range, 8 + 396..8 + 396 + 48);
        assert_eq!(child(track, "ISRC").value, "“USRC17607839”");
        assert_eq!(child(track, "Type").value, "audio, pre-emphasis");
        assert_eq!(child(child(track, "Index point"), "Index point number").value, "1");
    }

    #[test]
    fn a_frame_size_or_a_sample_count_of_zero_is_unknown() {
        let mut info = vec![0x10, 0, 0x10, 0, 0, 0, 0, 0, 0, 0];
        let packed: u64 = 44_100 << 44 | 1 << 41 | 15 << 36;
        info.extend(packed.to_be_bytes());
        info.extend([0; 16]);
        let mut bytes = b"fLaC".to_vec();
        bytes.extend(block(0x80, &info));
        let root = read(fields, &bytes).unwrap();
        let info = child(&root, "STREAMINFO");
        assert_eq!(child(info, "Minimum frame size").value, "unknown");
        assert_eq!(
            child(info, "Stream format").value,
            "16-bit, stereo, 44,100 Hz, samples unknown"
        );
    }
}

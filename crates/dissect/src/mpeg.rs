//! The fields of MP3 and ADTS AAC files: their ID3 tags and the header of their first frame.

use super::{
    Encoding, MAX_READ, Order, Record, Source, blob, finish, id3, in_bytes, in_entries, size, text,
};
use crate::Field;
use crate::magic::{AdtsFrame, MpegFrame, clock};
use crate::numbers::quantity;

/// The most ID3v2 tags that a file has in a row at its start.
const MAX_TAGS: usize = 16;

/// The first frame of a stream.
enum Frame {
    Mpeg(MpegFrame),
    Adts(AdtsFrame),
}

impl Frame {
    /// Reads the frame at the start of `bytes`.
    ///
    /// A frame of free format finds its length at the next header.
    fn read(bytes: &[u8]) -> Option<Frame> {
        let mpeg = MpegFrame::measure(bytes);
        let adts = || bytes.get(..7).and_then(|b| AdtsFrame::read(b.try_into().ok()?));
        mpeg.map(Frame::Mpeg).or_else(|| adts().map(Frame::Adts))
    }

    fn len(&self) -> u64 {
        u64::from(match self {
            Frame::Mpeg(frame) => frame.len,
            Frame::Adts(frame) => frame.len,
        })
    }

    /// Whether the header of a frame of the same stream starts `bytes`.
    fn followed(&self, bytes: &[u8]) -> bool {
        match self {
            Frame::Mpeg(this) => bytes
                .get(..4)
                .and_then(|b| MpegFrame::read(b.try_into().ok()?))
                .is_some_and(|next| this.same_stream(&next)),
            Frame::Adts(this) => bytes
                .get(..7)
                .and_then(|b| AdtsFrame::read(b.try_into().ok()?))
                .is_some_and(|next| this.rate == next.rate),
        }
    }
}

/// Reads the fields of an MP3 or an ADTS AAC file.
///
/// A file without an ID3 tag needs two frames in a row at its start, because a frame's magic is short.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    let len = source.len;
    // A tagger may write a new tag in front of an old one.
    let mut tags = Vec::new();
    let mut start = 0;
    while tags.len() < MAX_TAGS && source.room() {
        let Some(tag) = id3::tag(source, start) else { break };
        start = tag.range.end;
        tags.push(tag);
    }
    let window = source.head(start, MAX_READ);
    let found = match tags.is_empty() {
        false => (0..window.len().saturating_sub(3)).find_map(|k| {
            let frame = Frame::read(&window[k..])?;
            let next = source.head(start + k as u64 + frame.len(), 7);
            (next.len() < 7 || frame.followed(&next)).then_some((k, frame))
        }),
        true => {
            let frame = Frame::read(&window)?;
            let next = source.head(frame.len(), 7);
            if !frame.followed(&next) {
                return None;
            }
            Some((0, frame))
        }
    };
    let v1 = id3::v1(source).filter(|v1| v1.range.start >= start);
    let mut end = v1.as_ref().map_or(len, |v1| v1.range.start);
    // Taggers stack APEv2, Lyrics3 and appended ID3v2 tags before ID3v1 in any order, so each is peeled off the end.
    let mut tail = Vec::new();
    while tail.len() < MAX_TAGS && source.room() {
        let readers: [fn(&mut Source, u64) -> Option<Field>; 3] = [ape, lyrics, appended];
        let Some(tag) = readers.iter().find_map(|reader| reader(source, end)) else { break };
        if tag.range.start < start {
            break;
        }
        end = tag.range.start;
        tail.push(tag);
    }
    let found = found.filter(|(k, _)| start + (*k as u64) < end);
    let mut children = tags;
    let mut name = "audio with ID3 tag";
    let mut value = String::new();
    if let Some((k, frame)) = found {
        let at = start + k as u64;
        children.push(blob("Junk", start..at));
        let bytes = source.head(at, frame.len().min(end - at));
        let (field, detail, seconds) = match &frame {
            Frame::Mpeg(header) => {
                let stream = source.head(at, MAX_READ.min(end - at));
                let average = header.clone().averaged(&stream, end - at);
                (mpeg(header, &bytes, at), average.describe(), header.seconds(&stream, end - at))
            }
            Frame::Adts(header) => (adts(header, &bytes, at), header.describe(), None),
        };
        name = match &frame {
            Frame::Mpeg(MpegFrame { layer: 3, .. }) => "MP3 audio",
            Frame::Mpeg(_) => "MPEG audio",
            Frame::Adts(_) => "AAC audio",
        };
        value =
            [Some(detail), seconds.map(clock)].into_iter().flatten().collect::<Vec<_>>().join(", ");
        let next = field.range.end;
        children.push(field);
        if next < end {
            children.push(blob("Frames", next..end));
        }
    } else if start < end {
        children.push(blob("Data", start..end));
    }
    children.extend(tail.into_iter().rev());
    children.extend(v1);
    let children = source.finish(children, 0..len, "Trailing bytes");
    Some(Field::new(name, value, 0..len).with(children))
}

/// Reads the APEv2 tag whose footer ends at `end`, or none where no footer ends there.
fn ape(source: &mut Source, end: u64) -> Option<Field> {
    let at = end.checked_sub(32)?;
    let bytes = source.read(at..end)?;
    if !bytes.starts_with(b"APETAGEX") {
        return None;
    }
    let mut record = Record::new(&bytes, at, Order::Little);
    record.raw("Preamble", 8, "“APETAGEX”");
    let version = record.count("Version", 4);
    // The size counts the items and the footer, and not the header.
    let size = record.number("Size", 4, in_bytes)?;
    let count = record.count("Items", 4).unwrap_or_default();
    let names = [(1 << 31, "has header"), (1 << 30, "no footer"), (1 << 29, "is header")];
    let flags = record.flags("Flags", 4, &names).unwrap_or_default();
    record.raw("Reserved", 8, "");
    let header = if flags & 1 << 31 != 0 { 32 } else { 0 };
    let start = end.checked_sub(size.checked_add(header)?)?.min(at);
    let mut children = Vec::new();
    if header > 0 && start + 32 <= at {
        children.push(blob("Header", start..start + 32));
    }
    let items = start + header..at;
    if !items.is_empty() {
        children.push(blob("Items", items));
    }
    children.push(Field::new("Footer", "", at..end).with(record.fields));
    let children = source.finish(children, start..end, "Data");
    let name = if version == Some(1000) { "APEv1 tag" } else { "APEv2 tag" };
    Some(Field::new(name, quantity(count as usize, "item"), start..end).with(children))
}

/// Reads the ID3v2.4 tag whose footer ends at `end`, or none where no footer ends there.
fn appended(source: &mut Source, end: u64) -> Option<Field> {
    let at = end.checked_sub(10)?;
    let footer = source.read(at..end)?;
    let [b'3', b'D', b'I', 4, _, _, ref size @ ..] = footer[..] else { return None };
    let size = id3::tag_size(size)?;
    let start = at.checked_sub(size)?.checked_sub(10)?;
    id3::tag(source, start).filter(|tag| tag.range == (start..end))
}

/// The longest lyrics that a Lyrics3 tag of version 1 may contain.
const LYRICS1_MAX: u64 = 5100;

/// Reads the Lyrics3 tag that ends at `end`, or none where no tag ends there.
///
/// A tag of version 2 ends with the size of its fields and `LYRICS200`. A tag of version 1 ends with `LYRICSEND`
/// without a size, so it starts at the last `LYRICSBEGIN` within [`LYRICS1_MAX`] bytes.
fn lyrics(source: &mut Source, end: u64) -> Option<Field> {
    let tail = source.read(end.checked_sub(15)?..end)?;
    if tail.ends_with(b"LYRICS200") {
        let digits = std::str::from_utf8(&tail[..6]).ok()?;
        let size: u64 =
            digits.parse().ok().filter(|_| digits.bytes().all(|b| b.is_ascii_digit()))?;
        let start = end.checked_sub(15)?.checked_sub(size)?;
        if !source.has(start, b"LYRICSBEGIN") {
            return None;
        }
        let bytes = source.head(start, size);
        let mut children = vec![Field::new("LYRICSBEGIN", "", start..start + 11).labeled("Begin")];
        let mut at = 11;
        while at + 8 <= bytes.len() && children.len() < super::MAX_FIELDS {
            let id = &bytes[at..at + 3];
            let Some(len) = std::str::from_utf8(&bytes[at + 3..at + 8])
                .ok()
                .and_then(|n| n.parse::<usize>().ok())
            else {
                break;
            };
            if !id.iter().all(u8::is_ascii_uppercase) || at + 8 + len > bytes.len() {
                break;
            }
            let id = text(id, Encoding::Ascii);
            let place = |from: usize, to: usize| start + from as u64..start + to as u64;
            let data = &bytes[at + 8..at + 8 + len];
            let mut fields = vec![
                Field::new("ID", format!("“{id}”"), place(at, at + 3)),
                Field::new("Size", in_bytes(len as u64), place(at + 3, at + 8)),
            ];
            if len > 0 {
                fields.push(Field::new(
                    "Data",
                    format!("“{}”", text(data, Encoding::Latin1)),
                    place(at + 8, at + 8 + len),
                ));
            }
            let label = lyrics_field(&id);
            children.push(Field::new(id, "", place(at, at + 8 + len)).labeled(label).with(fields));
            at += 8 + len;
        }
        let body = finish(children, start..start + size, "Data");
        let mut children = body;
        children.push(Field::new("Size", in_bytes(size), end - 15..end - 9));
        children.push(Field::new("LYRICS200", "", end - 9..end).labeled("End"));
        let children = source.finish(children, start..end, "Data");
        return Some(Field::new("Lyrics3 tag", "version 2", start..end).with(children));
    }
    if !tail.ends_with(b"LYRICSEND") {
        return None;
    }
    let marker = end - 9;
    let from = marker.saturating_sub(LYRICS1_MAX + 11);
    let window = source.head(from, marker - from);
    let k = window.windows(11).rposition(|w| w == b"LYRICSBEGIN")?;
    let start = from + k as u64;
    let lyrics = &window[k + 11..];
    let mut children = vec![Field::new("LYRICSBEGIN", "", start..start + 11).labeled("Begin")];
    children.push(Field::new(
        "Lyrics",
        format!("“{}”", text(lyrics, Encoding::Latin1)),
        start + 11..marker,
    ));
    children.push(Field::new("LYRICSEND", "", marker..end).labeled("End"));
    let children = source.finish(children, start..end, "Data");
    Some(Field::new("Lyrics3 tag", "version 1", start..end).with(children))
}

/// Names a field of a Lyrics3 tag of version 2 in words.
fn lyrics_field(id: &str) -> &'static str {
    match id {
        "IND" => "Indications",
        "LYR" => "Lyrics",
        "INF" => "Information",
        "AUT" => "Author",
        "EAL" => "Album",
        "EAR" => "Artist",
        "ETT" => "Title",
        "IMG" => "Images",
        _ => "",
    }
}

/// Reads the first frame of MPEG audio at `at`.
fn mpeg(header: &MpegFrame, bytes: &[u8], at: u64) -> Field {
    let mut record = Record::new(bytes, at, Order::Big);
    record.raw("Header", 4, header.describe());
    if header.crc {
        record.address("CRC", 2);
    }
    let xing = header.xing_offset();
    let tag = bytes.get(xing..xing + 4).filter(|tag| matches!(*tag, b"Xing" | b"Info"));
    if let Some(tag) = tag {
        let tag = text(tag, Encoding::Ascii);
        let side = xing - usize::try_from(record.offset() - at).unwrap_or_default();
        record.raw("Side information", side, in_bytes(side as u64));
        let mark = record.fields.len();
        record.raw("ID", 4, format!("“{tag}”"));
        let flags =
            record.flags("Flags", 4, &[(1, "frames"), (2, "bytes"), (4, "TOC"), (8, "quality")]);
        let flags = flags.unwrap_or_default();
        if flags & 1 != 0 {
            record.count("Frames", 4);
        }
        if flags & 2 != 0 {
            record.number("Bytes", 4, in_bytes);
        }
        if flags & 4 != 0 {
            record.raw("TOC", 100, "100 entries");
        }
        if flags & 8 != 0 {
            record.count("Quality", 4);
        }
        let kind = if tag == "Info" { "constant bit rate" } else { "variable bit rate" };
        record.group(mark, tag.as_str(), kind);
        if header.lame_offset(bytes).is_some() {
            lame(&mut record);
        }
    } else if bytes.get(36..40) == Some(b"VBRI") && bytes.get(40..42) == Some(&[0, 1]) {
        let side = 36 - usize::try_from(record.offset() - at).unwrap_or_default();
        record.raw("Side information", side, in_bytes(side as u64));
        let mark = record.fields.len();
        record.raw("ID", 4, "“VBRI”");
        record.count("Version", 2);
        record.count("Delay", 2);
        record.count("Quality", 2);
        record.number("Bytes", 4, in_bytes);
        record.count("Frames", 4);
        let entries = record.count("TOC entries", 2);
        record.count("TOC scale", 2);
        let width = record.count("TOC entry size", 2);
        record.count("Frames per TOC entry", 2);
        if let Some((entries, width)) = entries.zip(width) {
            let rest = bytes
                .len()
                .saturating_sub(usize::try_from(record.offset() - at).unwrap_or_default());
            let toc = usize::try_from(entries * width).unwrap_or(usize::MAX).min(rest);
            record.raw("TOC", toc, in_entries(entries as usize));
        }
        record.group(mark, "VBRI", "variable bit rate");
    }
    let frame_end = at + bytes.len() as u64;
    let children = finish(record.fields, at..frame_end, "Audio data");
    let field = Field::new("Frame", header.describe(), at..frame_end).labeled("First frame");
    field.with(children)
}

/// Reads the LAME tag that follows the fields of a Xing or an Info header.
fn lame(record: &mut Record) {
    let mark = record.fields.len();
    let encoder = record.text("Encoder", 9, Encoding::Ascii);
    record.number("Revision and VBR method", 1, |n| {
        format!("revision {}, method {}", n >> 4, n & 0x0F)
    });
    record.number("Lowpass", 1, |n| format!("{} Hz", size(n * 100)));
    record.number("Peak amplitude", 4, |n| format!("{}", n as f64 / f64::from(1 << 23)));
    record.address("Radio replay gain", 2);
    record.address("Audiophile replay gain", 2);
    record.address("Flags and ATH type", 1);
    record.number("Bit rate", 1, |n| format!("{n} kbit/s"));
    record.number("Encoder delay and padding", 3, |n| {
        format!("delay {}, padding {}", n >> 12, n & 0x0FFF)
    });
    record.address("Miscellaneous", 1);
    record.count("MP3 gain", 1);
    record.address("Preset and surround", 2);
    record.number("Music length", 4, in_bytes);
    record.address("Music CRC", 2);
    record.address("Tag CRC", 2);
    record.group(mark, "LAME tag", encoder.unwrap_or_default());
}

/// Reads the first frame of ADTS at `at`.
fn adts(header: &AdtsFrame, bytes: &[u8], at: u64) -> Field {
    let width = if header.crc { 9 } else { 7 };
    let mut record = Record::new(bytes, at, Order::Big);
    record.raw("Header", 7, format!("{}, {}", header.describe(), in_bytes(header.len.into())));
    if header.crc {
        record.address("CRC", 2);
    }
    let mut children = record.fields;
    let frame_end = at + bytes.len() as u64;
    if at + width < frame_end {
        children.push(blob("Raw data", at + width..frame_end));
    }
    let children = finish(children, at..frame_end, "Raw data");
    Field::new("Frame", header.describe(), at..frame_end).labeled("First frame").with(children)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_cuts_tile, child, names, read, read_tiled};
    use super::*;

    fn frames(count: usize) -> Vec<u8> {
        let mut frame = vec![0xFF, 0xFB, 0x90, 0x64];
        frame.resize(417, 0);
        frame.repeat(count)
    }

    #[test]
    fn an_mp3_reads_as_its_tags_and_its_first_frame_with_the_length_from_its_size() {
        let mut bytes = id3::tests::tag(20);
        let tag = bytes.len() as u64;
        bytes.extend(frames(10));
        bytes.extend(id3::tests::v1());
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.name, "MP3 audio");
        assert_eq!(root.value, "MPEG-1 Layer III, 128 kbit/s, 44100 Hz, joint stereo, 0:00");
        assert_eq!(names(&root), ["ID3v2.4 tag", "Frame", "Frames", "ID3v1 tag"]);
        let tag_field = &root.children[0];
        assert_eq!(tag_field.value, "Band – Hum");
        assert_eq!(
            names(tag_field),
            ["Identifier", "Version", "Flags", "Size", "TIT2", "TPE1", "Padding"]
        );
        assert_eq!(child(tag_field, "TIT2").label, "Title");
        assert_eq!(child(&root, "Frame").range, tag..tag + 417);
        let v1 = child(&root, "ID3v1 tag");
        assert_eq!(v1.value, "Band – Hum");
        assert_eq!(child(v1, "Track").value, "7");
    }

    #[test]
    fn an_mp3_with_a_xing_header_counts_its_frames_for_its_length() {
        let mut frame = vec![0xFF, 0xFB, 0x90, 0x64];
        frame.resize(36, 0);
        frame.extend(b"Xing\0\0\0\x01");
        frame.extend(3000u32.to_be_bytes());
        frame.resize(417, 0);
        frame.extend(frames(2));
        let root = read_tiled(fields, &frame);
        assert!(root.value.ends_with(", 1:18"), "{}", root.value);
        let first = child(&root, "Frame");
        assert_eq!(names(first), ["Header", "Side information", "Xing", "Audio data"]);
        assert_eq!(child(child(first, "Xing"), "Frames").value, "3,000");
    }

    #[test]
    fn a_xing_header_after_a_crc_starts_where_it_would_without_one() {
        let mut frame = vec![0xFF, 0xFA, 0x90, 0x64, 0xAB, 0xCD];
        frame.resize(36, 0);
        frame.extend(b"Xing\0\0\0\x01");
        frame.extend(3000u32.to_be_bytes());
        frame.resize(417, 0);
        frame.extend(frames(2));
        let root = read_tiled(fields, &frame);
        assert!(root.value.ends_with(", 1:18"), "{}", root.value);
        let first = child(&root, "Frame");
        let names = names(first);
        assert_eq!(names, ["Header", "CRC", "Side information", "Xing", "Audio data"]);
        assert_eq!(child(first, "Side information").range, 6..36);
        assert_eq!(child(first, "Xing").range.start, 36);
    }

    #[test]
    fn a_lame_tag_after_an_info_header_is_read_and_its_delay_and_padding_shorten_the_length() {
        let mut frame = vec![0xFF, 0xFB, 0x90, 0x64];
        frame.resize(36, 0);
        frame.extend(b"Info\0\0\0\x0F");
        frame.extend(3082u32.to_be_bytes());
        frame.extend(1_000_000u32.to_be_bytes());
        frame.extend([0; 100]);
        frame.extend(50u32.to_be_bytes());
        let lame = frame.len();
        frame.extend(b"LAME3.100");
        frame.extend([0x24, 0xC4, 0, 0, 0, 0, 0, 0, 0, 0, 0x26, 0x80]);
        let gap = (576u32 << 12) | 1728;
        frame.extend(&gap.to_be_bytes()[1..]);
        frame.extend([0; 4]);
        frame.extend(1_000_000u32.to_be_bytes());
        frame.extend([0; 4]);
        frame.resize(417, 0);
        frame.extend(frames(2));
        let root = read_tiled(fields, &frame);
        let first = child(&root, "Frame");
        assert_eq!(names(first), ["Header", "Side information", "Info", "LAME tag", "Audio data"]);
        let tag = child(first, "LAME tag");
        assert_eq!(tag.range, lame as u64..lame as u64 + 36);
        assert_eq!(tag.value, "LAME3.100");
        assert_eq!(child(tag, "Encoder delay and padding").value, "delay 576, padding 1728");
        // 3,082 frames of 1,152 samples are 80.51 seconds at 44,100 Hz, and 80.46 seconds less the 2,304 samples.
        assert!(root.value.ends_with(", 1:20"), "{}", root.value);
    }

    #[test]
    fn a_vbri_header_of_version_1_reads_its_table_of_contents() {
        let mut frame = vec![0xFF, 0xFB, 0x90, 0x64];
        frame.resize(36, 0);
        frame.extend(b"VBRI\0\x01\0\0\0\x4B");
        frame.extend(1_000_000u32.to_be_bytes());
        frame.extend(3000u32.to_be_bytes());
        frame.extend([0, 10, 0, 1, 0, 2, 0, 30]);
        frame.extend([0x11; 20]);
        frame.resize(417, 0);
        frame.extend(frames(2));
        let root = read_tiled(fields, &frame);
        assert!(root.value.ends_with(", 1:18"), "{}", root.value);
        let vbri = child(child(&root, "Frame"), "VBRI");
        assert_eq!(vbri.range, 36..36 + 26 + 20);
        assert_eq!(child(vbri, "TOC").value, "10 entries");
        frame[41] = 2;
        let root = read(fields, &frame).unwrap();
        assert_eq!(names(child(&root, "Frame")), ["Header", "Audio data"]);
    }

    #[test]
    fn a_stream_of_free_format_ends_each_frame_at_the_next_header_and_gives_no_length() {
        let mut frame = vec![0xFF, 0xFB, 0x00, 0x64];
        frame.resize(300, 0);
        let root = read_tiled(fields, &frame.repeat(3));
        assert_eq!(root.name, "MP3 audio");
        assert_eq!(root.value, "MPEG-1 Layer III, free format, 44100 Hz, joint stereo");
        assert_eq!(child(&root, "Frame").range, 0..300);
        assert_eq!(child(&root, "Frames").range, 300..900);
    }

    #[test]
    fn an_he_aac_stream_from_afconvert_names_its_core_rate() {
        // `afconvert -f adts -d aach -b 32000` of 4,410 frames of stereo at 44,100 Hz, which `afinfo` reads as
        // `2 ch, 32000 Hz, aach` over `2 ch, 16000 Hz, aac`, in 5 packets of 794 bytes.
        let bytes = include_bytes!("samples/adts-he-aac.aac");
        let root = read_tiled(fields, bytes);
        assert_eq!(root.name, "AAC audio");
        assert_eq!(root.value, "AAC LC core, 16000 Hz, stereo");
        assert_eq!(root.range, 0..794);
        assert_eq!(child(&root, "Frame").range, 0..27);
    }

    #[test]
    fn an_adts_stream_reads_as_its_first_frame_and_a_lone_sync_word_is_not_audio() {
        let mut frame = vec![0xFF, 0xF1, 0x50, 0x80, 0x02, 0x1F, 0xFC];
        frame.resize(16, 0);
        let bytes = frame.repeat(3);
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.name, "AAC audio");
        assert_eq!(root.value, "AAC LC core, 44100 Hz, stereo");
        assert_eq!(names(&root), ["Frame", "Frames"]);
        assert!(read(fields, &[0xFF, 0xFB, 0x90, 0x64, 1, 2, 3, 4, 5, 6, 7, 8]).is_none());
        let mut bytes = id3::tests::tag(0);
        bytes.extend(frames(3));
        assert_cuts_tile(fields, &bytes);
    }

    #[test]
    fn a_second_id3_tag_and_an_ape_tag_before_the_id3v1_tag_are_named() {
        let mut bytes = id3::tests::tag(0);
        bytes.extend(id3::tests::tag(4));
        let audio = bytes.len() as u64;
        bytes.extend(frames(3));
        let ape = bytes.len() as u64;
        bytes.extend(b"APETAGEX");
        bytes.extend(
            [&2000u32.to_le_bytes()[..], &64u32.to_le_bytes(), &1u32.to_le_bytes()].concat(),
        );
        bytes.extend((1u32 << 31 | 1 << 29).to_le_bytes());
        bytes.extend([0; 8]);
        bytes.extend([1, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend(b"Title\0Hum");
        bytes.resize(bytes.len() + 15, 0);
        bytes.extend(b"APETAGEX");
        bytes.extend(
            [&2000u32.to_le_bytes()[..], &64u32.to_le_bytes(), &1u32.to_le_bytes()].concat(),
        );
        bytes.extend((1u32 << 31).to_le_bytes());
        bytes.extend([0; 8]);
        bytes.extend(id3::tests::v1());
        let root = read_tiled(fields, &bytes);
        let names = names(&root);
        assert_eq!(
            names,
            ["ID3v2.4 tag", "ID3v2.4 tag", "Frame", "Frames", "APEv2 tag", "ID3v1 tag"]
        );
        assert_eq!(child(&root, "Frame").range.start, audio);
        let tag = child(&root, "APEv2 tag");
        assert_eq!(tag.range, ape..ape + 96);
        assert_eq!(super::super::tests::names(tag), ["Header", "Items", "Footer"]);
        assert_eq!(child(tag, "Items").range, ape + 32..ape + 64);
    }

    #[test]
    fn appended_id3_and_lyrics3_tags_at_the_end_are_named_and_not_frames() {
        let mut bytes = frames(3);
        let appended = bytes.len() as u64;
        let mut tag = id3::tests::tag(0);
        tag[5] |= 0x10;
        let footer = [b"3DI".as_slice(), &tag[3..10]].concat();
        tag.extend(footer);
        let tag_len = tag.len() as u64;
        bytes.extend(tag);
        let lyrics2 = bytes.len() as u64;
        let body = b"LYRICSBEGININD00002\x31\x30LYR00005hello";
        bytes.extend(body);
        bytes.extend(format!("{:06}LYRICS200", body.len()).as_bytes());
        let v1 = bytes.len() as u64;
        bytes.extend(id3::tests::v1());
        let root = read_tiled(fields, &bytes);
        assert_eq!(names(&root), ["Frame", "Frames", "ID3v2.4 tag", "Lyrics3 tag", "ID3v1 tag"]);
        assert_eq!(child(&root, "ID3v2.4 tag").range, appended..appended + tag_len);
        let lyrics = child(&root, "Lyrics3 tag");
        assert_eq!(lyrics.range, lyrics2..v1);
        assert_eq!(
            super::super::tests::names(lyrics),
            ["LYRICSBEGIN", "IND", "LYR", "Size", "LYRICS200"]
        );
        assert_eq!(child(child(lyrics, "LYR"), "Data").value, "“hello”");
        assert_cuts_tile(fields, &bytes);
    }

    #[test]
    fn a_lyrics3_tag_of_version_1_ends_at_lyricsend_and_starts_at_its_last_lyricsbegin() {
        let mut bytes = frames(3);
        let start = bytes.len() as u64;
        bytes.extend(b"LYRICSBEGINla la\r\nLYRICSEND");
        let end = bytes.len() as u64;
        bytes.extend(id3::tests::v1());
        let root = read_tiled(fields, &bytes);
        let lyrics = child(&root, "Lyrics3 tag");
        assert_eq!(lyrics.range, start..end);
        assert_eq!(lyrics.value, "version 1");
        assert_eq!(child(lyrics, "Lyrics").range, start + 11..end - 9);
    }

    #[test]
    fn a_varying_bit_rate_is_averaged_in_the_summary() {
        let mut bytes = frames(100);
        bytes[36..40].copy_from_slice(b"Xing");
        bytes[43] = 1;
        // Half as many frames as the bytes have, so twice 128 kbit/s less the rounding of a frame.
        bytes[44..48].copy_from_slice(&50u32.to_be_bytes());
        let root = read_tiled(fields, &bytes);
        assert!(root.value.contains("255 kbit/s"), "{}", root.value);
        assert!(child(&root, "Frame").value.contains("128 kbit/s"));
    }
}

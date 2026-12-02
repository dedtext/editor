//! The fields of the chunks of Apple's Core Audio Format.

use std::ops::Range;

use super::{
    Encoding, MAX_FIELDS, MAX_READ, Order, Record, Source, blob, hertz, in_bytes, size, text,
};
use crate::Field;
use crate::magic::{
    CAF_FLOAT, CAF_LITTLE_ENDIAN, caf_codec, caf_format, caf_seconds, channels, clock,
};

/// The stream that the `desc` chunk describes, and the frames that a `pakt` chunk counts.
#[derive(Default)]
struct Stream {
    rate: Option<f64>,
    bytes_per_packet: u64,
    frames_per_packet: u64,
    /// The valid frames that a packet table counts.
    frames: Option<u64>,
    format: Option<String>,
}

/// Reads the fields of a CAF file's header and chunks.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    let head = source.head(0, 8);
    if !head.starts_with(b"caff") {
        return None;
    }
    let mut record = Record::new(&head, 0, Order::Big);
    record.raw(("mFileType", "File type"), 4, "“caff”");
    record.count(("mFileVersion", "Version"), 2);
    record.address(("mFileFlags", "Flags"), 2);
    let mut children = record.fields;
    let mut stream = Stream::default();
    let mut at = 8;
    let mut seconds = None;
    while at < source.len && children.len() < MAX_FIELDS && source.room() {
        let Some((field, length)) = chunk(source, at, &mut stream) else { break };
        at = field.range.end;
        seconds = seconds.or(length);
        children.push(field);
    }
    let children = source.finish(children, 0..source.len, "Trailing bytes");
    let parts = [stream.format, seconds.map(clock)];
    let value = parts.into_iter().flatten().collect::<Vec<_>>().join(", ");
    Some(Field::new("CAF audio", value, 0..source.len).with(children))
}

/// Reads the chunk at `at`, and the length of the sound where it is the `data` chunk.
///
/// A size of -1 is allowed only for a `data` chunk, which then runs to the end of the file.
fn chunk(source: &mut Source, at: u64, stream: &mut Stream) -> Option<(Field, Option<f64>)> {
    let head = source.read(at..at + 12)?;
    if !head[..4].iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        return None;
    }
    let id = text(&head[..4], Encoding::Ascii);
    let mut record = Record::new(&head, at, Order::Big);
    record.raw(("mChunkType", "Chunk type"), 4, format!("“{id}”"));
    let stated = record.number(("mChunkSize", "Size"), 8, |n| match n {
        u64::MAX => "to the end of the file".into(),
        n => in_bytes(n),
    })?;
    let data = at + 12..match stated {
        u64::MAX => source.len,
        n => (at + 12).saturating_add(n).min(source.len),
    };
    let mut children = record.fields;
    let (value, members, length) = contents(source, &id, &data, stream);
    match members.is_empty() {
        true if !data.is_empty() => children.push(blob("Data", data.clone())),
        _ => children.extend(members),
    }
    let children = source.finish(children, at..data.end, "Data");
    let field = Field::new(id.trim_end(), value, at..data.end).labeled(label(&id));
    Some((field.with(children), length))
}

/// Names a chunk in words, such as `Audio description` for `desc`.
fn label(id: &str) -> &'static str {
    match id {
        "desc" => "Audio description",
        "data" => "Audio data",
        "pakt" => "Packet table",
        "chan" => "Channel layout",
        "kuki" => "Magic cookie",
        "info" => "Information",
        "free" => "Free",
        "mark" => "Markers",
        "regn" => "Regions",
        "strg" => "Strings",
        "uuid" => "Extension",
        "peak" => "Peak",
        "ovvw" => "Overview",
        "edct" => "Edit comments",
        "inst" => "Instrument",
        "midi" => "MIDI",
        "umid" => "Unique material ID",
        "ldsc" => "Format list",
        _ => "",
    }
}

/// Reads the value and the fields of the data of a chunk, and the length of the sound for the `data` chunk.
fn contents(
    source: &mut Source,
    id: &str,
    data: &Range<u64>,
    stream: &mut Stream,
) -> (String, Vec<Field>, Option<f64>) {
    let at = data.start;
    let small = data.end - data.start <= MAX_READ;
    let bytes = match id {
        "desc" | "pakt" | "chan" | "info" if small => source.read(data.clone()),
        "pakt" => source.read(at..at + 24),
        "data" => source.read(at..(at + 4).min(data.end)),
        _ => None,
    };
    let Some(bytes) = bytes else {
        return (in_bytes(data.end - data.start), Vec::new(), None);
    };
    match id {
        "desc" => {
            let (value, fields) = description(&bytes, at, stream);
            (value, fields, None)
        }
        "pakt" => {
            let mut record = Record::new(&bytes, at, Order::Big);
            record.count(("mNumberPackets", "Packets"), 8);
            stream.frames = record.count(("mNumberValidFrames", "Valid frames"), 8);
            record.count(("mPrimingFrames", "Priming frames"), 4);
            record.count(("mRemainderFrames", "Remainder frames"), 4);
            let table = record.offset()..data.end;
            let mut fields = record.fields;
            fields.push(blob("Packet sizes", table));
            (String::new(), fields, None)
        }
        "chan" => {
            let mut record = Record::new(&bytes, at, Order::Big);
            record.address(("mChannelLayoutTag", "Layout"), 4);
            record.address(("mChannelBitmap", "Channel bitmap"), 4);
            let count = record.count(("mNumberChannelDescriptions", "Descriptions"), 4);
            for _ in 0..count.unwrap_or_default().min(MAX_FIELDS as u64) {
                if record.ahead(0, 20).is_none() || !source.room() {
                    break;
                }
                let mark = record.fields.len();
                record.address(("mChannelLabel", "Label"), 4);
                record.address(("mChannelFlags", "Flags"), 4);
                for axis in ["mCoordinates[0]", "mCoordinates[1]", "mCoordinates[2]"] {
                    record.number(axis, 4, |bits| f32::from_bits(bits as u32).to_string());
                }
                record.group(mark, ("mChannelDescriptions", "Channel description"), "");
            }
            (
                count.map(|n| format!("{} descriptions", size(n))).unwrap_or_default(),
                record.fields,
                None,
            )
        }
        "info" => information(&bytes, at),
        "data" => {
            let mut record = Record::new(&bytes, at, Order::Big);
            record.count(("mEditCount", "Edit count"), 4);
            let audio = record.offset()..data.end;
            let mut fields = record.fields;
            fields.push(blob("Audio", audio.clone()));
            let audio_len = audio.end - audio.start;
            let length = match (stream.frames, stream.rate) {
                (Some(frames), Some(rate)) => Some(frames as f64 / rate),
                _ => caf_seconds(
                    stream.rate,
                    stream.bytes_per_packet,
                    stream.frames_per_packet,
                    audio_len,
                ),
            };
            (length.map(clock).unwrap_or_default(), fields, length)
        }
        _ => (String::new(), Vec::new(), None),
    }
}

/// Splits the data of the `desc` chunk into fields.
fn description(bytes: &[u8], at: u64, stream: &mut Stream) -> (String, Vec<Field>) {
    let mut record = Record::new(bytes, at, Order::Big);
    let rate = bytes.get(..8).and_then(|b| b.try_into().ok()).map(f64::from_be_bytes);
    let rate = rate.filter(|rate| rate.is_finite() && *rate > 0.0);
    record.raw(("mSampleRate", "Sample rate"), 8, rate.map(hz).unwrap_or_default());
    let code: Option<[u8; 4]> = bytes.get(8..12).and_then(|code| code.try_into().ok());
    let flags = Order::Big.u32(bytes, 12).map(u64::from).unwrap_or_default();
    let codec = code.map(|code| caf_format(code, flags));
    record.raw(("mFormatID", "Format"), 4, code.map(caf_codec).unwrap_or_default());
    // Only the flags of `lpcm` have a meaning that the CAF spec gives.
    let names: &[(u64, &str)] = match code.as_ref() {
        Some(b"lpcm") => &[(CAF_FLOAT, "float"), (CAF_LITTLE_ENDIAN, "little-endian")],
        _ => &[],
    };
    record.flags(("mFormatFlags", "Format flags"), 4, names);
    let bytes_per_packet = record.number(("mBytesPerPacket", "Bytes per packet"), 4, in_bytes);
    let frames_per_packet = record.count(("mFramesPerPacket", "Frames per packet"), 4);
    let count = record.count(("mChannelsPerFrame", "Channels"), 4);
    let bits = record.count(("mBitsPerChannel", "Bits per channel"), 4);
    stream.rate = rate;
    stream.bytes_per_packet = bytes_per_packet.unwrap_or_default();
    stream.frames_per_packet = frames_per_packet.unwrap_or_default();
    let parts = [
        codec,
        bits.filter(|&bits| bits > 0).map(|bits| format!("{bits}-bit")),
        count.map(|n| channels(u32::try_from(n).unwrap_or(u32::MAX))),
        rate.map(hz),
    ];
    let summary = parts.into_iter().flatten().collect::<Vec<_>>().join(", ");
    stream.format = Some(summary.clone()).filter(|summary| !summary.is_empty());
    (summary, record.fields)
}

/// Writes a sample rate, such as `44,100 Hz`.
fn hz(rate: f64) -> String {
    hertz(rate.round() as u64)
}

/// Splits the data of the `info` chunk into a count and pairs of UTF-8 keys and values.
fn information(bytes: &[u8], at: u64) -> (String, Vec<Field>, Option<f64>) {
    let mut record = Record::new(bytes, at, Order::Big);
    let count = record.count(("mNumEntries", "Entries"), 4).unwrap_or_default();
    let mut fields = record.fields;
    let mut offset = 4;
    let mut title = String::new();
    for _ in 0..count.min(MAX_FIELDS as u64) {
        let Some(key_len) = bytes.get(offset..).and_then(|rest| rest.iter().position(|&b| b == 0))
        else {
            break;
        };
        let value_at = offset + key_len + 1;
        let Some(value_len) =
            bytes.get(value_at..).and_then(|rest| rest.iter().position(|&b| b == 0))
        else {
            break;
        };
        let key = text(&bytes[offset..offset + key_len], Encoding::Utf8);
        let value = text(&bytes[value_at..value_at + value_len], Encoding::Utf8);
        if key == "title" {
            title = value.clone();
        }
        let end = value_at + value_len + 1;
        let range = at + offset as u64..at + end as u64;
        fields.push(Field::new(key, format!("“{value}”"), range));
        offset = end;
    }
    (title, fields, None)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_cuts_tile, child, names, read, read_tiled};
    use super::*;

    /// Writes a chunk of `id` with `data`.
    fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.extend((data.len() as u64).to_be_bytes());
        bytes.extend(data);
        bytes
    }

    /// Writes a `desc` chunk of 16-bit PCM at `rate` with `count` channels.
    fn pcm(rate: f64, count: u32) -> Vec<u8> {
        let mut desc = rate.to_be_bytes().to_vec();
        desc.extend(b"lpcm");
        for n in [2, 2 * count, 1, count, 16] {
            desc.extend(n.to_be_bytes());
        }
        chunk(b"desc", &desc)
    }

    #[test]
    fn a_file_that_does_not_start_with_caff_is_not_read() {
        assert!(read(fields, b"RIFF\0\0\0\0WAVE").is_none());
    }

    #[test]
    fn a_caf_reads_as_its_chunks_with_the_format_and_length_named() {
        let mut bytes = b"caff\0\x01\0\0".to_vec();
        bytes.extend(pcm(8000.0, 1));
        let mut info = 1u32.to_be_bytes().to_vec();
        info.extend(b"title\0Glass\0");
        bytes.extend(chunk(b"info", &info));
        let mut data = 0u32.to_be_bytes().to_vec();
        data.extend(vec![0; 16_000]);
        bytes.extend(chunk(b"data", &data));
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "PCM, 16-bit, mono, 8,000 Hz, 0:01");
        let top = ["mFileType", "mFileVersion", "mFileFlags", "desc", "info", "data"];
        assert_eq!(names(&root), top);
        assert_eq!(child(child(&root, "desc"), "mSampleRate").value, "8,000 Hz");
        assert_eq!(child(child(&root, "info"), "title").value, "“Glass”");
        assert_eq!(child(&root, "data").value, "0:01");
    }

    #[test]
    fn a_packet_table_gives_the_length_of_packets_of_variable_size() {
        let mut desc = 44_100f64.to_be_bytes().to_vec();
        desc.extend(b"aac ");
        for n in [0u32, 0, 1024, 2, 0] {
            desc.extend(n.to_be_bytes());
        }
        let mut pakt = 2u64.to_be_bytes().to_vec();
        pakt.extend(88_200u64.to_be_bytes());
        pakt.extend([0, 0, 8, 0, 0, 0, 0, 0, 0x10, 0x20]);
        let mut bytes = b"caff\0\x01\0\0".to_vec();
        bytes.extend(chunk(b"desc", &desc));
        bytes.extend(chunk(b"pakt", &pakt));
        bytes.extend(b"data");
        bytes.extend(u64::MAX.to_be_bytes());
        bytes.extend([0; 4 + 32]);
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "AAC, stereo, 44,100 Hz, 0:02");
        assert_eq!(child(child(&root, "data"), "mChunkSize").value, "to the end of the file");
        assert_eq!(child(&root, "data").range.end, bytes.len() as u64);
    }

    #[test]
    fn a_caf_cut_at_every_byte_keeps_its_fields_in_order() {
        let mut bytes = b"caff\0\x01\0\0".to_vec();
        bytes.extend(pcm(48_000.0, 2));
        bytes.extend(chunk(b"data", &[0; 12]));
        assert_cuts_tile(fields, &bytes);
    }

    /// The CAF file that `afconvert -f caff -d LEF32` writes from 800 frames of mono at 8,000 Hz.
    const FLOAT: &[u8] = include_bytes!("samples/caf-float-little-endian.caf");

    #[test]
    fn a_caf_of_lpcm_names_its_float_and_little_endian_flags_as_afinfo_does() {
        let root = read_tiled(fields, FLOAT);
        // `afinfo` gives "1 ch, 8000 Hz, Float32", "estimated duration: 0.100000 sec" and "audio data file offset: 4096".
        let desc = child(&root, "desc");
        assert_eq!(child(desc, "mFormatFlags").value, "0x00000003 · float, little-endian");
        assert_eq!(desc.value, "IEEE float, 32-bit, mono, 8,000 Hz");
        let data = child(&root, "data");
        assert_eq!(child(data, "Audio").range, 4096..FLOAT.len() as u64);
        assert_eq!(data.value, "0:00");
        assert_eq!(
            names(&root),
            ["mFileType", "mFileVersion", "mFileFlags", "desc", "info", "free", "data"]
        );
    }

    #[test]
    fn a_channel_layout_splits_its_descriptions_of_20_bytes() {
        let mut layout = vec![0; 8];
        layout.extend(2u32.to_be_bytes());
        for label in [1u32, 2] {
            layout.extend(label.to_be_bytes());
            layout.extend([0; 4]);
            layout.extend(1f32.to_be_bytes());
            layout.extend([0; 8]);
        }
        layout.extend([0xEE; 3]);
        let mut bytes = b"caff\0\x01\0\0".to_vec();
        bytes.extend(chunk(b"chan", &layout));
        bytes.extend(chunk(b"ldsc", &[0; 4]));
        let root = read_tiled(fields, &bytes);
        let chan = child(&root, "chan");
        let fields = [
            "mChunkType",
            "mChunkSize",
            "mChannelLayoutTag",
            "mChannelBitmap",
            "mNumberChannelDescriptions",
            "mChannelDescriptions",
            "mChannelDescriptions",
            "Data",
        ];
        assert_eq!(names(chan), fields);
        let first = &chan.children[5];
        assert_eq!(first.range, 32..52);
        assert_eq!(child(first, "mCoordinates[0]").value, "1");
        assert_eq!(child(&root, "ldsc").label, "Format list");
    }
}

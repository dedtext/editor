//! The fields of the RIFF chunks of WAVE files and the IFF chunks of AIFF files.

use std::ops::Range;

use super::{
    Encoding, MAX_FIELDS, MAX_READ, Order, Record, Source, blob, coded, hertz, in_bytes,
    record_end, size, text,
};
use crate::Field;
use crate::magic::{
    WAVE_EXTENSIBLE, aiff_codec, aiff_frames, channels as channel_words, clock, extended,
    wave_codec, wave_constant, wave_extension,
};

/// The size of a chunk of an RF64 file whose `ds64` chunk gives the size in its place.
const WIDE: u64 = 0xFFFF_FFFF;

/// The ID of a chunk and the range of its data.
///
/// The end follows any pad byte.
struct Chunk {
    id: String,
    data: Range<u64>,
    end: u64,
}

/// The format and the length of the sound of a file.
#[derive(Default)]
struct Sound {
    /// The format, such as `PCM, 16-bit, stereo, 44,100 Hz`.
    format: Option<String>,
    /// The format tag of a WAVE file, or the tag that the SubFormat of an extensible one names.
    tag: Option<u64>,
    /// The samples in a second of a WAVE file.
    rate: Option<u64>,
    /// The bytes in a second of a WAVE file.
    byte_rate: Option<u64>,
    /// The samples that the `fact` chunk of a WAVE file counts.
    samples: Option<u64>,
    /// Whether the file is RF64.
    wide: bool,
    /// The size of the form that a `ds64` chunk gives in place of the size of the RIFF chunk.
    riff_size: Option<u64>,
    /// The size of the data that a `ds64` chunk gives in place of the size of the `data` chunk.
    data_size: Option<u64>,
    /// The count of samples that a `ds64` chunk gives in place of the count of the `fact` chunk.
    sample_count: Option<u64>,
    /// The sizes of other chunks that the table of a `ds64` chunk gives.
    sizes: Vec<(String, u64)>,
    seconds: Option<f64>,
    /// The count of `LIST` chunks that the walk is in.
    depth: usize,
}

impl Sound {
    /// Writes the format and the length of the sound, such as `PCM, 16-bit, stereo, 44,100 Hz, 3:12`.
    fn summary(&self) -> String {
        let parts = [self.format.clone(), self.seconds.map(clock)];
        parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

/// The deepest that `LIST` chunks nest before the walk stops going down.
const MAX_DEPTH: usize = 16;

/// Reads a function that names the data of a chunk and gives its fields.
type Contents = fn(&mut Source, &Chunk, &mut Sound) -> (String, Vec<Field>);

/// Reads the fields of a WAVE file's RIFF header and chunks.
pub(super) fn wave(source: &mut Source) -> Option<Field> {
    let head = source.head(0, 12);
    let form = head.get(..4)?;
    if !matches!(form, b"RIFF" | b"RF64") || head.get(8..12) != Some(b"WAVE") {
        return None;
    }
    let mut sound = Sound { wide: form == b"RF64", ..Sound::default() };
    let mut record = Record::new(&head, 0, Order::Little);
    record.raw(("ckID", "Chunk ID"), 4, format!("“{}”", text(form, Encoding::Ascii)));
    let size = record.number(("ckSize", "Size"), 4, |n| stated(n, sound.wide))?;
    record.raw(("WAVEID", "Form type"), 4, "“WAVE”");
    let children = walk(source, record.fields, size, Order::Little, wave_chunk, &mut sound);
    Some(Field::new("WAVE audio", sound.summary(), 0..source.len).with(children))
}

/// Reads the fields of an AIFF or AIFF-C file's FORM header and chunks.
pub(super) fn aiff(source: &mut Source) -> Option<Field> {
    let head = source.head(0, 12);
    let form = match head.get(8..12) {
        Some(b"AIFF") if head.starts_with(b"FORM") => "AIFF",
        Some(b"AIFC") if head.starts_with(b"FORM") => "AIFC",
        _ => return None,
    };
    let mut record = Record::new(&head, 0, Order::Big);
    record.raw(("ckID", "Chunk ID"), 4, "“FORM”");
    let size = record.number(("ckSize", "Size"), 4, in_bytes)?;
    record.raw(("formType", "Form type"), 4, format!("“{form}”"));
    let mut sound = Sound::default();
    let children = walk(source, record.fields, size, Order::Big, aiff_chunk, &mut sound);
    let name = if form == "AIFC" { "AIFF-C audio" } else { "AIFF audio" };
    Some(Field::new(name, sound.summary(), 0..source.len).with(children))
}

/// Writes the size of a RIFF chunk, or where the `ds64` chunk of an RF64 file gives the size of [`WIDE`].
fn stated(size: u64, wide: bool) -> String {
    match size {
        WIDE if wide => "in the ds64 chunk".into(),
        size => in_bytes(size),
    }
}

/// Reads the chunks of a form whose header gives the `size` of the form after the first 8 bytes.
///
/// The walk stops at an ID that is not text, and the bytes from there to the end of the form are one field. The bytes
/// past the form are trailing bytes.
fn walk(
    source: &mut Source,
    mut fields: Vec<Field>,
    size: u64,
    order: Order,
    contents: Contents,
    sound: &mut Sound,
) -> Vec<Field> {
    let mut end = size.saturating_add(8).min(source.len);
    let mut at = 12;
    while at < end && fields.len() < MAX_FIELDS && source.room() {
        let Some(field) = chunk(source, at, end, order, contents, sound) else { break };
        if let Some(riff_size) = sound.riff_size.take().filter(|_| size == WIDE) {
            end = riff_size.saturating_add(8).min(source.len);
        }
        at = field.range.end;
        fields.push(field);
    }
    // A form too short for its own header ends with the header.
    let end = end.max(record_end(&fields, 0));
    let mut fields = source.finish(fields, 0..end, "Data");
    if end < source.len {
        fields.push(blob("Trailing bytes", end..source.len));
    }
    fields
}

/// Reads the chunk at `at` that may not run past `limit`, or none where no chunk starts there.
fn chunk(
    source: &mut Source,
    at: u64,
    limit: u64,
    order: Order,
    contents: Contents,
    sound: &mut Sound,
) -> Option<Field> {
    let head = source.read(at..at + 8).filter(|_| at + 8 <= limit)?;
    if !head[..4].iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        return None;
    }
    let id = text(&head[..4], Encoding::Ascii);
    let mut record = Record::new(&head, at, order);
    record.raw(("ckID", "Chunk ID"), 4, format!("“{id}”"));
    let size = record.number(("ckSize", "Size"), 4, |n| stated(n, sound.wide))?;
    let mut children = record.fields;
    // An RF64 chunk whose size does not fit 32 bits gives it in the `ds64` chunk.
    let wide = match id.as_str() {
        _ if size != WIDE || !sound.wide => None,
        "data" => sound.data_size,
        id => sound.sizes.iter().find(|(name, _)| name == id).map(|(_, size)| *size),
    };
    let size = wide.unwrap_or(size);
    let data = at + 8..(at + 8).saturating_add(size).min(limit);
    let end = (data.end + (size & 1)).min(limit);
    let chunk = Chunk { id, data, end };
    let (value, members) = contents(source, &chunk, sound);
    match members.is_empty() {
        true if !chunk.data.is_empty() => children.push(blob("Data", chunk.data.clone())),
        _ => children.extend(source.finish(members, chunk.data.clone(), "Data")),
    }
    if chunk.data.end < chunk.end {
        children.push(blob("Pad", chunk.data.end..chunk.end));
    }
    let children = source.finish(children, at..chunk.end, "Data");
    let id = chunk.id.trim_end();
    let label = chunk_label(id);
    Some(Field::new(id, value, at..chunk.end).labeled(label).with(children))
}

/// Names a chunk of a RIFF or IFF file in words, such as `Format` for `fmt `.
fn chunk_label(id: &str) -> &'static str {
    match id {
        "fmt" => "Format",
        "data" => "Samples",
        "fact" => "Sample count",
        "LIST" => "List",
        "ds64" => "64-bit sizes",
        "bext" => "Broadcast extension",
        "cue" => "Cue points",
        "smpl" => "Sampler",
        "id3" | "ID3" => "ID3 tag",
        "JUNK" | "PAD" | "FLLR" => "Padding",
        "COMM" => "Common",
        "SSND" => "Sound data",
        "FVER" => "Format version",
        "MARK" => "Markers",
        "INST" => "Instrument",
        "COMT" => "Comments",
        "NAME" | "INAM" => "Title",
        "AUTH" | "IART" => "Artist",
        "(c)" | "ICOP" => "Copyright",
        "ANNO" | "ICMT" => "Comment",
        "IPRD" => "Album",
        "ICRD" => "Date",
        "IGNR" => "Genre",
        "ISFT" => "Software",
        "ITRK" | "IPRT" => "Track",
        "IENG" => "Engineer",
        _ => "",
    }
}

/// Reads the bytes of `range` when they are few enough to read at once.
fn small(source: &mut Source, range: &Range<u64>) -> Option<Vec<u8>> {
    (range.end - range.start <= MAX_READ).then(|| source.read(range.clone())).flatten()
}

/// Reads the value and the fields of the data of a chunk of a WAVE file.
fn wave_chunk(source: &mut Source, chunk: &Chunk, sound: &mut Sound) -> (String, Vec<Field>) {
    let at = chunk.data.start;
    let bytes = match chunk.id.as_str() {
        "fmt " | "fact" | "ds64" | "LIST" => small(source, &chunk.data),
        id if info(id) => small(source, &chunk.data),
        _ => None,
    };
    match (chunk.id.as_str(), bytes.as_deref()) {
        ("fmt ", Some(bytes)) => format(bytes, at, sound),
        ("fact", Some(bytes)) => {
            let mut record = Record::new(bytes, at, Order::Little);
            let wide = sound.wide;
            let count = record.number(("dwSampleLength", "Samples"), 4, |n| match n {
                WIDE if wide => "in the ds64 chunk".into(),
                n => size(n),
            });
            sound.samples = match count {
                Some(WIDE) if sound.wide => sound.sample_count,
                count => count,
            };
            let rest = record.offset()..chunk.data.end;
            let mut fields = record.fields;
            if !rest.is_empty() {
                fields.push(blob("Format-specific data", rest));
            }
            (sound.samples.map(size).unwrap_or_default(), fields)
        }
        ("ds64", Some(bytes)) => (String::new(), sizes(bytes, at, sound)),
        ("LIST", Some(bytes)) if bytes.len() >= 4 && sound.depth < MAX_DEPTH => {
            let kind = text(&bytes[..4], Encoding::Ascii);
            let kind_field = Field::new("listType", format!("“{kind}”"), at..at + 4);
            let mut fields = vec![kind_field.labeled("List type")];
            let mut inner = at + 4;
            sound.depth += 1;
            while inner < chunk.data.end && fields.len() < MAX_FIELDS && source.room() {
                let Some(field) =
                    self::chunk(source, inner, chunk.data.end, Order::Little, wave_chunk, sound)
                else {
                    break;
                };
                inner = field.range.end;
                fields.push(field);
            }
            sound.depth -= 1;
            (kind, fields)
        }
        (id, Some(bytes)) if info(id) => words(bytes, at),
        ("data", _) => {
            let size = chunk.data.end - chunk.data.start;
            // Only a codec of a constant rate lasts its size over its bytes in a second.
            let byte_rate = sound.byte_rate.filter(|_| sound.tag.is_some_and(wave_constant));
            sound.seconds = match (byte_rate, sound.samples, sound.rate) {
                (Some(byte_rate), _, _) => Some(size as f64 / byte_rate as f64),
                (None, Some(samples), Some(rate)) => Some(samples as f64 / rate as f64),
                _ => None,
            };
            (sound.seconds.map(clock).unwrap_or_else(|| in_bytes(size)), Vec::new())
        }
        _ => (in_bytes(chunk.data.end - chunk.data.start), Vec::new()),
    }
}

/// Whether `id` names a chunk of text in a list of `INFO`, such as `INAM`.
fn info(id: &str) -> bool {
    id.starts_with('I') && id.bytes().all(|b| b.is_ascii_uppercase())
}

/// Splits the data of a `ds64` chunk into fields, and keeps the sizes that it gives in `sound`.
fn sizes(bytes: &[u8], at: u64, sound: &mut Sound) -> Vec<Field> {
    let mut record = Record::new(bytes, at, Order::Little);
    sound.riff_size = record.number(("riffSize", "RIFF size"), 8, in_bytes);
    sound.data_size = record.number(("dataSize", "Data size"), 8, in_bytes);
    sound.sample_count = record.count(("sampleCount", "Samples"), 8);
    let count = record.count(("tableLength", "Table length"), 4).unwrap_or_default();
    for _ in 0..count.min(MAX_FIELDS as u64) {
        let Some(id) = record.ahead(0, 12).map(|entry| text(&entry[..4], Encoding::Ascii)) else {
            break;
        };
        let mark = record.fields.len();
        record.raw(("chunkId", "Chunk ID"), 4, format!("“{id}”"));
        let size = record.number(("chunkSize", "Size"), 8, in_bytes);
        sound.sizes.extend(size.map(|size| (id.clone(), size)));
        record.group(mark, ("table", "Chunk size"), id.trim_end());
    }
    record.fields
}

/// Splits the data of a WAVE file's `fmt ` chunk into fields.
fn format(bytes: &[u8], at: u64, sound: &mut Sound) -> (String, Vec<Field>) {
    let mut record = Record::new(bytes, at, Order::Little);
    let tag = record.code(("wFormatTag", "Format"), 2, wave_codec);
    let channels = record.count(("nChannels", "Channels"), 2);
    let rate = record.number(("nSamplesPerSec", "Sample rate"), 4, hertz);
    sound.byte_rate = record
        .number(("nAvgBytesPerSec", "Byte rate"), 4, |n| format!("{} bytes per second", size(n)))
        .filter(|&rate| rate > 0);
    record.number(("nBlockAlign", "Block align"), 2, in_bytes);
    let bits = record.count(("wBitsPerSample", "Bits per sample"), 2);
    let extension = bytes.get(16..).unwrap_or_default();
    let length = record.count(("cbSize", "Extension size"), 2);
    // An extensible format names its codec in the GUID of its SubFormat.
    let stated = tag;
    let tag = match stated {
        Some(WAVE_EXTENSIBLE) => wave_extension(extension),
        tag => tag,
    };
    if let Some(length) = length {
        let mut rest = usize::try_from(length).unwrap_or(usize::MAX);
        if stated == Some(WAVE_EXTENSIBLE) && length >= 22 {
            record.count(("wValidBitsPerSample", "Valid bits"), 2);
            record.address(("dwChannelMask", "Channel mask"), 4);
            let value = match (tag, extension.get(8..24)) {
                (Some(tag), _) => coded(tag, wave_codec(tag)),
                (None, Some(bytes)) => guid(bytes),
                (None, None) => String::new(),
            };
            record.raw(("SubFormat", "Sub-format"), 16, value);
            rest -= 22;
        }
        let left = bytes.len().saturating_sub(usize::try_from(record.offset() - at).unwrap_or(0));
        let width = rest.min(left);
        if width > 0 {
            record.raw("Format-specific data", width, in_bytes(width as u64));
        }
    }
    sound.tag = tag;
    sound.rate = rate.filter(|&rate| rate > 0);
    let codec = tag.and_then(wave_codec);
    let parts = [
        codec.map(str::to_string),
        bits.filter(|&bits| bits > 0).map(|bits| format!("{bits}-bit")),
        channels.map(channel_words),
        rate.map(hertz),
    ];
    let summary = parts.into_iter().flatten().collect::<Vec<_>>().join(", ");
    sound.format = Some(summary.clone()).filter(|summary| !summary.is_empty());
    (summary, record.fields)
}

/// Writes the 16 bytes of a GUID in its usual form, such as `{00000001-0000-0010-8000-00AA00389B71}`.
fn guid(bytes: &[u8]) -> String {
    let Ok(bytes) = <[u8; 16]>::try_from(bytes) else { return String::new() };
    let data1 = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let data2 = u16::from_le_bytes([bytes[4], bytes[5]]);
    let data3 = u16::from_le_bytes([bytes[6], bytes[7]]);
    let tail: String = bytes[10..].iter().map(|b| format!("{b:02X}")).collect();
    format!("{{{data1:08X}-{data2:04X}-{data3:04X}-{:02X}{:02X}-{tail}}}", bytes[8], bytes[9])
}

/// Reads the data of a chunk as ASCII text that may end at a NUL.
fn words(bytes: &[u8], at: u64) -> (String, Vec<Field>) {
    let text = text(bytes.split(|&b| b == 0).next().unwrap_or_default(), Encoding::Ascii);
    let field = Field::new("Text", format!("“{text}”"), at..at + bytes.len() as u64);
    (text, if bytes.is_empty() { Vec::new() } else { vec![field] })
}

/// Reads the value and the fields of the data of a chunk of an AIFF file.
fn aiff_chunk(source: &mut Source, chunk: &Chunk, sound: &mut Sound) -> (String, Vec<Field>) {
    let at = chunk.data.start;
    let bytes = match chunk.id.as_str() {
        "COMM" | "FVER" | "NAME" | "AUTH" | "(c) " | "ANNO" => small(source, &chunk.data),
        "SSND" => source.read(at..(at + 8).min(chunk.data.end)),
        _ => None,
    };
    match (chunk.id.as_str(), bytes.as_deref()) {
        ("COMM", Some(bytes)) => common(bytes, at, sound),
        ("FVER", Some(bytes)) => {
            let mut record = Record::new(bytes, at, Order::Big);
            record.address(("timestamp", "Version"), 4);
            (String::new(), record.fields)
        }
        ("SSND", Some(bytes)) => {
            let mut record = Record::new(bytes, at, Order::Big);
            record.number(("offset", "Offset"), 4, in_bytes);
            record.number(("blockSize", "Block size"), 4, in_bytes);
            let mut fields = record.fields;
            let samples = record_end(&fields, at)..chunk.data.end;
            fields.push(blob("soundData", samples).labeled("Samples"));
            (sound.seconds.map(clock).unwrap_or_default(), fields)
        }
        (_, Some(bytes)) => words(bytes, at),
        _ => (in_bytes(chunk.data.end - chunk.data.start), Vec::new()),
    }
}

/// Splits the data of an AIFF file's `COMM` chunk into fields.
fn common(bytes: &[u8], at: u64, sound: &mut Sound) -> (String, Vec<Field>) {
    let mut record = Record::new(bytes, at, Order::Big);
    let channels = record.count(("numChannels", "Channels"), 2);
    let frames = record.count(("numSampleFrames", "Sample frames"), 4);
    let bits = record.count(("sampleSize", "Bits per sample"), 2);
    let rate = bytes.get(8..18).map(extended);
    let show = rate.map(|rate| hertz(rate.round() as u64)).unwrap_or_default();
    record.raw(("sampleRate", "Sample rate"), 10, show);
    let compression: Option<[u8; 4]> = bytes.get(18..22).and_then(|code| code.try_into().ok());
    if let Some(code) = compression {
        record.raw(
            ("compressionType", "Compression"),
            4,
            format!("“{}”", text(&code, Encoding::Ascii)),
        );
        if let Some(&count) = bytes.get(22) {
            // A pstring has a pad byte that its count leaves out where the count is even.
            let width = ((2 + usize::from(count)) & !1).min(bytes.len() - 22);
            let name = bytes.get(23..).unwrap_or_default();
            // The spec names ASCII, and Apple writes UTF-8, such as `μ-Law 2:1`.
            let name = text(&name[..usize::from(count).min(name.len())], Encoding::Utf8);
            record.raw(("compressionName", "Compression name"), width, format!("“{name}”"));
        }
    }
    let rate = rate.filter(|rate| rate.is_finite() && *rate > 0.0);
    let frames = frames.and_then(|frames| aiff_frames(compression, frames));
    sound.seconds = frames.zip(rate).map(|(frames, rate)| frames as f64 / rate);
    let parts = [
        compression.and_then(aiff_codec),
        bits.filter(|&bits| bits > 0).map(|bits| format!("{bits}-bit")),
        channels.map(channel_words),
        rate.map(|rate| hertz(rate.round() as u64)),
    ];
    let summary = parts.into_iter().flatten().collect::<Vec<_>>().join(", ");
    sound.format = Some(summary.clone()).filter(|summary| !summary.is_empty());
    (summary, record.fields)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::tests::{assert_cuts_tile, child, names, read, read_tiled};
    use super::*;

    /// Writes a chunk of `id` with `data` in `order`, and a pad byte after data of odd size.
    pub(crate) fn chunk(id: &[u8; 4], data: &[u8], order: Order) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.extend(order.u32_bytes(data.len() as u32));
        bytes.extend(data);
        if data.len() % 2 == 1 {
            bytes.push(0);
        }
        bytes
    }

    /// Writes a WAVE file of 16-bit stereo PCM at 44,100 Hz with `seconds` of silence.
    pub(crate) fn wave_file(seconds: usize) -> Vec<u8> {
        let mut body = b"WAVE".to_vec();
        body.extend(chunk(
            b"fmt ",
            b"\x01\0\x02\0\x44\xac\0\0\x10\xb1\x02\0\x04\0\x10\0",
            Order::Little,
        ));
        let mut list = b"INFO".to_vec();
        list.extend(chunk(b"INAM", b"Tone\0", Order::Little));
        body.extend(chunk(b"LIST", &list, Order::Little));
        body.extend(chunk(b"data", &vec![0; 176_400 * seconds], Order::Little));
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((body.len() as u32).to_le_bytes());
        bytes.extend(body);
        bytes
    }

    #[test]
    fn a_wave_reads_as_its_chunks_with_the_format_named_and_the_length_from_the_data() {
        let root = read_tiled(wave, &wave_file(2));
        assert_eq!(root.value, "PCM, 16-bit, stereo, 44,100 Hz, 0:02");
        assert_eq!(names(&root), ["ckID", "ckSize", "WAVEID", "fmt", "LIST", "data"]);
        let format = child(&root, "fmt");
        assert_eq!(format.label, "Format");
        assert_eq!(child(format, "wFormatTag").value, "1 · PCM");
        assert_eq!(child(format, "nSamplesPerSec").value, "44,100 Hz");
        assert_eq!(child(format, "nSamplesPerSec").range, 24..28);
        let list = child(&root, "LIST");
        assert_eq!(list.value, "INFO");
        assert_eq!(child(list, "INAM").value, "Tone");
        assert_eq!(child(list, "INAM").label, "Title");
        assert_eq!(child(&root, "data").value, "0:02");
    }

    #[test]
    fn a_wave_cut_short_ends_its_data_at_the_end_of_the_file_and_other_riff_has_no_fields() {
        let bytes = wave_file(1);
        assert_cuts_tile(wave, &bytes[..80]);
        let root = read(wave, &bytes[..100]).unwrap();
        assert_eq!(root.children.last().unwrap().range.end, 100);
        assert!(read(wave, b"RIFF\0\0\0\0WEBPVP8 ").is_none());
        assert!(read(aiff, &bytes).is_none());
    }

    #[test]
    fn an_aiff_reads_as_its_chunks_with_the_common_chunk_named() {
        let mut body = b"AIFF".to_vec();
        // Two channels of 44,100 frames of 16 bits at 44,100 Hz.
        let mut common = vec![0, 2, 0, 0, 0xAC, 0x44, 0, 16];
        common.extend([0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
        body.extend(chunk(b"COMM", &common, Order::Big));
        body.extend(chunk(b"NAME", b"Tone", Order::Big));
        let mut sound = vec![0; 8];
        sound.extend([0; 16]);
        body.extend(chunk(b"SSND", &sound, Order::Big));
        let mut bytes = b"FORM".to_vec();
        bytes.extend((body.len() as u32).to_be_bytes());
        bytes.extend(body);
        let root = read_tiled(aiff, &bytes);
        assert_eq!(root.name, "AIFF audio");
        assert_eq!(root.value, "16-bit, stereo, 44,100 Hz, 0:01");
        assert_eq!(names(&root), ["ckID", "ckSize", "formType", "COMM", "NAME", "SSND"]);
        assert_eq!(child(child(&root, "COMM"), "sampleRate").value, "44,100 Hz");
        assert_eq!(child(&root, "NAME").value, "Tone");
        let ssnd = child(&root, "SSND");
        assert_eq!(names(ssnd), ["ckID", "ckSize", "offset", "blockSize", "soundData"]);
        assert_cuts_tile(aiff, &bytes);
    }

    /// Writes a form of `kind` in `order` with `body` after the form type.
    fn form(magic: &[u8; 4], kind: &[u8; 4], body: &[u8], order: Order) -> Vec<u8> {
        let mut bytes = magic.to_vec();
        bytes.extend(order.u32_bytes(4 + body.len() as u32));
        bytes.extend(kind);
        bytes.extend(body);
        bytes
    }

    #[test]
    fn the_walk_ends_at_the_size_of_the_form_and_the_bytes_past_it_trail() {
        let mut bytes = wave_file(0);
        let form_end = bytes.len() as u64;
        bytes.extend(b"TAG");
        bytes.extend([0; 125]);
        let root = read_tiled(wave, &bytes);
        assert_eq!(
            names(&root),
            ["ckID", "ckSize", "WAVEID", "fmt", "LIST", "data", "Trailing bytes"]
        );
        assert_eq!(child(&root, "Trailing bytes").range, form_end..form_end + 128);
        let mut aiff = form(b"FORM", b"AIFF", &chunk(b"NAME", b"Tone", Order::Big), Order::Big);
        aiff.extend(b"junk");
        let root = read_tiled(super::aiff, &aiff);
        assert_eq!(names(&root), ["ckID", "ckSize", "formType", "NAME", "Trailing bytes"]);
    }

    #[test]
    fn an_rf64_takes_its_sizes_from_ds64_and_lists_the_table_of_ds64() {
        let mut ds64 = Vec::new();
        for size in [0u64, 8, 2] {
            ds64.extend(size.to_le_bytes());
        }
        ds64.extend(1u32.to_le_bytes());
        ds64.extend(b"JUNK");
        ds64.extend(2u64.to_le_bytes());
        let mut body = chunk(b"ds64", &ds64, Order::Little);
        body.extend(chunk(
            b"fmt ",
            b"\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0",
            Order::Little,
        ));
        body.extend(b"JUNK\xFF\xFF\xFF\xFFab");
        body.extend(b"data\xFF\xFF\xFF\xFF");
        body.extend([0; 8]);
        let mut bytes = form(b"RF64", b"WAVE", &body, Order::Little);
        let form_end = bytes.len() as u64;
        bytes[4..8].copy_from_slice(&[0xFF; 4]);
        bytes[20..28].copy_from_slice(&(form_end - 8).to_le_bytes());
        bytes.extend([0xAA; 6]);
        let root = read_tiled(wave, &bytes);
        assert_eq!(child(&root, "ckSize").value, "in the ds64 chunk");
        let ds64 = child(&root, "ds64");
        let fields =
            ["ckID", "ckSize", "riffSize", "dataSize", "sampleCount", "tableLength", "table"];
        assert_eq!(names(ds64), fields);
        let table = child(ds64, "table");
        assert_eq!(table.value, "JUNK");
        assert_eq!(names(table), ["chunkId", "chunkSize"]);
        assert_eq!(table.range, 48..60);
        assert_eq!(child(&root, "JUNK").range.end - child(&root, "JUNK").range.start, 10);
        let data = child(&root, "data");
        assert_eq!(child(data, "ckSize").value, "in the ds64 chunk");
        assert_eq!(data.range.end, form_end);
        assert_eq!(child(&root, "Trailing bytes").range, form_end..form_end + 6);
    }

    #[test]
    fn an_extensible_wave_names_the_codec_of_its_sub_format_guid() {
        let mut format =
            b"\xFE\xFF\x02\0\x44\xac\0\0\x20\x62\x05\0\x08\0\x20\0\x16\0\x20\0\x03\0\0\0".to_vec();
        format.extend(b"\x03\0\0\0\0\0\x10\0\x80\0\0\xAA\0\x38\x9B\x71");
        let mut body = chunk(b"fmt ", &format, Order::Little);
        body.extend(chunk(b"data", &[0; 32], Order::Little));
        let root = read_tiled(wave, &form(b"RIFF", b"WAVE", &body, Order::Little));
        assert!(root.value.starts_with("IEEE float, 32-bit, stereo, 44,100 Hz"), "{}", root.value);
        assert_eq!(child(child(&root, "fmt"), "SubFormat").value, "3 · IEEE float");
        // The GUID of Ambisonic B-format starts as PCM does and is not a format tag.
        let ambisonic = b"\x01\0\0\0\x21\x07\xD3\x11\x86\x44\xC8\xC1\xCA\0\0\0";
        format[24..].copy_from_slice(ambisonic);
        let body = chunk(b"fmt ", &format, Order::Little);
        let root = read(wave, &form(b"RIFF", b"WAVE", &body, Order::Little)).unwrap();
        assert_eq!(root.value, "32-bit, stereo, 44,100 Hz");
        let sub_format = child(child(&root, "fmt"), "SubFormat");
        assert_eq!(sub_format.value, "{00000001-0721-11D3-8644-C8C1CA000000}");
    }

    #[test]
    fn the_extra_bytes_of_fmt_and_fact_are_fields_and_fact_gives_the_length_of_adpcm() {
        // Microsoft ADPCM of mono at 8,000 Hz, with 32 bytes of coefficients after cbSize.
        let mut format = b"\x02\0\x01\0\x40\x1f\0\0\x00\x10\0\0\0\x01\x04\0\x20\0".to_vec();
        format.extend([0x11; 32]);
        let mut body = chunk(b"fmt ", &format, Order::Little);
        body.extend(chunk(b"fact", &[0x80, 0x3E, 0, 0, 1, 2, 3, 4], Order::Little));
        body.extend(chunk(b"data", &[0; 100], Order::Little));
        let root = read_tiled(wave, &form(b"RIFF", b"WAVE", &body, Order::Little));
        let format = child(&root, "fmt");
        assert_eq!(child(format, "Format-specific data").range, 38..70);
        let fact = child(&root, "fact");
        assert_eq!(names(fact), ["ckID", "ckSize", "dwSampleLength", "Format-specific data"]);
        assert_eq!(child(fact, "Format-specific data").range, 82..86);
        assert_eq!(root.value, "Microsoft ADPCM, 4-bit, mono, 8,000 Hz, 0:02");
    }

    #[test]
    fn a_wave_of_a_codec_of_variable_rate_without_fact_has_no_length() {
        let format = b"\x55\0\x01\0\x40\x1f\0\0\xE8\x03\0\0\x01\0\0\0";
        let mut body = chunk(b"fmt ", format, Order::Little);
        body.extend(chunk(b"data", &[0; 4000], Order::Little));
        let root = read(wave, &form(b"RIFF", b"WAVE", &body, Order::Little)).unwrap();
        assert_eq!(root.value, "MPEG Layer 3, mono, 8,000 Hz");
    }

    /// The AIFF-C file that `afconvert -f AIFC -d ima4` writes from 4,410 stereo frames at 44.1 kHz.
    const IMA4: &[u8] = include_bytes!("samples/aiff-c-ima4.aifc");

    /// The AIFF-C file that `afconvert -f AIFC -d BEI16` writes from 800 frames of mono at 8,000 Hz.
    const PCM_PAD: &[u8] = include_bytes!("samples/aiff-c-pcm-pad.aifc");

    #[test]
    fn an_ima4_aiff_c_counts_packets_of_64_frames_as_afinfo_does() {
        let root = read_tiled(aiff, IMA4);
        // `afinfo` gives "estimated duration: 0.100136 sec" and "audio packets: 69".
        let common = child(&root, "COMM");
        assert_eq!(child(common, "numSampleFrames").value, "69");
        assert_eq!(common.value, "IMA 4:1 ADPCM, stereo, 44,100 Hz");
        assert_eq!(root.value, "IMA 4:1 ADPCM, stereo, 44,100 Hz, 0:00");
        let mut sound = Sound::default();
        read_common(IMA4, &mut sound);
        assert_eq!(sound.seconds.map(|s| (s * 1e6).round()), Some(100_136.0));
        // `afinfo` gives "audio data file offset: 4096", which is past the offset and block size of SSND.
        assert_eq!(child(child(&root, "SSND"), "soundData").range.start, 4096);
    }

    /// Reads the `COMM` chunk of an AIFF-C file that starts at 24 into `sound`.
    fn read_common(bytes: &[u8], sound: &mut Sound) {
        let size = Order::Big.u32(bytes, 28).unwrap() as usize;
        common(&bytes[32..32 + size], 32, sound);
    }

    #[test]
    fn a_compression_name_of_even_count_has_a_pad_byte_in_its_field() {
        let root = read_tiled(aiff, PCM_PAD);
        let common = child(&root, "COMM");
        // The 68 bytes of COMM end with a count of 44, 44 bytes of name and a pad byte.
        assert_eq!(common.range, 24..100);
        let name = child(common, "compressionName");
        assert_eq!(name.range, 54..100);
        assert_eq!(name.value, "“Linear PCM, 16 bit big-endian signed integer”");
        // `afinfo` gives "1 ch, 8000 Hz, lpcm (0x0000000E) 16-bit big-endian signed integer" and 0.1 s.
        assert_eq!(common.value, "16-bit, mono, 8,000 Hz");
        let mut sound = Sound::default();
        read_common(PCM_PAD, &mut sound);
        assert_eq!(sound.seconds, Some(0.1));
    }

    #[test]
    fn a_little_endian_aiff_c_counts_its_frames_and_names_its_order() {
        let mut common = vec![0, 2, 0, 0, 0xAC, 0x44, 0, 16];
        common.extend([0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
        common.extend(b"sowt\x00\0");
        let mut body = chunk(b"COMM", &common, Order::Big);
        body.extend(chunk(b"SSND", &[0; 8], Order::Big));
        let root = read_tiled(aiff, &form(b"FORM", b"AIFC", &body, Order::Big));
        assert_eq!(root.value, "little-endian PCM, 16-bit, stereo, 44,100 Hz, 0:01");
    }

    #[test]
    fn list_chunks_nest_only_as_deep_as_the_walk_goes() {
        fn depth(field: &Field) -> usize {
            1 + field.children.iter().map(depth).max().unwrap_or(0)
        }
        let mut lists = b"INFO".to_vec();
        for _ in 0..1000 {
            lists = [b"INFO".to_vec(), chunk(b"LIST", &lists, Order::Little)].concat();
        }
        let body = [b"WAVE".to_vec(), chunk(b"LIST", &lists, Order::Little)].concat();
        let root = read_tiled(wave, &chunk(b"RIFF", &body, Order::Little));
        assert_eq!(depth(&root), MAX_DEPTH + 3);
    }
}

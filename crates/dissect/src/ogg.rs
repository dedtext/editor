//! The fields of the pages of an Ogg file and the headers of Vorbis, Opus and Theora.

use super::{
    MAX_FIELDS, MAX_READ, Order, Record, Source, dimensions, flac, hertz, in_bytes, record_end,
};
use crate::Field;
use crate::magic::{channels, clock};

/// The bytes of a page's header before its table of segments.
const HEADER: u64 = 27;

/// The first logical stream of a file.
struct Stream {
    serial: u64,
    codec: Codec,
    /// The samples in a second of a granule of Vorbis or Opus.
    rate: u64,
    /// The samples that an Opus decoder drops at the start.
    skip: u64,
}

#[derive(Clone, Copy, PartialEq)]
enum Codec {
    Vorbis,
    Opus,
    Theora,
    Other,
}

/// Reads the fields of an Ogg file's pages.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    if !source.has(0, b"OggS\0") {
        return None;
    }
    let len = source.len;
    let mut children = Vec::new();
    let mut at = 0;
    let mut stream = None;
    let mut codecs = Vec::new();
    let (mut has_data, mut chained) = (false, false);
    while at < len && children.len() < MAX_FIELDS && source.room() {
        let Some((field, found)) = page(source, at) else { break };
        if let Some((found, summary)) = found {
            codecs.push(summary);
            stream = stream.or(Some(found));
            chained |= has_data;
        } else {
            has_data = true;
        }
        at = field.range.end;
        children.push(field);
    }
    let children = source.finish(children, 0..len, "Trailing bytes");
    // The last granule of a chain is that of its last link.
    let seconds = stream.filter(|_| !chained).and_then(|stream| length(source, &stream));
    let parts = codecs.into_iter().chain(seconds.map(clock));
    Some(Field::new("Ogg media", parts.collect::<Vec<_>>().join(", "), 0..len).with(children))
}

/// Reads the page at `at`.
///
/// A first page also gives its stream and a summary of the stream.
fn page(source: &mut Source, at: u64) -> Option<(Field, Option<(Stream, String)>)> {
    let head = source.head(at, HEADER + 255);
    if !head.starts_with(b"OggS") || head.len() < HEADER as usize {
        return None;
    }
    let count = usize::from(head[26]);
    let segments = head.get(27..27 + count)?;
    let body: u64 = segments.iter().map(|&n| u64::from(n)).sum();
    let mut record = Record::new(&head, at, Order::Little);
    record.raw(("capture_pattern", "Magic"), 4, "“OggS”");
    record.count(("stream_structure_version", "Version"), 1);
    let flags = [(1, "continued"), (2, "first"), (4, "last")];
    let flags = record.flags(("header_type_flag", "Flags"), 1, &flags).unwrap_or_default();
    record.number(("granule_position", "Granule"), 8, |n| match n {
        u64::MAX => "none".into(),
        n => super::size(n),
    });
    let serial = record.address(("bitstream_serial_number", "Serial"), 4).unwrap_or_default();
    let sequence = record.count(("page_sequence_number", "Sequence"), 4).unwrap_or_default();
    record.address(("CRC_checksum", "Checksum"), 4);
    record.count(("number_page_segments", "Segments"), 1);
    record.raw(("segment_table", "Segment table"), count, in_bytes(count as u64));
    let mut children = record.fields;
    let data = source.clip(at + HEADER + count as u64..at + HEADER + count as u64 + body);
    let mut found = None;
    let mut value = format!("#{} · {}", super::size(sequence), in_bytes(data.end - data.start));
    let mut inner = data.start;
    // The first page of a stream holds its identification header, and only that.
    if flags & 2 != 0 {
        let bytes = source.head(data.start, (data.end - data.start).min(MAX_READ));
        if let Some((name, summary, stream, fields)) = identification(&bytes, data.start) {
            inner = record_end(&fields, inner);
            let header = Field::new(name, summary.clone(), data.start..inner).with(fields);
            children.push(header);
            value = format!("{name} · {summary}");
            found = Some((Stream { serial, ..stream }, summary));
        }
    } else if source.has(data.start, b"\x03vorbis") || source.has(data.start, b"OpusTags") {
        let bytes = source.head(data.start, (data.end - data.start).min(MAX_READ));
        if let Some((name, fields)) = comment_header(&bytes, data.start) {
            inner = record_end(&fields, inner);
            children.push(Field::new(name, String::new(), data.start..inner).with(fields));
            value = name.to_string();
        }
    }
    let children = source.finish(children, at..data.end, "Data");
    Some((Field::new("Page", value, at..data.end).with(children), found))
}

/// Splits the identification header of a stream at `at` into fields.
///
/// It gives the header's name, the words for the stream, the stream and the fields.
fn identification(bytes: &[u8], at: u64) -> Option<(&'static str, String, Stream, Vec<Field>)> {
    let stream = |codec, rate, skip| Stream { serial: 0, codec, rate, skip };
    if bytes.starts_with(b"\x01vorbis") {
        let mut record = Record::new(bytes, at, Order::Little);
        record.raw(("packet_type", "Packet type"), 1, "1 · identification");
        record.raw("vorbis", 6, "“vorbis”");
        record.count(("vorbis_version", "Version"), 4);
        let count = record.count(("audio_channels", "Channels"), 1)?;
        let rate = record.number(("audio_sample_rate", "Sample rate"), 4, hertz)?;
        record.number(("bitrate_maximum", "Maximum bit rate"), 4, bits);
        let nominal = record.number(("bitrate_nominal", "Nominal bit rate"), 4, bits);
        record.number(("bitrate_minimum", "Minimum bit rate"), 4, bits);
        record.number(("blocksize", "Block sizes"), 1, |n| {
            format!("{} and {}", 1u64 << (n & 0x0F), 1u64 << (n >> 4))
        });
        record.count(("framing_flag", "Framing"), 1);
        let mut summary = format!("Vorbis, {}, {}", channels(count), hertz(rate));
        if let Some(nominal) = nominal.filter(|&n| n as u32 as i32 > 0) {
            summary.push_str(&format!(", {}", bits(nominal)));
        }
        let header = "Vorbis identification header";
        return Some((header, summary, stream(Codec::Vorbis, rate, 0), record.fields));
    }
    if bytes.starts_with(b"OpusHead") {
        let mut record = Record::new(bytes, at, Order::Little);
        record.raw(("magic_signature", "Magic"), 8, "“OpusHead”");
        record.count(("version", "Version"), 1);
        let count = record.count(("channel_count", "Channels"), 1)?;
        let skip = record.count(("pre_skip", "Pre-skip"), 2)?;
        let rate = record.number(("input_sample_rate", "Input sample rate"), 4, hertz);
        record.number(("output_gain", "Output gain"), 2, |n| {
            format!("{:.1} dB", f64::from(n as u16 as i16) / 256.0)
        });
        let family = record.count(("channel_mapping_family", "Mapping family"), 1);
        // A family other than 0 gives the streams and a table that maps each channel to one of them.
        if family.is_some_and(|family| family != 0) {
            record.count(("stream_count", "Streams"), 1);
            record.count(("coupled_count", "Coupled streams"), 1);
            let width = usize::try_from(count).unwrap_or(usize::MAX);
            record.raw(("channel_mapping", "Channel mapping"), width, in_bytes(count));
        }
        let mut summary = format!("Opus, {}", channels(count));
        if let Some(rate) = rate.filter(|&rate| rate > 0) {
            summary.push_str(&format!(", {}", hertz(rate)));
        }
        let header = "Opus identification header";
        return Some((header, summary, stream(Codec::Opus, 48_000, skip), record.fields));
    }
    if bytes.starts_with(b"\x80theora") {
        let mut record = Record::new(bytes, at, Order::Big);
        record.raw(("packet_type", "Packet type"), 1, "0x80 · identification");
        record.raw("theora", 6, "“theora”");
        let version = bytes.get(7..10).map(|v| format!("{}.{}.{}", v[0], v[1], v[2]));
        record.raw(("VMAJ VMIN VREV", "Version"), 3, version.unwrap_or_default());
        record.number(("FMBW", "Width in macroblocks"), 2, super::size);
        record.number(("FMBH", "Height in macroblocks"), 2, super::size);
        let width = record.count(("PICW", "Picture width"), 3)?;
        let height = record.count(("PICH", "Picture height"), 3)?;
        record.count(("PICX", "Picture x"), 1);
        record.count(("PICY", "Picture y"), 1);
        let numerator = record.count(("FRN", "Frame rate numerator"), 4);
        let denominator = record.count(("FRD", "Frame rate denominator"), 4);
        record.count(("PARN", "Aspect ratio numerator"), 3);
        record.count(("PARD", "Aspect ratio denominator"), 3);
        record.code(("CS", "Color space"), 1, |n| match n {
            0 => Some("undefined"),
            1 => Some("Rec. 470M"),
            2 => Some("Rec. 470BG"),
            _ => None,
        });
        record.number(("NOMBR", "Nominal bit rate"), 3, |n| format!("{} bit/s", super::size(n)));
        record.number(("QUAL KFGSHIFT PF", "Quality, keyframe shift and pixel format"), 2, |n| {
            let format = ["4:2:0", "reserved", "4:2:2", "4:4:4"][(n >> 3 & 0x03) as usize];
            format!("quality {}, shift {}, {format}", n >> 10, n >> 5 & 0x1F)
        });
        let mut summary = format!("Theora, {}", dimensions(width, height));
        if let Some((n, d)) = numerator.zip(denominator).filter(|(_, d)| *d > 0) {
            summary.push_str(&format!(", {:.3} fps", n as f64 / d as f64).replace(".000", ""));
        }
        let header = "Theora identification header";
        return Some((header, summary, stream(Codec::Theora, 0, 0), record.fields));
    }
    let (name, codec) = [(&b"\x7fFLAC"[..], "FLAC"), (b"Speex   ", "Speex")]
        .into_iter()
        .find(|(magic, _)| bytes.starts_with(magic))?;
    let header = Field::new("Magic", format!("“{codec}”"), at..at + name.len() as u64);
    Some(("Identification header", codec.to_string(), stream(Codec::Other, 0, 0), vec![header]))
}

/// Splits a comment header of Vorbis or Opus at `at` into fields.
fn comment_header(bytes: &[u8], at: u64) -> Option<(&'static str, Vec<Field>)> {
    let (name, width, magic) = if bytes.starts_with(b"\x03vorbis") {
        ("Vorbis comment header", 7, "“vorbis”")
    } else if bytes.starts_with(b"OpusTags") {
        ("Opus comment header", 8, "“OpusTags”")
    } else {
        return None;
    };
    let mut fields = vec![Field::new("Magic", magic, at..at + width as u64)];
    fields.extend(flac::comments(&bytes[width..], at + width as u64));
    Some((name, fields))
}

/// Writes a bit rate, such as `128 kbit/s`.
fn bits(n: u64) -> String {
    match n {
        0 => "unset".into(),
        n if n >= u64::from(u32::MAX) || n as i32 <= 0 => "unset".into(),
        n => format!("{} kbit/s", n / 1000),
    }
}

/// Reads the length of `stream` from the granule of its last page in the last bytes of the file.
fn length(source: &mut Source, stream: &Stream) -> Option<f64> {
    if stream.rate == 0 || stream.codec == Codec::Theora || stream.codec == Codec::Other {
        return None;
    }
    let start = source.len.saturating_sub(MAX_READ);
    let tail = source.read(start..source.len)?;
    let granule = (0..tail.len().saturating_sub(HEADER as usize)).rev().find_map(|k| {
        let page = &tail[k..];
        let serial = Order::Little.u32(page, 14)?;
        if !page.starts_with(b"OggS") || u64::from(serial) != stream.serial {
            return None;
        }
        let granule = u64::from_le_bytes(page.get(6..14)?.try_into().ok()?);
        (granule != u64::MAX).then_some(granule)
    })?;
    Some(granule.saturating_sub(stream.skip) as f64 / stream.rate as f64)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_cuts_tile, child, names, read, read_tiled};
    use super::*;

    /// Writes a page of `flags` and `granule` whose one packet is `packet`.
    fn page(flags: u8, granule: u64, sequence: u32, packet: &[u8]) -> Vec<u8> {
        let mut bytes = b"OggS\0".to_vec();
        bytes.push(flags);
        bytes.extend(granule.to_le_bytes());
        bytes.extend(0x1234u32.to_le_bytes());
        bytes.extend(sequence.to_le_bytes());
        bytes.extend([0; 4]);
        bytes.push(1);
        bytes.push(packet.len() as u8);
        bytes.extend(packet);
        bytes
    }

    /// Writes an Ogg Vorbis file of stereo at 44,100 Hz whose last granule is three seconds in.
    fn vorbis() -> Vec<u8> {
        let mut id = b"\x01vorbis".to_vec();
        id.extend(0u32.to_le_bytes());
        id.push(2);
        id.extend(44_100u32.to_le_bytes());
        id.extend(0u32.to_le_bytes());
        id.extend(128_000u32.to_le_bytes());
        id.extend(0u32.to_le_bytes());
        id.extend([0xB8, 1]);
        let mut comments = b"\x03vorbis".to_vec();
        comments.extend(3u32.to_le_bytes());
        comments.extend(b"ded");
        comments.extend(1u32.to_le_bytes());
        comments.extend(9u32.to_le_bytes());
        comments.extend(b"TITLE=Hum");
        comments.push(1);
        let mut bytes = page(2, 0, 0, &id);
        bytes.extend(page(0, 0, 1, &comments));
        bytes.extend(page(4, 132_300, 2, &[0; 40]));
        bytes
    }

    #[test]
    fn an_ogg_vorbis_names_its_headers_and_takes_its_length_from_the_last_granule() {
        let root = read_tiled(fields, &vorbis());
        assert_eq!(root.value, "Vorbis, stereo, 44,100 Hz, 128 kbit/s, 0:03");
        assert_eq!(names(&root), ["Page", "Page", "Page"]);
        let first = &root.children[0];
        let header = child(first, "Vorbis identification header");
        assert_eq!(child(header, "audio_sample_rate").value, "44,100 Hz");
        assert_eq!(child(first, "header_type_flag").value, "0x02 · first");
        let comments = child(&root.children[1], "Vorbis comment header");
        assert_eq!(child(comments, "TITLE").value, "Hum");
    }

    #[test]
    fn an_opus_stream_counts_its_length_at_48_khz_after_its_pre_skip() {
        let mut head = b"OpusHead\x01\x02".to_vec();
        head.extend(312u16.to_le_bytes());
        head.extend(48_000u32.to_le_bytes());
        head.extend([0, 0, 0]);
        let mut bytes = page(2, 0, 0, &head);
        bytes.extend(page(4, 312 + 96_000, 1, &[0; 10]));
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "Opus, stereo, 48,000 Hz, 0:02");
        assert_cuts_tile(fields, &bytes);
        assert!(read(fields, b"fLaC").is_none());
    }
    #[test]
    fn an_opus_head_of_mapping_family_1_reads_its_streams_and_its_channel_mapping() {
        let mut head = b"OpusHead\x01\x06".to_vec();
        head.extend(312u16.to_le_bytes());
        head.extend(48_000u32.to_le_bytes());
        head.extend([0, 0, 1, 4, 2, 0, 4, 1, 2, 3, 5]);
        let root = read_tiled(fields, &page(2, 0, 0, &head));
        let header = child(&root.children[0], "Opus identification header");
        assert_eq!(header.range.end - header.range.start, 27);
        assert_eq!(child(header, "stream_count").value, "4");
        assert_eq!(child(header, "coupled_count").value, "2");
        assert_eq!(child(header, "channel_mapping").range.start, header.range.start + 21);
        assert_eq!(names(&root.children[0]).last(), Some(&"Opus identification header"));
    }

    #[test]
    fn a_theora_identification_header_reads_all_42_bytes() {
        let mut head = b"\x80theora\x03\x02\x01\0\x14\0\x0F".to_vec();
        head.extend([0, 1, 0x40, 0, 0, 0xF0, 0, 0]);
        head.extend(30u32.to_be_bytes());
        head.extend(1u32.to_be_bytes());
        head.extend([0, 0, 1, 0, 0, 1, 2, 0x07, 0xA1, 0x20, 0xC0, 0xC0]);
        let root = read_tiled(fields, &page(2, 0, 0, &head));
        assert_eq!(root.value, "Theora, 320 × 240, 30 fps");
        let header = child(&root.children[0], "Theora identification header");
        assert_eq!(header.range.end - header.range.start, 42);
        assert_eq!(child(header, "CS").value, "2 · Rec. 470BG");
        assert_eq!(child(header, "NOMBR").value, "500,000 bit/s");
        let packed = child(header, "QUAL KFGSHIFT PF");
        assert_eq!(packed.value, "quality 48, shift 6, 4:2:0");
    }

    #[test]
    fn a_vorbis_bit_rate_past_the_signed_range_is_left_out_of_the_summary() {
        let mut bytes = vorbis();
        // The nominal bit rate is the third word after the rate, at 28 + 20 of the first page.
        bytes[48..52].copy_from_slice(&0x8000_0000u32.to_le_bytes());
        let root = read(fields, &bytes).unwrap();
        assert_eq!(root.value, "Vorbis, stereo, 44,100 Hz, 0:03");
    }
}

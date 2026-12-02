//! The fields of the EBML elements of a Matroska or WebM file.

use std::ops::Range;

use super::{
    Encoding, MAX_FIELDS, MAX_READ, Order, Record, Source, blob, hertz, hex, in_bytes, record_end,
    size, text, utc,
};
use crate::Field;
use crate::magic::clock;

/// The deepest that elements nest before the walk stops going down.
const MAX_DEPTH: usize = 12;

/// The seconds from 1970 to 2001, when the dates of Matroska start.
const EPOCH: i64 = 978_307_200;

/// The ID of the EBML header at the start of every file.
const EBML: u64 = 0x1A45_DFA3;

/// The ID of a cluster of blocks.
const CLUSTER: u64 = 0x1F43_B675;

/// The ID of the information of a segment.
const INFO: u64 = 0x1549_A966;

/// The IDs of the children of a cluster.
///
/// They are Timestamp, SilentTracks, Position, PrevSize, SimpleBlock, BlockGroup, EncryptedBlock, CRC-32 and Void.
const CLUSTER_CHILDREN: [u64; 9] = [0xE7, 0x5854, 0xA7, 0xAB, 0xA3, 0xA0, 0xAF, 0xBF, 0xEC];

/// The IDs of the elements that come before the blocks of a cluster: Timestamp, Position, PrevSize, CRC-32 and Void.
const CLUSTER_HEAD: [u64; 5] = [0xE7, 0xA7, 0xAB, 0xBF, 0xEC];

/// The kind of the data of an element.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Master,
    /// A master whose children the walk passes over, because there may be many.
    Span,
    Uint,
    Float,
    /// A string of ASCII by RFC 8794 7.4.
    Ascii,
    /// A string of UTF-8 by RFC 8794 7.5.
    Text,
    Date,
    Binary,
}

/// Finds the name, the label and the kind of the element of `id`.
fn element(id: u64) -> Option<(&'static str, &'static str, Kind)> {
    use Kind::*;
    Some(match id {
        EBML => ("EBML", "EBML header", Master),
        0x4286 => ("EBMLVersion", "EBML version", Uint),
        0x42F7 => ("EBMLReadVersion", "EBML read version", Uint),
        0x42F2 => ("EBMLMaxIDLength", "Longest ID", Uint),
        0x42F3 => ("EBMLMaxSizeLength", "Longest size", Uint),
        0x4282 => ("DocType", "Document type", Ascii),
        0x4287 => ("DocTypeVersion", "Document version", Uint),
        0x4285 => ("DocTypeReadVersion", "Document read version", Uint),
        0x1853_8067 => ("Segment", "", Master),
        0x114D_9B74 => ("SeekHead", "Seek index", Master),
        0x4DBB => ("Seek", "", Master),
        0x53AB => ("SeekID", "Element", Binary),
        0x53AC => ("SeekPosition", "Position", Uint),
        INFO => ("Info", "Segment information", Master),
        0x73A4 => ("SegmentUUID", "Segment UUID", Binary),
        0x2AD7B1 => ("TimestampScale", "Timestamp scale", Uint),
        0x4489 => ("Duration", "", Float),
        0x4461 => ("DateUTC", "Date", Date),
        0x7BA9 => ("Title", "", Text),
        0x4D80 => ("MuxingApp", "Muxing app", Text),
        0x5741 => ("WritingApp", "Writing app", Text),
        0x1654_AE6B => ("Tracks", "", Master),
        0xAE => ("TrackEntry", "Track", Master),
        0xD7 => ("TrackNumber", "Track number", Uint),
        0x73C5 => ("TrackUID", "Track UID", Uint),
        0x83 => ("TrackType", "Track type", Uint),
        0xB9 => ("FlagEnabled", "Enabled", Uint),
        0x88 => ("FlagDefault", "Default", Uint),
        0x55AA => ("FlagForced", "Forced", Uint),
        0x9C => ("FlagLacing", "Lacing", Uint),
        0x23E383 => ("DefaultDuration", "Frame duration", Uint),
        0x536E => ("Name", "", Text),
        0x22B59C => ("Language", "", Ascii),
        0x22B59D => ("LanguageBCP47", "Language", Ascii),
        0x86 => ("CodecID", "Codec", Ascii),
        0x63A2 => ("CodecPrivate", "Codec data", Binary),
        0x258688 => ("CodecName", "Codec name", Text),
        0x56AA => ("CodecDelay", "Codec delay", Uint),
        0x56BB => ("SeekPreRoll", "Seek pre-roll", Uint),
        0xE0 => ("Video", "", Master),
        0xB0 => ("PixelWidth", "Width", Uint),
        0xBA => ("PixelHeight", "Height", Uint),
        0x54B0 => ("DisplayWidth", "Display width", Uint),
        0x54BA => ("DisplayHeight", "Display height", Uint),
        0x9A => ("FlagInterlaced", "Interlacing", Uint),
        0x55B0 => ("Colour", "Color", Master),
        0xE1 => ("Audio", "", Master),
        0xB5 => ("SamplingFrequency", "Sample rate", Float),
        0x78B5 => ("OutputSamplingFrequency", "Output sample rate", Float),
        0x9F => ("Channels", "", Uint),
        0x6264 => ("BitDepth", "Bit depth", Uint),
        CLUSTER => ("Cluster", "", Span),
        0xE7 => ("Timestamp", "", Uint),
        0xA7 => ("Position", "", Uint),
        0xAB => ("PrevSize", "Previous size", Uint),
        0xA3 => ("SimpleBlock", "Block", Binary),
        0xA0 => ("BlockGroup", "Block group", Span),
        0x1C53_BB6B => ("Cues", "Cue index", Span),
        0x1043_A770 => ("Chapters", "", Span),
        0x1254_C367 => ("Tags", "", Span),
        0x1941_A469 => ("Attachments", "", Span),
        0xEC => ("Void", "Padding", Binary),
        0xBF => ("CRC-32", "Checksum", Binary),
        _ => return None,
    })
}

/// The facts of a segment that the walk has read so far.
struct Segment {
    /// The nanoseconds in a tick of the segment's timestamps.
    scale: u64,
    duration: Option<f64>,
    doc_type: Option<String>,
    tracks: Vec<String>,
}

/// Reads the fields of a Matroska or WebM file.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    let head = source.head(0, 4);
    if head != EBML.to_be_bytes()[4..] {
        return None;
    }
    let len = source.len;
    let mut segment =
        Segment { scale: 1_000_000, duration: None, doc_type: None, tracks: Vec::new() };
    let children = elements(source, 0..len, 0, &mut segment);
    let name = match segment.doc_type.as_deref() {
        Some("webm") => "WebM media",
        _ => "Matroska media",
    };
    let seconds = segment.duration.map(|ticks| ticks * segment.scale as f64 / 1e9);
    let parts = seconds.map(clock).into_iter().chain(segment.tracks);
    Some(Field::new(name, parts.collect::<Vec<_>>().join(" · "), 0..len).with(children))
}

/// Reads the elements in `range`, and the bytes past the last as one field.
fn elements(
    source: &mut Source,
    range: Range<u64>,
    depth: usize,
    segment: &mut Segment,
) -> Vec<Field> {
    let mut fields = Vec::new();
    let mut at = range.start;
    while at < range.end && fields.len() < MAX_FIELDS && source.room() {
        let Some(field) = one(source, at, range.end, depth, segment) else { break };
        at = field.range.end;
        fields.push(field);
    }
    let name = if depth == 0 { "Trailing bytes" } else { "Data" };
    source.finish(fields, range, name)
}

/// Reads the ID of an element and its width.
///
/// The marker bits stay in the value.
fn read_id(bytes: &[u8]) -> Option<(u64, usize)> {
    let first = *bytes.first()?;
    let width = first.leading_zeros() as usize + 1;
    if width > 4 {
        return None;
    }
    let value = bytes.get(..width)?.iter().fold(0, |sum, &b| sum << 8 | u64::from(b));
    Some((value, width))
}

/// Reads the size of an element and its width.
///
/// The marker bit is not part of the value.
///
/// A size of all ones, which marks an unknown size, reads as `u64::MAX`.
fn read_size(bytes: &[u8]) -> Option<(u64, usize)> {
    let first = *bytes.first()?;
    let width = first.leading_zeros() as usize + 1;
    if width > 8 {
        return None;
    }
    let mask = if width == 8 { 0 } else { 0xFF >> width };
    let rest = bytes.get(1..width)?;
    let value = rest.iter().fold(u64::from(first & mask), |sum, &b| sum << 8 | u64::from(b));
    let ones = (1u64 << (7 * width)) - 1;
    Some((if value == ones { u64::MAX } else { value }, width))
}

/// Reads the element at `at` that may not run past `limit`, or none where no element starts there.
fn one(
    source: &mut Source,
    at: u64,
    limit: u64,
    depth: usize,
    segment: &mut Segment,
) -> Option<Field> {
    let head = source.head(at, 12.min(limit - at));
    let (id, _) = read_id(&head)?;
    let known = element(id);
    if depth == 0 && known.is_none() {
        return None;
    }
    let mut record = Record::new(&head, at, Order::Big);
    record.varint("ID", read_id, |n| hex(n, (64 - n.leading_zeros() as usize).div_ceil(8)))?;
    let size = record.varint("Size", read_size, |n| match n {
        u64::MAX => "unknown".into(),
        n => in_bytes(n),
    })?;
    let mut children = record.fields;
    let start = record_end(&children, at);
    let end = match size {
        u64::MAX if id == CLUSTER => cluster_end(source, start, limit),
        u64::MAX => limit,
        size => start.saturating_add(size).min(limit),
    };
    let (name, label, kind) = known.unwrap_or(("Unknown", "", Kind::Binary));
    let content = start..end;
    let (value, members) = match kind {
        Kind::Master if depth + 1 < MAX_DEPTH => {
            let mut members = elements(source, content.clone(), depth + 1, segment);
            if id == INFO {
                rescale(&mut members, segment);
            }
            (summary(id, &members, segment), members)
        }
        Kind::Span if id == CLUSTER => cluster(source, content.clone(), segment),
        Kind::Master | Kind::Span | Kind::Binary => (in_bytes(end - start), Vec::new()),
        _ => {
            let bytes = source.head(start, (end - start).min(MAX_READ));
            (leaf(id, kind, &bytes, segment), Vec::new())
        }
    };
    let inner = record_end(&members, start);
    children.extend(members);
    let scalar = matches!(kind, Kind::Uint | Kind::Float | Kind::Ascii | Kind::Text | Kind::Date);
    if inner < end && scalar {
        children.push(Field::new("Value", value.clone(), inner..end));
    }
    let children = source.finish(children, at..end, "Data");
    let value = if known.is_none() { hex(id, 4) } else { value };
    Some(Field::new(name, value, at..end).labeled(label).with(children))
}

/// Reads the number, the text or the date of an element.
///
/// It keeps the scale, the length and the document type in `segment`.
fn leaf(id: u64, kind: Kind, bytes: &[u8], segment: &mut Segment) -> String {
    let number = || bytes.iter().take(8).fold(0u64, |sum, &b| sum << 8 | u64::from(b));
    match kind {
        Kind::Uint => {
            let n = number();
            match id {
                0x2AD7B1 => {
                    segment.scale = n;
                    format!("{} ns", size(n))
                }
                0x83 => super::coded(n, track_type(n)),
                0x23E383 | 0x56AA | 0x56BB => format!("{} ns", size(n)),
                _ => size(n),
            }
        }
        Kind::Float => {
            let value = match bytes.len() {
                4 => f64::from(f32::from_bits(number() as u32)),
                8 => f64::from_bits(number()),
                _ => 0.0,
            };
            if id == 0x4489 {
                segment.duration = Some(value);
                return clock(value * segment.scale as f64 / 1e9);
            }
            if id == 0xB5 || id == 0x78B5 {
                return hertz(value.round() as u64);
            }
            format!("{value}")
        }
        Kind::Ascii | Kind::Text => {
            let encoding = if kind == Kind::Ascii { Encoding::Ascii } else { Encoding::Utf8 };
            let text = text(bytes.split(|&b| b == 0).next().unwrap_or_default(), encoding);
            if id == 0x4282 {
                segment.doc_type = Some(text.to_string());
            }
            format!("“{text}”")
        }
        Kind::Date => {
            let nanoseconds = number() as i64;
            utc(EPOCH.saturating_add(nanoseconds / 1_000_000_000))
        }
        _ => in_bytes(bytes.len() as u64),
    }
}

/// Looks up the words for a track type.
fn track_type(kind: u64) -> Option<&'static str> {
    Some(match kind {
        1 => "video",
        2 => "audio",
        3 => "complex",
        0x10 => "logo",
        0x11 => "subtitle",
        0x12 => "buttons",
        0x20 => "control",
        0x21 => "metadata",
        _ => return None,
    })
}

/// Writes the value of a master element from its children.
///
/// A track reads as its codec and size, such as `V_VP9 1,920 × 1,080`, and joins the tracks of `segment`.
fn summary(id: u64, members: &[Field], segment: &mut Segment) -> String {
    let find = |fields: &[Field], name: &str| {
        fields.iter().find(|field| field.name == name).map(|field| field.value.clone())
    };
    match id {
        0xAE => {
            let codec = find(members, "CodecID").map(|c| c.trim_matches(['“', '”']).to_string());
            let video = members.iter().find(|f| f.name == "Video");
            let audio = members.iter().find(|f| f.name == "Audio");
            let detail = match (video, audio) {
                (Some(video), _) => {
                    let width = find(&video.children, "PixelWidth");
                    let height = find(&video.children, "PixelHeight");
                    width.zip(height).map(|(w, h)| format!("{w} × {h}"))
                }
                (_, Some(audio)) => {
                    let rate = find(&audio.children, "SamplingFrequency");
                    let channels = find(&audio.children, "Channels").map(|n| match n.as_str() {
                        "1" => "mono".to_string(),
                        "2" => "stereo".to_string(),
                        n => format!("{n} channels"),
                    });
                    let parts = [rate, channels].into_iter().flatten().collect::<Vec<_>>();
                    (!parts.is_empty()).then(|| parts.join(" "))
                }
                _ => None,
            };
            let track = [codec, detail].into_iter().flatten().collect::<Vec<_>>().join(" ");
            if !track.is_empty() {
                segment.tracks.push(track.clone());
            }
            track
        }
        INFO => find(members, "Duration").unwrap_or_default(),
        0x1654_AE6B => crate::numbers::quantity(
            members.iter().filter(|field| field.name == "TrackEntry").count(),
            "track",
        ),
        EBML => find(members, "DocType").unwrap_or_default(),
        _ => String::new(),
    }
}

/// Writes the length of the `Duration` in the `members` of an `Info` again by the scale of the whole `Info`.
///
/// The `TimestampScale` may come after the `Duration`.
fn rescale(members: &mut [Field], segment: &Segment) {
    let Some(duration) = segment.duration else { return };
    let value = clock(duration * segment.scale as f64 / 1e9);
    for field in members.iter_mut().filter(|field| field.name == "Duration") {
        field.value = value.clone();
        for child in field.children.iter_mut().filter(|child| child.name == "Value") {
            child.value = value.clone();
        }
    }
}

/// Walks a cluster of unknown size from the start of its data to the end of the cluster.
///
/// By RFC 8794 6.2, the cluster ends at the first element that is not a child of a cluster, such as the next cluster.
/// It ends at `limit` at the latest.
fn cluster_end(source: &mut Source, start: u64, limit: u64) -> u64 {
    let mut at = start;
    while at < limit && source.room() {
        let head = source.head(at, 12.min(limit - at));
        let Some((id, id_width)) = read_id(&head) else { return at };
        let Some((size, size_width)) = head.get(id_width..).and_then(read_size) else { return at };
        if !CLUSTER_CHILDREN.contains(&id) || size == u64::MAX {
            return at;
        }
        at = at.saturating_add((id_width + size_width) as u64).saturating_add(size);
    }
    at.min(limit)
}

/// Reads the elements before the blocks of a cluster, such as a timestamp after a CRC-32.
///
/// The blocks are one span.
fn cluster(
    source: &mut Source,
    content: Range<u64>,
    segment: &mut Segment,
) -> (String, Vec<Field>) {
    let mut fields = Vec::new();
    let mut at = content.start;
    let mut value = None;
    while at < content.end && fields.len() < MAX_FIELDS && source.room() {
        let head = source.head(at, 4.min(content.end - at));
        match read_id(&head) {
            Some((id, _)) if CLUSTER_HEAD.contains(&id) => {}
            _ => break,
        }
        let Some(field) = one(source, at, content.end, MAX_DEPTH, segment) else { break };
        if field.name == "Timestamp" && value.is_none() {
            // An empty unsigned number is 0, and the value has at most 8 bytes.
            let range = field.children.iter().find(|child| child.name == "Value");
            let range = range.map_or(0..0, |child| child.range.clone());
            let bytes = source.head(range.start, (range.end - range.start).min(8));
            let ticks = bytes.iter().fold(0u64, |sum, &b| sum << 8 | u64::from(b));
            value = Some(clock(ticks as f64 * segment.scale as f64 / 1e9));
        }
        at = field.range.end;
        fields.push(field);
    }
    fields.push(blob("Blocks", at..content.end));
    (value.unwrap_or_else(|| in_bytes(content.end - content.start)), fields)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_cuts_tile, child, names, read, read_tiled};
    use super::*;

    /// Writes an element of `id` with `data` and a size of one byte.
    fn element(id: &[u8], data: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.push(0x80 | data.len() as u8);
        bytes.extend(data);
        bytes
    }

    /// Writes an element of `id` with `data` and a size of eight bytes.
    fn wide(id: &[u8], data: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.push(0x01);
        bytes.extend(&(data.len() as u64).to_be_bytes()[1..]);
        bytes.extend(data);
        bytes
    }

    /// Writes a WebM of three seconds with a VP9 track and an Opus track and two clusters.
    fn webm() -> Vec<u8> {
        let mut header = element(&[0x42, 0x86], &[1]);
        header.extend(element(&[0x42, 0x82], b"webm"));
        let mut bytes = element(&[0x1A, 0x45, 0xDF, 0xA3], &header);
        let mut info = element(&[0x2A, 0xD7, 0xB1], &[0x0F, 0x42, 0x40]);
        info.extend(element(&[0x44, 0x89], &3000f64.to_be_bytes()));
        let mut body = element(&[0x15, 0x49, 0xA9, 0x66], &info);
        let mut video = element(&[0xD7], &[1]);
        video.extend(element(&[0x83], &[1]));
        video.extend(element(&[0x86], b"V_VP9"));
        let mut size = element(&[0xB0], &[0x07, 0x80]);
        size.extend(element(&[0xBA], &[0x04, 0x38]));
        video.extend(element(&[0xE0], &size));
        let mut audio = element(&[0xD7], &[2]);
        audio.extend(element(&[0x83], &[2]));
        audio.extend(element(&[0x86], b"A_OPUS"));
        let mut sound = element(&[0xB5], &48_000f32.to_be_bytes());
        sound.extend(element(&[0x9F], &[2]));
        audio.extend(element(&[0xE1], &sound));
        let mut tracks = element(&[0xAE], &video);
        tracks.extend(element(&[0xAE], &audio));
        body.extend(element(&[0x16, 0x54, 0xAE, 0x6B], &tracks));
        for timestamp in [0u8, 0x0B] {
            let mut cluster = element(&[0xE7], &[timestamp, 0xB8]);
            cluster.extend(element(&[0xA3], &[0x81, 0, 0, 0x80, 1, 2, 3]));
            body.extend(element(&[0x1F, 0x43, 0xB6, 0x75], &cluster));
        }
        bytes.extend(wide(&[0x18, 0x53, 0x80, 0x67], &body));
        bytes
    }

    #[test]
    fn a_webm_reads_as_its_elements_with_its_length_tracks_and_clusters_named() {
        let root = read_tiled(fields, &webm());
        assert_eq!(root.name, "WebM media");
        assert_eq!(root.value, "0:03 · V_VP9 1,920 × 1,080 · A_OPUS 48,000 Hz stereo");
        assert_eq!(names(&root), ["EBML", "Segment"]);
        assert_eq!(child(child(&root, "EBML"), "DocType").value, "“webm”");
        let segment = child(&root, "Segment");
        assert_eq!(names(segment), ["ID", "Size", "Info", "Tracks", "Cluster", "Cluster"]);
        let info = child(segment, "Info");
        assert_eq!(child(info, "TimestampScale").value, "1,000,000 ns");
        assert_eq!(child(info, "Duration").value, "0:03");
        assert_eq!(child(segment, "Tracks").value, "2 tracks");
        let cluster = &segment.children[5];
        assert_eq!(cluster.value, "0:03");
        assert_eq!(names(cluster), ["ID", "Size", "Timestamp", "Blocks"]);
    }

    /// Writes a Matroska file with `body` after an `Info` of a scale of 1 ms in a segment of unknown size.
    fn segment(body: &[u8]) -> Vec<u8> {
        let mut bytes = element(&[0x1A, 0x45, 0xDF, 0xA3], &element(&[0x42, 0x82], b"matroska"));
        let mut segment =
            element(&[0x15, 0x49, 0xA9, 0x66], &element(&[0x2A, 0xD7, 0xB1], &[0x0F, 0x42, 0x40]));
        segment.extend(body);
        bytes.extend([0x18, 0x53, 0x80, 0x67, 0xFF]);
        bytes.extend(segment);
        bytes
    }

    #[test]
    fn a_cluster_of_unknown_size_ends_at_the_first_element_that_it_may_not_hold() {
        let mut body = Vec::new();
        for timestamp in [0u8, 0x0B] {
            body.extend([0x1F, 0x43, 0xB6, 0x75, 0xFF]);
            body.extend(element(&[0xE7], &[timestamp, 0xB8]));
            body.extend(element(&[0xA3], &[0x81, 0, 0, 0x80, 1, 2, 3]));
            body.extend(element(&[0xEC], &[0; 3]));
            body.extend(element(&[0xA3], &[0x81, 0, 0x10, 0x80, 4]));
        }
        body.extend(element(&[0x1C, 0x53, 0xBB, 0x6B], &[0; 6]));
        let root = read_tiled(fields, &segment(&body));
        let segment = child(&root, "Segment");
        assert_eq!(names(segment), ["ID", "Size", "Info", "Cluster", "Cluster", "Cues"]);
        let cluster = &segment.children[4];
        assert_eq!(cluster.value, "0:03");
        assert_eq!(names(cluster), ["ID", "Size", "Timestamp", "Blocks"]);
        assert_eq!(cluster.range.end - cluster.range.start, 5 + 4 + 9 + 5 + 7);
    }

    #[test]
    fn a_cluster_reads_its_timestamp_after_a_crc_32_and_an_empty_timestamp_is_0() {
        let mut first = element(&[0xBF], &[1, 2, 3, 4]);
        first.extend(element(&[0xE7], &[0x2E, 0xE0]));
        first.extend(element(&[0xA3], &[0x81, 0, 0, 0x80, 1]));
        let mut body = element(&[0x1F, 0x43, 0xB6, 0x75], &first);
        let mut second = element(&[0xE7], &[]);
        second.extend(element(&[0xA3], &[0x81, 0, 0, 0x80, 1]));
        body.extend(element(&[0x1F, 0x43, 0xB6, 0x75], &second));
        let root = read_tiled(fields, &segment(&body));
        let segment = child(&root, "Segment");
        let first = &segment.children[3];
        assert_eq!(names(first), ["ID", "Size", "CRC-32", "Timestamp", "Blocks"]);
        assert_eq!(first.value, "0:12");
        let second = &segment.children[4];
        assert_eq!(names(second), ["ID", "Size", "Timestamp", "Blocks"]);
        assert_eq!(second.value, "0:00");
    }

    #[test]
    fn a_duration_takes_the_scale_of_its_info_even_where_the_scale_comes_after_it() {
        let mut info = element(&[0x44, 0x89], &3000f64.to_be_bytes());
        info.extend(element(&[0x2A, 0xD7, 0xB1], &[0x1E, 0x84, 0x80]));
        info.extend(element(&[0x56, 0xAA], &[0x01]));
        let mut bytes = element(&[0x1A, 0x45, 0xDF, 0xA3], &element(&[0x42, 0x82], b"matroska"));
        bytes
            .extend(element(&[0x18, 0x53, 0x80, 0x67], &element(&[0x15, 0x49, 0xA9, 0x66], &info)));
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "0:06");
        let info = child(child(&root, "Segment"), "Info");
        assert_eq!(info.value, "0:06");
        assert_eq!(child(info, "Duration").value, "0:06");
        assert_eq!(child(child(info, "Duration"), "Value").value, "0:06");
        assert_eq!(child(info, "CodecDelay").value, "1 ns");
    }

    #[test]
    fn an_ascii_string_escapes_bytes_past_ascii_and_a_utf_8_string_decodes_them() {
        let mut track = element(&[0x86], b"V_\xC3\xA9");
        track.extend(element(&[0x53, 0x6E], b"caf\xC3\xA9"));
        let mut bytes = element(&[0x1A, 0x45, 0xDF, 0xA3], &element(&[0x42, 0x82], b"matroska"));
        let tracks = element(&[0x16, 0x54, 0xAE, 0x6B], &element(&[0xAE], &track));
        bytes.extend(element(&[0x18, 0x53, 0x80, 0x67], &tracks));
        let root = read_tiled(fields, &bytes);
        let track = child(child(child(&root, "Segment"), "Tracks"), "TrackEntry");
        assert_eq!(child(track, "CodecID").value, "“V_\\xC3\\xA9”");
        assert_eq!(child(track, "Name").value, "“café”");
    }

    #[test]
    fn a_matroska_cut_anywhere_reads_its_elements_in_order_and_other_files_have_no_fields() {
        let bytes = webm();
        assert_cuts_tile(fields, &bytes);
        assert!(read(fields, b"OggS\0").is_none());
        assert_eq!(read_size(&[0xFF]), Some((u64::MAX, 1)));
        assert_eq!(read_size(&[0x40, 0x02]), Some((2, 2)));
        assert_eq!(read_id(&[0x1A, 0x45, 0xDF, 0xA3]), Some((EBML, 4)));
    }
}

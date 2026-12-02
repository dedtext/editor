//! The fields of the box tree of ISO base media files, such as MP4, M4A and QuickTime movies.

use std::ops::Range;

use super::{
    Encoding, MAX_FIELDS, MAX_READ, Order, Record, Source, coded, dimensions, hertz, hex, in_bytes,
    record_end, size, text, utc,
};
use crate::Field;
use crate::magic::clock;

/// The deepest that boxes nest before the walk stops going down.
const MAX_DEPTH: usize = 16;

/// The seconds from 1904, when the times of a movie start, to 1970.
const MAC_EPOCH: i64 = 2_082_844_800;

/// The types of box that a file of this format may start with.
///
/// A movie of QuickTime may start without `ftyp`, and a segment of DASH starts with `styp`, `sidx` or `moof`.
const FIRST: [&[u8; 4]; 10] =
    [b"ftyp", b"moov", b"mdat", b"wide", b"free", b"skip", b"pnot", b"styp", b"sidx", b"moof"];

/// The facts of a movie and its tracks that the walk has read so far.
#[derive(Default)]
struct Movie {
    /// The ticks in a second of the movie's durations.
    timescale: Option<u64>,
    seconds: Option<f64>,
    /// The handler of the track that the walk is in, such as `vide`.
    handler: Option<String>,
    /// The codec and the size or the rate of the track that the walk is in, such as `H.264 1,920 × 1,080`.
    track: Option<String>,
    tracks: Vec<String>,
    major: Option<String>,
    /// The keys of a QuickTime `meta` box under an `mdta` handler.
    ///
    /// The items of its `ilst` are typed by the index of a key.
    keys: Option<Vec<String>>,
    /// The object type in the `esds` of the current sample entry, and the audio object type for MPEG-4 audio.
    object: Option<(u64, Option<u64>)>,
    /// The channels in the `esds` of the current sample entry.
    channels: Option<u64>,
}

/// Reads the fields of the boxes of an ISO base media file.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    let head = source.head(0, 8);
    let kind: &[u8; 4] = head.get(4..8)?.try_into().ok()?;
    let size = Order::Big.u32(&head, 0)?;
    if !FIRST.contains(&kind) || (2..8).contains(&size) {
        return None;
    }
    let len = source.len;
    let mut movie = Movie::default();
    let children = boxes(source, 0..len, 0, &mut movie, "");
    let name = match movie.major.as_deref() {
        Some("qt  ") => "QuickTime movie",
        Some("M4A " | "M4B " | "M4P ") => "MPEG-4 audio",
        Some("avif" | "avis") => "AVIF image",
        Some("heic" | "heix" | "heim" | "heis" | "hevc" | "hevx" | "mif1" | "msf1") => "HEIF image",
        _ if matches!(kind, b"styp" | b"sidx" | b"moof") => "MPEG-4 media segment",
        _ => "MPEG-4 media",
    };
    let parts = movie.seconds.map(clock).into_iter().chain(movie.tracks.iter().cloned());
    let value = parts.collect::<Vec<_>>().join(" · ");
    Some(Field::new(name, value, 0..len).with(children))
}

/// Reads the boxes in `range` inside a box of `parent`, and the bytes past the last as one field.
fn boxes(
    source: &mut Source,
    range: Range<u64>,
    depth: usize,
    movie: &mut Movie,
    parent: &str,
) -> Vec<Field> {
    let mut fields = Vec::new();
    let mut at = range.start;
    while at + 8 <= range.end && fields.len() < MAX_FIELDS && source.room() {
        let Some(field) = one(source, at, range.end, depth, movie, parent) else { break };
        at = field.range.end;
        fields.push(field);
    }
    let name = if depth == 0 { "Trailing bytes" } else { "Data" };
    source.finish(fields, range, name)
}

/// Reads the box at `at` inside a box of `parent` that may not run past `limit`, or none where no box starts there.
///
/// The items of an `ilst` under an `mdta` handler are typed by the index of a key. A `wave` ends with a box of type 0.
/// So the children of both may have any type.
fn one(
    source: &mut Source,
    at: u64,
    limit: u64,
    depth: usize,
    movie: &mut Movie,
    parent: &str,
) -> Option<Field> {
    let head = source.read(at..(at + 32).min(limit))?;
    let code = Order::Big.u32(&head, 4)?;
    let printable = head.get(4..8)?.iter().all(|&b| b.is_ascii_graphic() || b == b' ' || b == 0xA9);
    let keyed = parent == "ilst" && movie.keys.is_some();
    let (kind, type_text) = match () {
        _ if keyed => (format!("key {code}"), format!("{} · key {code}", hex(u64::from(code), 4))),
        _ if printable => {
            let kind = fourcc(head.get(4..8)?);
            (kind.clone(), format!("“{kind}”"))
        }
        _ if parent == "ilst" || parent == "wave" => {
            (hex(u64::from(code), 4), hex(u64::from(code), 4))
        }
        _ => return None,
    };
    let mut record = Record::new(&head, at, Order::Big);
    let size = record.number("size", 4, |n| match n {
        0 => "0 · to the end".into(),
        1 => "1 · 64-bit".into(),
        n => in_bytes(n),
    })?;
    record.raw("type", 4, type_text);
    let size = match size {
        0 => limit - at,
        1 => record.number("largesize", 8, in_bytes)?,
        size => size,
    };
    if kind == "uuid" {
        let usertype =
            record.ahead(0, 16).map(|id| id.iter().map(|b| format!("{b:02x}")).collect::<String>());
        record.raw(("usertype", "Extended type"), 16, usertype.unwrap_or_default());
    }
    let mut children = record.fields;
    let start = record_end(&children, at);
    if size < start - at {
        return None;
    }
    let content = start..at.saturating_add(size).min(limit);
    let (value, members) = match parent {
        "ilst" if depth + 1 < MAX_DEPTH => {
            let key =
                keyed.then(|| movie.keys.as_ref()?.get(code.checked_sub(1)? as usize).cloned());
            let key = key.flatten().map(|key| format!("“{key}”"));
            (key, boxes(source, content.clone(), depth + 1, movie, "item"))
        }
        _ => contents(source, &kind, content.clone(), depth, movie, parent),
    };
    children.extend(members);
    let name = if kind == "mdat" { "Media data" } else { "Data" };
    let children = source.finish(children, at..content.end, name);
    let value = value.unwrap_or_else(|| in_bytes(content.end - at));
    let label = match (parent, code) {
        ("ilst", _) => "Item",
        ("wave", 0) => "Terminator",
        _ => label(&kind),
    };
    Some(Field::new(kind, value, at..content.end).labeled(label).with(children))
}

/// Reads the fields inside a box of `kind` inside a box of `parent`, and the value that names the box where it has one.
fn contents(
    source: &mut Source,
    kind: &str,
    content: Range<u64>,
    depth: usize,
    movie: &mut Movie,
    parent: &str,
) -> (Option<String>, Vec<Field>) {
    let deeper = depth + 1 < MAX_DEPTH;
    match kind {
        "moov" | "mdia" | "minf" | "stbl" | "udta" | "edts" | "dinf" | "mvex" | "moof" | "traf"
        | "mfra" | "tref" | "ilst" | "sinf" | "schi" | "gmhd" | "wave" | "tapt" | "iprp"
        | "ipco"
            if deeper =>
        {
            (None, boxes(source, content, depth + 1, movie, kind))
        }
        "trak" if deeper => {
            movie.handler = None;
            movie.track = None;
            let fields = boxes(source, content, depth + 1, movie, kind);
            let track = movie.track.take();
            movie.tracks.extend(track.clone());
            (track, fields)
        }
        "meta" if deeper => {
            // A QuickTime `meta` is a plain container, while an ISO one starts with a version and flags.
            let plain = source.has(content.start + 4, b"hdlr");
            let mut fields = Vec::new();
            let mut inner = content.start;
            if !plain && content.end - content.start >= 4 {
                fields.extend(full_box(&source.head(inner, 4), inner, &[]).0.fields);
                inner += 4;
            }
            let outer = movie.keys.take();
            if source.has(inner + 4, b"hdlr") && source.has(inner + 16, b"mdta") {
                movie.keys = Some(Vec::new());
            }
            fields.extend(boxes(source, inner..content.end, depth + 1, movie, kind));
            movie.keys = outer;
            (None, fields)
        }
        "dref" | "iinf" | "iref" if deeper => {
            let bytes = source.head(content.start, 8.min(content.end - content.start));
            let (mut record, version) = full_box(&bytes, content.start, &[]);
            match kind {
                "dref" => record.count(("entry_count", "Entries"), 4),
                "iinf" if version == 0 => record.count(("entry_count", "Entries"), 2),
                "iinf" => record.count(("entry_count", "Entries"), 4),
                _ => None,
            };
            let inner = record.offset().min(content.end);
            let mut fields = record.fields;
            fields.extend(boxes(source, inner..content.end, depth + 1, movie, kind));
            (None, fields)
        }
        "stts" | "ctts" | "stss" | "stsc" | "stsz" | "stz2" | "stco" | "co64" | "elst" | "vmhd"
        | "smhd" | "mfhd" | "tfhd" | "tfdt" | "trex" | "trun" | "sidx" | "pitm" | "iloc" => {
            let bytes = source.head(content.start, (content.end - content.start).min(MAX_READ));
            (None, table(kind, &bytes, content))
        }
        "mehd" => {
            let bytes = source.head(content.start, (content.end - content.start).min(MAX_READ));
            (None, fragment_duration(&bytes, content.start, movie))
        }
        "esds" => {
            let bytes = source.head(content.start, (content.end - content.start).min(MAX_READ));
            let mut fields = full_box(&bytes, content.start, &[]).0.fields;
            let rest = bytes.get(4..).unwrap_or_default();
            fields.extend(descriptors(rest, content.start + 4, 0, movie));
            (None, fields)
        }
        "keys" => {
            let bytes = source.head(content.start, (content.end - content.start).min(MAX_READ));
            (None, keys(&bytes, content.start, movie))
        }
        "data" | "mean" | "name" if parent == "item" => {
            let bytes = source.head(content.start, (content.end - content.start).min(MAX_READ));
            item_data(kind, &bytes, content)
        }
        "ftyp" | "styp" | "mvhd" | "tkhd" | "mdhd" | "hdlr" | "stsd" => {
            let bytes = source.head(content.start, (content.end - content.start).min(MAX_READ));
            let at = content.start;
            match kind {
                "ftyp" => file_type(&bytes, at, Some(movie)),
                "styp" => file_type(&bytes, at, None),
                "mvhd" => movie_header(&bytes, at, movie),
                "tkhd" => track_header(&bytes, at, movie),
                "mdhd" => media_header(&bytes, at),
                "hdlr" => handler(&bytes, at, movie),
                _ if deeper => descriptions(source, &bytes, content, depth, movie),
                _ => (None, Vec::new()),
            }
        }
        _ => (None, Vec::new()),
    }
}

/// Names a type of box in words, such as `Movie header` for `mvhd`.
fn label(kind: &str) -> &'static str {
    match kind {
        "ftyp" => "File type",
        "styp" => "Segment type",
        "moov" => "Movie",
        "mvhd" => "Movie header",
        "trak" => "Track",
        "tkhd" => "Track header",
        "tref" => "Track references",
        "mdia" => "Media",
        "mdhd" => "Media header",
        "hdlr" => "Handler",
        "minf" => "Media information",
        "vmhd" => "Video media header",
        "smhd" => "Sound media header",
        "gmhd" => "Base media header",
        "dinf" => "Data information",
        "dref" => "Data references",
        "stbl" => "Sample table",
        "stsd" => "Sample descriptions",
        "stts" => "Time to sample",
        "ctts" => "Composition offsets",
        "stss" => "Sync samples",
        "stsc" => "Sample to chunk",
        "stsz" | "stz2" => "Sample sizes",
        "stco" | "co64" => "Chunk offsets",
        "sgpd" => "Sample group descriptions",
        "sbgp" => "Sample to group",
        "sdtp" => "Sample dependencies",
        "cslg" => "Composition shift",
        "tapt" => "Aperture modes",
        "edts" => "Edits",
        "elst" => "Edit list",
        "mdat" => "Media data",
        "free" | "skip" => "Free space",
        "wide" => "Padding",
        "keys" => "Keys",
        "data" => "Value",
        "wave" => "Sound extensions",
        "frma" => "Original format",
        "chan" => "Channel layout",
        "udta" => "User data",
        "meta" => "Metadata",
        "ilst" => "Item list",
        "mvex" => "Movie extends",
        "moof" => "Movie fragment",
        "mfhd" => "Movie fragment header",
        "traf" => "Track fragment",
        "tfhd" => "Track fragment header",
        "trun" => "Track run",
        "sidx" => "Segment index",
        "mfra" => "Fragment random access",
        "mehd" => "Movie extends header",
        "avcC" => "AVC configuration",
        "hvcC" => "HEVC configuration",
        "av1C" => "AV1 configuration",
        "vpcC" => "VP configuration",
        "esds" => "Elementary stream descriptor",
        "dOps" => "Opus configuration",
        "pasp" => "Pixel aspect ratio",
        "colr" => "Color",
        "btrt" => "Bit rate",
        "uuid" => "Extension",
        "iinf" => "Item information",
        "iloc" => "Item locations",
        "iref" => "Item references",
        "pitm" => "Primary item",
        "iprp" => "Item properties",
        "ipco" => "Item property container",
        "tfdt" => "Decode time",
        "trex" => "Track extends",
        _ => "",
    }
}

/// Reads the version and the flags of a full box, and returns the record of the bytes after them and the version.
///
/// `names` names the flags.
fn full_box<'a>(bytes: &'a [u8], at: u64, names: &[(u64, &str)]) -> (Record<'a>, u64) {
    let mut record = Record::new(bytes, at, Order::Big);
    let version = record.count("version", 1).unwrap_or_default();
    record.flags("flags", 3, names);
    // The fields of a box that is cut off inside its flags would start past its end.
    record.skip(4 - (record.offset() - at) as usize);
    (record, version)
}

/// Divides `duration` by the `timescale` that it counts in.
fn seconds(timescale: Option<u64>, duration: Option<u64>) -> Option<f64> {
    let timescale = timescale.filter(|&scale| scale > 0)?;
    Some(duration? as f64 / timescale as f64)
}

/// Writes a time of a movie in seconds since 1904.
fn mac_time(n: u64) -> String {
    match n {
        0 => "none".into(),
        n => utc(i64::try_from(n).unwrap_or(i64::MAX).saturating_sub(MAC_EPOCH)),
    }
}

/// Writes a duration in ticks of `timescale` with its length, such as `9,216,000 · 3:12`.
fn ticks(n: u64, timescale: Option<u64>) -> String {
    match timescale.filter(|&scale| scale > 0) {
        Some(_) if n == u64::MAX || n == u64::from(u32::MAX) => format!("{} · unknown", size(n)),
        Some(scale) => format!("{} · {}", size(n), clock(n as f64 / scale as f64)),
        None => size(n),
    }
}

/// Writes a fixed-point number of `bits` fractional bits, such as `1.0`.
fn fixed(n: u64, bits: u32) -> String {
    decimal(n as f64 / f64::from(1u32 << bits))
}

/// Splits an `ftyp` box into its brands.
///
/// A `styp` has the same fields, but its brand does not name the file, so it is read with no `movie`.
fn file_type(bytes: &[u8], at: u64, movie: Option<&mut Movie>) -> (Option<String>, Vec<Field>) {
    let mut record = Record::new(bytes, at, Order::Big);
    let major = bytes.get(..4).map(|brand| text(brand, Encoding::Ascii));
    record.raw(
        ("major_brand", "Major brand"),
        4,
        format!("“{}”", major.clone().unwrap_or_default()),
    );
    // QuickTime gives its minor version as a date in BCD, such as 0x20050300.
    match major.as_deref() {
        Some("qt  ") => record.address(("minor_version", "Minor version"), 4),
        _ => record.count(("minor_version", "Minor version"), 4),
    };
    let brands: Vec<String> = bytes
        .get(8..)
        .unwrap_or_default()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| text(b, Encoding::Ascii))
        .collect();
    if !brands.is_empty() {
        let value = brands.iter().map(|brand| brand.trim_end()).collect::<Vec<_>>().join(", ");
        record.raw(("compatible_brands", "Compatible brands"), 4 * brands.len(), value);
    }
    if let Some(movie) = movie {
        movie.major = major.clone();
    }
    (major.map(|major| major.trim_end().to_string()), record.fields)
}

/// Splits an `mvhd` box into fields, and keeps the movie's time scale and length.
fn movie_header(bytes: &[u8], at: u64, movie: &mut Movie) -> (Option<String>, Vec<Field>) {
    let (mut record, version) = full_box(bytes, at, &[]);
    let wide = if version == 1 { 8 } else { 4 };
    record.number(("creation_time", "Created"), wide, mac_time);
    record.number(("modification_time", "Modified"), wide, mac_time);
    let timescale =
        record.number(("timescale", "Time scale"), 4, |n| format!("{} per second", size(n)));
    let duration = record.number(("duration", "Duration"), wide, |n| ticks(n, timescale));
    record.number(("rate", "Rate"), 4, |n| signed_fixed(n, 4, 16));
    record.number(("volume", "Volume"), 2, |n| signed_fixed(n, 2, 8));
    record.raw("reserved", 10, "");
    record.raw(("matrix", "Matrix"), 36, "");
    record.raw("pre_defined", 24, "");
    record.count(("next_track_ID", "Next track"), 4);
    movie.timescale = timescale;
    let duration = duration.filter(|&d| d != 0 && d != u64::from(u32::MAX) && d != u64::MAX);
    movie.seconds = seconds(timescale, duration);
    (movie.seconds.map(clock), record.fields)
}

/// Splits an `mehd` box into fields, and keeps the length of a fragmented movie whose `mvhd` does not give it.
fn fragment_duration(bytes: &[u8], at: u64, movie: &mut Movie) -> Vec<Field> {
    let (mut record, version) = full_box(bytes, at, &[]);
    let wide = if version == 1 { 8 } else { 4 };
    let duration =
        record.number(("fragment_duration", "Duration"), wide, |n| ticks(n, movie.timescale));
    let all_ones = u64::MAX >> (64 - 8 * wide);
    let duration = duration.filter(|&d| d != 0 && d != all_ones);
    movie.seconds = movie.seconds.or_else(|| seconds(movie.timescale, duration));
    record.fields
}

/// Splits a `tkhd` box into fields.
fn track_header(bytes: &[u8], at: u64, movie: &Movie) -> (Option<String>, Vec<Field>) {
    let quicktime = movie.major.as_deref().is_none_or(|major| major == "qt  ");
    let eighth = if quicktime { "in poster" } else { "size is aspect ratio" };
    let names = [(1, "enabled"), (2, "in movie"), (4, "in preview"), (8, eighth)];
    let (mut record, version) = full_box(bytes, at, &names);
    let wide = if version == 1 { 8 } else { 4 };
    record.number(("creation_time", "Created"), wide, mac_time);
    record.number(("modification_time", "Modified"), wide, mac_time);
    let track = record.count(("track_ID", "Track"), 4);
    record.raw("reserved", 4, "");
    record.number(("duration", "Duration"), wide, |n| ticks(n, movie.timescale));
    record.raw("reserved", 8, "");
    record.number(("layer", "Layer"), 2, |n| (n as u16 as i16).to_string());
    record.number(("alternate_group", "Alternate group"), 2, |n| (n as u16 as i16).to_string());
    record.number(("volume", "Volume"), 2, |n| signed_fixed(n, 2, 8));
    record.raw("reserved", 2, "");
    record.raw(("matrix", "Matrix"), 36, "");
    let width = record.number(("width", "Width"), 4, |n| size(n >> 16));
    let height = record.number(("height", "Height"), 4, |n| size(n >> 16));
    let value = match width.zip(height) {
        Some((width, height)) if width > 0 => dimensions(width >> 16, height >> 16),
        _ => track.map(|track| format!("track {track}")).unwrap_or_default(),
    };
    (Some(value), record.fields)
}

/// Splits an `mdhd` box into fields.
fn media_header(bytes: &[u8], at: u64) -> (Option<String>, Vec<Field>) {
    let (mut record, version) = full_box(bytes, at, &[]);
    let wide = if version == 1 { 8 } else { 4 };
    record.number(("creation_time", "Created"), wide, mac_time);
    record.number(("modification_time", "Modified"), wide, mac_time);
    let timescale =
        record.number(("timescale", "Time scale"), 4, |n| format!("{} per second", size(n)));
    let duration = record.number(("duration", "Duration"), wide, |n| ticks(n, timescale));
    record.number(("language", "Language"), 2, language);
    record.raw("pre_defined", 2, "");
    let all_ones = if version == 1 { u64::MAX } else { u64::from(u32::MAX) };
    let duration = duration.filter(|&d| d != all_ones);
    (seconds(timescale, duration).map(clock), record.fields)
}

/// Writes the language of an `mdhd` box.
///
/// QuickTime gives a Macintosh language code below 0x400, where 0 is English, and 0x7FFF where the language is not
/// given. Every other value packs three letters of ISO 639-2/T in five bits each.
fn language(n: u64) -> String {
    let letters = [n >> 10 & 0x1F, n >> 5 & 0x1F, n & 0x1F];
    match n {
        0 => "Macintosh code 0 · English".into(),
        1..0x400 => format!("Macintosh code {n}"),
        0x7FFF => "unspecified".into(),
        _ if n < 0x8000 && letters.iter().all(|letter| (1..=26).contains(letter)) => {
            let code: String = letters.iter().map(|&c| char::from(0x60 + c as u8)).collect();
            format!("“{code}”")
        }
        _ => hex(n, 2),
    }
}

/// Splits an `hdlr` box into fields, and keeps the handler of the track.
fn handler(bytes: &[u8], at: u64, movie: &mut Movie) -> (Option<String>, Vec<Field>) {
    let (mut record, _) = full_box(bytes, at, &[]);
    // QuickTime puts a component type of `mhlr` or `dhlr` where ISO has a `pre_defined` of 0.
    let component = bytes.get(4..8).filter(|component| component.iter().any(|&b| b != 0));
    let component = component.map(fourcc);
    match &component {
        Some(component) => {
            let words = match component.as_str() {
                "mhlr" => " · media handler",
                "dhlr" => " · data handler",
                _ => "",
            };
            record.raw(("component_type", "Component type"), 4, format!("“{component}”{words}"))
        }
        None => record.raw("pre_defined", 4, ""),
    };
    let kind = bytes.get(8..12).map(fourcc).unwrap_or_default();
    let words = handler_name(&kind);
    let value =
        if words.is_empty() { format!("“{kind}”") } else { format!("“{kind}” · {words}") };
    record.raw(("handler_type", "Handler"), 4, value);
    if component.is_some() {
        let maker = bytes.get(12..16).map(fourcc).unwrap_or_default();
        record.raw(("component_manufacturer", "Manufacturer"), 4, format!("“{maker}”"));
        record.address(("component_flags", "Component flags"), 4);
        record.address(("component_flags_mask", "Component flags mask"), 4);
    } else {
        record.raw("reserved", 12, "");
    }
    let name = bytes.get(24..).unwrap_or_default();
    if !name.is_empty() {
        // QuickTime gives the name as a Pascal string, and ISO as UTF-8 that ends at a NUL. The text of a Pascal
        // string is in a Macintosh encoding, so only its ASCII is read.
        let text = match name.first() {
            Some(&n) if usize::from(n) + 1 == name.len() => text(&name[1..], Encoding::Ascii),
            _ => text(name.split(|&b| b == 0).next().unwrap_or_default(), Encoding::Utf8),
        };
        record.raw("name", name.len(), format!("“{text}”"));
    }
    let data = component.as_deref() == Some("dhlr");
    if movie.handler.is_none() && !data && kind != "dhlr" && kind != "alis" && kind != "url " {
        movie.handler = Some(kind.clone());
    }
    (Some(if words.is_empty() { kind } else { words.into() }), record.fields)
}

/// Looks up the words for the handler of a track.
fn handler_name(kind: &str) -> &'static str {
    match kind {
        "vide" => "video",
        "soun" => "sound",
        "text" | "sbtl" | "subt" => "subtitles",
        "hint" => "hint",
        "meta" | "mdir" => "metadata",
        "tmcd" => "timecode",
        "pict" => "picture",
        _ => "",
    }
}

/// Splits an `stsd` box into its sample entries.
fn descriptions(
    source: &mut Source,
    bytes: &[u8],
    content: Range<u64>,
    depth: usize,
    movie: &mut Movie,
) -> (Option<String>, Vec<Field>) {
    let at = content.start;
    let (mut record, version) = full_box(bytes, at, &[]);
    let count = record.count(("entry_count", "Entries"), 4).unwrap_or_default();
    // QuickTime extends a sound description of version 1 or 2 only under a `stsd` of version 0.
    let quicktime = version == 0;
    let mut fields = record.fields;
    let mut inner = at + 8;
    let mut first = None;
    for _ in 0..count.min(MAX_FIELDS as u64) {
        if inner + 8 > content.end || !source.room() {
            break;
        }
        let Some(entry) = entry(source, inner, content.end, depth, quicktime, movie) else {
            break;
        };
        inner = entry.range.end;
        first = first.or_else(|| Some(entry.value.clone()));
        fields.push(entry);
    }
    if movie.track.is_none() {
        movie.track = first.clone();
    }
    (first, fields)
}

/// Reads a sample entry of an `stsd` box.
///
/// The fields depend on the handler of the track, and on whether the entry may have QuickTime's extensions.
fn entry(
    source: &mut Source,
    at: u64,
    limit: u64,
    depth: usize,
    quicktime: bool,
    movie: &mut Movie,
) -> Option<Field> {
    let head = source.head(at, 8);
    let size = u64::from(Order::Big.u32(&head, 0)?);
    let end = at.saturating_add(size).min(limit);
    if size < 8 {
        return None;
    }
    let bytes = source.head(at, (end - at).min(MAX_READ));
    let format = text(bytes.get(4..8)?, Encoding::Ascii);
    let mut record = Record::new(&bytes, at, Order::Big);
    record.number("size", 4, in_bytes);
    record.raw(
        ("format", "Codec"),
        4,
        codec(&format).map_or(format!("“{format}”"), |name| format!("“{format}” · {name}")),
    );
    record.raw("reserved", 6, "");
    record.count(("data_reference_index", "Data reference"), 2);
    let (detail, audio) = match movie.handler.as_deref() {
        Some("vide" | "pict" | "auxv") => (video(&mut record), None),
        Some("soun") => (None, sound(&mut record, quicktime)),
        _ => (None, None),
    };
    let mut children = record.fields;
    let start = record_end(&children, at);
    (movie.object, movie.channels) = (None, None);
    // An entry of another handler may have fields of its own before its boxes, such as those of `tx3g`, so its bytes
    // past the common fields stay one span unless its format has none.
    let plain = detail.is_some() || audio.is_some() || matches!(format.as_str(), "wvtt" | "urim");
    if start < end && depth + 1 < MAX_DEPTH && plain {
        children.extend(boxes(source, start..end, depth + 1, movie, format.trim_end()));
    }
    // The codec of an MPEG-4 sample entry is the object type of its `esds`, which may be MP3 or MPEG-2 video.
    let name = match format.as_str() {
        "mp4a" | "mp4v" | "mp4s" => {
            movie.object.take().and_then(|(object, audio)| match (object, audio) {
                (0x40, Some(1..=7 | 17 | 19..=23 | 29 | 39 | 42)) | (0x66..=0x68, _) => Some("AAC"),
                (object, _) => object_type(object),
            })
        }
        format => codec(format),
    };
    let name = name.unwrap_or(format.trim_end());
    let detail = detail.or_else(|| {
        let (rate, channels) = audio?;
        // The entry has 16 bits for a rate and often 2 for the channels, so the configuration of the codec wins.
        let config = |at| Order::Big.u32(&bytes, at).map(u64::from);
        let rate = match (format.as_str(), bytes.get(40..44)) {
            ("alac", Some(b"alac")) => config(68),
            ("fLaC", Some(b"dfLa")) => config(62).map(|word| word >> 12),
            _ => None,
        }
        .or(rate);
        let channels = crate::magic::channels(movie.channels.unwrap_or(channels));
        let rate = rate.filter(|&rate| rate > 0).map(|rate| hertz(rate) + " ");
        Some(rate.unwrap_or_default() + &channels)
    });
    let value = detail.map_or_else(|| name.to_string(), |detail| format!("{name} {detail}"));
    let children = source.finish(children, at..end, "Data");
    Some(Field::new(format.trim_end(), value, at..end).labeled("Sample entry").with(children))
}

/// Reads the fields of a visual sample entry after the common ones, and gives its size.
fn video(record: &mut Record) -> Option<String> {
    record.raw("pre_defined", 2, "")?;
    record.raw("reserved", 2, "")?;
    record.raw("pre_defined", 12, "")?;
    let width = record.count(("width", "Width"), 2)?;
    let height = record.count(("height", "Height"), 2)?;
    record.number(("horizresolution", "Horizontal resolution"), 4, |n| {
        format!("{} dpi", fixed(n, 16))
    });
    record
        .number(("vertresolution", "Vertical resolution"), 4, |n| format!("{} dpi", fixed(n, 16)));
    record.raw("reserved", 4, "");
    record.count(("frame_count", "Frames per sample"), 2);
    let name = record.ahead(0, 32).map(|name| {
        let count = usize::from(name[0]).min(31);
        // The name is in a Macintosh encoding, so only its ASCII is read.
        text(&name[1..1 + count], Encoding::Ascii)
    });
    record.raw(("compressorname", "Compressor"), 32, format!("“{}”", name.unwrap_or_default()));
    record.count(("depth", "Depth"), 2);
    record.raw("pre_defined", 2, "");
    Some(dimensions(width, height))
}

/// Reads the fields of an audio sample entry after the common ones, and gives its channels and rate.
///
/// A QuickTime sound description of version 2 keeps the rate and the channels past the fields of version 0. Those
/// fields are then constants.
fn sound(record: &mut Record, quicktime: bool) -> Option<(Option<u64>, u64)> {
    let version = record.count(("version", "Version"), 2)?;
    record.raw("revision_level", 2, "")?;
    record.raw("vendor", 4, "")?;
    let channels = record.count(("channelcount", "Channels"), 2)?;
    record.count(("samplesize", "Bits per sample"), 2);
    record.raw("pre_defined", 2, "");
    record.raw("reserved", 2, "");
    let rate = record.number(("samplerate", "Sample rate"), 4, |n| hertz(n >> 16));
    Some(match (quicktime, version) {
        (true, 1) => {
            record.count(("samplesPerPacket", "Frames per packet"), 4);
            record.count(("bytesPerPacket", "Bytes per packet"), 4);
            record.count(("bytesPerFrame", "Bytes per frame"), 4);
            record.count(("bytesPerSample", "Bytes per sample"), 4);
            (rate.map(|rate| rate >> 16), channels)
        }
        (true, 2) => {
            record.number(("sizeOfStructOnly", "Description size"), 4, in_bytes);
            let rate = record.number(("audioSampleRate", "Sample rate"), 8, |n| {
                let rate = f64::from_bits(n);
                match rate.fract() == 0.0 && (0.0..1e12).contains(&rate) {
                    true => hertz(rate as u64),
                    false => format!("{rate} Hz"),
                }
            });
            let channels = record.count(("numAudioChannels", "Channels"), 4);
            record.raw(("always7F000000", "Reserved"), 4, "");
            record.count(("constBitsPerChannel", "Bits per channel"), 4);
            record.address(("formatSpecificFlags", "Format flags"), 4);
            record.count(("constBytesPerAudioPacket", "Bytes per packet"), 4);
            record.count(("constLPCMFramesPerAudioPacket", "Frames per packet"), 4);
            let rate = rate.map(f64::from_bits).filter(|rate| rate.is_finite() && *rate >= 0.0);
            (rate.map(|rate| rate.round() as u64), channels?)
        }
        _ => (rate.map(|rate| rate >> 16), channels),
    })
}

/// Splits a full box of a table or of a fragment into fields and one span of entries.
///
/// The span runs from the end of the fields to the end of the box at most, even where `bytes` stop sooner.
fn table(kind: &str, bytes: &[u8], content: Range<u64>) -> Vec<Field> {
    let at = content.start;
    let names: &[(u64, &str)] = match kind {
        "tfhd" => &[
            (0x1, "base data offset"),
            (0x2, "sample description index"),
            (0x8, "default duration"),
            (0x10, "default size"),
            (0x20, "default flags"),
            (0x1_0000, "duration is empty"),
            (0x2_0000, "base is moof"),
        ],
        "trun" => &[
            (0x1, "data offset"),
            (0x4, "first sample flags"),
            (0x100, "durations"),
            (0x200, "sizes"),
            (0x400, "flags"),
            (0x800, "composition offsets"),
        ],
        _ => &[],
    };
    let (mut record, version) = full_box(bytes, at, names);
    let flags = bytes
        .get(1..4)
        .map_or(0, |flags| flags.iter().fold(0u64, |sum, &b| sum << 8 | u64::from(b)));
    let wide = if version == 1 { 8 } else { 4 };
    let entries = |record: &mut Record, count: u64, width: u64| {
        let start = record.offset();
        let span = count.saturating_mul(width).min(content.end.saturating_sub(start));
        if span > 0 {
            let value = format!("{} × {}", size(count), in_bytes(width));
            record
                .fields
                .push(Field::new("entries", value, start..start + span).labeled("Entries"));
        }
    };
    let count = |record: &mut Record| record.count(("entry_count", "Entries"), 4);
    match kind {
        "stts" | "ctts" => {
            let n = count(&mut record).unwrap_or_default();
            entries(&mut record, n, 8);
        }
        "stss" | "stco" => {
            let n = count(&mut record).unwrap_or_default();
            entries(&mut record, n, 4);
        }
        "co64" => {
            let n = count(&mut record).unwrap_or_default();
            entries(&mut record, n, 8);
        }
        "stsc" => {
            let n = count(&mut record).unwrap_or_default();
            entries(&mut record, n, 12);
        }
        "elst" => {
            let n = count(&mut record).unwrap_or_default();
            entries(&mut record, n, if version == 1 { 20 } else { 12 });
        }
        "stsz" => {
            let each = record.number(("sample_size", "Sample size"), 4, |n| match n {
                0 => "0 · each its own".into(),
                n => in_bytes(n),
            });
            let n = record.count(("sample_count", "Samples"), 4).unwrap_or_default();
            if each == Some(0) {
                entries(&mut record, n, 4);
            }
        }
        "stz2" => {
            record.raw("reserved", 3, "");
            let bits = record.count(("field_size", "Bits per size"), 1).unwrap_or_default();
            let n = record.count(("sample_count", "Samples"), 4).unwrap_or_default();
            // The sizes pack `bits` bits each, and the last byte is padded where they end inside it.
            let start = record.offset();
            let span = n.saturating_mul(bits).div_ceil(8).min(content.end.saturating_sub(start));
            if span > 0 {
                let value = format!("{} × {bits} bits", size(n));
                record
                    .fields
                    .push(Field::new("entries", value, start..start + span).labeled("Entries"));
            }
        }
        "vmhd" => {
            record.count(("graphicsmode", "Graphics mode"), 2);
            record.raw(("opcolor", "Color"), 6, "");
        }
        "smhd" => {
            record.number(("balance", "Balance"), 2, |n| signed_fixed(n, 2, 8));
            record.raw("reserved", 2, "");
        }
        "mfhd" => {
            record.count(("sequence_number", "Sequence"), 4);
        }
        "tfhd" => {
            record.count(("track_ID", "Track"), 4);
            if flags & 0x1 != 0 {
                record.address(("base_data_offset", "Base data offset"), 8);
            }
            if flags & 0x2 != 0 {
                record.count(("sample_description_index", "Sample description"), 4);
            }
            if flags & 0x8 != 0 {
                record.count(("default_sample_duration", "Default duration"), 4);
            }
            if flags & 0x10 != 0 {
                record.number(("default_sample_size", "Default size"), 4, in_bytes);
            }
            if flags & 0x20 != 0 {
                record.address(("default_sample_flags", "Default flags"), 4);
            }
        }
        "tfdt" => {
            record.count(("baseMediaDecodeTime", "Decode time"), wide);
        }
        "trex" => {
            record.count(("track_ID", "Track"), 4);
            record.count(("default_sample_description_index", "Sample description"), 4);
            record.count(("default_sample_duration", "Default duration"), 4);
            record.number(("default_sample_size", "Default size"), 4, in_bytes);
            record.address(("default_sample_flags", "Default flags"), 4);
        }
        "trun" => {
            let n = record.count(("sample_count", "Samples"), 4).unwrap_or_default();
            if flags & 0x1 != 0 {
                record.number(("data_offset", "Data offset"), 4, |n| (n as u32 as i32).to_string());
            }
            if flags & 0x4 != 0 {
                record.address(("first_sample_flags", "First sample flags"), 4);
            }
            // Each sample has a field of 4 bytes for each of the bits 0x100, 0x200, 0x400 and 0x800 that is set.
            let width = 4 * u64::from((flags & 0xF00).count_ones());
            entries(&mut record, n, width);
        }
        "sidx" => {
            record.count(("reference_ID", "Reference"), 4);
            let timescale = record
                .number(("timescale", "Time scale"), 4, |n| format!("{} per second", size(n)));
            record.number(("earliest_presentation_time", "Earliest time"), wide, |n| {
                ticks(n, timescale)
            });
            record.number(("first_offset", "First offset"), wide, in_bytes);
            record.raw("reserved", 2, "");
            let n = record.count(("reference_count", "References"), 2).unwrap_or_default();
            entries(&mut record, n, 12);
        }
        "pitm" => {
            record.count(("item_ID", "Item"), if version == 0 { 2 } else { 4 });
        }
        "iloc" => locations(&mut record, version, content.end),
        _ => {}
    }
    record.fields
}

/// Reads the items and the extents of an `iloc` box after the version and the flags.
fn locations(record: &mut Record, version: u64, end: u64) {
    let Some(sizes) = record.number(("offset_size", "Offset and length sizes"), 1, |n| {
        format!("{} · {}", n >> 4, n & 0xF)
    }) else {
        return;
    };
    let Some(more) = record.number(("base_offset_size", "Base offset and index sizes"), 1, |n| {
        format!("{} · {}", n >> 4, n & 0xF)
    }) else {
        return;
    };
    let (offset_size, length_size) = ((sizes >> 4) as usize, (sizes & 0xF) as usize);
    let base_size = (more >> 4) as usize;
    let index_size = if version == 0 { 0 } else { (more & 0xF) as usize };
    let wide = if version < 2 { 2 } else { 4 };
    let count = record.count(("item_count", "Items"), wide).unwrap_or_default();
    let widths = [offset_size, length_size, base_size, index_size];
    // A size other than 0, 4 or 8 bytes is not defined, so the items after it are not read.
    if widths.iter().any(|width| !matches!(width, 0 | 4 | 8)) {
        return;
    }
    let number = |record: &mut Record, name: (&str, &str), width: usize| match width {
        0 => Some(0),
        width => record.count(name, width),
    };
    for _ in 0..count.min(MAX_FIELDS as u64) {
        if record.offset() >= end {
            break;
        }
        let mark = record.fields.len();
        let Some(item) = record.count(("item_ID", "Item"), wide) else { break };
        if version > 0 && record.code(("construction_method", "Construction"), 2, method).is_none()
        {
            break;
        }
        let read = record.count(("data_reference_index", "Data reference"), 2).is_some()
            && number(record, ("base_offset", "Base offset"), base_size).is_some();
        let Some(extents) = read.then(|| record.count(("extent_count", "Extents"), 2)).flatten()
        else {
            break;
        };
        for _ in 0..extents {
            let extent = record.fields.len();
            let read = number(record, ("extent_index", "Index"), index_size).is_some()
                && number(record, ("extent_offset", "Offset"), offset_size).is_some()
                && number(record, ("extent_length", "Length"), length_size).is_some();
            if !read {
                break;
            }
            record.group(extent, "extent", "");
        }
        record.group(mark, format!("item {item}").as_str(), "");
    }
}

/// Looks up the words for the construction method of an item's location.
fn method(n: u64) -> Option<&'static str> {
    Some(match n & 0xF {
        0 => "file offset",
        1 => "idat offset",
        2 => "item offset",
        _ => return None,
    })
}

/// Writes `value` with 1 to 3 decimals, such as `1.0` or `0.75`.
fn decimal(value: f64) -> String {
    format!("{:?}", (value * 1000.0).round() / 1000.0)
}

/// Writes a signed fixed-point number of `width` bytes and `bits` fractional bits, such as `-1.0`.
fn signed_fixed(n: u64, width: usize, bits: u32) -> String {
    let shift = 64 - 8 * width as u32;
    decimal(((n << shift) as i64 >> shift) as f64 / f64::from(1u32 << bits))
}

/// The deepest that the descriptors of an `esds` nest before the walk stops going down.
const MAX_DESCRIPTOR_DEPTH: usize = 4;

/// Reads the descriptors of MPEG-4 Systems in `bytes` from the offset `at`.
fn descriptors(bytes: &[u8], at: u64, depth: usize, movie: &mut Movie) -> Vec<Field> {
    let mut fields = Vec::new();
    let mut offset = 0;
    while offset + 2 <= bytes.len() && fields.len() < MAX_FIELDS {
        let Some(field) = descriptor(&bytes[offset..], at + offset as u64, depth, movie) else {
            break;
        };
        offset += (field.range.end - field.range.start) as usize;
        fields.push(field);
    }
    fields
}

/// Reads the descriptor at the start of `bytes` by the fields of ISO/IEC 14496-1 7.2.6.
///
/// The tag of the descriptor decides the fields.
fn descriptor(bytes: &[u8], at: u64, depth: usize, movie: &mut Movie) -> Option<Field> {
    let mut record = Record::new(bytes, at, Order::Big);
    let tag = record.number("tag", 1, |n| coded(n, descriptor_name(n).map(|(name, _)| name)))?;
    let length = record.varint("sizeOfInstance", descriptor_size, in_bytes)?;
    let start = record.offset();
    let end = start.saturating_add(length).min(at + bytes.len() as u64);
    let body = bytes.get((start - at) as usize..(end - at) as usize).unwrap_or_default();
    let mut inner = Record::new(body, start, Order::Big);
    let mut value = in_bytes(end - at);
    let nested = match tag {
        3 => {
            inner.count(("ES_ID", "Stream"), 2);
            let names = [(0x80, "depends on a stream"), (0x40, "URL"), (0x20, "OCR stream")];
            let flags = inner.flags(("flags", "Flags"), 1, &names).unwrap_or_default();
            if flags & 0x80 != 0 {
                inner.count(("dependsOn_ES_ID", "Depends on"), 2);
            }
            if flags & 0x40 != 0 {
                let width = inner.count(("URLlength", "URL length"), 1).unwrap_or_default();
                inner.text(("URLstring", "URL"), width as usize, Encoding::Utf8);
            }
            if flags & 0x20 != 0 {
                inner.count(("OCR_ES_Id", "OCR stream"), 2);
            }
            true
        }
        4 => {
            let object = inner.number(("objectTypeIndication", "Object type"), 1, |n| {
                object_type(n).map_or(hex(n, 1), |name| format!("{} · {name}", hex(n, 1)))
            });
            inner.number(("streamType", "Stream type"), 1, |n| size(n >> 2));
            inner.count(("bufferSizeDB", "Buffer size"), 3);
            inner.count(("maxBitrate", "Peak bit rate"), 4);
            inner.count(("avgBitrate", "Average bit rate"), 4);
            if let Some(object) = object {
                movie.object = Some((object, None));
                value = object_type(object).map_or(hex(object, 1), str::to_string);
            }
            true
        }
        5 => {
            if let Some((0x40, audio)) = movie.object.as_mut() {
                // The audio object type of an AudioSpecificConfig is 5 bits, or 6 more past an escape of 31.
                let bits = u64::from(*body.first().unwrap_or(&0)) << 8
                    | u64::from(*body.get(1).unwrap_or(&0));
                *audio = match bits >> 11 {
                    31 => Some(32 + (bits >> 5 & 0x3F)),
                    kind => Some(kind),
                };
                // The channels follow an index of the rate in 4 bits, unless either has an escape.
                let escaped = bits >> 11 == 31 || bits >> 7 & 0xF == 0xF;
                movie.channels = match bits >> 3 & 0xF {
                    count @ 1..=6 if !escaped => Some(count),
                    7 if !escaped => Some(8),
                    _ => None,
                };
            }
            false
        }
        _ => false,
    };
    let mut children = record.fields;
    let offset = inner.offset();
    children.extend(inner.fields);
    if nested && depth + 1 < MAX_DESCRIPTOR_DEPTH {
        let rest = body.get((offset - start) as usize..).unwrap_or_default();
        children.extend(descriptors(rest, offset, depth + 1, movie));
    }
    let children = super::finish(children, at..end, "Data");
    let (name, label) = descriptor_name(tag).unwrap_or(("Descriptor", ""));
    Some(Field::new(name, value, at..end).labeled(label).with(children))
}

/// Reads the size of a descriptor and the width of the size.
///
/// The size takes 7 bits from each of up to 4 bytes while the top bit is set.
fn descriptor_size(bytes: &[u8]) -> Option<(u64, usize)> {
    let mut size = 0;
    for (index, &byte) in bytes.iter().take(4).enumerate() {
        size = size << 7 | u64::from(byte & 0x7F);
        if byte & 0x80 == 0 || index == 3 {
            return Some((size, index + 1));
        }
    }
    None
}

/// Looks up the name and the words for the tag of a descriptor.
fn descriptor_name(tag: u64) -> Option<(&'static str, &'static str)> {
    Some(match tag {
        3 => ("ES_Descriptor", "Elementary stream"),
        4 => ("DecoderConfigDescriptor", "Decoder configuration"),
        5 => ("DecoderSpecificInfo", "Decoder information"),
        6 => ("SLConfigDescriptor", "Sync layer configuration"),
        _ => return None,
    })
}

/// Maps an object type of MPEG-4 Systems in the list of the MP4 registration authority to a codec.
fn object_type(object: u64) -> Option<&'static str> {
    Some(match object {
        0x20 => "MPEG-4 Visual",
        0x21 => "H.264",
        0x23 => "HEVC",
        0x40 => "MPEG-4 Audio",
        0x60..=0x65 => "MPEG-2 Video",
        0x66..=0x68 => "MPEG-2 AAC",
        0x69 => "MPEG-2 Audio",
        0x6A => "MPEG-1 Video",
        0x6B => "MPEG-1 Audio",
        0x6C => "JPEG",
        0x6D => "PNG",
        0xA5 => "AC-3",
        0xA6 => "E-AC-3",
        0xA9 => "DTS",
        0xAD => "Opus",
        _ => return None,
    })
}

/// Splits a QuickTime `keys` box into its keys, and keeps them for the items of the `ilst` after it.
fn keys(bytes: &[u8], at: u64, movie: &mut Movie) -> Vec<Field> {
    let (mut record, _) = full_box(bytes, at, &[]);
    let count = record.count(("entry_count", "Entries"), 4).unwrap_or_default();
    let mut names = Vec::new();
    for index in 1..=count.min(MAX_FIELDS as u64) {
        let mark = record.fields.len();
        let Some(size) = record.number(("key_size", "Size"), 4, in_bytes) else { break };
        if size < 8 {
            record.group(mark, format!("key {index}").as_str(), "");
            break;
        }
        let Some(space) = record.ahead(0, 4).map(fourcc) else { break };
        record.raw(("key_namespace", "Namespace"), 4, format!("“{space}”"));
        let width = usize::try_from(size).unwrap_or(usize::MAX).saturating_sub(8);
        let Some(name) = record.ahead(0, width).map(|name| text(name, Encoding::Utf8)) else {
            record.group(mark, format!("key {index}").as_str(), "");
            break;
        };
        record.raw(("key_value", "Key"), width, format!("“{name}”"));
        record.group(mark, format!("key {index}").as_str(), format!("“{name}”"));
        names.push(name);
    }
    if let Some(keys) = movie.keys.as_mut() {
        *keys = names;
    }
    record.fields
}

/// Splits a box inside an item of an `ilst` into fields.
///
/// The box is a `data` box with a type and a value, or the `mean` or the `name` of a free-form item.
fn item_data(kind: &str, bytes: &[u8], content: Range<u64>) -> (Option<String>, Vec<Field>) {
    let at = content.start;
    let mut record = Record::new(bytes, at, Order::Big);
    let mut kind_code = 1;
    if kind == "data" {
        record.count(("type_set", "Type set"), 1);
        kind_code = record.code(("type", "Type"), 3, data_type).unwrap_or_default();
        record.count(("country", "Country"), 2);
        record.count(("language", "Language"), 2);
    } else {
        record = full_box(bytes, at, &[]).0;
    }
    let start = record.offset().min(content.end);
    let mut fields = record.fields;
    let rest = bytes.get((start - at) as usize..).unwrap_or_default();
    let shown = match kind_code {
        1 => Some(text(rest, Encoding::Utf8)),
        2 => Some(text(rest, Encoding::Utf16Be)),
        _ => None,
    };
    // A value longer than the bytes that were read is text only up to where the read stopped.
    let shown = shown.filter(|_| content.end - start == rest.len() as u64);
    let value =
        shown.as_ref().map_or_else(|| in_bytes(content.end - start), |text| format!("“{text}”"));
    fields.push(Field::new("value", value.clone(), start..content.end).labeled("Value"));
    (Some(value), fields)
}

/// Looks up the words for the type of the value of a `data` box, such as `1 · UTF-8`.
fn data_type(kind: u64) -> Option<&'static str> {
    Some(match kind {
        0 => "binary",
        1 => "UTF-8",
        2 => "UTF-16",
        13 => "JPEG",
        14 => "PNG",
        21 => "signed integer",
        22 => "unsigned integer",
        23 => "32-bit float",
        24 => "64-bit float",
        27 => "BMP",
        28 => "metadata box",
        _ => return None,
    })
}

/// Writes the type of a box as text.
///
/// The byte 0xA9 is the `©` that starts the types of QuickTime's user data.
fn fourcc(bytes: &[u8]) -> String {
    let mut kind = String::new();
    for &b in bytes {
        match b {
            0xA9 => kind.push('©'),
            b => kind.push_str(&text(&[b], Encoding::Ascii)),
        }
    }
    kind
}

/// Maps the format of a sample entry to a codec, such as `avc1` to `H.264`.
fn codec(format: &str) -> Option<&'static str> {
    Some(match format {
        "avc1" | "avc3" => "H.264",
        "hvc1" | "hev1" => "HEVC",
        "dvh1" | "dvhe" => "Dolby Vision",
        "av01" => "AV1",
        "vp09" => "VP9",
        "vp08" => "VP8",
        "apcn" | "apch" | "apcs" | "apco" | "ap4h" | "ap4x" => "ProRes",
        "jpeg" | "mjpa" | "mjpb" => "Motion JPEG",
        "ac-3" => "AC-3",
        "ec-3" => "E-AC-3",
        "Opus" => "Opus",
        "fLaC" => "FLAC",
        "alac" => "ALAC",
        ".mp3" => "MP3",
        "samr" => "AMR",
        "sowt" | "twos" | "lpcm" | "ipcm" | "fpcm" | "in24" | "in32" | "fl32" | "fl64" => "PCM",
        "tx3g" => "Timed text",
        "wvtt" => "WebVTT",
        "tmcd" => "Timecode",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_cuts_tile, child, names, read, read_tiled, unhex};
    use super::*;

    /// Writes a box of `kind` with `data`.
    fn boxed(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut bytes = ((8 + data.len()) as u32).to_be_bytes().to_vec();
        bytes.extend(kind);
        bytes.extend(data);
        bytes
    }

    /// Writes a full box of `kind` with version 0 and `data`.
    fn full(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut body = vec![0; 4];
        body.extend(data);
        boxed(kind, &body)
    }

    /// Writes a track of `handler` with one sample entry of `format` and `fields` after its common fields.
    fn track(handler: &[u8; 4], format: &[u8; 4], fields: &[u8]) -> Vec<u8> {
        let mut hdlr = vec![0; 4];
        hdlr.extend(handler);
        hdlr.extend([0; 12]);
        hdlr.extend(b"Handler\0");
        let mut entry = vec![0; 6];
        entry.extend(1u16.to_be_bytes());
        entry.extend(fields);
        let mut stsd = 1u32.to_be_bytes().to_vec();
        stsd.extend(boxed(format, &entry));
        let stbl = boxed(b"stbl", &full(b"stsd", &stsd));
        let minf = boxed(b"minf", &stbl);
        let mut mdia = full(b"hdlr", &hdlr);
        mdia.extend(minf);
        boxed(b"trak", &boxed(b"mdia", &mdia))
    }

    /// Writes an MP4 of three seconds with a video track and a sound track before its media data.
    fn mp4() -> Vec<u8> {
        let mut bytes = boxed(b"ftyp", b"isom\0\0\x02\0isomavc1");
        let mut mvhd = vec![0; 8];
        mvhd.extend(1000u32.to_be_bytes());
        mvhd.extend(3000u32.to_be_bytes());
        mvhd.extend(0x0001_0000u32.to_be_bytes());
        mvhd.extend(0x0100u16.to_be_bytes());
        mvhd.extend([0; 10 + 36 + 24]);
        mvhd.extend(3u32.to_be_bytes());
        let mut moov = full(b"mvhd", &mvhd);
        let mut visual = vec![0; 16];
        visual.extend(1920u16.to_be_bytes());
        visual.extend(1080u16.to_be_bytes());
        visual.extend([0; 50]);
        moov.extend(track(b"vide", b"avc1", &visual));
        let mut audio = vec![0; 8];
        audio.extend(2u16.to_be_bytes());
        audio.extend(16u16.to_be_bytes());
        audio.extend([0; 4]);
        audio.extend((44_100u32 << 16).to_be_bytes());
        moov.extend(track(b"soun", b"mp4a", &audio));
        bytes.extend(boxed(b"moov", &moov));
        bytes.extend(boxed(b"mdat", &[0; 64]));
        bytes
    }

    #[test]
    fn an_mp4_reads_as_its_box_tree_with_the_movie_length_and_each_track_codec_named() {
        let root = read_tiled(fields, &mp4());
        assert_eq!(root.name, "MPEG-4 media");
        assert_eq!(root.value, "0:03 · H.264 1,920 × 1,080 · mp4a 44,100 Hz stereo");
        assert_eq!(names(&root), ["ftyp", "moov", "mdat"]);
        let ftyp = child(&root, "ftyp");
        assert_eq!(child(ftyp, "compatible_brands").value, "isom, avc1");
        let moov = child(&root, "moov");
        assert_eq!(names(moov), ["size", "type", "mvhd", "trak", "trak"]);
        let mvhd = child(moov, "mvhd");
        assert_eq!(child(mvhd, "duration").value, "3,000 · 0:03");
        assert_eq!(child(mvhd, "duration").label, "Duration");
        let video = &moov.children[3];
        assert_eq!(video.value, "H.264 1,920 × 1,080");
        let mdia = child(video, "mdia");
        assert_eq!(child(child(mdia, "hdlr"), "handler_type").value, "“vide” · video");
        let stsd = child(child(child(mdia, "minf"), "stbl"), "stsd");
        let avc1 = child(stsd, "avc1");
        assert_eq!(child(avc1, "width").value, "1,920");
        assert_eq!(moov.children[4].value, "mp4a 44,100 Hz stereo");
        assert_eq!(names(child(&root, "mdat")), ["size", "type", "Media data"]);
    }

    /// Looks up the sample entry in the first track of `root`.
    fn first_entry(root: &Field) -> &Field {
        let trak = child(child(root, "moov"), "trak");
        let stbl = child(child(child(trak, "mdia"), "minf"), "stbl");
        child(stbl, "stsd").children.iter().find(|field| field.label == "Sample entry").unwrap()
    }

    #[test]
    fn a_quicktime_sound_description_of_version_2_reads_its_rate_and_channels_past_the_constants() {
        // `avconvert -p PresetPassthrough` of a WAV of 96 kHz, 24-bit stereo, which `afinfo` reads as
        // "2 ch, 96000 Hz, lpcm (0x0000000C) 24-bit little-endian signed integer" with its audio at offset 681.
        let root = read_tiled(fields, include_bytes!("samples/quicktime-lpcm-v2.mov"));
        assert_eq!(root.name, "QuickTime movie");
        assert_eq!(root.value, "0:00 · PCM 96,000 Hz stereo");
        let lpcm = first_entry(&root);
        assert_eq!(lpcm.range, 501..573);
        assert_eq!(child(lpcm, "channelcount").value, "3");
        assert_eq!(child(lpcm, "audioSampleRate").value, "96,000 Hz");
        assert_eq!(child(lpcm, "numAudioChannels").value, "2");
        assert_eq!(child(lpcm, "constBitsPerChannel").value, "24");
        assert_eq!(child(lpcm, "formatSpecificFlags").value, "0x0000000C");
        assert_eq!(child(lpcm, "constBytesPerAudioPacket").value, "6");
        let mdat = child(&root, "mdat");
        assert_eq!(child(mdat, "Media data").range.start, 681);
    }

    #[test]
    fn quicktime_sound_fields_are_read_only_under_a_description_of_version_0() {
        let mut audio = 1u16.to_be_bytes().to_vec();
        audio.extend([0; 6]);
        audio.extend(2u16.to_be_bytes());
        audio.extend(16u16.to_be_bytes());
        audio.extend([0; 4]);
        audio.extend((48_000u32 << 16).to_be_bytes());
        audio.extend(boxed(b"srat", &[0, 0, 0, 0, 0, 0, 0xBB, 0x80]));
        let mut bytes = boxed(b"ftyp", b"isom\0\0\0\0");
        let mut moov = track(b"soun", b"sowt", &audio);
        // An ISO `AudioSampleEntryV1` sits in a `stsd` of version 1, and its boxes follow its common fields.
        let at = moov.windows(4).position(|w| w == b"stsd").unwrap() + 4;
        moov[at] = 1;
        bytes.extend(boxed(b"moov", &moov));
        let root = read_tiled(fields, &bytes);
        let entry = first_entry(&root);
        assert_eq!(names(entry)[11..], ["samplerate", "srat"]);
        assert_eq!(entry.value, "PCM 48,000 Hz stereo");
    }

    #[test]
    fn a_quicktime_meta_reads_its_keys_and_the_items_of_its_ilst_by_the_index_of_their_key() {
        // The `hdlr` and `keys` of `avconvert -p PresetPassthrough --disableMetadataFilter` of a QuickTime movie.
        let mut meta =
            unhex("0000002268646c7200000000000000006d6474610000000000000000000000000000");
        meta.extend(unhex(
            "000000336b6579730000000000000001000000236d647461636f6d2e6170706c652e717569636b74696d652e617274776f726b",
        ));
        let mut value = 13u32.to_be_bytes().to_vec();
        value.extend([0, 0, 0, 0, 0xFF, 0xD8, 0xFF, 0xE0]);
        let item = boxed(&1u32.to_be_bytes(), &boxed(b"data", &value));
        meta.extend(boxed(b"ilst", &item));
        let mut bytes = boxed(b"ftyp", b"qt  \0\0\0\0qt  ");
        bytes.extend(boxed(b"moov", &boxed(b"meta", &meta)));
        let root = read_tiled(fields, &bytes);
        let meta = child(child(&root, "moov"), "meta");
        assert_eq!(names(meta), ["size", "type", "hdlr", "keys", "ilst"]);
        let keys = child(meta, "keys");
        let key = child(keys, "key 1");
        assert_eq!(names(key), ["key_size", "key_namespace", "key_value"]);
        assert_eq!(child(key, "key_namespace").value, "“mdta”");
        assert_eq!(child(key, "key_value").value, "“com.apple.quicktime.artwork”");
        let item = child(child(meta, "ilst"), "key 1");
        assert_eq!(item.value, "“com.apple.quicktime.artwork”");
        assert_eq!(child(item, "type").value, "0x00000001 · key 1");
        let data = child(item, "data");
        assert_eq!(
            names(data),
            ["size", "type", "type_set", "type", "country", "language", "value"]
        );
        assert_eq!(data.children[3].value, "13 · JPEG");
        assert_eq!(child(data, "value").value, "4 bytes");
    }

    #[test]
    fn an_itunes_item_reads_its_mean_name_and_data_and_a_wave_reads_to_its_terminator() {
        // `avconvert -p PresetAppleM4A`, which writes an iTunSMPB item under `udta`.
        let root = read_tiled(fields, include_bytes!("samples/m4a-aac.m4a"));
        let meta = child(child(child(&root, "moov"), "udta"), "meta");
        let item = child(child(meta, "ilst"), "----");
        assert_eq!(names(item), ["size", "type", "mean", "name", "data"]);
        assert_eq!(child(child(item, "mean"), "value").value, "“com.apple.iTunes”");
        assert_eq!(child(child(item, "name"), "value").value, "“iTunSMPB”");
        let data = child(item, "data");
        assert_eq!(data.children[3].value, "1 · UTF-8");
        assert!(child(data, "value").value.starts_with("“ 00000000 00000840 00000108"));
        // The `mp4a` of version 1 of the same movie, whose `wave` holds an `esds` and ends with a terminator.
        let entry = unhex(
            "0000000000000001000100000000000000020010fffe0000ac4400000000040000000001000000020000000200000018\
             6368616e000000000065000200000000000000000000005b776176650000000c66726d616d7034610000000c6d703461\
             000000000000003365736473000000000380808022000000048080801440150018000001f4000001f400058080800212\
             100680808001020000000800000000",
        );
        let moov = track(b"soun", b"mp4a", &entry[8..]);
        let mut bytes = boxed(b"ftyp", b"qt  \0\0\0\0qt  ");
        bytes.extend(boxed(b"moov", &moov));
        let root = read_tiled(fields, &bytes);
        let mp4a = first_entry(&root);
        assert_eq!(child(mp4a, "samplesPerPacket").value, "1,024");
        let wave = child(mp4a, "wave");
        assert_eq!(names(wave), ["size", "type", "frma", "mp4a", "esds", "0x00000000"]);
        assert_eq!(wave.children[5].label, "Terminator");
        assert_eq!(mp4a.value, "AAC 44,100 Hz stereo");
    }

    /// Writes the `ftyp` and the `moov` of a fragmented movie with `mvex` after an `mvhd` of length 0.
    fn fragmented(mvex: &[u8]) -> Vec<u8> {
        let mut bytes = boxed(b"ftyp", b"iso6\0\0\0\0iso6");
        let mut mvhd = vec![0; 8];
        mvhd.extend(1000u32.to_be_bytes());
        mvhd.extend([0; 4 + 4 + 2 + 10 + 36 + 24]);
        mvhd.extend(2u32.to_be_bytes());
        let mut moov = full(b"mvhd", &mvhd);
        moov.extend(boxed(b"mvex", mvex));
        bytes.extend(boxed(b"moov", &moov));
        bytes
    }

    #[test]
    fn a_fragmented_movie_takes_its_length_from_mehd_and_a_length_of_0_is_unknown() {
        let root = read_tiled(fields, &fragmented(&full(b"mehd", &5000u32.to_be_bytes())));
        assert_eq!(root.value, "0:05");
        let mvex = child(child(&root, "moov"), "mvex");
        assert_eq!(child(child(mvex, "mehd"), "fragment_duration").value, "5,000 · 0:05");
        let root = read_tiled(fields, &fragmented(&[]));
        assert_eq!(root.value, "");
    }

    #[test]
    fn a_quicktime_handler_reads_its_component_type_and_manufacturer() {
        // The `mdia` of `avconvert -p PresetPassthrough` of a WAV, with an `mhlr` here and a `dhlr` in its `minf`.
        let root = read(fields, include_bytes!("samples/quicktime-lpcm-v2.mov")).unwrap();
        let mdia = child(child(child(&root, "moov"), "trak"), "mdia");
        let hdlr = child(mdia, "hdlr");
        assert_eq!(hdlr.range, 312..361);
        assert_eq!(child(hdlr, "component_type").value, "“mhlr” · media handler");
        assert_eq!(child(hdlr, "handler_type").value, "“soun” · sound");
        assert_eq!(child(hdlr, "component_manufacturer").value, "“appl”");
        assert_eq!(child(hdlr, "component_flags").value, "0x00000000");
        assert_eq!(child(hdlr, "name").value, "“Core Media Audio”");
        let data = child(child(mdia, "minf"), "hdlr");
        assert_eq!(child(data, "component_type").value, "“dhlr” · data handler");
        assert_eq!(child(data, "handler_type").value, "“alis”");
        assert_eq!(child(data, "name").value, "“Core Media Data Handler”");
    }

    #[test]
    fn an_mpeg_4_sample_entry_names_its_codec_by_the_object_type_of_its_esds() {
        // `avconvert -p PresetAppleM4A`, which `afinfo` reads as "2 ch, 48000 Hz, aac".
        let root = read_tiled(fields, include_bytes!("samples/m4a-aac.m4a"));
        assert_eq!(root.name, "MPEG-4 audio");
        assert_eq!(root.value, "0:00 · AAC 48,000 Hz stereo");
        let mp4a = first_entry(&root);
        let es = child(child(mp4a, "esds"), "ES_Descriptor");
        assert_eq!(
            names(es),
            [
                "tag",
                "sizeOfInstance",
                "ES_ID",
                "flags",
                "DecoderConfigDescriptor",
                "SLConfigDescriptor"
            ]
        );
        let config = child(es, "DecoderConfigDescriptor");
        assert_eq!(child(config, "objectTypeIndication").value, "0x40 · MPEG-4 Audio");
        assert_eq!(child(config, "DecoderSpecificInfo").range, 491..498);
        // An `esds` of MP3 or of MPEG-2 video under `mp4a` or `mp4v`.
        let esds = |object: u8| {
            let mut config = vec![0x04, 13, object, 0x15];
            config.extend([0; 11]);
            let mut es = vec![0x03, 3 + config.len() as u8, 0, 1, 0];
            es.extend(config);
            full(b"esds", &es)
        };
        let mut audio = vec![0; 8];
        audio.extend(2u16.to_be_bytes());
        audio.extend(16u16.to_be_bytes());
        audio.extend([0; 4]);
        audio.extend((44_100u32 << 16).to_be_bytes());
        audio.extend(esds(0x6B));
        let mut visual = vec![0; 16];
        visual.extend(1920u16.to_be_bytes());
        visual.extend(1080u16.to_be_bytes());
        visual.extend([0; 50]);
        visual.extend(esds(0x61));
        let mut moov = track(b"soun", b"mp4a", &audio);
        moov.extend(track(b"vide", b"mp4v", &visual));
        let mut bytes = boxed(b"ftyp", b"isom\0\0\0\0isom");
        bytes.extend(boxed(b"moov", &moov));
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "MPEG-1 Audio 44,100 Hz stereo · MPEG-2 Video 1,920 × 1,080");
    }

    #[test]
    fn a_media_segment_starts_with_styp_sidx_or_moof_and_a_movie_may_start_without_ftyp() {
        let mut segment = boxed(b"styp", b"msdh\0\0\0\0msdhmsix");
        segment.extend(boxed(b"moof", &boxed(b"mfhd", &[0, 0, 0, 0, 0, 0, 0, 1])));
        let root = read_tiled(fields, &segment);
        assert_eq!(root.name, "MPEG-4 media segment");
        assert_eq!(names(&root), ["styp", "moof"]);
        assert_eq!(child(child(&root, "styp"), "compatible_brands").value, "msdh, msix");
        let root = read(fields, &segment[24..]).unwrap();
        assert_eq!(root.name, "MPEG-4 media segment");
        let root = read(fields, &boxed(b"wide", &[])).unwrap();
        assert_eq!(root.name, "MPEG-4 media");
    }

    #[test]
    fn a_sample_table_splits_its_counts_from_one_span_of_entries_that_ends_where_the_count_says() {
        // `afinfo` reads the audio of the M4A as 7 packets of 1,024 frames from offset 890, and the audio of the
        // movie as 960 packets of 6 bytes from offset 681.
        let m4a = include_bytes!("samples/m4a-aac.m4a");
        let root = read(fields, m4a).unwrap();
        let trak = child(child(&root, "moov"), "trak");
        let stbl = child(child(child(trak, "mdia"), "minf"), "stbl");
        let stsz = child(stbl, "stsz");
        assert_eq!(
            names(stsz),
            ["size", "type", "version", "flags", "sample_size", "sample_count", "entries"]
        );
        assert_eq!(child(stsz, "sample_count").value, "7");
        assert_eq!(child(stsz, "entries").range, 576..604);
        let stco = child(stbl, "stco");
        assert_eq!(child(stco, "entries").range, 620..624);
        assert_eq!(u32::from_be_bytes(m4a[620..624].try_into().unwrap()), 890);
        assert_eq!(child(child(stbl, "stts"), "entries").value, "1 × 8 bytes");
        let root = read(fields, include_bytes!("samples/quicktime-lpcm-v2.mov")).unwrap();
        let trak = child(child(&root, "moov"), "trak");
        let stbl = child(child(child(trak, "mdia"), "minf"), "stbl");
        let stsz = child(stbl, "stsz");
        assert_eq!(
            names(stsz),
            ["size", "type", "version", "flags", "sample_size", "sample_count"]
        );
        assert_eq!(child(stsz, "sample_size").value, "6 bytes");
        assert_eq!(child(stsz, "sample_count").value, "960");
        assert_eq!(names(child(child(trak, "edts"), "elst"))[4..], ["entry_count", "entries"]);
        // A count past the end of its box ends the span at the end of the box.
        let mut stco = 1000u32.to_be_bytes().to_vec();
        stco.extend(681u32.to_be_bytes());
        let mut bytes = boxed(b"ftyp", b"isom\0\0\0\0");
        bytes.extend(full(b"stco", &stco));
        let root = read_tiled(fields, &bytes);
        assert_eq!(child(child(&root, "stco"), "entries").range, 32..36);
    }

    #[test]
    fn a_movie_fragment_reads_the_fields_that_its_flags_name_and_one_span_of_samples() {
        let mut tfhd = vec![0, 0x02, 0, 0x28];
        tfhd.extend(1u32.to_be_bytes());
        tfhd.extend(1024u32.to_be_bytes());
        tfhd.extend(0x0101_0000u32.to_be_bytes());
        let mut tfdt = vec![1, 0, 0, 0];
        tfdt.extend(48_000u64.to_be_bytes());
        let mut trun = vec![0, 0, 0x03, 0x01];
        trun.extend(2u32.to_be_bytes());
        trun.extend((-8i32).to_be_bytes());
        trun.extend([0; 16]);
        let mut traf = boxed(b"tfhd", &tfhd);
        traf.extend(boxed(b"tfdt", &tfdt));
        traf.extend(boxed(b"trun", &trun));
        let mut sidx = 1u32.to_be_bytes().to_vec();
        sidx.extend(48_000u32.to_be_bytes());
        sidx.extend([0; 8 + 2]);
        sidx.extend(1u16.to_be_bytes());
        sidx.extend([0; 12]);
        let mut bytes = boxed(b"styp", b"msdh\0\0\0\0msdh");
        bytes.extend(full(b"sidx", &sidx));
        let mut moof = full(b"mfhd", &1u32.to_be_bytes());
        moof.extend(boxed(b"traf", &traf));
        bytes.extend(boxed(b"moof", &moof));
        let root = read_tiled(fields, &bytes);
        assert_eq!(names(child(&root, "sidx"))[9..], ["reference_count", "entries"]);
        let traf = child(child(&root, "moof"), "traf");
        let tfhd = child(traf, "tfhd");
        assert_eq!(
            names(tfhd)[4..],
            ["track_ID", "default_sample_duration", "default_sample_flags"]
        );
        assert_eq!(
            child(tfhd, "flags").value,
            "0x020028 · default duration, default flags, base is moof"
        );
        assert_eq!(child(child(traf, "tfdt"), "baseMediaDecodeTime").value, "48,000");
        let trun = child(traf, "trun");
        assert_eq!(child(trun, "data_offset").value, "-8");
        assert_eq!(child(trun, "entries").value, "2 × 8 bytes");
        assert_eq!(names(trun).last(), Some(&"entries"));
    }

    #[test]
    fn a_heif_meta_reads_its_item_information_locations_and_properties() {
        let mut meta = full(b"hdlr", b"\0\0\0\0pict\0\0\0\0\0\0\0\0\0\0\0\0\0");
        meta.extend(full(b"pitm", &1u16.to_be_bytes()));
        let mut iinf = 1u16.to_be_bytes().to_vec();
        iinf.extend(boxed(b"infe", b"\x02\0\0\0\0\x01\0\0av01\0"));
        meta.extend(full(b"iinf", &iinf));
        let mut iloc = vec![1, 0, 0, 0, 0x44, 0x00];
        iloc.extend(1u16.to_be_bytes());
        iloc.extend([0, 1, 0, 0, 0, 0, 0, 1]);
        iloc.extend(200u32.to_be_bytes());
        iloc.extend(64u32.to_be_bytes());
        meta.extend(boxed(b"iloc", &iloc));
        meta.extend(boxed(b"iprp", &boxed(b"ipco", &full(b"ispe", &[0, 0, 0, 1, 0, 0, 0, 1]))));
        meta.extend(boxed(b"uuid", &[0xAB; 20]));
        let mut bytes = boxed(b"ftyp", b"avif\0\0\0\0mif1avif");
        bytes.extend(full(b"meta", &meta));
        let root = read_tiled(fields, &bytes);
        let meta = child(&root, "meta");
        assert_eq!(
            names(meta)[2..],
            ["version", "flags", "hdlr", "pitm", "iinf", "iloc", "iprp", "uuid"]
        );
        assert_eq!(child(child(meta, "pitm"), "item_ID").value, "1");
        assert_eq!(names(child(meta, "iinf"))[4..], ["entry_count", "infe"]);
        let item = child(child(meta, "iloc"), "item 1");
        assert_eq!(
            names(item),
            ["item_ID", "construction_method", "data_reference_index", "extent_count", "extent"]
        );
        assert_eq!(names(child(item, "extent")), ["extent_offset", "extent_length"]);
        assert_eq!(child(child(item, "extent"), "extent_offset").value, "200");
        assert_eq!(names(child(child(meta, "iprp"), "ipco"))[2..], ["ispe"]);
        let uuid = child(meta, "uuid");
        assert_eq!(names(uuid), ["size", "type", "usertype", "Data"]);
        assert_eq!(child(uuid, "usertype").value, "ab".repeat(16));
    }

    #[test]
    fn signed_fields_read_as_signed_and_a_quicktime_minor_version_reads_as_its_date() {
        let mut tkhd = vec![0; 20 + 8];
        tkhd.extend(0xFFFFu16.to_be_bytes());
        tkhd.extend(0xFFFEu16.to_be_bytes());
        tkhd.extend(0xFF00u16.to_be_bytes());
        tkhd.extend([0; 2 + 36 + 8]);
        let mut bytes = boxed(b"ftyp", b"qt  \x20\x05\x03\0qt  ");
        bytes.extend(boxed(b"moov", &boxed(b"trak", &full(b"tkhd", &tkhd))));
        let root = read_tiled(fields, &bytes);
        assert_eq!(child(child(&root, "ftyp"), "minor_version").value, "0x20050300");
        let tkhd = child(child(child(&root, "moov"), "trak"), "tkhd");
        assert_eq!(child(tkhd, "layer").value, "-1");
        assert_eq!(child(tkhd, "alternate_group").value, "-2");
        assert_eq!(child(tkhd, "volume").value, "-1.0");
        let root = read(fields, &boxed(b"ftyp", b"avif\0\0\0\0avifmif1")).unwrap();
        assert_eq!(root.name, "AVIF image");
    }

    #[test]
    fn a_sample_entry_of_another_handler_keeps_its_own_fields_in_one_span() {
        // A `tx3g` whose display flags and justification read as a box of 8 bytes of type "abcd".
        let mut text = 8u32.to_be_bytes().to_vec();
        text.extend(b"abcd");
        text.extend([0; 30]);
        let cue = boxed(b"vttC", b"WEBVTT");
        let mut moov = track(b"text", b"tx3g", &text);
        moov.extend(track(b"subt", b"wvtt", &cue));
        let mut bytes = boxed(b"ftyp", b"isom\0\0\0\0isom");
        bytes.extend(boxed(b"moov", &moov));
        let root = read_tiled(fields, &bytes);
        let tx3g = first_entry(&root);
        assert_eq!(names(tx3g), ["size", "format", "reserved", "data_reference_index", "Data"]);
        let trak = &child(&root, "moov").children[3];
        let stbl = child(child(child(trak, "mdia"), "minf"), "stbl");
        let wvtt = child(child(stbl, "stsd"), "wvtt");
        assert_eq!(names(wvtt), ["size", "format", "reserved", "data_reference_index", "vttC"]);
    }

    #[test]
    fn a_media_language_reads_as_iso_639_letters_a_macintosh_code_or_unspecified() {
        assert_eq!(language(0x55C4), "“und”");
        assert_eq!(language(0x15C7), "“eng”");
        assert_eq!(language(0), "Macintosh code 0 · English");
        assert_eq!(language(11), "Macintosh code 11");
        assert_eq!(language(0x7FFF), "unspecified");
        assert_eq!(language(0x8000 | 0x55C4), "0xD5C4");
    }

    #[test]
    fn an_mp4_cut_anywhere_reads_its_boxes_in_order_and_other_files_have_no_fields() {
        let bytes = mp4();
        assert_cuts_tile(fields, &bytes);
        assert!(read(fields, b"\0\0\0\x08abcd").is_none());
        assert!(read(fields, b"RIFF\0\0\0\0WAVE").is_none());
    }

    #[test]
    fn the_channels_of_aac_come_from_its_configuration() {
        // An object type of 0x40, then a configuration of AAC LC at 44,100 Hz.
        let channels = |config: [u8; 2]| {
            let config = [&[5, 2], &config[..]].concat();
            let decoder = [&[4, 17, 0x40], &[0; 12][..], &config].concat();
            let mut movie = Movie::default();
            descriptors(&decoder, 0, 0, &mut movie);
            movie.channels
        };
        assert_eq!(channels([0x12, 0x08]), Some(1));
        assert_eq!(channels([0x12, 0x38]), Some(8), "configuration 7");
        assert_eq!(channels([0x17, 0x88]), None, "a rate of its own");
        assert_eq!([1.0, 0.75, -0.5].map(decimal), ["1.0", "0.75", "-0.5"]);
    }
}

//! The fields of a JPEG image's segments and scans.

use super::{
    Encoding, MAX_FIELDS, MAX_READ, Name, Order, Record, Source, blob, coded, dimensions, finish,
    hex, in_entries, text,
};
use crate::Field;
use crate::numbers::quantity;

/// The first bytes of every JPEG.
const START: [u8; 3] = [0xFF, 0xD8, 0xFF];

/// The start of the payload of a segment of EXIF.
const EXIF: &[u8] = b"Exif\0\0";

/// The start of the payload of an APP2 segment of the Multi-Picture Format, CIPA DC-007.
const MPF: &[u8] = b"MPF\0";

/// The marker of the end of the image.
const EOI: u8 = 0xD9;

/// The marker of the start of a scan.
const SOS: u8 = 0xDA;

/// The marker of the number of lines.
///
/// It sets the height of a frame whose header gives 0.
const DNL: u8 = 0xDC;

/// The marker of the start of a JPEG-LS frame in ITU-T T.87.
const SOF55: u8 = 0xF7;

/// Reads the fields of a JPEG's segments and scans, the images after its end and the bytes past them.
///
/// The images after the end are those of a file of several pictures, such as the gain map of an Ultra HDR photo.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    if !source.has(0, &START) {
        return None;
    }
    let len = source.len;
    let first = image(source, 0, MAX_FIELDS);
    let mut children = first.fields;
    let mut at = first.end;
    let mut number = 1;
    while at < len && children.len() < MAX_FIELDS && source.room() {
        // An image may start right after the one before it, or where the MPF segment of the first image says.
        let start = match source.has(at, &START) {
            true => at,
            false => match first.images.iter().copied().filter(|&n| n > at).min() {
                Some(n) if source.has(n, &START) => n,
                _ => break,
            },
        };
        number += 1;
        let image = image(source, start, MAX_FIELDS - children.len());
        let range = start..image.end;
        let members = source.finish(image.fields, range.clone(), "Data");
        let value = size_value(image.size);
        children.push(Field::new(format!("Image {number}"), value, range).with(members));
        at = image.end;
    }
    let children = source.finish(children, 0..len, "Trailing bytes");
    Some(Field::new("JPEG image", size_value(first.size), 0..len).with(children))
}

/// The segments and scans of one image up to its EOI or to where they stop.
struct Image {
    fields: Vec<Field>,
    size: Option<(usize, usize)>,
    end: u64,
    /// The offsets in the file of the images after this one that its MPF segment lists.
    images: Vec<u64>,
}

/// Reads at most `room` fields of the segments and scans of the image at `at`.
fn image(source: &mut Source, mut at: u64, room: usize) -> Image {
    let mut fields = Vec::new();
    let mut size = None;
    let mut lines = None;
    let mut lossless = false;
    let mut images = Vec::new();
    while at < source.len && fields.len() < room && source.room() {
        let segment = match segment(source, at, lossless) {
            Some(segment) => segment,
            None => {
                // Decoders pass over stray bytes to the next marker, as libjpeg does with its warning of extraneous
                // bytes, so the walk does too within one read.
                let Some(next) = next_marker(source, at) else { break };
                fields.push(blob("Extraneous bytes", at..next));
                at = next;
                continue;
            }
        };
        at = segment.field.range.end;
        size = size.or(segment.size);
        lines = lines.or(segment.lines);
        lossless |= segment.marker == SOF55;
        images.extend(segment.images);
        fields.push(segment.field);
        match segment.marker {
            EOI => break,
            SOS => {
                let end = scan_end(source, at, lossless);
                if at < end {
                    fields.push(blob("Scan data", at..end));
                    at = end;
                }
            }
            _ => {}
        }
    }
    // A frame whose header gives a height of 0 takes its height from the DNL segment after its first scan.
    let size =
        size.map(|(width, height)| (width, if height == 0 { lines.unwrap_or(0) } else { height }));
    Image { fields, size, end: at, images }
}

/// Finds the next marker after `at` within one read, or none where no marker follows.
fn next_marker(source: &mut Source, at: u64) -> Option<u64> {
    let bytes = source.head(at, MAX_READ);
    let k = bytes.windows(2).position(|pair| pair[0] == 0xFF && !matches!(pair[1], 0x00 | 0xFF))?;
    Some(at + k as u64).filter(|&next| next > at)
}

/// Writes the size of an image, such as `640 × 480`, or nothing where it has no frame.
fn size_value(size: Option<(usize, usize)>) -> String {
    size.map_or(String::new(), |(width, height)| dimensions(width as u64, height as u64))
}

/// A segment's field, its marker, and the width and height in pixels where it is a frame.
struct Segment {
    marker: u8,
    field: Field,
    size: Option<(usize, usize)>,
    /// The number of lines where the segment is a DNL.
    lines: Option<usize>,
    /// The offsets in the file of the images after the first where the segment is an MPF.
    images: Vec<u64>,
}

/// Reads the segment at `at`, or none where no marker starts there.
///
/// A segment that runs past the end of the file ends there. Where `lossless`, the frame is JPEG-LS and a scan header
/// has the fields of T.87.
fn segment(source: &mut Source, at: u64, lossless: bool) -> Option<Segment> {
    let head = source.head(at, 16);
    // A marker may be padded with more bytes of 0xFF.
    let fill = head.iter().take_while(|&&b| b == 0xFF).count();
    let marker = *head.get(fill).filter(|_| fill > 0)?;
    if marker == 0 {
        return None;
    }
    let payload_start = at + fill as u64 + 1;
    let mut children = vec![Field::new("Marker", marker_value(marker), at..payload_start)];
    let name = marker_name(marker);
    if matches!(marker, 0x01 | 0xD0..=0xD7 | 0xD8 | EOI) {
        let field = Field::new(name, "", at..payload_start).with(children);
        return Some(Segment { marker, field, size: None, lines: None, images: Vec::new() });
    }
    let length = source.head(payload_start, 2);
    let mut record = Record::new(&length, payload_start, Order::Big);
    let Some(length) = record.count(length_name(marker), 2) else {
        let field = Field::new(name, "", at..payload_start).with(children);
        return Some(Segment { marker, field, size: None, lines: None, images: Vec::new() });
    };
    children.extend(record.fields);
    let data = source.clip(payload_start + 2..payload_start + length.max(2));
    let bytes = source.read(data.clone()).unwrap_or_default();
    let start = data.start;
    let mut lines = None;
    let payload = match marker {
        0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => frame(&bytes, start),
        0xDE | SOF55 => frame(&bytes, start),
        0xC4 => Payload::from_fields(huffman_tables(&bytes, start)),
        0xDB => Payload::from_fields(quantization_tables(&bytes, start)),
        0xDD => {
            let mut record = Record::new(&bytes, start, Order::Big);
            record.count(("Ri", "Interval"), 2);
            Payload::from_fields(record.fields)
        }
        DNL => {
            let mut record = Record::new(&bytes, start, Order::Big);
            lines = record.count(("NL", "Lines"), 2).map(|n| n as usize);
            Payload::from_fields(record.fields)
        }
        0xDF => {
            let mut record = Record::new(&bytes, start, Order::Big);
            record.number(("Eh, Ev", "Expansion"), 1, |n| {
                format!("horizontal {} · vertical {}", n >> 4, n & 0xF)
            });
            Payload::from_fields(record.fields)
        }
        0xF8 => Payload::from_fields(ls_parameters(&bytes, start)),
        SOS if lossless => Payload::from_fields(ls_scan_header(&bytes, start)),
        SOS => Payload::from_fields(scan_header(&bytes, start)),
        0xFE => {
            // T.81 does not name an encoding for a comment.
            let text = text(&bytes, Encoding::Ascii);
            let fields = (!bytes.is_empty())
                .then(|| Field::new("Cmi", text.clone(), data.clone()).labeled("Text"))
                .into_iter()
                .collect();
            Payload { fields, value: Some(text), size: None, label: None }
        }
        0xE0..=0xEF => application(marker, &bytes, start),
        _ => Payload::from_fields(Vec::new()),
    };
    children.extend(payload.fields);
    let children = source.finish(children, at..data.end, "Data");
    let name = payload.label.map_or(name.clone(), |label| format!("{name} · {label}"));
    let value = payload.value.unwrap_or_else(|| quantity((data.end - data.start) as usize, "byte"));
    let field = Field::new(name, value, at..data.end).with(children);
    let images = match bytes.strip_prefix(MPF) {
        Some(tiff) if marker == 0xE2 => {
            mpf_images(tiff, start + MPF.len() as u64).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    Some(Segment { marker, field, size: payload.size, lines, images })
}

/// The fields of a segment's payload and what they say of the segment.
struct Payload {
    fields: Vec<Field>,
    /// The value of the segment where it is not the size of the payload.
    value: Option<String>,
    size: Option<(usize, usize)>,
    /// The words after the marker in the segment's name, such as `JFIF`.
    label: Option<String>,
}

impl Payload {
    fn from_fields(fields: Vec<Field>) -> Payload {
        Payload { fields, value: None, size: None, label: None }
    }
}

/// Scans the data of a scan from `at` to the next marker that is not a restart.
///
/// A byte of 0xFF in the data is followed by a 0x00, or in a JPEG-LS scan where `lossless` by a byte below 0x80.
/// Where the budget stops the scan, the data ends where it stopped.
fn scan_end(source: &mut Source, at: u64, lossless: bool) -> u64 {
    let mut chunk_start = at;
    while chunk_start < source.len {
        let chunk = source.head(chunk_start, MAX_READ);
        let marker = chunk.windows(2).position(|pair| {
            let data = if lossless { pair[1] < 0x80 } else { pair[1] == 0x00 };
            pair[0] == 0xFF && !data && !matches!(pair[1], 0xD0..=0xD7 | 0xFF)
        });
        if let Some(mut k) = marker {
            while k > 0 && chunk[k - 1] == 0xFF {
                k -= 1;
            }
            return chunk_start + k as u64;
        }
        if chunk.is_empty() && source.spent() {
            return chunk_start;
        }
        if chunk.len() < 2 {
            break;
        }
        // The last byte is read again, as it may be the first of a marker.
        chunk_start += chunk.len() as u64 - 1;
    }
    source.len
}

/// Names the marker `marker`, such as `SOF0` or `APP1`.
fn marker_name(marker: u8) -> String {
    let name = match marker {
        0x01 => "TEM",
        0xC4 => "DHT",
        0xC8 => "JPG",
        0xCC => "DAC",
        0xD8 => "SOI",
        EOI => "EOI",
        SOS => "SOS",
        0xDB => "DQT",
        DNL => "DNL",
        0xDD => "DRI",
        0xDE => "DHP",
        0xDF => "EXP",
        0xFE => "COM",
        SOF55 => "SOF55",
        0xF8 => "LSE",
        0xC0..=0xCF => return format!("SOF{}", marker - 0xC0),
        0xD0..=0xD7 => return format!("RST{}", marker - 0xD0),
        0xE0..=0xEF => return format!("APP{}", marker - 0xE0),
        0xF0..=0xFD => return format!("JPG{}", marker - 0xF0),
        _ => return format!("Marker {}", hex(u64::from(marker), 1)),
    };
    name.to_string()
}

/// Looks up the T.81 symbol for the length of a segment that starts with `marker`, such as `Lf`.
fn length_name(marker: u8) -> Name<'static> {
    let symbol = match marker {
        0xC4 => "Lh",
        0xCC => "La",
        0xC0..=0xCF | 0xDE | SOF55 => "Lf",
        0xF8 => "Ll",
        SOS => "Ls",
        0xDB => "Lq",
        0xDC => "Ld",
        0xDD => "Lr",
        0xDF => "Le",
        0xFE => "Lc",
        0xE0..=0xEF => "Lp",
        _ => return Name("Length", ""),
    };
    Name(symbol, "Length")
}

/// Writes the two bytes of a marker with what it marks, such as `0xFFC2 · progressive`.
fn marker_value(marker: u8) -> String {
    let meaning = match marker {
        0xC0 => "baseline",
        0xC1 => "extended sequential, Huffman",
        0xC2 => "progressive, Huffman",
        0xC3 => "lossless, Huffman",
        0xC5 => "differential sequential, Huffman",
        0xC6 => "differential progressive, Huffman",
        0xC7 => "differential lossless, Huffman",
        0xC9 => "extended sequential, arithmetic",
        0xCA => "progressive, arithmetic",
        0xCB => "lossless, arithmetic",
        0xCD => "differential sequential, arithmetic",
        0xCE => "differential progressive, arithmetic",
        0xCF => "differential lossless, arithmetic",
        0xCC => "arithmetic conditioning",
        SOF55 => "JPEG-LS",
        0xF8 => "JPEG-LS parameters",
        DNL => "number of lines",
        0xDE => "hierarchical progression",
        0xDF => "expand reference components",
        0xC4 => "Huffman tables",
        0xD8 => "start of image",
        EOI => "end of image",
        SOS => "start of scan",
        0xDB => "quantization tables",
        0xDD => "restart interval",
        0xD0..=0xD7 => "restart",
        0xFE => "comment",
        _ => "",
    };
    let code = hex(0xFF00 | u64::from(marker), 2);
    if meaning.is_empty() { code } else { format!("{code} · {meaning}") }
}

/// Names a component of a frame or a scan by its id, such as `1 · Y`.
fn component(id: u64) -> Option<&'static str> {
    Some(match id {
        1 => "Y",
        2 => "Cb",
        3 => "Cr",
        0x52 => "R",
        0x47 => "G",
        0x42 => "B",
        _ => return None,
    })
}

/// Splits the payload of a frame at `at` into its fields and reads its size.
fn frame(bytes: &[u8], at: u64) -> Payload {
    let mut record = Record::new(bytes, at, Order::Big);
    record.number(("P", "Precision"), 1, |n| format!("{n} bits"));
    let height = record.count(("Y", "Height"), 2);
    let width = record.count(("X", "Width"), 2);
    let count = record.count(("Nf", "Components"), 1).unwrap_or_default();
    // The components of 4 are those of CMYK or YCCK, whose ids are often 1 to 4 too.
    let name = |id| component(id).filter(|_| count != 4);
    components(&mut record, count, 3, |record| {
        let id = record.number(("C", "Identifier"), 1, |n| coded(n, name(n)))?;
        record.number(("H, V", "Sampling"), 1, |n| format!("{} × {}", n >> 4, n & 0xF));
        record.count(("Tq", "Table"), 1);
        name(id)
    });
    let size = width.zip(height).map(|(width, height)| (width as usize, height as usize));
    let value = size.map(|(width, height)| dimensions(width as u64, height as u64));
    Payload { fields: record.fields, value, size, label: None }
}

/// Groups the next fields of `record` into those of each of `count` components.
///
/// `read` reads the `width` bytes of one component and returns its name.
fn components(
    record: &mut Record,
    count: u64,
    width: usize,
    read: impl Fn(&mut Record) -> Option<&'static str>,
) {
    for k in 1..=count {
        if record.ahead(0, width).is_none() {
            // The fields after a component that is cut off are past the end.
            return record.skip(width);
        }
        let mark = record.fields.len();
        let name = read(record).unwrap_or_default();
        record.group(mark, format!("Component {k}").as_str(), name);
    }
}

/// Splits the payload of a segment of quantization tables at `at` into its tables.
fn quantization_tables(bytes: &[u8], at: u64) -> Vec<Field> {
    let mut fields = Vec::new();
    let mut k = 0;
    while let Some(&flags) = bytes.get(k) {
        let width = if flags >> 4 == 0 { 64 } else { 128 };
        let end = (k + 1 + width).min(bytes.len());
        let start = at + k as u64;
        let mut children =
            vec![Field::new("Pq, Tq", table_flags(flags), start..start + 1).labeled("Precision")];
        if k + 1 < end {
            children.push(blob("Qk", start + 1..at + end as u64).labeled("Values"));
        }
        let name = format!("Table {}", flags & 0xF);
        fields
            .push(Field::new(name, quantity(width, "byte"), start..at + end as u64).with(children));
        k = end;
    }
    fields
}

/// Writes the byte of a quantization table's precision and number, such as `8-bit · table 0`.
fn table_flags(flags: u8) -> String {
    let bits = if flags >> 4 == 0 { 8 } else { 16 };
    format!("{bits}-bit · table {}", flags & 0xF)
}

/// Splits the payload of a segment of Huffman tables at `at` into its tables.
fn huffman_tables(bytes: &[u8], at: u64) -> Vec<Field> {
    let mut fields = Vec::new();
    let mut k = 0;
    while let Some(&flags) = bytes.get(k) {
        let start = at + k as u64;
        let class = if flags >> 4 == 0 { "DC" } else { "AC" };
        let value = format!("{class} · table {}", flags & 0xF);
        let mut children = vec![Field::new("Tc, Th", value, start..start + 1).labeled("Class")];
        let counts = bytes.get(k + 1..(k + 17).min(bytes.len())).unwrap_or_default();
        let symbols: usize = counts.iter().map(|&n| usize::from(n)).sum();
        if !counts.is_empty() {
            let range = start + 1..start + 1 + counts.len() as u64;
            children.push(Field::new("Li", quantity(symbols, "code"), range).labeled("Counts"));
        }
        let end = (k + 17 + symbols).min(bytes.len()).max(k + 1 + counts.len());
        if k + 17 < end {
            children.push(blob("Vij", start + 17..at + end as u64).labeled("Symbols"));
        }
        let name = format!("{class} table {}", flags & 0xF);
        fields.push(
            Field::new(name, quantity(symbols, "code"), start..at + end as u64).with(children),
        );
        k = end;
    }
    fields
}

/// Splits the header of a scan at `at` into its fields.
fn scan_header(bytes: &[u8], at: u64) -> Vec<Field> {
    let mut record = Record::new(bytes, at, Order::Big);
    let count = record.count(("Ns", "Components"), 1).unwrap_or_default();
    let name = |id| component(id).filter(|_| count != 4);
    components(&mut record, count, 2, |record| {
        let id = record.number(("Cs", "Identifier"), 1, |n| coded(n, name(n)))?;
        record.number(("Td, Ta", "Tables"), 1, |n| format!("DC {} · AC {}", n >> 4, n & 0xF));
        name(id)
    });
    record.count(("Ss", "Spectral start"), 1);
    record.count(("Se", "Spectral end"), 1);
    record.number(("Ah, Al", "Approximation"), 1, |n| format!("high {} · low {}", n >> 4, n & 0xF));
    record.fields
}

/// Splits the header of a JPEG-LS scan at `at` into the fields of T.87 C.2.3.
fn ls_scan_header(bytes: &[u8], at: u64) -> Vec<Field> {
    let mut record = Record::new(bytes, at, Order::Big);
    let count = record.count(("Ns", "Components"), 1).unwrap_or_default();
    components(&mut record, count, 2, |record| {
        let id = record.code(("Ci", "Identifier"), 1, component)?;
        record.count(("Tmi", "Mapping table"), 1);
        component(id)
    });
    record.count(("NEAR", "Near-lossless bound"), 1);
    record.code(("ILV", "Interleave"), 1, |n| match n {
        0 => Some("none"),
        1 => Some("line"),
        2 => Some("sample"),
        _ => None,
    });
    record.number(("Ah, Al", "Point transform"), 1, |n| (n & 0xF).to_string());
    record.fields
}

/// Splits the payload of a JPEG-LS parameters segment at `at` into the fields of T.87 C.2.4.1.
///
/// Only the preset coding parameters have fields. The payload of another kind is one span.
fn ls_parameters(bytes: &[u8], at: u64) -> Vec<Field> {
    let mut record = Record::new(bytes, at, Order::Big);
    let id = record.code(("ID", "Kind"), 1, |n| match n {
        1 => Some("preset coding parameters"),
        2 => Some("mapping table"),
        3 => Some("mapping table continuation"),
        4 => Some("oversize image dimension"),
        _ => None,
    });
    if id == Some(1) {
        record.count(("MAXVAL", "Largest sample"), 2);
        record.count(("T1", "Threshold 1"), 2);
        record.count(("T2", "Threshold 2"), 2);
        record.count(("T3", "Threshold 3"), 2);
        record.count(("RESET", "Reset"), 2);
    }
    record.fields
}

/// Splits the payload of an application segment at `at` into fields if its id is known.
fn application(marker: u8, bytes: &[u8], at: u64) -> Payload {
    if marker == 0xEE && bytes.starts_with(b"Adobe") {
        return adobe(bytes, at);
    }
    let Some(nul) = bytes.iter().take(80).position(|&b| b == 0) else {
        return Payload::from_fields(Vec::new());
    };
    let id = &bytes[..nul];
    if id.is_empty() || !id.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        return Payload::from_fields(Vec::new());
    }
    let label = text(id, Encoding::Ascii);
    let exif = marker == 0xE1 && bytes.starts_with(EXIF);
    let width = match (marker, label.as_str()) {
        _ if exif => EXIF.len(),
        // These have no NUL, and the number after them starts with one.
        (0xEB, "JP") | (0xEC, "Ducky") => nul,
        _ => nul + 1,
    };
    let mut record = Record::new(bytes, at, Order::Big);
    record.raw("identifier", width, format!("“{label}”"));
    let mut fields = record.fields;
    let rest = &bytes[width..];
    let start = at + width as u64;
    match (marker, label.as_str()) {
        (0xE0, "JFIF") => fields.extend(jfif(rest, start)),
        _ if (exif || (marker == 0xE2 && bytes.starts_with(MPF))) && !rest.is_empty() => {
            let range = start..start + rest.len() as u64;
            let members = finish(tiff(rest, start), range.clone(), "Data");
            let tiff = Field::new("TIFF", quantity(rest.len(), "byte"), range).with(members);
            fields.push(tiff);
        }
        _ => {}
    }
    Payload { fields, value: None, size: None, label: Some(label) }
}

/// Splits the payload of an Adobe APP14 segment at `at` into the fields of Adobe Technical Note 5116.
///
/// The identifier `Adobe` has no NUL after it.
fn adobe(bytes: &[u8], at: u64) -> Payload {
    let mut record = Record::new(bytes, at, Order::Big);
    record.raw("identifier", 5, "“Adobe”");
    record.count(("DCTEncodeVersion", "Version"), 2);
    record.address(("APP14Flags0", "Flags 0"), 2);
    record.address(("APP14Flags1", "Flags 1"), 2);
    record.code(("ColorTransform", "Color transform"), 1, |n| match n {
        0 => Some("none, RGB or CMYK"),
        1 => Some("YCbCr"),
        2 => Some("YCCK"),
        _ => None,
    });
    Payload { fields: record.fields, value: None, size: None, label: Some("Adobe".to_string()) }
}

/// Reads the offsets in the file of the images after the first from the TIFF at `at` of an MPF segment.
///
/// Each entry of the MP Entry value has 16 bytes, and its offset counts from the start of the TIFF. The first image
/// has the offset 0.
fn mpf_images(tiff: &[u8], at: u64) -> Option<Vec<u64>> {
    let order = match tiff.get(..2)? {
        b"II" => Order::Little,
        b"MM" => Order::Big,
        _ => return None,
    };
    let directory = usize::try_from(order.u32(tiff, 4)?).ok()?;
    let count = usize::from(order.u16(tiff, directory)?);
    let entry = (0..count)
        .map(|k| directory + 2 + 12 * k)
        .find(|&entry| order.u16(tiff, entry) == Some(0xB002))?;
    let size = usize::try_from(order.u32(tiff, entry + 4)?).ok()?;
    let offset = usize::try_from(order.u32(tiff, entry + 8)?).ok()?;
    let entries = tiff.get(offset..offset.checked_add(size)?)?;
    let offsets = entries.as_chunks::<16>().0.iter().filter_map(|entry| order.u32(entry, 8));
    Some(offsets.filter(|&n| n != 0).map(|n| at + u64::from(n)).collect())
}

/// Splits the header of a JFIF segment after the identifier at `at` into fields.
fn jfif(bytes: &[u8], at: u64) -> Vec<Field> {
    let mut record = Record::new(bytes, at, Order::Big);
    record.number("version", 2, |n| format!("{}.{:02}", n >> 8, n & 0xFF));
    record.code("units", 1, |n| match n {
        0 => Some("aspect ratio"),
        1 => Some("dots per inch"),
        2 => Some("dots per centimeter"),
        _ => None,
    });
    record.count("Xdensity", 2);
    record.count("Ydensity", 2);
    let width = record.count(("Xthumbnail", "Thumbnail width"), 1).unwrap_or(0);
    let height = record.count(("Ythumbnail", "Thumbnail height"), 1).unwrap_or(0);
    let end = record.offset();
    let mut fields = record.fields;
    // The thumbnail is 3 bytes of RGB for each pixel.
    let tail = (end + 3 * width * height).min(at + bytes.len() as u64);
    fields.push(blob("Thumbnail", end..tail));
    fields
}

/// The most directories that the TIFF of an EXIF segment reads, so that directories that point at each other end.
const MAX_DIRECTORIES: usize = 16;

/// Splits the TIFF data of an EXIF segment at `at` into its header, directories and the values outside them.
fn tiff(bytes: &[u8], at: u64) -> Vec<Field> {
    let order = match bytes.get(..2) {
        Some(b"II") => Order::Little,
        Some(b"MM") => Order::Big,
        _ => return Vec::new(),
    };
    let mut record = Record::new(bytes, at, order);
    let words = if order == Order::Little { "II · little-endian" } else { "MM · big-endian" };
    record.raw("Byte order", 2, words);
    record.count("Magic", 2);
    let offset = record.address("IFD0 offset", 4);
    let mut fields = vec![Field::new("TIFF header", "", at..record.offset()).with(record.fields)];
    let mut queue: Vec<(String, u64)> =
        offset.map(|n| ("IFD0".to_string(), n)).into_iter().collect();
    let mut seen = Vec::new();
    while let Some((name, offset)) = queue.pop() {
        if seen.len() >= MAX_DIRECTORIES || seen.contains(&offset) {
            continue;
        }
        seen.push(offset);
        // A directory inside the header would overlap it.
        let offset = usize::try_from(offset).ok().filter(|&n| n >= 8 && n < bytes.len());
        let Some(directory) = offset.and_then(|n| directory(bytes, n, at, order, &name)) else {
            continue;
        };
        fields.push(directory.field);
        fields.extend(directory.values);
        // Only the chain of IFD0 goes on to a next directory, such as IFD1 of the thumbnail.
        let number = name.strip_prefix("IFD").and_then(|n| n.parse::<usize>().ok());
        if let Some((number, next)) = number.zip(directory.next.filter(|&n| n != 0)) {
            queue.push((format!("IFD{}", number + 1), next));
        }
        queue.extend(directory.links);
    }
    fields
}

/// The field of a TIFF directory and of the values and directories that its entries point at.
struct Directory {
    field: Field,
    values: Vec<Field>,
    /// The names and offsets of the directories that its entries point at, such as the Exif IFD.
    links: Vec<(String, u64)>,
    next: Option<u64>,
}

/// Reads the directory `name` at `offset` in the TIFF `bytes` that start at `at` in the file.
fn directory(bytes: &[u8], offset: usize, at: u64, order: Order, name: &str) -> Option<Directory> {
    let start = at + offset as u64;
    let mut record = Record::new(&bytes[offset..], start, order);
    let count = record.count("Count", 2).unwrap_or(0) as usize;
    let mut end = record.offset();
    let mut fields = record.fields;
    let mut values = Vec::new();
    let mut links = Vec::new();
    let (mut thumbnail, mut thumbnail_size) = (None, None);
    let (mut strips, mut strip_sizes) = (Vec::new(), Vec::new());
    let mut whole = true;
    for k in 0..count {
        let from = offset + 2 + 12 * k;
        let Some(entry) = bytes.get(from..from + 12) else {
            whole = false;
            break;
        };
        end = at + from as u64 + 12;
        match order.u16(entry, 0) {
            Some(0x0111) => strips = numbers(bytes, entry, order),
            Some(0x0117) => strip_sizes = numbers(bytes, entry, order),
            _ => {}
        }
        let entry = directory_entry(bytes, entry, at, end - 12, order);
        match (entry.tag, entry.number) {
            (0x8769, Some(n)) => links.push(("Exif IFD".to_string(), n)),
            (0x8825, Some(n)) => links.push(("GPS IFD".to_string(), n)),
            (0xA005, Some(n)) => links.push(("Interop IFD".to_string(), n)),
            (0x0201, n) => thumbnail = n,
            (0x0202, n) => thumbnail_size = n,
            _ => {}
        }
        values.extend(entry.value);
        fields.push(entry.field);
    }
    let next = offset + 2 + 12 * count;
    let mut next_offset = None;
    if whole {
        let mut record =
            Record::new(bytes.get(next..).unwrap_or_default(), at + next as u64, order);
        next_offset = record.address("Next IFD offset", 4);
        if next_offset.is_some() {
            end = record.offset();
            fields.extend(record.fields);
        }
    }
    let tail = bytes.len() as u64;
    if let Some((from, size)) = thumbnail.zip(thumbnail_size).filter(|&(from, _)| from < tail) {
        values.push(blob("Thumbnail", at + from..at + from.saturating_add(size).min(tail)));
    }
    // An uncompressed thumbnail keeps its pixels in strips.
    for (from, size) in strips.into_iter().zip(strip_sizes).filter(|&(from, _)| from < tail) {
        let range = at + from..at + from.saturating_add(size).min(tail);
        values.push(blob("Thumbnail strip", range));
    }
    let field = Field::new(name, in_entries(count), start..end).with(fields);
    (start < end).then_some(Directory { field, values, links, next: next_offset })
}

/// The most strips of a thumbnail that a reader lists.
const MAX_STRIPS: usize = 1024;

/// Reads the unsigned numbers of a TIFF directory `entry` of type SHORT or LONG, in line or at their offset.
fn numbers(bytes: &[u8], entry: &[u8], order: Order) -> Vec<u64> {
    let width = match order.u16(entry, 2) {
        Some(3) => 2,
        Some(4) => 4,
        _ => return Vec::new(),
    };
    let count = order.u32(entry, 4).map_or(0, |n| n as usize).min(MAX_STRIPS);
    let data = match count * width {
        0..=4 => entry.get(8..12),
        total => order
            .u32(entry, 8)
            .and_then(|offset| bytes.get(offset as usize..(offset as usize).checked_add(total)?)),
    };
    let Some(data) = data else { return Vec::new() };
    (0..count)
        .filter_map(|k| match width {
            2 => order.u16(data, 2 * k).map(u64::from),
            _ => order.u32(data, 4 * k).map(u64::from),
        })
        .collect()
}

/// The field of an entry of a TIFF directory.
///
/// `number` is its first value where that is a short or a long. `value` is the field of the value where the value
/// is outside the entry.
struct Entry {
    field: Field,
    tag: u64,
    number: Option<u64>,
    value: Option<Field>,
}

/// Reads one entry of 12 bytes at `at` in a TIFF directory.
///
/// The value may be at an offset in `tiff`, which starts at `base` in the file.
fn directory_entry(tiff: &[u8], entry: &[u8], base: u64, at: u64, order: Order) -> Entry {
    let mut record = Record::new(entry, at, order);
    let tag = record.code("Tag", 2, |n| tag_name(n).map(|(name, _)| name)).unwrap_or_default();
    let kind = record.code("Type", 2, |n| type_name(n).map(|(name, _)| name)).unwrap_or_default();
    let count = record.count("Count", 4).unwrap_or_default();
    let (name, label) = tag_name(tag).map_or_else(
        || (format!("Tag {}", hex(tag, 2)), ""),
        |(name, label)| (name.to_string(), label),
    );
    let size =
        type_name(kind).and_then(|(_, width)| usize::try_from(count).ok()?.checked_mul(width));
    let mut outside = None;
    let data = match size {
        Some(size) if size <= 4 => {
            let data = entry.get(8..8 + size).unwrap_or_default();
            record.raw("Value", 4, value(data, kind, order));
            Some(data)
        }
        Some(size) => {
            let offset = record.address("Offset", 4).and_then(|n| usize::try_from(n).ok());
            let range = offset.and_then(|offset| Some(offset..offset.checked_add(size)?));
            let range = range.filter(|range| range.end <= tiff.len());
            outside = range.clone();
            range.map(|range| &tiff[range])
        }
        // The width of a value of an unknown type is unknown, so these bytes may hold the value or its offset.
        None => {
            let word = entry.get(8..12).and_then(|word| order.u32(word, 0)).unwrap_or_default();
            record.raw("Value or offset", 4, hex(u64::from(word), 4));
            None
        }
    };
    let text = data.map(|data| value(data, kind, order)).unwrap_or_default();
    let number = data.filter(|_| count > 0).and_then(|data| match kind {
        3 => order.u16(data, 0).map(u64::from),
        4 | 13 => order.u32(data, 0).map(u64::from),
        _ => None,
    });
    let value = outside.map(|range| {
        let range = base + range.start as u64..base + range.end as u64;
        Field::new(format!("{name} value"), text.clone(), range).labeled(label)
    });
    let field = Field::new(name, text, at..at + 12).labeled(label).with(record.fields);
    Entry { field, tag, number, value }
}

/// Maps a common TIFF `tag` to its name in the TIFF or Exif spec, such as `Make`, and plain words where they help.
fn tag_name(tag: u64) -> Option<(&'static str, &'static str)> {
    Some(match tag {
        0x0100 => ("ImageWidth", "Width"),
        0x0101 => ("ImageLength", "Height"),
        0x0103 => ("Compression", ""),
        0x0106 => ("PhotometricInterpretation", "Color space"),
        0x010E => ("ImageDescription", "Description"),
        0x010F => ("Make", ""),
        0x0110 => ("Model", ""),
        0x0112 => ("Orientation", ""),
        0x011A => ("XResolution", ""),
        0x011B => ("YResolution", ""),
        0x0128 => ("ResolutionUnit", ""),
        0x0131 => ("Software", ""),
        0x0132 => ("DateTime", "Modified"),
        0x013B => ("Artist", ""),
        0x0201 => ("JPEGInterchangeFormat", "Thumbnail"),
        0x0202 => ("JPEGInterchangeFormatLength", "Thumbnail size"),
        0x0213 => ("YCbCrPositioning", ""),
        0x8298 => ("Copyright", ""),
        0x8769 => ("ExifIFDPointer", "Exif directory"),
        0x8825 => ("GPSInfoIFDPointer", "GPS directory"),
        0xA005 => ("InteroperabilityIFDPointer", "Interoperability directory"),
        0xB000 => ("MPFVersion", "MPF version"),
        0xB001 => ("NumberOfImages", "Images"),
        0xB002 => ("MPEntry", "Image entries"),
        _ => return None,
    })
}

/// Names a TIFF type and gives the width in bytes of each of its values.
fn type_name(kind: u64) -> Option<(&'static str, usize)> {
    Some(match kind {
        1 => ("byte", 1),
        2 => ("ASCII", 1),
        3 => ("short", 2),
        4 => ("long", 4),
        5 => ("rational", 8),
        6 => ("signed byte", 1),
        7 => ("undefined", 1),
        8 => ("signed short", 2),
        9 => ("signed long", 4),
        10 => ("signed rational", 8),
        11 => ("float", 4),
        12 => ("double", 8),
        13 => ("IFD", 4),
        129 => ("UTF-8", 1),
        _ => return None,
    })
}

/// Writes one value of a TIFF type.
type Show = fn(&[u8], Order) -> Option<String>;

/// Writes the values `data` of a TIFF type, such as `“Canon”`, `6` or `72/1`.
///
/// A long list or text ends with `…`. Many entries may share the same data, so the cost of one is bounded.
fn value(data: &[u8], kind: u64, order: Order) -> String {
    /// The most values of a list in a field.
    const MAX_VALUES: usize = 8;
    /// The most bytes of a text in a field.
    const MAX_TEXT: usize = 1024;
    let (width, show): (usize, Show) = match kind {
        2 | 129 => {
            let head = &data[..data.len().min(MAX_TEXT)];
            let words = head.split(|&b| b == 0).next().unwrap_or_default();
            let encoding = if kind == 2 { Encoding::Ascii } else { Encoding::Utf8 };
            let more = if words.len() < data.len() && words.len() == MAX_TEXT { "…" } else { "" };
            return format!("“{}{more}”", text(words, encoding));
        }
        1 | 7 => (1, |w, _| Some(w[0].to_string())),
        6 => (1, |w, _| Some((w[0] as i8).to_string())),
        3 => (2, |w, order| Some(order.u16(w, 0)?.to_string())),
        8 => (2, |w, order| Some((order.u16(w, 0)? as i16).to_string())),
        4 | 13 => (4, |w, order| Some(order.u32(w, 0)?.to_string())),
        9 => (4, |w, order| Some((order.u32(w, 0)? as i32).to_string())),
        11 => (4, |w, order| Some(f32::from_bits(order.u32(w, 0)?).to_string())),
        5 => (8, |w, order| Some(format!("{}/{}", order.u32(w, 0)?, order.u32(w, 4)?))),
        10 => {
            (8, |w, order| Some(format!("{}/{}", order.u32(w, 0)? as i32, order.u32(w, 4)? as i32)))
        }
        12 => (8, |w, order| {
            let (first, second) = (u64::from(order.u32(w, 0)?), u64::from(order.u32(w, 4)?));
            let bits = match order {
                Order::Little => second << 32 | first,
                Order::Big => first << 32 | second,
            };
            Some(f64::from_bits(bits).to_string())
        }),
        _ => return String::new(),
    };
    let values = data.chunks_exact(width);
    let more = if values.len() > MAX_VALUES { ", …" } else { "" };
    let first_values: Vec<String> =
        values.take(MAX_VALUES).filter_map(|w| show(w, order)).collect();
    first_values.join(", ") + more
}

#[cfg(test)]
mod tests {
    use super::super::tests::{child, names, read, read_tiled};
    use super::*;

    /// Wraps `payload` in a segment of `marker` with its length.
    fn segment(marker: u8, payload: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0xFF, marker];
        bytes.extend((payload.len() as u16 + 2).to_be_bytes());
        bytes.extend(payload);
        bytes
    }

    /// Writes a JPEG of 4,032 × 3,024 pixels with JFIF, EXIF, a comment and a scan, then `trailer` past its end.
    fn jpeg(trailer: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8];
        bytes.extend(segment(0xE0, b"JFIF\0\x01\x02\x01\0\x48\0\x48\0\0"));
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x02".to_vec();
        exif.extend([0x01, 0x0F, 0, 2, 0, 0, 0, 4, b'D', b'e', b'd', 0]);
        exif.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0]);
        exif.extend([0; 4]);
        bytes.extend(segment(0xE1, &exif));
        bytes.extend(segment(0xFE, b"made by ded"));
        let mut table = vec![0];
        table.extend([1; 64]);
        bytes.extend(segment(0xDB, &table));
        bytes.extend(segment(
            0xC0,
            &[8, 0x0B, 0xD0, 0x0F, 0xC0, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1],
        ));
        let mut huffman = vec![0x10, 0, 2];
        huffman.extend([0; 14]);
        huffman.extend([0x01, 0x02]);
        bytes.extend(segment(0xC4, &huffman));
        bytes.extend(segment(0xDA, &[1, 1, 0x00, 0, 63, 0]));
        bytes.extend([0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD0, 0x56]);
        bytes.extend([0xFF, 0xD9]);
        bytes.extend(trailer);
        bytes
    }

    #[test]
    fn a_jpeg_reads_as_its_segments_and_scan_with_its_frame_exif_and_comment_named() {
        let root = read_tiled(fields, &jpeg(b"tail"));
        assert_eq!(root.value, "4,032 × 3,024");
        assert_eq!(
            names(&root),
            [
                "SOI", "APP0 · JFIF", "APP1 · Exif", "COM", "DQT", "SOF0", "DHT", "SOS",
                "Scan data", "EOI", "Trailing bytes"
            ]
        );
        let jfif = child(&root, "APP0 · JFIF");
        assert_eq!(names(jfif)[..4], ["Marker", "Lp", "identifier", "version"]);
        assert_eq!(child(jfif, "version").value, "1.02");
        assert_eq!(child(jfif, "units").value, "1 · dots per inch");
        let tiff = child(child(&root, "APP1 · Exif"), "TIFF");
        assert_eq!(child(child(tiff, "TIFF header"), "Byte order").value, "MM · big-endian");
        let directory = child(tiff, "IFD0");
        assert_eq!(names(directory), ["Count", "Make", "Orientation", "Next IFD offset"]);
        assert_eq!(child(directory, "Make").value, "“Ded”");
        assert_eq!(child(child(directory, "Orientation"), "Type").value, "3 · short");
        assert_eq!(child(directory, "Orientation").value, "6");
        assert_eq!(child(&root, "COM").value, "made by ded");
        let frame = child(&root, "SOF0");
        assert_eq!(child(frame, "Marker").value, "0xFFC0 · baseline");
        assert_eq!(child(frame, "X").value, "4,032");
        assert_eq!(child(frame, "X").label, "Width");
        assert_eq!(child(frame, "Lf").label, "Length");
        assert_eq!(child(child(frame, "Component 1"), "H, V").value, "2 × 2");
        assert_eq!(child(child(&root, "DHT"), "AC table 0").value, "2 codes");
        assert_eq!(child(&root, "Scan data").value, "7 bytes");
        assert_eq!(child(&root, "Trailing bytes").value, "4 bytes");
    }

    #[test]
    fn an_adobe_segment_ends_its_identifier_before_the_version_and_names_the_transform() {
        let mut bytes = vec![0xFF, 0xD8];
        bytes.extend(segment(0xEE, b"Adobe\x00\x64\x80\x00\x00\x00\x02"));
        bytes.extend([0xFF, 0xD9]);
        let root = read_tiled(fields, &bytes);
        let adobe = child(&root, "APP14 · Adobe");
        assert_eq!(
            names(adobe),
            [
                "Marker",
                "Lp",
                "identifier",
                "DCTEncodeVersion",
                "APP14Flags0",
                "APP14Flags1",
                "ColorTransform"
            ]
        );
        assert_eq!(child(adobe, "identifier").range, 6..11);
        assert_eq!(child(adobe, "DCTEncodeVersion").value, "100");
        assert_eq!(child(adobe, "APP14Flags0").value, "0x8000");
        assert_eq!(child(adobe, "ColorTransform").value, "2 · YCCK");
    }

    #[test]
    fn a_jpeg_ls_frame_names_its_markers_and_its_scan_keeps_bytes_after_0xff_below_0x80() {
        let mut bytes = vec![0xFF, 0xD8];
        bytes.extend(segment(0xF7, &[8, 0, 2, 0, 3, 1, 1, 0x11, 0]));
        bytes.extend(segment(0xF8, &[1, 0, 255, 0, 3, 0, 7, 0, 21, 0, 64]));
        bytes.extend(segment(0xDA, &[1, 1, 0, 2, 0, 0]));
        bytes.extend([0x12, 0xFF, 0x7F, 0x34]);
        bytes.extend([0xFF, 0xD9]);
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "3 × 2");
        assert_eq!(names(&root), ["SOI", "SOF55", "LSE", "SOS", "Scan data", "EOI"]);
        assert_eq!(child(child(&root, "SOF55"), "Marker").value, "0xFFF7 · JPEG-LS");
        let parameters = child(&root, "LSE");
        assert_eq!(child(parameters, "Ll").label, "Length");
        assert_eq!(child(parameters, "ID").value, "1 · preset coding parameters");
        assert_eq!(child(parameters, "RESET").value, "64");
        let scan = child(&root, "SOS");
        assert_eq!(names(scan)[4..], ["NEAR", "ILV", "Ah, Al"]);
        assert_eq!(child(scan, "NEAR").value, "2");
        assert_eq!(child(&root, "Scan data").value, "4 bytes");
    }

    #[test]
    fn a_frame_of_height_0_takes_its_height_from_dnl_and_a_hierarchical_one_from_dhp() {
        let mut bytes = vec![0xFF, 0xD8];
        bytes.extend(segment(0xC9, &[8, 0, 0, 0x02, 0x80, 1, 1, 0x11, 0]));
        bytes.extend(segment(0xDA, &[1, 1, 0x00, 0, 63, 0]));
        bytes.extend([0x12, 0x34]);
        bytes.extend(segment(0xDC, &[0x01, 0xE0]));
        bytes.extend([0xFF, 0xD9]);
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "640 × 480");
        assert_eq!(child(child(&root, "DNL"), "NL").value, "480");
        let marker = child(child(&root, "SOF9"), "Marker");
        assert_eq!(marker.value, "0xFFC9 · extended sequential, arithmetic");
        let mut bytes = vec![0xFF, 0xD8];
        bytes.extend(segment(0xDE, &[8, 0, 100, 0, 200, 1, 1, 0x11, 0]));
        bytes.extend(segment(0xC5, &[8, 0, 50, 0, 100, 1, 1, 0x11, 0]));
        bytes.extend([0xFF, 0xD9]);
        let root = read(fields, &bytes).unwrap();
        assert_eq!(root.value, "200 × 100");
        assert_eq!(child(child(&root, "DHP"), "X").value, "200");
    }

    #[test]
    fn a_jfif_thumbnail_spans_three_bytes_for_each_of_its_pixels() {
        let mut bytes = vec![0xFF, 0xD8];
        bytes.extend(segment(0xE0, b"JFIF\0\x01\x02\x00\0\x01\0\x01\x01\x01\xAA\xBB\xCC\xDD"));
        bytes.extend([0xFF, 0xD9]);
        let root = read_tiled(fields, &bytes);
        let jfif = child(&root, "APP0 · JFIF");
        assert_eq!(child(jfif, "Thumbnail").range, 0x14..0x17);
        assert_eq!(names(jfif).last(), Some(&"Data"));
    }

    #[test]
    fn an_exif_segment_reads_its_sub_directories_the_values_they_point_at_and_its_thumbnail() {
        let mut tiff = b"MM\0\x2a\0\0\0\x08\0\x03".to_vec();
        tiff.extend([0x01, 0x0F, 0, 2, 0, 0, 0, 8, 0, 0, 0, 50]);
        tiff.extend([0x87, 0x69, 0, 4, 0, 0, 0, 1, 0, 0, 0, 58]);
        tiff.extend([0x99, 0x99, 0, 99, 0, 0, 0, 1, 0, 0, 0, 1]);
        tiff.extend([0, 0, 0, 104]);
        tiff.extend(b"Ded Cam\0");
        tiff.extend([0, 2]);
        tiff.extend([0x82, 0x9A, 0, 5, 0, 0, 0, 1, 0, 0, 0, 88]);
        tiff.extend([0x92, 0x01, 0, 10, 0, 0, 0, 1, 0, 0, 0, 96]);
        tiff.extend([0; 4]);
        tiff.extend([0, 0, 0, 1, 0, 0, 0, 100]);
        tiff.extend([0xFF, 0xFF, 0xFF, 0xFD, 0, 0, 0, 2]);
        tiff.extend([0, 2]);
        tiff.extend([0x02, 0x01, 0, 4, 0, 0, 0, 1, 0, 0, 0, 134]);
        tiff.extend([0x02, 0x02, 0, 4, 0, 0, 0, 1, 0, 0, 0, 4]);
        tiff.extend([0; 4]);
        tiff.extend([0xFF, 0xD8, 0xFF, 0xD9]);
        let mut bytes = vec![0xFF, 0xD8];
        let mut exif = EXIF.to_vec();
        exif.extend(&tiff);
        bytes.extend(segment(0xE1, &exif));
        bytes.extend([0xFF, 0xD9]);
        let root = read_tiled(fields, &bytes);
        let tiff = child(child(&root, "APP1 · Exif"), "TIFF");
        assert_eq!(
            names(tiff),
            [
                "TIFF header",
                "IFD0",
                "Make value",
                "Exif IFD",
                "Tag 0x829A value",
                "Tag 0x9201 value",
                "IFD1",
                "Thumbnail"
            ]
        );
        // The TIFF starts after the marker, the length and the 6 bytes of the identifier.
        let base = 12;
        assert_eq!(child(tiff, "Make value").range, base + 50..base + 58);
        assert_eq!(child(tiff, "Make value").value, "“Ded Cam”");
        assert_eq!(child(tiff, "Exif IFD").range, base + 58..base + 88);
        assert_eq!(child(tiff, "Exif IFD").value, "2 entries");
        assert_eq!(child(tiff, "Tag 0x829A value").value, "1/100");
        assert_eq!(child(tiff, "Tag 0x9201 value").value, "-3/2");
        assert_eq!(child(tiff, "Thumbnail").range, base + 134..base + 138);
        let unknown = child(child(tiff, "IFD0"), "Tag 0x9999");
        assert_eq!(names(unknown), ["Tag", "Type", "Count", "Value or offset"]);
    }

    #[test]
    fn tiff_values_of_signed_float_and_utf8_types_are_written() {
        assert_eq!(value(&[0xFE, 0x02], 6, Order::Big), "-2, 2");
        assert_eq!(value(&[0xFF, 0xFE], 8, Order::Big), "-2");
        assert_eq!(value(&[0xFE, 0xFF, 0xFF, 0xFF], 9, Order::Little), "-2");
        assert_eq!(value(&1.5f32.to_be_bytes(), 11, Order::Big), "1.5");
        assert_eq!(value(&(-0.25f64).to_le_bytes(), 12, Order::Little), "-0.25");
        assert_eq!(value("café\0".as_bytes(), 129, Order::Big), "“café”");
    }

    #[test]
    fn the_images_after_the_end_of_a_jpeg_read_as_images_where_they_follow_it_or_mpf_lists_them() {
        let mut mpf = MPF.to_vec();
        mpf.extend(b"MM\0\x2a\0\0\0\x08\0\x01");
        mpf.extend([0xB0, 0x02, 0, 7, 0, 0, 0, 32, 0, 0, 0, 26]);
        mpf.extend([0; 4]);
        mpf.extend([0x20, 0x03, 0, 0, 0, 0, 0, 70, 0, 0, 0, 0, 0, 0, 0, 0]);
        mpf.extend([0, 0, 0, 0, 0, 0, 0, 17, 0, 0, 0, 62, 0, 0, 0, 0]);
        let mut bytes = vec![0xFF, 0xD8];
        bytes.extend(segment(0xE2, &mpf));
        bytes.extend([0xFF, 0xD9, 0, 0]);
        bytes.extend([0xFF, 0xD8]);
        bytes.extend(segment(0xC0, &[8, 0, 2, 0, 3, 1, 1, 0x11, 0]));
        bytes.extend([0xFF, 0xD9, 0xFF, 0xD8, 0xFF, 0xD9]);
        bytes.extend(b"tail");
        let root = read_tiled(fields, &bytes);
        assert_eq!(
            names(&root),
            ["SOI", "APP2 · MPF", "EOI", "Unused bytes", "Image 2", "Image 3", "Trailing bytes"]
        );
        let second = child(&root, "Image 2");
        assert_eq!((second.range.clone(), second.value.as_str()), (72..89, "3 × 2"));
        assert_eq!(names(second), ["SOI", "SOF0", "EOI"]);
        assert_eq!(child(&root, "Image 3").range, 89..93);
        let tiff = child(child(&root, "APP2 · MPF"), "TIFF");
        assert_eq!(child(tiff, "MPEntry value").range, 36..68);
    }

    #[test]
    fn a_jpeg_that_sips_wrote_matches_the_offsets_of_an_independent_walk_and_of_file() {
        let bytes = include_bytes!("samples/jpeg-exif-sips.jpg");
        let root = read_tiled(fields, bytes);
        // `file` says "Exif Standard: [TIFF image data, big-endian, direntries=4 …], baseline, precision 8, 60x40".
        assert_eq!(root.value, "60 × 40");
        assert_eq!(
            names(&root),
            [
                "SOI",
                "APP0 · JFIF",
                "APP1 · Exif",
                "APP13 · Photoshop 3.0",
                "SOF0",
                "DHT",
                "DHT",
                "DHT",
                "DHT",
                "DQT",
                "DQT",
                "DRI",
                "SOS",
                "Scan data",
                "EOI"
            ]
        );
        let exif = child(&root, "APP1 · Exif");
        assert_eq!(exif.range, 20..150);
        let tiff = child(exif, "TIFF");
        assert_eq!(
            names(tiff),
            ["TIFF header", "IFD0", "XResolution value", "YResolution value", "Exif IFD"]
        );
        assert_eq!(child(tiff, "IFD0").range, 38..92);
        assert_eq!(child(tiff, "XResolution value").range, 92..100);
        assert_eq!(child(tiff, "XResolution value").value, "72/1");
        assert_eq!(child(tiff, "YResolution value").range, 100..108);
        assert_eq!(child(tiff, "Exif IFD").range, 108..150);
        assert_eq!(child(tiff, "Exif IFD").value, "3 entries");
        assert_eq!(child(&root, "SOF0").range, 208..227);
        assert_eq!(child(&root, "Scan data").range, 817..884);
        assert_eq!(child(&root, "EOI").range, 884..886);
        let head = &bytes[..];
        assert_eq!(crate::magic::name(head, bytes.len() as u64).as_deref(), Some("JPEG, 60 × 40"));
    }

    #[test]
    fn a_jpeg_cut_anywhere_or_with_garbage_after_its_start_gives_fields_that_nest() {
        let bytes = jpeg(b"");
        for end in 3..bytes.len() {
            let root = read_tiled(fields, &bytes[..end]);
            assert_eq!(root.range.end, end as u64);
        }
        let root = read(fields, &[0xFF, 0xD8, 0xFF, 0xFF, 0x00, 0x13, 0x37]).unwrap();
        assert_eq!(names(&root), ["SOI", "Trailing bytes"]);
        assert!(read(fields, b"GIF89a").is_none());
    }

    #[test]
    fn stray_bytes_between_segments_are_extraneous_and_the_walk_goes_on_to_the_next_marker() {
        let mut bytes = jpeg(b"");
        let table = bytes.windows(2).position(|pair| pair == [0xFF, 0xDB]).unwrap();
        bytes.splice(table..table, [0, 0, 0]);
        let root = read_tiled(fields, &bytes);
        let stray = child(&root, "Extraneous bytes");
        assert_eq!(stray.range, table as u64..table as u64 + 3);
        assert_eq!(names(&root).last(), Some(&"EOI"));
    }

    #[test]
    fn an_uncompressed_thumbnail_reads_each_of_its_strips() {
        let mut tiff = b"MM\0\x2a\0\0\0\x08\0\x02".to_vec();
        tiff.extend([0x01, 0x11, 0, 4, 0, 0, 0, 2, 0, 0, 0, 38]);
        tiff.extend([0x01, 0x17, 0, 3, 0, 0, 0, 2, 0, 3, 0, 5]);
        tiff.extend([0; 4]);
        tiff.extend([0, 0, 0, 46, 0, 0, 0, 49]);
        tiff.extend([1, 2, 3, 4, 5, 6, 7, 8]);
        let mut bytes = vec![0xFF, 0xD8];
        let mut exif = EXIF.to_vec();
        exif.extend(&tiff);
        bytes.extend(segment(0xE1, &exif));
        bytes.extend([0xFF, 0xD9]);
        let root = read_tiled(fields, &bytes);
        let tiff = child(child(&root, "APP1 · Exif"), "TIFF");
        let base = 12;
        let strips: Vec<_> = tiff
            .children
            .iter()
            .filter(|field| field.name == "Thumbnail strip")
            .map(|field| field.range.clone())
            .collect();
        assert_eq!(strips, [base + 46..base + 49, base + 49..base + 54]);
    }

    #[test]
    fn a_long_list_or_text_in_a_tiff_value_is_cut_short() {
        assert_eq!(value(&[7; 60_000], 7, Order::Big), "7, 7, 7, 7, 7, 7, 7, 7, …");
        assert_eq!(value(&[7; 8], 1, Order::Big), "7, 7, 7, 7, 7, 7, 7, 7");
        assert_eq!(value(&[b'a'; 60_000], 2, Order::Big), format!("“{}…”", "a".repeat(1024)));
        assert_eq!(value(&[b'a'; 1024], 2, Order::Big), format!("“{}”", "a".repeat(1024)));
    }

    #[test]
    fn four_components_have_no_names_and_ducky_has_no_nul() {
        let four = [&[8, 0, 1, 0, 1, 4][..], &[1, 0x11, 0].repeat(4)].concat();
        assert_eq!(frame(&four, 0).fields[4].value, "");
        let three = [&[8, 0, 1, 0, 1, 3][..], &[1, 0x11, 0].repeat(3)].concat();
        assert_eq!(frame(&three, 0).fields[4].value, "Y");
        assert_eq!(application(0xEC, b"Ducky\0\x01\0\x04", 0).fields[0].range, 0..5);
    }
}

use super::{Magic, Order, array, bytes, channels, clock, has, u24_le};
use crate::id3::tag_size;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG: &[u8] = b"\xff\xd8\xff";

/// Returns the width and height in pixels that the head of a PNG, a JPEG or a GIF gives.
pub fn size(head: &[u8]) -> Option<(u32, u32)> {
    png_size(head).or_else(|| jpeg_size(head)).or_else(|| gif_size(head))
}

/// The images that only their magic names.
pub(super) const MAGIC: [Magic; 4] = [
    (0, b"II*\0", "TIFF"),
    (0, b"MM\0*", "TIFF"),
    (0, b"II+\0", "BigTIFF"),
    (0, b"MM\0+", "BigTIFF"),
];

/// Appends the size of an image to its name.
fn sized(name: &mut String, size: Option<(u32, u32)>) {
    if let Some((width, height)) = size {
        name.push_str(&format!(", {width} × {height}"));
    }
}

/// Whether the head of a PNG starts with an `IHDR` chunk of the 13 bytes that the spec gives it.
fn png_header(head: &[u8]) -> bool {
    head.starts_with(PNG) && has(head, 12, b"IHDR") && Order::Big.u32(head, 8) == Some(13)
}

fn png_size(head: &[u8]) -> Option<(u32, u32)> {
    png_header(head).then_some(())?;
    Some((Order::Big.u32(head, 16)?, Order::Big.u32(head, 20)?))
}

pub(super) fn png(head: &[u8], _len: u64) -> Option<String> {
    if !head.starts_with(PNG) {
        return None;
    }
    let mut name = String::from("PNG");
    if !png_header(head) {
        return Some(name);
    }
    sized(&mut name, png_size(head));
    let color = match head.get(25) {
        Some(0) => Some("grayscale"),
        Some(2) => Some("RGB"),
        Some(3) => Some("indexed"),
        Some(4) => Some("grayscale with alpha"),
        Some(6) => Some("RGBA"),
        _ => None,
    };
    if let (Some(depth), Some(color)) = (head.get(24), color) {
        name.push_str(&format!(", {depth}-bit {color}"));
    }
    if head.get(28) == Some(&1) {
        name.push_str(", interlaced");
    }
    Some(name)
}

/// Returns the offset and the marker of the first start-of-frame or DHP segment that the head of a JPEG reaches.
///
/// A DHP segment comes before the frames of a hierarchical JPEG and gives the size of the whole image in the
/// layout of a frame header.
fn jpeg_frame(head: &[u8]) -> Option<(usize, u8)> {
    head.starts_with(JPEG).then_some(())?;
    let mut at = 2;
    loop {
        let [0xff, marker] = array(head, at)? else { return None };
        match marker {
            // A marker may be preceded by any number of fill bytes.
            0xff => at += 1,
            0x01 | 0xd0..=0xd7 => at += 2,
            0xd9 | 0xda => return None,
            0xc0..=0xcf | 0xde if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                return Some((at, marker));
            }
            _ => match Order::Big.u16(head, at + 2)? {
                segment_len @ 2.. => at += 2 + usize::from(segment_len),
                _ => return None,
            },
        }
    }
}

fn jpeg_size(head: &[u8]) -> Option<(u32, u32)> {
    let (at, _) = jpeg_frame(head)?;
    let (height, width) = (Order::Big.u16(head, at + 5)?, Order::Big.u16(head, at + 7)?);
    // A height of 0 leaves the height to a DNL segment after the first scan.
    (height > 0).then_some(())?;
    Some((width.into(), height.into()))
}

/// Reads a JPEG.
pub(super) fn jpeg(head: &[u8], _len: u64) -> Option<String> {
    if !head.starts_with(JPEG) {
        return None;
    }
    let mut name = String::from("JPEG");
    sized(&mut name, jpeg_size(head));
    if let Some((_, 0xc2 | 0xc6 | 0xca | 0xce)) = jpeg_frame(head) {
        name.push_str(", progressive");
    }
    Some(name)
}

fn gif_size(head: &[u8]) -> Option<(u32, u32)> {
    head.starts_with(b"GIF8").then_some(())?;
    Some((Order::Little.u16(head, 6)?.into(), Order::Little.u16(head, 8)?.into()))
}

pub(super) fn gif(head: &[u8], _len: u64) -> Option<String> {
    let name = match bytes(head, 0, 6)? {
        b"GIF87a" => "GIF87a",
        b"GIF89a" => "GIF89a",
        _ => return None,
    };
    let mut name = String::from(name);
    sized(&mut name, gif_size(head));
    Some(name)
}

/// Reads a RIFF container.
pub(super) fn riff(head: &[u8], len: u64) -> Option<String> {
    match (bytes(head, 0, 4)?, bytes(head, 8, 4)) {
        (b"RIFF", Some(b"WEBP")) => Some(webp(head)),
        (b"RIFF" | b"RF64", Some(b"WAVE")) => Some(wave(head, len)),
        (b"RIFF", Some(b"AVI ")) => Some("AVI".into()),
        (b"RIFF", _) => Some("RIFF".into()),
        _ => None,
    }
}

/// Finds where the data of the RIFF chunk `id` starts, walking the chunks in the head.
fn riff_find(head: &[u8], id: &[u8; 4]) -> Option<usize> {
    let mut at = 12usize;
    loop {
        let chunk: [u8; 4] = array(head, at)?;
        let size = usize::try_from(Order::Little.u32(head, at + 4)?).ok()?;
        if &chunk == id {
            return Some(at + 8);
        }
        // A chunk of odd size is followed by a byte of padding.
        at = at.checked_add(8)?.checked_add(size)?.checked_add(size & 1)?;
    }
}

fn webp(head: &[u8]) -> String {
    let mut name = String::from("WebP");
    let Some(chunk) = array::<4>(head, 12) else {
        return name;
    };
    let data = 20;
    let (size, detail) = match &chunk {
        b"VP8 " => {
            let size = match (
                bytes(head, data + 3, 3),
                Order::Little.u16(head, data + 6),
                Order::Little.u16(head, data + 8),
            ) {
                (Some(b"\x9d\x01\x2a"), Some(width), Some(height)) => {
                    Some((u32::from(width & 0x3fff), u32::from(height & 0x3fff)))
                }
                _ => None,
            };
            (size, None)
        }
        b"VP8L" => {
            let size = match (head.get(data), Order::Little.u32(head, data + 1)) {
                (Some(0x2f), Some(bits)) => {
                    Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
                }
                _ => None,
            };
            (size, Some("lossless"))
        }
        b"VP8X" => {
            let size = match (u24_le(head, data + 4), u24_le(head, data + 7)) {
                (Some(width), Some(height)) => Some((width + 1, height + 1)),
                _ => None,
            };
            let animated = head.get(data).is_some_and(|flags| flags & 0x02 != 0);
            (size, animated.then_some("animated"))
        }
        _ => (None, None),
    };
    sized(&mut name, size);
    if let Some(detail) = detail {
        name.push_str(", ");
        name.push_str(detail);
    }
    name
}

fn wave(head: &[u8], len: u64) -> String {
    let mut name = String::from("WAV");
    let Some(fmt) = riff_find(head, b"fmt ") else {
        return name;
    };
    let tag = match Order::Little.u16(head, fmt).map(u64::from) {
        Some(WAVE_EXTENSIBLE) => wave_extension(head.get(fmt + 16..).unwrap_or_default()),
        tag => tag,
    };
    if let Some(codec) = tag.and_then(wave_codec) {
        name.push_str(", ");
        name.push_str(codec);
    }
    if let Some(bits @ 1..) = Order::Little.u16(head, fmt + 14) {
        name.push_str(&format!(", {bits}-bit"));
    }
    if let Some(count @ 1..) = Order::Little.u16(head, fmt + 2) {
        name.push_str(", ");
        name.push_str(&channels(count));
    }
    let rate = Order::Little.u32(head, fmt + 4).filter(|&rate| rate > 0);
    if let Some(rate) = rate {
        name.push_str(&format!(", {rate} Hz"));
    }
    // An RF64 file gives the sizes that do not fit 32 bits in the `ds64` chunk.
    let ds64 = riff_find(head, b"ds64").filter(|_| head.starts_with(b"RF64"));
    let wide = |field: usize| {
        let at = ds64? + field;
        Some(
            u64::from(Order::Little.u32(head, at + 4)?) << 32
                | u64::from(Order::Little.u32(head, at)?),
        )
    };
    let stated = |at: usize, field: usize| match Order::Little.u32(head, at)? {
        u32::MAX if head.starts_with(b"RF64") => wide(field),
        size => Some(u64::from(size)),
    };
    let byte_rate = Order::Little.u32(head, fmt + 8).filter(|&rate| rate > 0);
    let seconds = match (tag.is_some_and(wave_constant), byte_rate, riff_find(head, b"data")) {
        // The data of a codec of a constant rate lasts its size over the bytes in a second.
        (true, Some(byte_rate), Some(data)) => stated(data - 4, 8).map(|size| {
            let size = size.min(len.saturating_sub(data as u64));
            size as f64 / f64::from(byte_rate)
        }),
        // Any other codec counts its samples in the `fact` chunk.
        _ => riff_find(head, b"fact")
            .and_then(|fact| stated(fact, 16))
            .zip(rate)
            .map(|(samples, rate)| samples as f64 / f64::from(rate)),
    };
    if let Some(seconds) = seconds {
        name.push_str(&format!(", {}", clock(seconds)));
    }
    name
}

/// The format tag of a WAVE file whose `fmt ` chunk names its codec in a SubFormat GUID.
pub(crate) const WAVE_EXTENSIBLE: u64 = 0xFFFE;

/// The last 12 bytes of the GUID of each SubFormat that names a WAVE format tag in its first 2 bytes.
const WAVE_GUID_TAIL: [u8; 12] = [0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71];

/// Reads the format tag that the extension of an extensible `fmt ` chunk names.
///
/// The extension starts at `cbSize`.
///
/// It is none where the extension is shorter than 22 bytes or its GUID is not one of a format tag.
pub(crate) fn wave_extension(extension: &[u8]) -> Option<u64> {
    let length = Order::Little.u16(extension, 0)?;
    let guid = bytes(extension, 8, 16).filter(|_| length >= 22)?;
    let tag = Order::Little.u32(guid, 0).filter(|&tag| tag <= 0xFFFF)?;
    (guid[4..] == WAVE_GUID_TAIL).then_some(u64::from(tag))
}

/// Whether the data of a WAVE format tag lasts its size over its bytes in a second.
pub(crate) fn wave_constant(tag: u64) -> bool {
    matches!(tag, 1 | 3 | 6 | 7)
}

/// Maps a WAVE format tag to a codec, such as `1` to `PCM`.
pub(crate) fn wave_codec(tag: u64) -> Option<&'static str> {
    Some(match tag {
        1 => "PCM",
        2 => "Microsoft ADPCM",
        3 => "IEEE float",
        6 => "A-law",
        7 => "µ-law",
        0x11 => "IMA ADPCM",
        0x50 => "MPEG",
        0x55 => "MPEG Layer 3",
        0xfffe => "extensible",
        _ => return None,
    })
}

/// The types of box other than `ftyp` that a file of the ISO base media format may start with.
///
/// A movie of QuickTime may start without `ftyp`, and a segment of DASH starts with `styp`, `sidx` or `moof`.
const ISO_FIRST: [&[u8; 4]; 9] =
    [b"moov", b"mdat", b"wide", b"free", b"skip", b"pnot", b"styp", b"sidx", b"moof"];

/// Reads a file of the ISO base media format.
pub(super) fn iso_media(head: &[u8], _len: u64) -> Option<String> {
    let mut name = match iso_brand(head) {
        Some(name) => name,
        None => {
            let kind = array::<4>(head, 4)?;
            let size = Order::Big.u32(head, 0)?;
            if !ISO_FIRST.contains(&&kind) || (2..8).contains(&size) {
                return None;
            }
            match &kind {
                b"styp" | b"sidx" | b"moof" => "MPEG-4 segment".into(),
                _ => "MPEG-4".into(),
            }
        }
    };
    if let Some(seconds) = movie_seconds(head)
        .filter(|_| !matches!(name.as_str(), "AVIF" | "HEIC" | "HEIF" | "Canon CR3"))
    {
        name.push_str(&format!(", {}", clock(seconds)));
    }
    Some(name)
}

/// Reads the length of a movie from the `mvhd` box in its `moov` box.
///
/// A fragmented movie with an `mvhd` of length 0 takes the length from its `mehd` box. The length is none where the
/// head does not reach these boxes.
fn movie_seconds(head: &[u8]) -> Option<f64> {
    let moov = iso_child(head, 0..head.len(), b"moov")?;
    let mvhd = iso_child(head, moov.clone(), b"mvhd")?.start;
    let (timescale, duration) = match head.get(mvhd)? {
        0 => (Order::Big.u32(head, mvhd + 12)?, iso_number(head, mvhd + 16, 4)?),
        _ => (Order::Big.u32(head, mvhd + 20)?, iso_number(head, mvhd + 24, 8)?),
    };
    let duration = match duration {
        0 => {
            let mvex = iso_child(head, moov, b"mvex")?;
            let mehd = iso_child(head, mvex, b"mehd")?.start;
            let wide = if *head.get(mehd)? == 1 { 8 } else { 4 };
            iso_number(head, mehd + 4, wide)?
        }
        duration => duration,
    };
    (timescale > 0 && duration > 0).then(|| duration as f64 / f64::from(timescale))
}

/// Reads a number of `width` bytes at `at`.
///
/// A number with every bit set is none, because a length of all ones is unknown.
fn iso_number(head: &[u8], at: usize, width: usize) -> Option<u64> {
    let number = bytes(head, at, width)?.iter().fold(0u64, |sum, &b| sum << 8 | u64::from(b));
    (number != u64::MAX >> (64 - 8 * width)).then_some(number)
}

/// Walks the boxes in `range` of the head to the content of the first box of `kind`.
///
/// The content may run past the end of the head.
fn iso_child(
    head: &[u8],
    range: std::ops::Range<usize>,
    kind: &[u8; 4],
) -> Option<std::ops::Range<usize>> {
    let mut at = range.start;
    while at + 8 <= range.end {
        let (size, header) = match Order::Big.u32(head, at)? {
            0 => (range.end - at, 8),
            1 => (usize::try_from(iso_number(head, at + 8, 8)?).ok()?, 16),
            size => (usize::try_from(size).ok()?, 8),
        };
        if size < header {
            return None;
        }
        let end = at.checked_add(size)?;
        if has(head, at + 4, kind) {
            return Some(at + header..end);
        }
        at = end;
    }
    None
}

/// Names a file of the ISO base media format by its brands.
fn iso_brand(head: &[u8]) -> Option<String> {
    if !has(head, 4, b"ftyp") {
        return None;
    }
    let Some(major) = array::<4>(head, 8) else {
        return Some("ISO media".into());
    };
    // The compatible brands follow the first sixteen bytes of the box and run to its end or to the end of the head.
    let box_len = Order::Big.u32(head, 0).and_then(|size| usize::try_from(size).ok()).unwrap_or(0);
    let compatible: Vec<[u8; 4]> =
        (16..box_len).step_by(4).map_while(|at| array(head, at)).collect();
    let has_brand = |brands: &[&[u8; 4]]| compatible.iter().any(|brand| brands.contains(&brand));
    let heic: &[&[u8; 4]] = &[b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx"];
    let avif: &[&[u8; 4]] = &[b"avif", b"avis"];
    let still = matches!(&major, b"mif1" | b"msf1");
    Some(match &major {
        brand if avif.contains(&brand) => "AVIF".into(),
        brand if heic.contains(&brand) => "HEIC".into(),
        _ if still && has_brand(avif) => "AVIF".into(),
        _ if still && has_brand(heic) => "HEIC".into(),
        _ if still => "HEIF".into(),
        b"qt  " => "QuickTime".into(),
        b"M4A " => "MPEG-4 audio".into(),
        b"M4B " => "MPEG-4 audiobook".into(),
        b"crx " => "Canon CR3".into(),
        brand if brand.starts_with(b"3g") => "3GPP".into(),
        brand if brand.iter().all(|byte| byte.is_ascii_graphic() || *byte == b' ') => {
            "MPEG-4".into()
        }
        _ => "ISO media".into(),
    })
}

pub(super) fn flac(head: &[u8], _len: u64) -> Option<String> {
    if !head.starts_with(b"fLaC") {
        return None;
    }
    let mut name = String::from("FLAC");
    // The first metadata block is always STREAMINFO, whose fields after its first ten bytes are packed in bits.
    if head.get(4).map(|header| header & 0x7f) != Some(0) {
        return Some(name);
    }
    let Some([a, b, c, d]) = array::<4>(head, 18) else {
        return Some(name);
    };
    let rate = u32::from(a) << 12 | u32::from(b) << 4 | u32::from(c) >> 4;
    let count = u32::from((c >> 1) & 0x07) + 1;
    let bits = (u32::from(c & 0x01) << 4 | u32::from(d) >> 4) + 1;
    name.push_str(&format!(", {bits}-bit, {}", channels(count)));
    if rate > 0 {
        name.push_str(&format!(", {rate} Hz"));
    }
    let samples = Order::Big.u32(head, 22).map(|low| u64::from(d & 0x0f) << 32 | u64::from(low));
    if let Some(samples @ 1..) = samples.filter(|_| rate > 0) {
        name.push_str(&format!(", {}", clock(samples as f64 / f64::from(rate))));
    }
    Some(name)
}

pub(super) fn ogg(head: &[u8], _len: u64) -> Option<String> {
    if !head.starts_with(b"OggS\0") {
        return None;
    }
    // The first packet follows the 27 bytes of the page's header and its table of segment lengths.
    let packet = head.get(26).map(|count| 27 + usize::from(*count));
    let codec = packet.and_then(|at| {
        [
            (&b"\x01vorbis"[..], "Ogg Vorbis"),
            (b"OpusHead", "Ogg Opus"),
            (b"\x7fFLAC", "Ogg FLAC"),
            (b"\x80theora", "Ogg Theora"),
            (b"Speex   ", "Ogg Speex"),
        ]
        .into_iter()
        .find_map(|(magic, codec)| has(head, at, magic).then_some(codec))
    });
    Some(codec.unwrap_or("Ogg").into())
}

/// Reads an ID3 tag, and calls the audio after it MP3 when the head reaches a frame of MPEG Layer III.
pub(super) fn id3(head: &[u8], len: u64) -> Option<String> {
    if !head.starts_with(b"ID3") {
        return None;
    }
    let Some([major @ 2..=4, _]) = array(head, 3) else {
        return Some("ID3 audio".into());
    };
    let size = array::<4>(head, 6).and_then(|size| tag_size(&size)).map(|size| size as usize);
    // Only version 2.4 has a footer.
    let footer = head.get(5).is_some_and(|flags| major == 4 && flags & 0x10 != 0);
    let start = size.map(|size| 10 + size + if footer { 10 } else { 0 });
    let frame = start.and_then(|start| head.get(start..));
    let header = frame.and_then(|frame| MpegFrame::read(array(frame, 0)?));
    let mp3 = match (header.as_ref(), frame.and_then(|frame| array::<2>(frame, 0))) {
        (Some(header), _) => header.layer == 3,
        // A head that stops inside the header shows only its sync and its layer.
        (None, Some([sync, bits])) => {
            frame.is_some_and(|frame| frame.len() < 4)
                && sync == 0xff
                && bits & 0xe0 == 0xe0
                && (bits >> 1) & 0x03 == 1
        }
        (None, None) => false,
    };
    let mut name = String::from(if mp3 { "MP3" } else { "ID3 audio" });
    let seconds = header.filter(|_| mp3).and_then(|header| {
        let bytes = len.saturating_sub(start? as u64);
        header.seconds(frame?, bytes)
    });
    if let Some(seconds) = seconds {
        name.push_str(&format!(", {}", clock(seconds)));
    }
    Some(name)
}

/// Reads a stream of MPEG audio or of ADTS AAC without a tag.
///
/// It needs two frames in a row in the head.
pub(super) fn mpeg_audio(head: &[u8], len: u64) -> Option<String> {
    if let Some(frame) = MpegFrame::measure(head) {
        let next = MpegFrame::read(array(head, frame.len as usize)?)?;
        if !frame.same_stream(&next) {
            return None;
        }
        let kind = if frame.layer == 3 { "MP3" } else { "MPEG audio" };
        let average = frame.clone().averaged(head, len);
        let (bitrate, rate, mode) = (average.bitrate_words(), frame.rate, frame.mode);
        let mut name = format!("{kind}, {bitrate}, {rate} Hz, {mode}");
        if let Some(seconds) = frame.seconds(head, len) {
            name.push_str(&format!(", {}", clock(seconds)));
        }
        return Some(name);
    }
    let frame = AdtsFrame::read(array(head, 0)?)?;
    let next = AdtsFrame::read(array(head, frame.len as usize)?)?;
    let detail = frame.describe();
    (next.rate == frame.rate).then(|| format!("AAC, {}", detail.trim_start_matches("AAC ")))
}

/// Reads an AIFF or an AIFF-C file.
pub(super) fn aiff(head: &[u8], _len: u64) -> Option<String> {
    let name = match bytes(head, 8, 4) {
        Some(b"AIFF") if head.starts_with(b"FORM") => "AIFF",
        Some(b"AIFC") if head.starts_with(b"FORM") => "AIFF-C",
        _ => return None,
    };
    let mut name = String::from(name);
    let mut at = 12usize;
    let common = loop {
        let chunk: [u8; 4] = match array(head, at) {
            Some(chunk) => chunk,
            None => return Some(name),
        };
        let Some(size) = Order::Big.u32(head, at + 4).and_then(|n| usize::try_from(n).ok()) else {
            return Some(name);
        };
        if &chunk == b"COMM" {
            break at + 8;
        }
        let Some(next) = at.checked_add(8 + size + (size & 1)) else { return Some(name) };
        at = next;
    };
    let (Some(count), Some(frames), Some(bits), Some(rate)) = (
        Order::Big.u16(head, common),
        Order::Big.u32(head, common + 2),
        Order::Big.u16(head, common + 6),
        bytes(head, common + 8, 10).map(extended),
    ) else {
        return Some(name);
    };
    // AIFF-C names its compression after the fields of AIFF, and AIFF has none.
    let compression = match name.as_str() {
        "AIFF-C" => match array(head, common + 18) {
            Some(code) => Some(code),
            None => return Some(name),
        },
        _ => None,
    };
    if let Some(codec) = compression.and_then(aiff_codec) {
        name.push_str(&format!(", {codec}"));
    }
    if bits > 0 {
        name.push_str(&format!(", {bits}-bit"));
    }
    name.push_str(&format!(", {}", channels(count)));
    let rate = Some(rate).filter(|rate| rate.is_finite() && *rate > 0.0);
    if let Some(rate) = rate {
        name.push_str(&format!(", {} Hz", rate.round()));
    }
    if let (Some(frames), Some(rate)) = (aiff_frames(compression, frames.into()), rate) {
        name.push_str(&format!(", {}", clock(frames as f64 / rate)));
    }
    Some(name)
}

/// Writes an AIFF-C compression type in words, or none for big-endian PCM.
pub(crate) fn aiff_codec(code: [u8; 4]) -> Option<String> {
    let name = match &code {
        b"NONE" | b"twos" => return None,
        b"sowt" => "little-endian PCM",
        b"fl32" | b"FL32" | b"fl64" | b"FL64" => "IEEE float",
        b"ima4" => "IMA 4:1 ADPCM",
        b"ulaw" | b"ULAW" => "\u{b5}-law",
        b"alaw" | b"ALAW" => "A-law",
        b"in24" | b"in32" => "PCM",
        b"raw " => "offset-binary PCM",
        _ => return Some(format!("\u{201c}{}\u{201d}", String::from_utf8_lossy(&code))),
    };
    Some(name.into())
}

/// Counts the sample frames of an AIFF or AIFF-C file from the `numSampleFrames` of its `COMM` chunk.
///
/// Apple writes a count of packets of 64 frames for `ima4`. The count is none for a compression whose count is not
/// known to be of frames.
pub(crate) fn aiff_frames(compression: Option<[u8; 4]>, count: u64) -> Option<u64> {
    match compression.as_ref() {
        None => Some(count),
        Some(b"ima4") => Some(count * 64),
        Some(
            b"NONE" | b"twos" | b"sowt" | b"fl32" | b"FL32" | b"fl64" | b"FL64" | b"in24" | b"in32"
            | b"raw " | b"ulaw" | b"ULAW" | b"alaw" | b"ALAW",
        ) => Some(count),
        Some(_) => None,
    }
}

/// Reads a file of Apple's Core Audio Format.
pub(super) fn caf(head: &[u8], len: u64) -> Option<String> {
    if !head.starts_with(b"caff") {
        return None;
    }
    let mut name = String::from("CAF");
    if bytes(head, 8, 4) != Some(b"desc") {
        return Some(name);
    }
    let (Some(rate), Some(code), Some(flags), Some(count), Some(bits)) = (
        bytes(head, 20, 8).and_then(|b| b.try_into().ok()).map(f64::from_be_bytes),
        array(head, 28),
        Order::Big.u32(head, 32),
        Order::Big.u32(head, 44),
        Order::Big.u32(head, 48),
    ) else {
        return Some(name);
    };
    name.push_str(&format!(", {}", caf_format(code, flags.into())));
    if bits > 0 {
        name.push_str(&format!(", {bits}-bit"));
    }
    name.push_str(&format!(", {}", channels(count)));
    let Some(rate) = Some(rate).filter(|rate| rate.is_finite() && *rate > 0.0) else {
        return Some(name);
    };
    name.push_str(&format!(", {} Hz", rate.round()));
    let per_packet = (Order::Big.u32(head, 36), Order::Big.u32(head, 40));
    let mut at = 52usize;
    while let (Some(chunk), Some(high), Some(low)) =
        (bytes(head, at, 4), Order::Big.u32(head, at + 4), Order::Big.u32(head, at + 8))
    {
        let size = u64::from(high) << 32 | u64::from(low);
        // Only a `data` chunk may have a size of -1, which runs to the end of the file.
        let audio = match size {
            u64::MAX => len.saturating_sub(at as u64 + 16),
            size => size.saturating_sub(4),
        };
        let seconds = match chunk {
            b"pakt" => Order::Big
                .u32(head, at + 20)
                .zip(Order::Big.u32(head, at + 24))
                .map(|(high, low)| (u64::from(high) << 32 | u64::from(low)) as f64 / rate),
            b"data" => caf_seconds(
                Some(rate),
                per_packet.0.unwrap_or_default().into(),
                per_packet.1.unwrap_or_default().into(),
                audio,
            ),
            _ => None,
        };
        if let Some(seconds) = seconds.filter(|s| s.is_finite() && *s > 0.0) {
            name.push_str(&format!(", {}", clock(seconds)));
            break;
        }
        let next = size.checked_add(12).and_then(|size| usize::try_from(size).ok());
        let Some(next) = next.and_then(|size| at.checked_add(size)) else {
            break;
        };
        at = next;
    }
    Some(name)
}

/// Writes the format ID and flags of a CAF file in words, such as `IEEE float` for `lpcm` with flag 1.
pub(crate) fn caf_format(code: [u8; 4], flags: u64) -> String {
    match &code {
        b"lpcm" if flags & CAF_FLOAT != 0 => "IEEE float".into(),
        _ => caf_codec(code),
    }
}

/// The flag of `mFormatFlags` that marks the samples of `lpcm` as floating point.
pub(crate) const CAF_FLOAT: u64 = 1 << 0;

/// The flag of `mFormatFlags` that marks the samples of `lpcm` as little-endian.
pub(crate) const CAF_LITTLE_ENDIAN: u64 = 1 << 1;

/// Writes the format ID of a CAF file in words, such as `AAC` for `aac `.
pub(crate) fn caf_codec(code: [u8; 4]) -> String {
    let name = match &code {
        b"lpcm" => "PCM",
        b"aac " => "AAC",
        b"alac" => "Apple Lossless",
        b"ima4" => "IMA 4:1 ADPCM",
        b".mp3" => "MP3",
        b"ulaw" => "\u{b5}-law",
        b"alaw" => "A-law",
        b"opus" => "Opus",
        b"flac" => "FLAC",
        b"ac-3" => "AC-3",
        b"MAC3" => "MACE 3:1",
        b"MAC6" => "MACE 6:1",
        _ => return format!("\u{201c}{}\u{201d}", String::from_utf8_lossy(&code)),
    };
    name.into()
}

/// Counts the seconds in `len` bytes of packets of a constant size, or none where the packets vary.
pub(crate) fn caf_seconds(
    rate: Option<f64>,
    bytes_per_packet: u64,
    frames_per_packet: u64,
    len: u64,
) -> Option<f64> {
    let rate = rate.filter(|rate| *rate > 0.0)?;
    (bytes_per_packet > 0 && frames_per_packet > 0)
        .then(|| (len / bytes_per_packet) as f64 * frames_per_packet as f64 / rate)
}

/// Reads the 80 bits of an IEEE 754 extended number, such as the sample rate of AIFF.
pub(crate) fn extended(bytes: &[u8]) -> f64 {
    let [a, b, mantissa @ ..] = bytes else { return 0.0 };
    let Ok(mantissa) = <[u8; 8]>::try_from(mantissa) else { return 0.0 };
    let exponent = i32::from(u16::from_be_bytes([*a & 0x7F, *b]));
    let mantissa = u64::from_be_bytes(mantissa);
    if exponent == 0 && mantissa == 0 {
        return 0.0;
    }
    let value = mantissa as f64 * 2f64.powi(exponent - 16383 - 63);
    if a & 0x80 != 0 { -value } else { value }
}

/// Reads a Matroska or a WebM file by walking its EBML elements.
///
/// The name has the length where the whole `Info` element of the segment is inside the head.
pub(super) fn matroska(head: &[u8], _len: u64) -> Option<String> {
    let (id, start, end) = ebml_element(head, 0)?;
    if id != 0x1A45_DFA3 {
        return None;
    }
    let mut name = String::from("Matroska");
    let Some(end) = end.filter(|&end| end <= head.len()) else { return Some(name) };
    let doc_type = ebml_children(head, start, end).find(|&(id, ..)| id == 0x4282);
    if let Some((_, start, Some(at))) = doc_type {
        let text = head.get(start..at).unwrap_or_default();
        if text.split(|&b| b == 0).next() == Some(b"webm") {
            name = "WebM".into();
        }
    }
    let Some((0x1853_8067, segment, segment_end)) = ebml_element(head, end) else {
        return Some(name);
    };
    let segment_end = segment_end.unwrap_or(usize::MAX);
    let info = ebml_children(head, segment, segment_end).find(|&(id, ..)| id == 0x1549_A966);
    let Some((_, start, Some(end))) =
        info.filter(|&(.., end)| end.is_some_and(|end| end <= head.len()))
    else {
        return Some(name);
    };
    let mut scale = 1_000_000;
    let mut duration = None;
    for (id, start, end) in ebml_children(head, start, end) {
        let Some(bytes) = end.and_then(|end| head.get(start..end)) else { break };
        let number = || bytes.iter().fold(0u64, |sum, &b| sum << 8 | u64::from(b));
        match (id, bytes.len()) {
            (0x2A_D7B1, 1..=8) => scale = number(),
            (0x4489, 4) => duration = Some(f64::from(f32::from_bits(number() as u32))),
            (0x4489, 8) => duration = Some(f64::from_bits(number())),
            _ => {}
        }
    }
    if let Some(duration) = duration.filter(|duration| duration.is_finite() && *duration >= 0.0) {
        name.push_str(&format!(", {}", clock(duration * scale as f64 / 1e9)));
    }
    Some(name)
}

/// Reads the header of the EBML element at `at`, and gives its ID and the offsets where its data starts and ends.
///
/// The end is none where the size is unknown.
fn ebml_element(head: &[u8], at: usize) -> Option<(u64, usize, Option<usize>)> {
    let first = *head.get(at)?;
    let id_width = first.leading_zeros() as usize + 1;
    if id_width > 4 {
        return None;
    }
    let id = bytes(head, at, id_width)?.iter().fold(0u64, |sum, &b| sum << 8 | u64::from(b));
    let first = *head.get(at + id_width)?;
    let size_width = first.leading_zeros() as usize + 1;
    if size_width > 8 {
        return None;
    }
    let rest = bytes(head, at + id_width + 1, size_width - 1)?;
    let mask = if size_width == 8 { 0 } else { 0xFF >> size_width };
    let size = rest.iter().fold(u64::from(first & mask), |sum, &b| sum << 8 | u64::from(b));
    let start = at + id_width + size_width;
    let unknown = size == (1u64 << (7 * size_width)) - 1;
    let end = match unknown {
        true => None,
        false => Some(usize::try_from(size).ok().and_then(|size| start.checked_add(size))?),
    };
    Some((id, start, end))
}

/// Walks the elements from `start` to `end` in the head, and stops at one of unknown size or one past the head.
fn ebml_children(
    head: &[u8],
    start: usize,
    end: usize,
) -> impl Iterator<Item = (u64, usize, Option<usize>)> + '_ {
    let mut at = Some(start);
    std::iter::from_fn(move || {
        let element = ebml_element(head, at.filter(|&at| at < end)?)?;
        at = element.2;
        Some(element)
    })
}

/// Reads a BMP.
pub(super) fn bmp(head: &[u8], _len: u64) -> Option<String> {
    if !head.starts_with(b"BM") {
        return None;
    }
    let header_len = Order::Little.u32(head, 14)?;
    let (width, height, planes, bits) = match header_len {
        12 => (
            u32::from(Order::Little.u16(head, 18)?),
            u32::from(Order::Little.u16(head, 20)?),
            Order::Little.u16(head, 22)?,
            Order::Little.u16(head, 24)?,
        ),
        16 | 40 | 52 | 56 | 64 | 108 | 124 => (
            Order::Little.u32(head, 18)?,
            // A negative height marks rows stored from the top down.
            (Order::Little.u32(head, 22)? as i32).unsigned_abs(),
            Order::Little.u16(head, 26)?,
            Order::Little.u16(head, 28)?,
        ),
        _ => return None,
    };
    if planes != 1 {
        return None;
    }
    Some(format!("BMP, {width} × {height}, {bits}-bit"))
}

/// Reads an icon or a cursor.
pub(super) fn ico(head: &[u8], _len: u64) -> Option<String> {
    let noun = match array(head, 0)? {
        [0, 0, 1, 0] => "icon",
        [0, 0, 2, 0] => "cursor",
        _ => return None,
    };
    let count = Order::Little.u16(head, 4).filter(|count| *count > 0)?;
    let [width, height, _, reserved] = array(head, 6)?;
    if reserved != 0 {
        return None;
    }
    if count > 1 {
        return Some(format!("Windows {noun}, {count} images"));
    }
    // A width or height of zero means 256.
    let side = |side: u8| if side == 0 { 256 } else { u32::from(side) };
    Some(format!("Windows {noun}, {} × {}", side(width), side(height)))
}

/// The facts in the header of a frame of MPEG audio.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MpegFrame {
    /// The version, such as `MPEG-1`.
    pub version: &'static str,
    /// The layer, from 1 to 3.
    pub layer: u8,
    /// The bit rate in kilobits a second.
    pub bitrate: u32,
    pub rate: u32,
    /// The channels, such as `joint stereo`.
    pub mode: &'static str,
    /// Whether a CRC of 16 bits follows the header.
    pub crc: bool,
    /// The bytes of the frame with its header.
    pub len: u32,
    /// The samples in each channel of the frame.
    pub samples: u32,
}

impl MpegFrame {
    /// Reads the four bytes of a frame header, or none where they are not one.
    ///
    /// A frame of free format has a bit rate and a length of 0, because only the next frame header bounds it.
    pub(crate) fn read(header: [u8; 4]) -> Option<MpegFrame> {
        let [sync, b1, b2, b3] = header;
        if sync != 0xFF || b1 & 0xE0 != 0xE0 {
            return None;
        }
        let (version, scale) = match b1 >> 3 & 0x03 {
            0 => ("MPEG-2.5", 4),
            2 => ("MPEG-2", 2),
            3 => ("MPEG-1", 1),
            _ => return None,
        };
        let layer = match b1 >> 1 & 0x03 {
            1 => 3,
            2 => 2,
            3 => 1,
            _ => return None,
        };
        let bitrates: [u32; 15] = match (scale, layer) {
            (1, 1) => [0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448],
            (1, 2) => [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
            (1, _) => [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
            (_, 1) => [0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],
            _ => [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
        };
        let bitrate = *bitrates.get(usize::from(b2 >> 4))?;
        let rate = [44_100, 48_000, 32_000].get(usize::from(b2 >> 2 & 0x03))? / scale;
        let padding = u32::from(b2 >> 1 & 0x01);
        let mode = ["stereo", "joint stereo", "dual channel", "mono"][usize::from(b3 >> 6)];
        let samples = match (layer, scale) {
            (1, _) => 384,
            (3, 2 | 4) => 576,
            _ => 1152,
        };
        let len = match (bitrate, layer) {
            (0, _) => 0,
            (_, 1) => (12 * bitrate * 1000 / rate + padding) * 4,
            _ => samples / 8 * bitrate * 1000 / rate + padding,
        };
        Some(MpegFrame { version, layer, bitrate, rate, mode, crc: b1 & 0x01 == 0, len, samples })
    }

    /// Reads the frame header at the start of `bytes`.
    ///
    /// A frame of free format ends at the next header of free format in the same stream. The frame is none where
    /// `bytes` lack that header.
    pub(crate) fn measure(bytes: &[u8]) -> Option<MpegFrame> {
        let mut frame = MpegFrame::read(array(bytes, 0)?)?;
        if frame.bitrate == 0 {
            let start = if frame.layer == 3 { frame.xing_offset() } else { 4 };
            let next = (start..bytes.len().saturating_sub(3).min(MAX_FREE_FRAME)).find(|&at| {
                let next = array(bytes, at).and_then(MpegFrame::read);
                next.is_some_and(|next| next.bitrate == 0 && frame.same_stream(&next))
            })?;
            frame.len = u32::try_from(next).ok()?;
        }
        Some(frame)
    }

    /// Whether `next` has the version, the layer and the rate of this frame.
    pub(crate) fn same_stream(&self, next: &MpegFrame) -> bool {
        (self.version, self.layer, self.rate) == (next.version, next.layer, next.rate)
    }

    /// Describes the frame, such as `MPEG-1 Layer III, 128 kbit/s, 44100 Hz, joint stereo`.
    pub(crate) fn describe(&self) -> String {
        let layer = ["I", "II", "III"][usize::from(self.layer - 1)];
        let (version, mode) = (self.version, self.mode);
        format!("{version} Layer {layer}, {}, {} Hz, {mode}", self.bitrate_words(), self.rate)
    }

    /// Writes the bit rate, such as `128 kbit/s`, or `free format`.
    pub(crate) fn bitrate_words(&self) -> String {
        match self.bitrate {
            0 => "free format".into(),
            bitrate => format!("{bitrate} kbit/s"),
        }
    }

    /// Skips the header and the side information of Layer III to where a Xing or an Info header starts.
    ///
    /// A CRC after the header does not move the offset in LAME, mpg123 or FFmpeg.
    pub(crate) fn xing_offset(&self) -> usize {
        let mono = self.mode == "mono";
        let side = match (self.version == "MPEG-1", mono) {
            (true, true) | (false, false) => 17,
            (true, false) => 32,
            (false, true) => 9,
        };
        4 + side
    }

    /// Reads the count of frames in a Xing, an Info or a VBRI header of version 1 in `frame`.
    pub(crate) fn frame_count(&self, frame: &[u8]) -> Option<u32> {
        let at = self.xing_offset();
        match bytes(frame, at, 4)? {
            b"Xing" | b"Info" if frame.get(at + 7).is_some_and(|flags| flags & 0x01 != 0) => {
                Order::Big.u32(frame, at + 8)
            }
            _ if has(frame, 36, b"VBRI") && Order::Big.u16(frame, 40) == Some(1) => {
                Order::Big.u32(frame, 36 + 14)
            }
            _ => None,
        }
    }

    /// Finds the LAME tag that follows the fields of a Xing or an Info header in `frame`.
    ///
    /// LAME and FFmpeg start the tag with the name of their encoder, `LAME`, `Lavf` or `Lavc`.
    pub(crate) fn lame_offset(&self, frame: &[u8]) -> Option<usize> {
        let at = self.xing_offset();
        if !matches!(bytes(frame, at, 4)?, b"Xing" | b"Info") {
            return None;
        }
        let flags = u32::from(*frame.get(at + 7)?);
        let widths = [(1, 4), (2, 4), (4, 100), (8, 4)];
        let fields: usize = widths.iter().filter(|(bit, _)| flags & bit != 0).map(|(_, n)| n).sum();
        let start = at + 8 + fields;
        let name = bytes(frame, start, LAME_TAG)?;
        matches!(&name[..4], b"LAME" | b"Lavf" | b"Lavc").then_some(start)
    }

    /// Reads the samples in each channel of the stream from the count of frames in its first frame.
    ///
    /// The count comes from a Xing, an Info or a VBRI header, less the delay and the padding of a LAME tag.
    pub(crate) fn stream_samples(&self, frame: &[u8]) -> Option<u64> {
        let frames = u64::from(self.frame_count(frame)?);
        let gap = self.lame_offset(frame).and_then(|at| {
            let [a, b, c] = array(frame, at + 21)?;
            let gap = u32::from_be_bytes([0, a, b, c]);
            Some(u64::from(gap >> 12) + u64::from(gap & 0x0FFF))
        });
        Some((frames * u64::from(self.samples)).saturating_sub(gap.unwrap_or_default()))
    }

    /// Reads the length in seconds of a stream that starts with `stream` and that has `len` bytes.
    ///
    /// Without a Xing, an Info or a VBRI header, the length comes from the bit rate only when the frames in `stream`
    /// show that it is constant. It is none for a stream of free format or of a varying rate.
    pub(crate) fn seconds(&self, stream: &[u8], len: u64) -> Option<f64> {
        match self.stream_samples(stream) {
            Some(samples) => Some(samples as f64 / f64::from(self.rate)),
            None if !self.constant(stream) => None,
            None => Some(len as f64 * 8.0 / (f64::from(self.bitrate) * 1000.0)),
        }
    }

    /// Replaces the bit rate of the frame with the average of the stream where the rate varies.
    pub(crate) fn averaged(self, stream: &[u8], len: u64) -> MpegFrame {
        let varies = has(stream, self.xing_offset(), b"Xing") || has(stream, 36, b"VBRI");
        let seconds = self.seconds(stream, len).filter(|_| varies);
        let average = seconds.map(|seconds| (len as f64 / seconds / 125.0).round() as u32);
        MpegFrame { bitrate: average.filter(|&rate| rate > 0).unwrap_or(self.bitrate), ..self }
    }

    /// Whether the whole frames at the start of `stream` number at least 2 and share this frame's bit rate.
    fn constant(&self, stream: &[u8]) -> bool {
        if self.bitrate == 0 {
            return false;
        }
        let mut at = 0usize;
        let mut count = 0;
        while let Some(header) = array(stream, at) {
            let Some(frame) = MpegFrame::read(header).filter(|frame| self.same_stream(frame))
            else {
                break;
            };
            if frame.bitrate != self.bitrate {
                return false;
            }
            count += 1;
            at += frame.len as usize;
        }
        count >= 2
    }
}

/// The most bytes that a reader looks through for the end of a frame of free format.
const MAX_FREE_FRAME: usize = 4096;

/// The bytes of a LAME tag.
pub(crate) const LAME_TAG: usize = 36;

/// The facts in the header of a frame of AAC in ADTS.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AdtsFrame {
    /// The profile, such as `LC`.
    pub profile: &'static str,
    pub rate: u32,
    pub channels: u8,
    /// Whether a CRC of 16 bits follows the header.
    pub crc: bool,
    /// The bytes of the frame with its header.
    pub len: u32,
}

impl AdtsFrame {
    /// Reads the seven bytes of an ADTS header, or none where they are not one.
    pub(crate) fn read(header: [u8; 7]) -> Option<AdtsFrame> {
        let [sync, b1, b2, b3, b4, b5, _] = header;
        if sync != 0xFF || b1 & 0xF6 != 0xF0 {
            return None;
        }
        let profile = ["Main", "LC", "SSR", "LTP"][usize::from(b2 >> 6)];
        let rates = [
            96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
            8_000, 7_350,
        ];
        let rate = *rates.get(usize::from(b2 >> 2 & 0x0F))?;
        let channels = match (b2 & 0x01) << 2 | b3 >> 6 {
            7 => 8,
            count => count,
        };
        let len = u32::from(b3 & 0x03) << 11 | u32::from(b4) << 3 | u32::from(b5) >> 5;
        let crc = b1 & 0x01 == 0;
        (len >= if crc { 9 } else { 7 }).then_some(AdtsFrame { profile, rate, channels, crc, len })
    }

    /// Describes the frame, such as `AAC LC core, 44100 Hz, stereo`.
    ///
    /// The rate and the channels are those of the AAC core. HE-AAC doubles the rate with SBR and makes stereo from
    /// mono with PS, and the header does not show either.
    pub(crate) fn describe(&self) -> String {
        let channels = match self.channels {
            0 => "channels in stream".into(),
            count => channels(count),
        };
        format!("AAC {} core, {} Hz, {channels}", self.profile, self.rate)
    }
}

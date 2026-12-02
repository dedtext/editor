//! Tells a file's format and an image's size from the file's first bytes.
//!
//! Each format has a reader that returns none unless the head starts with its magic. A reader that knows its magic
//! names the format even when the head stops before the details.
//!
//! Every field is read with [`bytes`] or [`Order`], which return none past the end of the head. An offset that a file
//! gives is followed only when it lands inside the head.

/// The most bytes from the start of a file that [`name`] reads.
pub const HEAD: usize = 4096;

mod archives;
mod documents;
pub(crate) mod executables;
mod media;

pub(crate) use executables::elf_machine;
pub use media::size;
pub(crate) use media::{
    AdtsFrame, CAF_FLOAT, CAF_LITTLE_ENDIAN, MpegFrame, WAVE_EXTENSIBLE, aiff_codec, aiff_frames,
    caf_codec, caf_format, caf_seconds, extended, wave_codec, wave_constant, wave_extension,
};

/// A function that names the format of a head if the head starts with the magic of that format.
type Reader = fn(&[u8], u64) -> Option<String>;

/// A format that only its magic names.
type Magic = (usize, &'static [u8], &'static str);

/// The readers of the formats.
const READERS: [Reader; 31] = [
    executables::elf,
    executables::mach_o,
    executables::universal_or_class,
    |head, _| magic(head, &executables::MAGIC),
    archives::zip,
    archives::bzip2,
    archives::seven_zip,
    archives::ar,
    archives::skippable,
    media::png,
    media::jpeg,
    media::gif,
    media::riff,
    |head, _| magic(head, &media::MAGIC),
    media::iso_media,
    documents::pdf,
    media::flac,
    media::ogg,
    media::id3,
    |head, _| magic(head, &documents::MAGIC),
    executables::wasm,
    documents::font,
    |head, _| magic(head, &archives::MAGIC),
    executables::pe,
    media::bmp,
    media::ico,
    documents::truetype,
    media::aiff,
    media::caf,
    media::matroska,
    media::mpeg_audio,
];

/// Identifies a format from the `head` of a file that has `len` bytes in all.
pub fn name(head: &[u8], len: u64) -> Option<String> {
    let head = head.get(..HEAD).unwrap_or(head);
    READERS.iter().find_map(|reader| reader(head, len))
}

/// Matches the head against `magics` and names the first hit.
fn magic(head: &[u8], magics: &[Magic]) -> Option<String> {
    magics.iter().find(|(at, magic, _)| has(head, *at, magic)).map(|(_, _, name)| (*name).into())
}

/// The byte order of a multi-byte field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Little,
    Big,
}

impl Order {
    pub fn u16(self, head: &[u8], at: usize) -> Option<u16> {
        let bytes = array(head, at)?;
        Some(match self {
            Order::Little => u16::from_le_bytes(bytes),
            Order::Big => u16::from_be_bytes(bytes),
        })
    }

    pub fn u32(self, head: &[u8], at: usize) -> Option<u32> {
        let bytes = array(head, at)?;
        Some(match self {
            Order::Little => u32::from_le_bytes(bytes),
            Order::Big => u32::from_be_bytes(bytes),
        })
    }

    pub fn u16_bytes(self, value: u16) -> [u8; 2] {
        if self == Order::Little { value.to_le_bytes() } else { value.to_be_bytes() }
    }

    pub fn u32_bytes(self, value: u32) -> [u8; 4] {
        if self == Order::Little { value.to_le_bytes() } else { value.to_be_bytes() }
    }

    /// The name that `file` gives the order.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Order::Little => "LSB",
            Order::Big => "MSB",
        }
    }
}

/// Slices the `count` bytes of `head` from `at`, or none if any of them is past its end.
fn bytes(head: &[u8], at: usize, count: usize) -> Option<&[u8]> {
    head.get(at..at.checked_add(count)?)
}

fn array<const N: usize>(head: &[u8], at: usize) -> Option<[u8; N]> {
    bytes(head, at, N)?.try_into().ok()
}

fn has(head: &[u8], at: usize, magic: &[u8]) -> bool {
    bytes(head, at, magic.len()) == Some(magic)
}

/// The 24-bit little-endian number at `at`.
fn u24_le(head: &[u8], at: usize) -> Option<u32> {
    let [a, b, c] = array(head, at)?;
    Some(u32::from_le_bytes([a, b, c, 0]))
}

/// The bytes from `at` as text, if they are a short run of printable ASCII.
fn text(head: &[u8], at: usize, count: usize) -> Option<&str> {
    if count > 64 {
        return None;
    }
    let bytes = bytes(head, at, count)?;
    if !bytes.iter().all(|byte| byte.is_ascii_graphic() || *byte == b' ') {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

/// Writes a duration in seconds as minutes and seconds, such as `3:12`, or with hours, such as `1:02:03`.
pub(crate) fn clock(seconds: f64) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 { seconds.round() as u64 } else { 0 };
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

fn plural(count: impl Into<u64>, noun: &str) -> String {
    let count = count.into();
    if count == 1 { format!("1 {noun}") } else { format!("{count} {noun}s") }
}

pub(crate) fn channels(count: impl Into<u64>) -> String {
    match count.into() {
        1 => "mono".into(),
        2 => "stereo".into(),
        count => plural(count, "channel"),
    }
}

#[cfg(test)]
mod tests;

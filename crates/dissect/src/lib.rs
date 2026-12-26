//! The fields of the structure of binary files, for the hex view and a Structure tab.
//!
//! Each format has a reader that returns none unless the file starts with its magic. A reader trusts no offset or
//! length that the file gives, so a field that runs past the end of the file ends there.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

use magic::Order;
use numbers::{quantity, thousands, utc};

mod bzip2;
mod caf;
mod elf;
mod field;
mod flac;
mod gif;
mod gzip;
mod id3;
mod iff;
mod iso;
mod jpeg;
mod mach_o;
pub mod magic;
mod matroska;
mod mpeg;
pub mod numbers;
mod ogg;
mod pe;
mod png;
mod seven_zip;
mod tar;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod wasm;
mod xz;
mod zip;
mod zstd;

pub use field::Field;

/// A reader of one format's fields.
type Reader = fn(&mut Source) -> Option<Field>;

/// The readers of images.
const IMAGES: [Reader; 3] = [png::fields, jpeg::fields, gif::fields];

/// The readers of archives and compressed data.
const ARCHIVES: [Reader; 7] = [
    zip::fields,
    gzip::fields,
    seven_zip::fields,
    xz::fields,
    zstd::fields,
    bzip2::fields,
    tar::fields,
];

/// The readers of executables and object code.
const EXECUTABLES: [Reader; 4] = [elf::fields, mach_o::fields, pe::fields, wasm::fields];

/// The readers of audio and video.
const MEDIA: [Reader; 8] = [
    iff::wave,
    iff::aiff,
    caf::fields,
    flac::fields,
    ogg::fields,
    iso::fields,
    matroska::fields,
    mpeg::fields,
];

/// The most fields that a reader lists at one level.
///
/// The rest of the bytes past them are one field.
pub(crate) const MAX_FIELDS: usize = 100_000;

/// The longest run of bytes that [`Source::read`] reads at once.
///
/// A parse keeps at most this many bytes of its file at once, apart from the heads of the records that it reads.
pub(crate) const MAX_READ: u64 = 64 << 10;

/// The most bytes that one parse reads from its file.
///
/// Each read is charged to the budget, and a read that the rest of the budget does not cover is refused. A refused
/// read stops the parse, so the time of a parse is bounded whatever sizes its file declares. 64 MiB reads in well
/// under a second from a disk's cache, and it covers the headers, tables and scans of any common file.
pub(crate) const READ_BUDGET: u64 = 64 << 20;

/// The most fields that one parse lists.
///
/// [`Source::finish`] counts each field once, when the first level above the field closes. Once the count reaches the budget, [`Source::room`] is false and every reader
/// stops adding fields. A field takes a few hundred bytes with its name and value. The tree of a parse thus stays
/// near 100 MiB, which is more rows than a person scrolls through.
pub(crate) const FIELD_BUDGET: usize = 500_000;

/// The name of a span whose bytes a parse did not read because a budget ran out.
pub(crate) const UNREAD: &str = "Unread";

/// The name of a span between two fields that no field of its parent claims.
pub(crate) const UNUSED: &str = "Unused bytes";

/// Reads the fields of the image at `path`.
pub fn image(path: &Path) -> Option<Field> {
    first(path, &IMAGES)
}

/// Reads the fields of the archive or compressed file at `path`.
pub fn archive(path: &Path) -> Option<Field> {
    first(path, &ARCHIVES)
}

/// Reads the fields of the executable or object file at `path`.
pub fn executable(path: &Path) -> Option<Field> {
    first(path, &EXECUTABLES)
}

/// Reads the fields of the audio or video file at `path`.
pub fn media(path: &Path) -> Option<Field> {
    first(path, &MEDIA)
}

/// Reads the fields of the file at `path` with the first of `readers` that knows its magic.
fn first(path: &Path, readers: &[Reader]) -> Option<Field> {
    let mut source = Source::open(path)?;
    readers.iter().find_map(|reader| reader(&mut source))
}

/// A file that a reader reads by its offsets.
///
/// A parse reads its file only through a source, which keeps the parse within [`READ_BUDGET`] and [`FIELD_BUDGET`].
pub(crate) struct Source {
    file: File,
    /// The number of bytes in the file.
    pub len: u64,
    /// The bytes that the parse has read.
    read: u64,
    /// The fields that the parse has closed with [`Source::finish`].
    fields: usize,
    /// Whether a read was refused because it would pass the budget.
    refused: bool,
}

impl Source {
    pub fn open(path: &Path) -> Option<Source> {
        let file = File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        Some(Source { file, len, read: 0, fields: 0, refused: false })
    }

    /// Reads the bytes of `range`.
    ///
    /// The read is none where a byte is past the end of the file or the range is longer than [`MAX_READ`]. It is
    /// also none where the rest of the [`READ_BUDGET`] does not cover the range. That refusal refuses every later read.
    pub fn read(&mut self, range: Range<u64>) -> Option<Vec<u8>> {
        if range.end > self.len || range.start > range.end || range.end - range.start > MAX_READ {
            return None;
        }
        let count = range.end - range.start;
        if self.refused || self.read + count > READ_BUDGET {
            self.refused = true;
            return None;
        }
        self.read += count;
        let mut bytes = vec![0; usize::try_from(count).ok()?];
        self.file.seek(SeekFrom::Start(range.start)).ok()?;
        self.file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    }

    /// Reads up to `count` bytes from `at`, fewer where the file ends first and at most [`MAX_READ`].
    ///
    /// It is empty where the budget refuses the read.
    pub fn head(&mut self, at: u64, count: u64) -> Vec<u8> {
        let end = at.saturating_add(count.min(MAX_READ)).min(self.len);
        self.read(at.min(self.len)..end).unwrap_or_default()
    }

    /// Whether the file has the bytes `magic` at `at`.
    pub fn has(&mut self, at: u64, magic: &[u8]) -> bool {
        self.head(at, magic.len() as u64) == magic
    }

    /// Clips `range` to the bytes of the file.
    pub fn clip(&self, range: Range<u64>) -> Range<u64> {
        range.start.min(self.len)..range.end.min(self.len).max(range.start.min(self.len))
    }

    /// Whether a budget has run out, so that the parse stops reading.
    pub fn spent(&self) -> bool {
        self.refused || self.fields >= FIELD_BUDGET
    }

    /// Writes a count of `noun`, such as `3 files`.
    ///
    /// Where a limit stopped the walk that counted, it writes `first 3 files`.
    pub fn total(&self, count: usize, noun: &str) -> String {
        let first = if self.spent() || count >= MAX_FIELDS { "first " } else { "" };
        first.to_string() + &quantity(count, noun)
    }

    /// Whether the parse may go on reading and adding fields.
    pub fn room(&self) -> bool {
        !self.spent()
    }

    /// Closes a parent of `range` with `children` as [`finish`] does, and counts them toward [`FIELD_BUDGET`].
    ///
    /// Once a budget has run out, every span that no child covers is named [`UNREAD`] instead, since the parse may
    /// have stopped before the fields that would cover it.
    pub fn finish(&mut self, children: Vec<Field>, range: Range<u64>, rest: &str) -> Vec<Field> {
        let mut fields = match self.spent() || children.len() >= MAX_FIELDS {
            true => tile(children, range, UNREAD, UNREAD),
            false => tile(children, range, UNUSED, rest),
        };
        self.fields = self.fields.saturating_add(count_new(&mut fields));
        fields
    }

    /// The bytes that the parse has read.
    #[cfg(test)]
    pub fn bytes_read(&self) -> u64 {
        self.read
    }
}

/// Counts the fields of `fields` and below them that no level has counted, and marks them.
fn count_new(fields: &mut [Field]) -> usize {
    let new = fields.iter_mut().filter(|field| !field.in_count);
    new.map(|field| {
        field.in_count = true;
        1 + count_new(&mut field.children)
    })
    .sum()
}

/// Counts `fields` and every field below them.
#[cfg(test)]
fn count(fields: &[Field]) -> usize {
    fields.iter().map(|field| 1 + count(&field.children)).sum()
}

/// Closes a parent of `range` with `children`, so that they tile its bytes.
///
/// A parent with no children stays a leaf. The children are put in order of their offsets. A child that is empty, that
/// is not inside `range`, or that overlaps one before it is dropped. The bytes between two children are a span named
/// [`UNUSED`], and the bytes past the last child are a span named `rest`, such as "Data" or "Trailing bytes".
pub(crate) fn finish(children: Vec<Field>, range: Range<u64>, rest: &str) -> Vec<Field> {
    tile(children, range, UNUSED, rest)
}

#[cfg(test)]
thread_local! {
    /// The children that [`tile`] dropped because they overlap a child before them or leave their parent.
    pub(crate) static DROPPED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Closes a parent as [`finish`] does and names the spans between children `gap`.
fn tile(mut children: Vec<Field>, range: Range<u64>, gap: &str, rest: &str) -> Vec<Field> {
    if children.is_empty() {
        return children;
    }
    if !children.is_sorted_by_key(|field| field.range.start) {
        children.sort_by_key(|field| (field.range.start, std::cmp::Reverse(field.range.end)));
    }
    let mut fields = Vec::with_capacity(children.len() + 1);
    let mut end = range.start;
    for child in children {
        if child.range.is_empty() {
            continue;
        }
        let inside = child.range.start >= end && child.range.end <= range.end;
        if !inside {
            #[cfg(test)]
            DROPPED.with_borrow_mut(|dropped| {
                dropped
                    .push(format!("{} at {:?} after {end} in {range:?}", child.name, child.range));
            });
            continue;
        }
        if end < child.range.start {
            fields.push(blob(gap, end..child.range.start));
        }
        end = child.range.end;
        fields.push(child);
    }
    if end < range.end {
        fields.push(blob(rest, end..range.end));
    }
    fields
}

/// The name of a field, and the plain words for it where the name is a spec's identifier.
///
/// A field whose spec names it in words, such as `Width`, has only the name. One whose spec names it by an
/// identifier, such as `e_entry`, has both, as in `("e_entry", "Entry")`. A lowercase word such as `magic` is its own
/// label with a capital first letter.
pub(crate) struct Name<'n>(pub &'n str, pub &'n str);

impl Name<'_> {
    fn field(self, value: impl Into<String>, range: Range<u64>) -> Field {
        let Name(name, label) = self;
        let label = match label.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase()) {
            true => name[..1.min(name.len())].to_ascii_uppercase() + &name[1.min(name.len())..],
            false => label.to_string(),
        };
        Field::new(name, value, range).labeled(label)
    }
}

impl<'n> From<&'n str> for Name<'n> {
    fn from(name: &'n str) -> Name<'n> {
        Name(name, "")
    }
}

impl<'n> From<(&'n str, &'n str)> for Name<'n> {
    fn from((name, label): (&'n str, &'n str)) -> Name<'n> {
        Name(name, label)
    }
}

/// The fields of a record of fixed widths in the order of its bytes.
///
/// A read past the end of the bytes returns none and adds no field, and so does a read past [`FIELD_BUDGET`] fields.
pub(crate) struct Record<'a> {
    bytes: &'a [u8],
    /// The offset in the file of the first of `bytes`.
    start: u64,
    order: Order,
    /// The offset in `bytes` of the next field.
    at: usize,
    /// The fields that the record has read, including those in a group.
    count: usize,
    pub fields: Vec<Field>,
}

impl<'a> Record<'a> {
    pub fn new(bytes: &'a [u8], start: u64, order: Order) -> Record<'a> {
        Record { bytes, start, order, at: 0, count: 0, fields: Vec::new() }
    }

    /// The offset in the file of the next field.
    pub fn offset(&self) -> u64 {
        self.start + self.at as u64
    }

    /// Whether the record has read [`FIELD_BUDGET`] fields. Every later read is none.
    pub fn full(&self) -> bool {
        self.count >= FIELD_BUDGET
    }

    /// Reads the next `width` bytes as an unsigned number and names it `show` of the number.
    ///
    /// A width is 1, 2, 4 or 8.
    pub fn number<'n>(
        &mut self,
        name: impl Into<Name<'n>>,
        width: usize,
        show: impl FnOnce(u64) -> String,
    ) -> Option<u64> {
        let bytes = self.bytes.get(self.at..self.at + width)?;
        let mut word = [0; 8];
        let value = match self.order {
            Order::Little => {
                word[..width].copy_from_slice(bytes);
                u64::from_le_bytes(word)
            }
            Order::Big => {
                word[8 - width..].copy_from_slice(bytes);
                u64::from_be_bytes(word)
            }
        };
        self.push(name, width, show(value))?;
        Some(value)
    }

    /// Reads the next `width` bytes as a count, such as `1,024`.
    pub fn count<'n>(&mut self, name: impl Into<Name<'n>>, width: usize) -> Option<u64> {
        self.number(name, width, size)
    }

    /// Reads the next `width` bytes as an offset or an address, such as `0x0040`.
    pub fn address<'n>(&mut self, name: impl Into<Name<'n>>, width: usize) -> Option<u64> {
        self.number(name, width, |n| hex(n, width))
    }

    /// Reads the next `width` bytes as a code that `names` may name, such as `2 · executable`.
    pub fn code<'n>(
        &mut self,
        name: impl Into<Name<'n>>,
        width: usize,
        names: fn(u64) -> Option<&'static str>,
    ) -> Option<u64> {
        self.number(name, width, |n| coded(n, names(n)))
    }

    /// Reads the next `width` bytes as bits that `names` may name, such as `0x0022 · executable, large address aware`.
    pub fn flags<'n>(
        &mut self,
        name: impl Into<Name<'n>>,
        width: usize,
        names: &[(u64, &str)],
    ) -> Option<u64> {
        self.number(name, width, |n| flagged(n, width, names))
    }

    /// Reads the next `width` bytes as text in `encoding` that ends at its first NUL, such as `“.text”`.
    pub fn text<'n>(
        &mut self,
        name: impl Into<Name<'n>>,
        width: usize,
        encoding: Encoding,
    ) -> Option<String> {
        let bytes = self.bytes.get(self.at..self.at + width)?;
        let text = text(bytes.split(|&b| b == 0).next().unwrap_or_default(), encoding);
        self.push(name, width, format!("“{text}”"))?;
        Some(text)
    }

    /// Adds the next `width` bytes as one field that `value` names.
    pub fn raw<'n>(
        &mut self,
        name: impl Into<Name<'n>>,
        width: usize,
        value: impl Into<String>,
    ) -> Option<&'a [u8]> {
        let bytes = self.bytes.get(self.at..self.at.checked_add(width)?)?;
        self.push(name, width, value.into())?;
        Some(bytes)
    }

    /// Reads the next number of a variable width with `decode`.
    ///
    /// The decoder gives the number and its width.
    pub fn varint<'n>(
        &mut self,
        name: impl Into<Name<'n>>,
        decode: fn(&[u8]) -> Option<(u64, usize)>,
        show: impl FnOnce(u64) -> String,
    ) -> Option<u64> {
        let (value, width) = decode(self.bytes.get(self.at..)?)?;
        self.push(name, width, show(value))?;
        Some(value)
    }

    /// Reads the `width` bytes that start `skip` bytes past the next field without passing over them.
    pub fn ahead(&self, skip: usize, width: usize) -> Option<&'a [u8]> {
        let start = self.at.checked_add(skip)?;
        self.bytes.get(start..start.checked_add(width)?)
    }

    /// Reads the next byte without passing over it.
    pub fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    /// Wraps the fields from the place `mark` in `fields` onward into one field whose bytes are theirs.
    ///
    /// Nothing changes where no field follows `mark`. The bytes that the record passed over without a field are spans
    /// as [`finish`] makes them.
    pub fn group<'n>(&mut self, mark: usize, name: impl Into<Name<'n>>, value: impl Into<String>) {
        let Some(first) = self.fields.get(mark) else { return };
        let range = first.range.start..self.offset();
        let children = finish(self.fields.split_off(mark), range.clone(), "Data");
        self.fields.push(name.into().field(value, range).with(children));
    }

    /// Passes over the next `width` bytes without a field and gives them, or none where they run past the end.
    pub fn take(&mut self, width: usize) -> Option<&'a [u8]> {
        let bytes = self.bytes.get(self.at..self.at.checked_add(width)?)?;
        self.at += width;
        Some(bytes)
    }

    /// Passes over the next `width` bytes without a field.
    pub fn skip(&mut self, width: usize) {
        self.at += width;
    }

    fn push<'n>(&mut self, name: impl Into<Name<'n>>, width: usize, value: String) -> Option<()> {
        if self.full() {
            return None;
        }
        self.count += 1;
        let start = self.offset();
        self.fields.push(name.into().field(value, start..start + width as u64));
        self.at += width;
        Some(())
    }
}

/// Reads the unsigned LEB128 number at the start of `bytes` and gives it with the number of its bytes.
///
/// A number that runs past the end of `bytes` or past 10 bytes is none.
pub(crate) fn leb128(bytes: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0;
    for (index, &byte) in bytes.iter().take(10).enumerate() {
        value |= u64::from(byte & 0x7F) << (7 * index);
        if byte & 0x80 == 0 {
            return Some((value, index + 1));
        }
    }
    None
}

/// Writes a count of bytes, such as `1,024 bytes`.
pub(crate) fn in_bytes(n: u64) -> String {
    quantity(usize::try_from(n).unwrap_or(usize::MAX), "byte")
}

/// Writes a count of entries, such as `1 entry` or `3 entries`.
pub(crate) fn in_entries(n: usize) -> String {
    match n {
        1 => "1 entry".into(),
        n => format!("{} entries", thousands(n)),
    }
}

/// Writes a size in bytes in the largest binary unit that divides it, such as `8 MiB`.
pub(crate) fn binary_size(n: u64) -> String {
    let units = [(40, "TiB"), (30, "GiB"), (20, "MiB"), (10, "KiB")];
    match units.iter().find(|(shift, _)| n >= 1 << shift && n.is_multiple_of(1 << shift)) {
        Some((shift, unit)) => format!("{} {unit}", size(n >> shift)),
        None => in_bytes(n),
    }
}

/// Writes `n` in hex with the digits of a field of `width` bytes, such as `0x0040`.
pub(crate) fn hex(n: u64, width: usize) -> String {
    format!("0x{n:0digits$X}", digits = width.min(8) * 2)
}

/// Writes a code with the name that `name` gives, such as `2 · executable`.
pub(crate) fn coded(n: u64, name: Option<&str>) -> String {
    match name {
        Some(name) => format!("{n} · {name}"),
        None => n.to_string(),
    }
}

/// Writes bits in hex with the names of those that are set, such as `0x0022 · executable, large address aware`.
pub(crate) fn flagged(n: u64, width: usize, names: &[(u64, &str)]) -> String {
    let set: Vec<&str> =
        names.iter().filter(|(bit, _)| n & bit != 0).map(|(_, name)| *name).collect();
    match set.is_empty() {
        true => hex(n, width),
        false => format!("{} · {}", hex(n, width), set.join(", ")),
    }
}

/// Reads bytes as Latin-1 text.
///
/// A reader whose spec names an encoding reads with [`text`] instead.
pub(crate) fn latin(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

/// An encoding of text that a spec names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    Utf8,
    /// ISO 8859-1, in which each byte is the character of its number.
    Latin1,
    /// The code page of the IBM PC, as in the names of a zip archive that does not set its UTF-8 flag.
    Cp437,
    Utf16Le,
    Utf16Be,
    /// The 7-bit characters, in which a byte of 0x80 or more is not text.
    Ascii,
}

/// The characters of code page 437 from 0x80 to 0xFF.
const CP437: [char; 128] = [
    'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', //
    'É', 'æ', 'Æ', 'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', '¢', '£', '¥', '₧', 'ƒ', //
    'á', 'í', 'ó', 'ú', 'ñ', 'Ñ', 'ª', 'º', '¿', '⌐', '¬', '½', '¼', '¡', '«', '»', //
    '░', '▒', '▓', '│', '┤', '╡', '╢', '╖', '╕', '╣', '║', '╗', '╝', '╜', '╛', '┐', //
    '└', '┴', '┬', '├', '─', '┼', '╞', '╟', '╚', '╔', '╩', '╦', '╠', '═', '╬', '╧', //
    '╨', '╤', '╥', '╙', '╘', '╒', '╓', '╫', '╪', '┘', '┌', '█', '▄', '▌', '▐', '▀', //
    'α', 'ß', 'Γ', 'π', 'Σ', 'σ', 'µ', 'τ', 'Φ', 'Θ', 'Ω', 'δ', '∞', 'φ', 'ε', '∩', //
    '≡', '±', '≥', '≤', '⌠', '⌡', '÷', '≈', '°', '∙', '·', '√', 'ⁿ', '²', '■', '\u{A0}', //
];

/// Decodes `bytes` as text in `encoding`.
///
/// A byte that does not decode in `encoding` is written as an escape such as `\xFF`, and so is a control character.
/// The text is thus one line and never in another encoding. An unpaired UTF-16 surrogate is written as `\u{D800}`.
pub(crate) fn text(bytes: &[u8], encoding: Encoding) -> String {
    let mut text = String::with_capacity(bytes.len());
    match encoding {
        Encoding::Utf8 => {
            for chunk in bytes.utf8_chunks() {
                chunk.valid().chars().for_each(|c| push_char(&mut text, c));
                chunk.invalid().iter().for_each(|&b| escaped(&mut text, b));
            }
        }
        Encoding::Latin1 => bytes.iter().for_each(|&b| push_char(&mut text, char::from(b))),
        Encoding::Cp437 => bytes.iter().for_each(|&b| match b {
            0x80.. => push_char(&mut text, CP437[usize::from(b - 0x80)]),
            _ => push_char(&mut text, char::from(b)),
        }),
        Encoding::Ascii => bytes.iter().for_each(|&b| match b.is_ascii() {
            true => push_char(&mut text, char::from(b)),
            false => escaped(&mut text, b),
        }),
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let (units, odd) = bytes.as_chunks::<2>();
            let units = units.iter().map(|&pair| match encoding {
                Encoding::Utf16Le => u16::from_le_bytes(pair),
                _ => u16::from_be_bytes(pair),
            });
            for unit in char::decode_utf16(units) {
                match unit {
                    Ok(c) => push_char(&mut text, c),
                    Err(e) => text.push_str(&format!("\\u{{{:X}}}", e.unpaired_surrogate())),
                }
            }
            odd.iter().for_each(|&b| escaped(&mut text, b));
        }
    }
    text
}

/// Writes `c`, or an escape where it is a control character.
fn push_char(text: &mut String, c: char) {
    match c {
        '\0' => text.push_str("\\0"),
        '\t' => text.push_str("\\t"),
        '\n' => text.push_str("\\n"),
        '\r' => text.push_str("\\r"),
        c if c.is_control() => match u8::try_from(c) {
            Ok(b) => escaped(text, b),
            Err(_) => text.push_str(&format!("\\u{{{:X}}}", u32::from(c))),
        },
        c => text.push(c),
    }
}

/// Writes the byte `b` as an escape such as `\xFF`.
fn escaped(text: &mut String, b: u8) {
    text.push_str(&format!("\\x{b:02X}"));
}

/// Ends at the last of `fields`, or at `at` where there are none.
pub(crate) fn record_end(fields: &[Field], at: u64) -> u64 {
    fields.last().map_or(at, |field| field.range.end)
}

/// Makes a field of the bytes of `range` whose value is their size.
pub(crate) fn blob(name: impl Into<String>, range: Range<u64>) -> Field {
    Field::new(name, in_bytes(range.end - range.start), range)
}

/// Writes a width and a height in pixels, such as `320 × 240`.
pub(crate) fn dimensions(width: u64, height: u64) -> String {
    format!("{} × {}", size(width), size(height))
}

/// Writes a rate in hertz, such as `44,100 Hz`.
pub(crate) fn hertz(n: u64) -> String {
    format!("{} Hz", size(n))
}

/// Writes a count with separators of thousands, such as `1,024`, even where it does not fit a `usize`.
pub(crate) fn size(n: u64) -> String {
    thousands(usize::try_from(n).unwrap_or(usize::MAX))
}

/// Writes the bits of `r`, `w` and `x` in `flags` as letters such as `r-x`.
pub(crate) fn rwx(flags: u64, bits: [u64; 3]) -> String {
    let letters = bits.iter().zip(['r', 'w', 'x']);
    letters.map(|(bit, letter)| if flags & bit != 0 { letter } else { '-' }).collect()
}

/// Reads the text of `bytes` up to its first NUL in `encoding`, and the number of bytes that it spans with the NUL.
pub(crate) fn zero_ended(bytes: &[u8], encoding: Encoding) -> (String, usize) {
    let words = bytes.split(|&b| b == 0).next().unwrap_or_default();
    (text(words, encoding), (words.len() + 1).min(bytes.len()))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Reads `bytes` with `reader` as [`read_any`] does, and fails where two of its fields overlap.
    #[track_caller]
    pub(crate) fn read(reader: Reader, bytes: &[u8]) -> Option<Field> {
        let field = read_any(reader, bytes);
        let dropped = DROPPED.take();
        assert!(dropped.is_empty(), "fields overlap: {dropped:#?}");
        field
    }

    /// Reads `bytes` with `reader` from a file of their own below the temporary folder.
    ///
    /// Fields that overlap are dropped as they are for a damaged file.
    pub(crate) fn read_any(reader: Reader, bytes: &[u8]) -> Option<Field> {
        DROPPED.take();
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("dissect-{}-{count}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("file");
        std::fs::write(&path, bytes).unwrap();
        let mut field = reader(&mut Source::open(&path).unwrap());
        if let Some(field) = &mut field {
            load_all(field, &path);
        }
        std::fs::remove_dir_all(&root).unwrap();
        field
    }

    /// Reads the members of `field` and of the fields below it that are still to be read.
    fn load_all(field: &mut Field, path: &Path) {
        if field.is_unread() {
            let members = field.load(path);
            field.fill(&[], members);
        }
        field.children.iter_mut().for_each(|child| load_all(child, path));
    }

    /// Reads bytes from their digits in hex, and passes over any other character.
    pub(crate) fn unhex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        digits
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    /// Lists the names of the children of `field`.
    pub(crate) fn names(field: &Field) -> Vec<&str> {
        field.children.iter().map(|child| child.name.as_str()).collect()
    }

    /// Looks up a child of `field` by `name`.
    pub(crate) fn child<'a>(field: &'a Field, name: &str) -> &'a Field {
        field.children.iter().find(|child| child.name == name).unwrap()
    }

    /// Asserts that the children of `field` and of each field below it tile their parent.
    ///
    /// Every child has bytes, and the children of a field cover its bytes in order with no gap and no overlap.
    #[track_caller]
    pub(crate) fn assert_tiled(field: &Field) {
        let mut end = field.range.start;
        for child in &field.children {
            let range = &child.range;
            assert!(range.start < range.end, "{} {range:?} in {} is empty", child.name, field.name);
            assert!(
                range.start <= end,
                "{} leaves {end}..{} of {} uncovered",
                child.name,
                range.start,
                field.name
            );
            assert!(
                range.start >= end,
                "{} {range:?} overlaps the field before it in {}",
                child.name,
                field.name
            );
            assert!(
                range.end <= field.range.end,
                "{} {range:?} runs past {} {:?}",
                child.name,
                field.name,
                field.range
            );
            end = range.end;
            assert_tiled(child);
        }
        if !field.children.is_empty() {
            assert_eq!(
                end, field.range.end,
                "{}..{} of {} is uncovered",
                end, field.range.end, field.name
            );
        }
    }

    /// Reads `bytes` with `reader` as [`read`] does, and asserts that the fields tile their parents.
    #[track_caller]
    pub(crate) fn read_tiled(reader: Reader, bytes: &[u8]) -> Field {
        let field = read(reader, bytes).unwrap();
        assert_tiled(&field);
        field
    }

    /// Asserts that the fields that `reader` finds in `bytes` tile their parents wherever `bytes` is cut short.
    #[track_caller]
    pub(crate) fn assert_cuts_tile(reader: Reader, bytes: &[u8]) {
        for cut in 0..bytes.len() {
            if let Some(root) = read(reader, &bytes[..cut]) {
                assert_tiled(&root);
            }
        }
    }

    #[test]
    fn finished_fields_are_in_order_and_apart_with_the_bytes_between_and_past_them_as_spans() {
        let fields = vec![
            Field::new("b", "", 8..12),
            Field::new("a", "", 2..4),
            Field::new("inside a", "", 2..3),
            Field::new("empty", "", 5..5),
            Field::new("outside", "", 12..20),
        ];
        let fields = finish(fields, 0..16, "Trailing bytes");
        assert_eq!(DROPPED.take().len(), 2);
        let ranges: Vec<_> = fields.iter().map(|f| (f.name.as_str(), f.range.clone())).collect();
        let expected =
            [(UNUSED, 0..2), ("a", 2..4), (UNUSED, 4..8), ("b", 8..12), ("Trailing bytes", 12..16)];
        assert_eq!(ranges, expected);
    }

    /// The length of each hostile file.
    ///
    /// The file is sparse past the bytes that the test writes.
    const HOSTILE_LEN: u64 = 4 << 30;

    /// Writes `words` in big-endian order.
    fn be(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_be_bytes()).collect()
    }

    /// Writes `words` in little-endian order.
    fn le(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    /// Writes a tar header that checks out for an entry of `size` bytes.
    fn tar_header(size: &[u8; 11]) -> Vec<u8> {
        let mut block = vec![0; 512];
        block[..4].copy_from_slice(b"huge");
        block[124..135].copy_from_slice(size);
        block[156] = b'0';
        block[257..265].copy_from_slice(b"ustar\x0000");
        block[148..156].fill(b' ');
        let sum: u32 = block.iter().map(|&b| u32::from(b)).sum();
        block[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        block
    }

    /// Bytes that a test writes at an offset of a file.
    type Patch = (u64, Vec<u8>);

    /// Lists the bytes and their offsets of files whose sizes and counts claim far more than any budget.
    fn hostile_files() -> Vec<(&'static str, Vec<Patch>)> {
        let end = HOSTILE_LEN;
        let mut thin = le(&[0xFEED_FACF, 0x0100_000C, 0, 2, u32::MAX, u32::MAX, 0, 0]);
        thin.extend(le(&[0x19, 72]));
        thin.extend([0; 16]);
        thin.extend([0xFF; 32]);
        thin.extend(le(&[5, 5, u32::MAX, 0]));
        let mut fat = be(&[0xCAFE_BABE, 44]);
        for _ in 0..44 {
            fat.extend(be(&[0x0100_000C, 0, 0x1000, u32::MAX, 12]));
        }
        let mut elf = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
        elf.extend([2, 0, 62, 0, 1, 0, 0, 0]);
        elf.extend([0u64, 64, 0x10_0000].iter().flat_map(|word| word.to_le_bytes()));
        elf.extend([0; 4]);
        elf.extend(
            [64u16, 56, 0xFFFF, 64, 0xFFFF, 0xFFFF].iter().flat_map(|half| half.to_le_bytes()),
        );
        let mut pe = vec![0; 0x80];
        pe[..2].copy_from_slice(b"MZ");
        pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        pe.extend(b"PE\0\0");
        pe.extend([
            0x64, 0x86, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0x22, 0,
        ]);
        let mut zip = b"PK\x03\x04\x14\0\0\0\0\0\0\0\0\0\0\0\0\0".to_vec();
        zip.extend([0xFF; 8]);
        zip.extend([0xFF; 4]);
        let mut zip_end = b"PK\x05\x06\0\0\0\0\xFF\xFF\xFF\xFF".to_vec();
        zip_end.extend([0xFF; 4]);
        zip_end.extend([0; 4]);
        zip_end.extend([0xFF; 2]);
        let mut riff = b"RF64\xFF\xFF\xFF\xFFWAVEds64\x1C\0\0\0".to_vec();
        riff.extend([0xFF; 8]);
        riff.extend((u64::MAX - 1).to_le_bytes());
        riff.extend([0; 12]);
        riff.extend(b"data\xFF\xFF\xFF\xFF");
        let mut caf = b"caff\0\x01\0\0data".to_vec();
        caf.extend((u64::MAX - 1).to_be_bytes());
        let mut ogg = b"OggS\0\x02".to_vec();
        ogg.extend([0; 20]);
        ogg.push(255);
        ogg.extend([255; 255]);
        ogg.extend(b"\x01vorbis");
        let mut seven = b"7z\xbc\xaf\x27\x1c\0\x04\0\0\0\0".to_vec();
        seven.extend((u64::MAX - 64).to_le_bytes());
        seven.extend(u64::MAX.to_le_bytes());
        seven.extend([0; 4]);
        vec![
            ("png", vec![(0, b"\x89PNG\r\n\x1a\n\x7F\xFF\xFF\xFFIDAT".to_vec())]),
            ("jpeg", vec![(0, vec![0xFF, 0xD8, 0xFF, 0xDA, 0, 2])]),
            (
                "gif",
                vec![(0, b"GIF89a\x01\0\x01\0\0\0\0\x2C\0\0\0\0\x01\0\x01\0\0\x02\xFF".to_vec())],
            ),
            ("zip", vec![(0, zip), (end - 22, zip_end)]),
            ("gzip", vec![(0, b"\x1f\x8b\x08\x0C\0\0\0\0\0\x03\xFF\xFF".to_vec())]),
            ("7z", vec![(0, seven)]),
            ("xz", vec![(0, b"\xfd7zXZ\0\0\x01\x69\x22\xde\x36".to_vec())]),
            ("zstd", vec![(0, vec![0x28, 0xB5, 0x2F, 0xFD, 0x20, 0, 0xF8, 0xFF, 0xFF])]),
            ("skippable", vec![(0, vec![0x50, 0x2A, 0x4D, 0x18, 0xFF, 0xFF, 0xFF, 0xFF])]),
            ("bzip2", vec![(0, b"BZh9".to_vec())]),
            ("tar", vec![(0, tar_header(b"77777777777"))]),
            ("elf", vec![(0, elf)]),
            ("mach-o", vec![(0, thin.clone())]),
            ("fat", vec![(0, be(&[0xCAFE_BABE, u32::MAX]))]),
            ("fat with huge slices", vec![(0, fat), (0x1000, thin)]),
            ("pe", vec![(0, pe)]),
            ("wasm", vec![(0, b"\0asm\x01\0\0\0\0\xFF\xFF\xFF\xFF\x0F".to_vec())]),
            ("riff", vec![(0, riff)]),
            ("aiff", vec![(0, b"FORM\xFF\xFF\xFF\xFFAIFFSSND\xFF\xFF\xFF\xFF".to_vec())]),
            ("caf", vec![(0, caf)]),
            ("flac", vec![(0, b"fLaC\x01\xFF\xFF\xFF".to_vec())]),
            ("ogg", vec![(0, ogg)]),
            ("mp4", vec![(0, b"\0\0\0\x01moov\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF".to_vec())]),
            (
                "matroska",
                vec![(
                    0,
                    vec![
                        0x1A, 0x45, 0xDF, 0xA3, 0x80, 0x18, 0x53, 0x80, 0x67, 0xFF, 0x1F, 0x43,
                        0xB6, 0x75, 0xFF, 0xE7, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE,
                    ],
                )],
            ),
            ("id3", vec![(0, b"ID3\x04\0\0\x7F\x7F\x7F\x7FTIT2\x7F\x7F\x7F\x7F\0\0\x03".to_vec())]),
        ]
    }

    #[test]
    fn every_reader_stays_within_the_budgets_on_files_that_claim_huge_sizes() {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!("dissect-hostile-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let readers = IMAGES.iter().chain(&ARCHIVES).chain(&EXECUTABLES).chain(&MEDIA);
        let readers: Vec<&Reader> = readers.collect();
        for (name, patches) in hostile_files() {
            let path = root.join(name);
            let mut file = File::create(&path).unwrap();
            file.set_len(HOSTILE_LEN).unwrap();
            for (at, bytes) in patches {
                file.seek(SeekFrom::Start(at)).unwrap();
                file.write_all(&bytes).unwrap();
            }
            drop(file);
            let mut read_by = 0;
            for reader in &readers {
                let mut source = Source::open(&path).unwrap();
                let field = reader(&mut source);
                assert!(source.bytes_read() <= READ_BUDGET, "{name} read {}", source.bytes_read());
                let Some(field) = field else { continue };
                read_by += 1;
                assert_tiled(&field);
                let fields = count(std::slice::from_ref(&field));
                assert!(fields <= 2 * FIELD_BUDGET, "{name} has {fields} fields");
            }
            // A universal binary lists fewer than 45 architectures, so no reader takes the first one.
            assert_eq!(read_by > 0, name != "fat", "{name} is read by {read_by} readers");
            // NTFS gives each file its full size on the disk.
            std::fs::remove_file(&path).unwrap();
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_source_refuses_a_read_past_max_read_or_past_the_budget_and_names_the_rest_unread() {
        let root = std::env::temp_dir().join(format!("dissect-budget-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("file");
        let file = File::create(&path).unwrap();
        file.set_len(READ_BUDGET * 2).unwrap();
        let mut source = Source::open(&path).unwrap();
        assert!(source.read(0..MAX_READ + 1).is_none());
        assert_eq!(source.head(0, MAX_READ + 1).len() as u64, MAX_READ);
        assert!(!source.spent());
        let mut at = MAX_READ;
        while source.read(at..at + MAX_READ).is_some() {
            at += MAX_READ;
        }
        assert_eq!(source.bytes_read(), READ_BUDGET);
        assert!(source.spent() && source.head(0, 1).is_empty());
        let fields = source.finish(vec![Field::new("a", "", 0..4)], 0..16, "Trailing bytes");
        assert_eq!(fields[1].name, UNREAD);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn text_decodes_each_encoding_and_escapes_the_bytes_that_do_not_decode() {
        assert_eq!(text(b"caf\xC3\xA9 \xFF", Encoding::Utf8), "café \\xFF");
        assert_eq!(text(b"caf\xE9", Encoding::Latin1), "café");
        assert_eq!(text(b"caf\x82 \xB0", Encoding::Cp437), "café ░");
        assert_eq!(text(b"caf\xE9", Encoding::Ascii), "caf\\xE9");
        assert_eq!(text(b"a\0b\x01\n", Encoding::Ascii), "a\\0b\\x01\\n");
        assert_eq!(text(b"h\0i\0\x00\xD8!", Encoding::Utf16Le), "hi\\u{D800}\\x21");
        assert_eq!(text(b"\0h\0i", Encoding::Utf16Be), "hi");
        assert_eq!(text(b"\xC2\x85", Encoding::Utf8), "\\x85");
    }

    #[test]
    fn leb128_reads_numbers_of_one_or_more_bytes_and_rejects_one_that_does_not_end() {
        assert_eq!(leb128(&[0x02, 0xFF]), Some((2, 1)));
        assert_eq!(leb128(&[0xE5, 0x8E, 0x26]), Some((624_485, 3)));
        assert_eq!(leb128(&[0x80, 0x80]), None);
        assert_eq!(leb128(&[0xFF; 12]), None);
    }

    #[test]
    fn a_record_reads_numbers_in_its_order_and_stops_at_the_end_of_its_bytes() {
        let bytes = [0x34, 0x12, 2, 0, b'a', 0, 0];
        let mut record = Record::new(&bytes, 0x10, Order::Little);
        assert_eq!(record.address("Offset", 2), Some(0x1234));
        assert_eq!(record.code("Kind", 2, |n| (n == 2).then_some("two")), Some(2));
        assert_eq!(record.text("Name", 3, Encoding::Ascii).as_deref(), Some("a"));
        assert_eq!(record.count("Past", 4), None);
        let fields: Vec<_> =
            record.fields.iter().map(|f| (f.value.as_str(), f.range.clone())).collect();
        assert_eq!(fields, [("0x1234", 0x10..0x12), ("2 · two", 0x12..0x14), ("“a”", 0x14..0x17)]);
    }

    #[test]
    fn a_record_reads_no_more_fields_than_the_budget_even_when_it_groups_them() {
        let bytes = vec![0; FIELD_BUDGET + 10];
        let mut record = Record::new(&bytes, 0, Order::Little);
        while record.count("Byte", 1).is_some() {
            if record.fields.len() == 1000 {
                record.group(0, "Group", "");
                record.fields.clear();
            }
        }
        assert!(record.full());
        assert_eq!(record.offset(), FIELD_BUDGET as u64);
    }

    #[test]
    fn a_field_counts_once_toward_the_budget_however_many_levels_close_above_it() {
        let mut source = Source::open(&std::env::current_exe().unwrap()).unwrap();
        let mut fields = vec![Field::new("a", "", 0..4), Field::new("b", "", 4..8)];
        for _ in 0..5 {
            let children = source.finish(fields, 0..8, "Data");
            fields = vec![Field::new("level", "", 0..8).with(children)];
        }
        assert_eq!(source.fields, count(&fields) - 1);
    }
}

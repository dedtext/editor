//! The fields of a 7z archive.

use std::collections::HashSet;

use super::xz::{filter_name, lzma2_dictionary};
use super::{
    Encoding, MAX_FIELDS, MAX_READ, Name, Order, Record, Source, UNREAD, binary_size, blob, finish,
    flagged, hex, in_bytes, size, text, utc,
};
use crate::Field;
use crate::numbers::quantity;

/// The first bytes of every 7z archive.
const SIGNATURE: &[u8] = b"7z\xbc\xaf\x27\x1c";

/// The bytes of the signature header. The packed streams start right after it.
const SIGNATURE_HEADER: u64 = 32;

/// The seconds from the start of Windows file times in 1601 to 1970.
const FILETIME_EPOCH: i64 = 11_644_473_600;

/// The most bytes of a header that a parse reads.
const HEADER_READ: u64 = 16 << 20;

/// The streams and files that the header lists.
#[derive(Default)]
struct Info {
    /// The offset of the first packed stream after the signature header.
    pack_pos: u64,
    pack_sizes: Vec<u64>,
    folders: Vec<Folder>,
    files: Option<u64>,
}

/// A folder's coders, and the number of packed streams and the size that it unpacks to.
#[derive(Default)]
struct Folder {
    codecs: Vec<String>,
    outputs: u64,
    packed: u64,
    /// The place of its unbound output among its unpack sizes.
    output: u64,
    sizes: Vec<u64>,
    crc: bool,
}

impl Folder {
    fn unpacked(&self) -> Option<u64> {
        self.sizes.get(usize::try_from(self.output).ok()?).copied()
    }
}

/// Reads the fields of a 7z archive.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    if !source.has(0, SIGNATURE) {
        return None;
    }
    let len = source.len;
    let head = source.head(0, SIGNATURE_HEADER);
    let mut record = Record::new(&head, 0, Order::Little);
    record.raw("kSignature", 6, "“7z” BC AF 27 1C");
    let major = record.count("Major", 1);
    let minor = record.count("Minor", 1);
    record.address(("StartHeaderCRC", "Checksum"), 4);
    let offset = record.address(("NextHeaderOffset", "Header offset"), 8);
    let header_size = record.number(("NextHeaderSize", "Header size"), 8, in_bytes);
    record.address(("NextHeaderCRC", "Header checksum"), 4);
    let version = match (major, minor) {
        (Some(major), Some(minor)) => format!("version {major}.{minor}"),
        _ => String::new(),
    };
    let end = record.offset();
    let mut children = vec![Field::new("Signature header", version, 0..end).with(record.fields)];
    let (Some(offset), Some(header_size)) = (offset, header_size) else {
        let children = source.finish(children, 0..len, "Trailing bytes");
        return Some(Field::new("7z archive", "", 0..len).with(children));
    };
    let header = source.clip(
        SIGNATURE_HEADER.saturating_add(offset)
            ..SIGNATURE_HEADER.saturating_add(offset).saturating_add(header_size),
    );
    let bytes = run(source, header.start..header.end.min(header.start + HEADER_READ));
    let mut record = Record::new(&bytes, header.start, Order::Little);
    let mut info = Info::default();
    let encoded = record.peek() == Some(0x17);
    let header_value = match encoded {
        true => {
            streams_info(&mut record, &mut info);
            let codecs = info.folders.first().map(|f| f.codecs.join(", ")).unwrap_or_default();
            let packed = info.pack_sizes.iter().fold(0u64, |sum, n| sum.saturating_add(*n));
            format!("{codecs}, {} packed", in_bytes(packed))
        }
        false => {
            self::header(&mut record, &mut info);
            info.files.map_or(String::new(), |n| quantity(n as usize, "file"))
        }
    };
    let packed = SIGNATURE_HEADER.min(len)..header.start.max(SIGNATURE_HEADER.min(len));
    if !packed.is_empty() {
        let streams = pack_streams(source, &info, packed.clone(), encoded);
        let value = in_bytes(packed.end - packed.start);
        children.push(Field::new("Packed streams", value, packed).with(streams));
    }
    if !header.is_empty() {
        let name = if encoded { "Encoded header" } else { "Header" };
        let whole = bytes.len() as u64 == header.end - header.start && !record.full();
        let rest = if whole { "Data" } else { UNREAD };
        let fields = source.finish(record.fields, header.clone(), rest);
        children.push(Field::new(name, header_value, header).with(fields));
    }
    let children = source.finish(children, 0..len, "Trailing bytes");
    let mut summary = Vec::new();
    if let Some(files) = info.files {
        summary.push(quantity(files as usize, "file"));
    }
    // The folders of an encoded header pack the header, and those of the files are in the header once decoded.
    match encoded {
        true => match info.folders.first().map(|f| f.codecs.join(", ")) {
            Some(codecs) if !codecs.is_empty() => summary.push(format!("{codecs}-encoded header")),
            _ => summary.push("encoded header".into()),
        },
        false => {
            let mut chains: Vec<String> = Vec::new();
            for chain in info.folders.iter().map(|f| f.codecs.join(", ")) {
                if !chain.is_empty() && !chains.contains(&chain) {
                    chains.push(chain);
                }
            }
            if !chains.is_empty() {
                summary.push(chains.join("; "));
            }
        }
    }
    Some(Field::new("7z archive", summary.join(" · "), 0..len).with(children))
}

/// Reads the bytes of `range` in reads of at most [`MAX_READ`], up to the first that the budget refuses.
fn run(source: &mut Source, range: std::ops::Range<u64>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut at = range.start;
    while at < range.end {
        let end = at.saturating_add(MAX_READ).min(range.end);
        let Some(chunk) = source.read(at..end) else { break };
        bytes.extend(chunk);
        at = end;
    }
    bytes
}

/// Splits the packed streams in `range` by the sizes of the header's pack info.
///
/// The bytes before the streams of an encoded header are the packed data of the files, whose sizes are in the header
/// once it is decoded.
fn pack_streams(
    source: &Source,
    info: &Info,
    range: std::ops::Range<u64>,
    encoded: bool,
) -> Vec<Field> {
    let mut streams = Vec::new();
    let mut at = range.start.saturating_add(info.pack_pos);
    let mut folders =
        info.folders.iter().flat_map(|f| (0..f.packed.min(MAX_FIELDS as u64)).map(move |_| f));
    for &pack in info.pack_sizes.iter().take(MAX_FIELDS) {
        let end = at.saturating_add(pack);
        let span = source.clip(at.min(range.end)..end.min(range.end));
        let folder = folders.next();
        let codecs = folder.map(|f| f.codecs.join(", ")).unwrap_or_default();
        let unpacked = folder.and_then(Folder::unpacked);
        let value = match unpacked {
            Some(unpacked) => format!("{codecs} · {} unpacked", in_bytes(unpacked)),
            None => codecs,
        };
        if !span.is_empty() {
            let name = if encoded { "Packed header" } else { "Pack stream" };
            streams.push(Field::new(name, value, span));
        }
        at = end;
    }
    let first = range.start.saturating_add(info.pack_pos).min(range.end);
    if encoded && range.start < first {
        streams.push(blob("Packed data", range.start..first));
    }
    finish(streams, range, "Data")
}

/// Reads a header that is not encoded.
fn header(record: &mut Record, info: &mut Info) -> Option<()> {
    if record.peek()? != 0x01 {
        return None;
    }
    property(record)?;
    for _ in 0..MAX_FIELDS {
        match record.peek()? {
            0x00 => {
                property(record);
                return Some(());
            }
            0x02 => grouped(record, "ArchiveProperties", archive_properties)?,
            0x03 => grouped(record, ("AdditionalStreamsInfo", "Extra streams"), |record| {
                property(record)?;
                streams_info(record, &mut Info::default())?;
                Some(String::new())
            })?,
            0x04 => grouped(record, ("MainStreamsInfo", "Streams"), |record| {
                property(record)?;
                streams_info(record, info)?;
                Some(quantity(info.folders.len(), "folder"))
            })?,
            0x05 => grouped(record, ("FilesInfo", "Files"), |record| files_info(record, info))?,
            _ => return None,
        }
    }
    None
}

/// Reads the archive's properties up to the type 0 that ends them.
fn archive_properties(record: &mut Record) -> Option<String> {
    property(record)?;
    for _ in 0..MAX_FIELDS {
        let kind = record.number("PropertyType", 1, |n| hex(n, 1))?;
        if kind == 0 {
            break;
        }
        let size = record.varint("PropertySize", number, in_bytes)?;
        record.raw("PropertyData", usize::try_from(size).ok()?, in_bytes(size))?;
    }
    Some(String::new())
}

/// Reads a `StreamsInfo` with its pack info, coders info and substreams info.
///
/// The `kEncodedHeader` that starts an encoded header reads in place of a `kMainStreamsInfo`.
fn streams_info(record: &mut Record, info: &mut Info) -> Option<()> {
    if record.peek()? == 0x17 {
        property(record)?;
    }
    for _ in 0..MAX_FIELDS {
        match record.peek()? {
            0x00 => {
                property(record);
                return Some(());
            }
            0x06 => grouped(record, ("PackInfo", "Packed"), |record| pack_info(record, info))?,
            0x07 => grouped(record, ("CodersInfo", "Coders"), |record| coders_info(record, info))?,
            0x08 => grouped(record, ("SubStreamsInfo", "Substreams"), |record| {
                substreams_info(record, info)
            })?,
            _ => return None,
        }
    }
    None
}

fn pack_info(record: &mut Record, info: &mut Info) -> Option<String> {
    property(record)?;
    info.pack_pos = record.varint(("PackPos", "Position"), number, |n| hex(n, 8))?;
    let count = record.varint(("NumPackStreams", "Streams"), number, size)?;
    for _ in 0..MAX_FIELDS {
        match record.peek()? {
            0x09 => {
                property(record)?;
                for _ in 0..count.min(MAX_FIELDS as u64) {
                    info.pack_sizes.push(record.varint(("PackSize", "Size"), number, in_bytes)?);
                }
            }
            0x0A => {
                property(record)?;
                digests(record, count)?;
            }
            0x00 => {
                property(record)?;
                return Some(quantity(count as usize, "stream"));
            }
            _ => skip_property(record)?,
        }
    }
    None
}

fn coders_info(record: &mut Record, info: &mut Info) -> Option<String> {
    property(record)?;
    for _ in 0..MAX_FIELDS {
        match record.peek()? {
            0x0B => break,
            0x00 => return None,
            _ => skip_property(record)?,
        }
    }
    property(record)?;
    let count = record.varint(("NumFolders", "Folders"), number, size)?;
    let external = record.number("External", 1, |n| hex(n, 1))?;
    if external != 0 {
        record.varint(("DataStreamIndex", "Stream"), number, size)?;
    } else {
        for _ in 0..count.min(MAX_FIELDS as u64) {
            let mut folder = Folder::default();
            let done = grouped(record, "Folder", |record| {
                self::folder(record, &mut folder)?;
                Some(folder.codecs.join(", "))
            });
            info.folders.push(folder);
            done?;
        }
    }
    for _ in 0..MAX_FIELDS {
        match record.peek()? {
            0x0C => {
                property(record)?;
                for folder in info.folders.iter_mut() {
                    for _ in 0..folder.outputs.min(MAX_FIELDS as u64) {
                        folder.sizes.push(record.varint(
                            ("UnPackSize", "Size"),
                            number,
                            in_bytes,
                        )?);
                    }
                }
            }
            0x0A => {
                property(record)?;
                let defined = digests(record, count)?;
                for (folder, crc) in info.folders.iter_mut().zip(defined) {
                    folder.crc = crc;
                }
            }
            0x00 => {
                property(record)?;
                return Some(quantity(count as usize, "folder"));
            }
            _ => skip_property(record)?,
        }
    }
    None
}

/// Reads a folder's coders, the pairs that bind them and the indices of its packed streams.
fn folder(record: &mut Record, folder: &mut Folder) -> Option<()> {
    let coders = record.varint(("NumCoders", "Coders"), number, size)?;
    let (mut inputs, mut outputs) = (0u64, 0u64);
    for _ in 0..coders.min(MAX_FIELDS as u64) {
        let mut streams = (1, 1);
        let done = grouped(record, "Coder", |record| {
            let flags = record.number("Flags", 1, |n| {
                let names = [(0x10, "complex"), (0x20, "attributes")];
                format!("{} · {}-byte ID", flagged(n, 1, &names), n & 0x0F)
            })?;
            let width = (flags & 0x0F) as usize;
            let id = match width {
                0 => &[][..],
                _ => record.raw(("CodecId", "Codec"), width, "")?,
            };
            let name = codec_name(id).map_or_else(|| ids(id), String::from);
            if let Some(field) = record.fields.last_mut().filter(|_| width > 0) {
                field.value = format!("{} · {name}", ids(id));
            }
            if flags & 0x10 != 0 {
                streams.0 = record.varint(("NumInStreams", "Inputs"), number, size)?;
                streams.1 = record.varint(("NumOutStreams", "Outputs"), number, size)?;
            }
            if flags & 0x20 != 0 {
                let width = record.varint(("PropertiesSize", "Size"), number, in_bytes)?;
                let width = usize::try_from(width).ok()?;
                if width > 0 {
                    let properties = record.raw("Properties", width, "")?;
                    if let Some(field) = record.fields.last_mut() {
                        field.value = codec_properties(id, properties);
                    }
                }
            }
            folder.codecs.push(name.clone());
            Some(name)
        });
        done?;
        inputs = inputs.saturating_add(streams.0);
        outputs = outputs.saturating_add(streams.1);
    }
    folder.outputs = outputs;
    let pairs = outputs.saturating_sub(1);
    let mut bound = HashSet::new();
    for _ in 0..pairs.min(MAX_FIELDS as u64) {
        let mut out = 0;
        grouped(record, ("BindPair", "Binding"), |record| {
            let input = record.varint(("InIndex", "Input"), number, size)?;
            out = record.varint(("OutIndex", "Output"), number, size)?;
            Some(format!("{input} ← {out}"))
        })?;
        bound.insert(out);
    }
    folder.output = (0..outputs.min(MAX_FIELDS as u64)).find(|n| !bound.contains(n)).unwrap_or(0);
    folder.packed = inputs.saturating_sub(pairs);
    if folder.packed > 1 {
        for _ in 0..folder.packed.min(MAX_FIELDS as u64) {
            record.varint(("PackedStreamIndex", "Stream"), number, size)?;
        }
    }
    Some(())
}

fn substreams_info(record: &mut Record, info: &mut Info) -> Option<String> {
    property(record)?;
    let mut counts: Vec<u64> = vec![1; info.folders.len()];
    for _ in 0..MAX_FIELDS {
        match record.peek()? {
            0x0D => {
                property(record)?;
                for count in counts.iter_mut() {
                    *count = record.varint(("NumUnPackStream", "Streams"), number, size)?;
                }
            }
            0x09 => {
                property(record)?;
                for &count in &counts {
                    for _ in 1..count.min(MAX_FIELDS as u64) {
                        record.varint(("UnPackSize", "Size"), number, in_bytes)?;
                    }
                }
            }
            0x0A => {
                property(record)?;
                let unknown = counts.iter().zip(&info.folders).fold(
                    0u64,
                    |sum, (&count, folder)| match count == 1 && folder.crc {
                        true => sum,
                        false => sum.saturating_add(count),
                    },
                );
                digests(record, unknown)?;
            }
            0x00 => {
                property(record)?;
                let streams = counts.iter().fold(0u64, |sum, n| sum.saturating_add(*n));
                return Some(quantity(streams as usize, "stream"));
            }
            _ => skip_property(record)?,
        }
    }
    None
}

/// Reads the CRCs of `count` streams, and whether each is defined.
fn digests(record: &mut Record, count: u64) -> Option<Vec<bool>> {
    let defined = self::defined(record, count)?;
    for _ in defined.iter().filter(|&&d| d) {
        record.address("CRC", 4)?;
    }
    Some(defined)
}

/// Reads an `AllAreDefined` byte, and the bits that follow a 0.
fn defined(record: &mut Record, count: u64) -> Option<Vec<bool>> {
    let count = count.min(MAX_FIELDS as u64) as usize;
    let all =
        record.number("AllAreDefined", 1, |n| if n == 0 { "no".into() } else { "yes".into() })?;
    if all != 0 {
        return Some(vec![true; count]);
    }
    bits(record, "Defined", count, "defined")
}

/// Reads a vector of `count` bits as a field that counts the bits that are set.
///
/// The first bit is the high bit of the first byte.
fn bits<'n>(
    record: &mut Record,
    name: impl Into<Name<'n>>,
    count: usize,
    noun: &str,
) -> Option<Vec<bool>> {
    if count == 0 {
        return Some(Vec::new());
    }
    let bytes = record.raw(name, count.div_ceil(8), "")?;
    let bits: Vec<bool> = (0..count).map(|k| bytes[k / 8] & (0x80 >> (k % 8)) != 0).collect();
    let set = bits.iter().filter(|&&b| b).count();
    if let Some(field) = record.fields.last_mut() {
        field.value = format!("{} {noun}", size(set as u64));
    }
    Some(bits)
}

fn files_info(record: &mut Record, info: &mut Info) -> Option<String> {
    property(record)?;
    let files = record.varint(("NumFiles", "Files"), number, size)?;
    info.files = Some(files);
    let count = files.min(MAX_FIELDS as u64) as usize;
    let mut empty = 0;
    for _ in 0..MAX_FIELDS {
        let kind = record.peek()?;
        if kind == 0 {
            property(record)?;
            return Some(quantity(count, "file"));
        }
        let mark = record.fields.len();
        property(record)?;
        let property_size = record.varint("Size", number, in_bytes)?;
        let start = record.offset();
        let data = record.take(usize::try_from(property_size).ok()?);
        let data = data.unwrap_or_default();
        let mut inner = Record::new(data, start, Order::Little);
        let value = match kind {
            0x0E => bits(&mut inner, "IsEmptyStream", count, "empty").map(|bits| {
                empty = bits.iter().filter(|&&b| b).count();
                quantity(empty, "empty stream")
            }),
            0x0F => bits(&mut inner, "IsEmptyFile", empty, "empty").map(|_| String::new()),
            0x10 => bits(&mut inner, "IsAnti", empty, "anti").map(|_| String::new()),
            0x11 => names(&mut inner, count),
            0x12..=0x14 => times(&mut inner, count),
            0x15 => attributes(&mut inner, count),
            _ => None,
        };
        record.fields.extend(finish(inner.fields, start..start + data.len() as u64, "Data"));
        record.group(mark, file_property(kind), value.unwrap_or_default());
        if data.len() as u64 != property_size {
            return None;
        }
    }
    None
}

/// Reads the names of files as UTF-16 text that ends at a NUL.
fn names(record: &mut Record, count: usize) -> Option<String> {
    let external = record.number("External", 1, |n| hex(n, 1))?;
    if external != 0 {
        record.varint(("DataIndex", "Stream"), number, size)?;
        return Some(String::new());
    }
    let mut names = 0;
    for _ in 0..count {
        let start = record.offset();
        let mut units = Vec::new();
        loop {
            let unit = record.take(2)?;
            match u16::from_le_bytes([unit[0], unit[1]]) {
                0 => break,
                unit => units.push(unit),
            }
        }
        let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        let name = text(&bytes, Encoding::Utf16Le);
        record.fields.push(Field::new("Name", format!("“{name}”"), start..record.offset()));
        names += 1;
    }
    Some(quantity(names, "name"))
}

/// Reads the Windows file times of files.
fn times(record: &mut Record, count: usize) -> Option<String> {
    let defined = defined(record, count as u64)?;
    let external = record.number("External", 1, |n| hex(n, 1))?;
    if external != 0 {
        record.varint(("DataIndex", "Stream"), number, size)?;
        return Some(String::new());
    }
    for _ in defined.iter().filter(|&&d| d) {
        record.number("Time", 8, |n| {
            let seconds = i64::try_from(n / 10_000_000).unwrap_or(i64::MAX);
            utc(seconds - FILETIME_EPOCH)
        })?;
    }
    Some(String::new())
}

/// Reads the Windows attributes of files.
///
/// The high half is a Unix mode where bit 15 is set.
fn attributes(record: &mut Record, count: usize) -> Option<String> {
    let defined = defined(record, count as u64)?;
    let external = record.number("External", 1, |n| hex(n, 1))?;
    if external != 0 {
        record.varint(("DataIndex", "Stream"), number, size)?;
        return Some(String::new());
    }
    for _ in defined.iter().filter(|&&d| d) {
        record.number("Attributes", 4, |n| {
            let names = [
                (0x01, "read-only"),
                (0x02, "hidden"),
                (0x04, "system"),
                (0x10, "directory"),
                (0x20, "archive"),
            ];
            match n & 0x8000 {
                0 => flagged(n, 4, &names),
                _ => format!("{} · mode {:o}", flagged(n & 0xFFFF, 2, &names), n >> 16),
            }
        })?;
    }
    Some(String::new())
}

/// Wraps the fields that `read` adds into one field with the value that `read` gives.
fn grouped<'a, 'n>(
    record: &mut Record<'a>,
    name: impl Into<Name<'n>>,
    read: impl FnOnce(&mut Record<'a>) -> Option<String>,
) -> Option<()> {
    let mark = record.fields.len();
    let value = read(record);
    record.group(mark, name, value.clone().unwrap_or_default());
    value.map(|_| ())
}

/// Reads a property ID as a field that its ID names, such as `kPackInfo`.
fn property(record: &mut Record) -> Option<u64> {
    let first = record.peek()?;
    let (id, _) = number(record.ahead(0, 1 + first.leading_ones() as usize)?)?;
    let name = property_name(id).unwrap_or("NID");
    record.varint(name, number, |n| hex(n, 1))
}

/// Reads a property whose ID is not known and passes over its data by its size.
///
/// 7-Zip passes over such a property in the same way.
fn skip_property(record: &mut Record) -> Option<()> {
    grouped(record, "Property", |record| {
        property(record)?;
        let size = record.varint("Size", number, in_bytes)?;
        if size > 0 {
            record.raw("Data", usize::try_from(size).ok()?, in_bytes(size))?;
        }
        Some(String::new())
    })
}

fn property_name(id: u64) -> Option<&'static str> {
    Some(match id {
        0x00 => "kEnd",
        0x01 => "kHeader",
        0x02 => "kArchiveProperties",
        0x03 => "kAdditionalStreamsInfo",
        0x04 => "kMainStreamsInfo",
        0x05 => "kFilesInfo",
        0x06 => "kPackInfo",
        0x07 => "kUnPackInfo",
        0x08 => "kSubStreamsInfo",
        0x09 => "kSize",
        0x0A => "kCRC",
        0x0B => "kFolder",
        0x0C => "kCodersUnPackSize",
        0x0D => "kNumUnPackStream",
        0x0E => "kEmptyStream",
        0x0F => "kEmptyFile",
        0x10 => "kAnti",
        0x11 => "kName",
        0x12 => "kCTime",
        0x13 => "kATime",
        0x14 => "kMTime",
        0x15 => "kWinAttributes",
        0x16 => "kComment",
        0x17 => "kEncodedHeader",
        0x18 => "kStartPos",
        0x19 => "kDummy",
        _ => return None,
    })
}

/// Describes in plain words the property of files with the ID `id`.
fn file_property(id: u8) -> &'static str {
    match id {
        0x0E => "Empty streams",
        0x0F => "Empty files",
        0x10 => "Anti items",
        0x11 => "Names",
        0x12 => "Creation times",
        0x13 => "Access times",
        0x14 => "Modification times",
        0x15 => "Attributes",
        0x16 => "Comment",
        0x18 => "Start positions",
        0x19 => "Padding",
        _ => "Property",
    }
}

/// Names a codec by its ID.
fn codec_name(id: &[u8]) -> Option<&'static str> {
    Some(match id {
        [0x00] => "Copy",
        &[id] => return filter_name(u64::from(id)),
        [0x03, 0x01, 0x01] => "LZMA",
        [0x03, 0x03, 0x01, 0x03] => "BCJ x86",
        [0x03, 0x03, 0x01, 0x1B] => "BCJ2",
        [0x03, 0x03, 0x02, 0x05] => "PowerPC",
        [0x03, 0x03, 0x04, 0x01] => "IA-64",
        [0x03, 0x03, 0x05, 0x01] => "ARM",
        [0x03, 0x03, 0x07, 0x01] => "ARM-Thumb",
        [0x03, 0x03, 0x08, 0x05] => "SPARC",
        [0x03, 0x04, 0x01] => "PPMd",
        [0x04, 0x01, 0x08] => "Deflate",
        [0x04, 0x01, 0x09] => "Deflate64",
        [0x04, 0x02, 0x02] => "BZip2",
        [0x04, 0xF7, 0x11, 0x01] => "Zstandard",
        [0x06, 0xF1, 0x07, 0x01] => "AES",
        _ => return None,
    })
}

/// Writes the properties of a coder, such as `lc 3 · lp 0 · pb 2 · 16 MiB dictionary`.
fn codec_properties(id: &[u8], properties: &[u8]) -> String {
    match (id, properties) {
        ([0x03, 0x01, 0x01], &[d, a, b, c, e]) => {
            let dictionary = u64::from(u32::from_le_bytes([a, b, c, e]));
            let (lc, lp, pb) = (d % 9, d / 9 % 5, d / 45);
            format!("lc {lc} · lp {lp} · pb {pb} · {} dictionary", binary_size(dictionary))
        }
        ([0x21], &[byte]) => match lzma2_dictionary(byte) {
            Some(dictionary) => format!("{} dictionary", binary_size(dictionary)),
            None => hex(u64::from(byte), 1),
        },
        ([0x03], &[byte]) => format!("distance {}", u16::from(byte) + 1),
        ([0x03, 0x04, 0x01], &[order, a, b, c, d]) => {
            let memory = u64::from(u32::from_le_bytes([a, b, c, d]));
            format!("order {order} · {} memory", binary_size(memory))
        }
        _ => quantity(properties.len(), "byte"),
    }
}

/// Writes bytes as pairs of hex digits, such as `03 01 01`.
fn ids(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
}

/// Reads the 7z number at the start of `bytes` and gives it with the number of its bytes.
///
/// The high bits of the first byte that are set count the bytes that follow it in little-endian order, and its
/// other bits are the highest bits of the number.
fn number(bytes: &[u8]) -> Option<(u64, usize)> {
    let first = *bytes.first()?;
    let mut value = 0u64;
    for k in 0..8 {
        let mask = 0x80u8 >> k;
        if first & mask == 0 {
            let high = u64::from(first & (mask - 1));
            return Some((value | high << (8 * k), k + 1));
        }
        value |= u64::from(*bytes.get(k + 1)?) << (8 * k);
    }
    Some((value, 9))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_cuts_tile, assert_tiled, child, names, read, read_tiled};
    use super::*;

    /// Writes a signature header for a next header of `size` bytes at `offset` past it.
    fn signature(offset: u64, size: u64) -> Vec<u8> {
        let mut bytes = SIGNATURE.to_vec();
        bytes.extend([0, 4]);
        bytes.extend(0x1122_3344u32.to_le_bytes());
        bytes.extend(offset.to_le_bytes());
        bytes.extend(size.to_le_bytes());
        bytes.extend(0x5566_7788u32.to_le_bytes());
        bytes
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
    }

    fn plain() -> Vec<u8> {
        let mut header = vec![0x01, 0x04];
        header.extend([0x06, 0x00, 0x01, 0x09, 0x0A, 0x00]);
        header.extend([0x07, 0x0B, 0x01, 0x00]);
        header.extend([0x02, 0x01, 0x04, 0x21, 0x21, 0x01, 0x16, 0x00, 0x01]);
        header.extend([0x0C, 0x0B, 0x0B, 0x0A, 0x01, 1, 2, 3, 4, 0x00]);
        header.extend([0x08, 0x0D, 0x02, 0x09, 0x05, 0x0A, 0x01, 1, 2, 3, 4, 5, 6, 7, 8, 0x00]);
        header.push(0x00);
        let names = [vec![0x00], utf16("a.txt"), utf16("b.txt")].concat();
        header.extend([0x05, 0x02, 0x11, names.len() as u8]);
        header.extend(names);
        header.extend([0x14, 18, 0x01, 0x00]);
        let time = (1_700_000_000 + FILETIME_EPOCH as u64) * 10_000_000;
        header.extend([time.to_le_bytes(), time.to_le_bytes()].concat());
        header.extend([0x15, 10, 0x01, 0x00]);
        header.extend([0x20u32.to_le_bytes(), 0x20u32.to_le_bytes()].concat());
        header.extend([0x00, 0x00]);
        let mut bytes = signature(10, header.len() as u64);
        bytes.extend([0xAA; 10]);
        bytes.extend(header);
        bytes
    }

    fn encoded() -> Vec<u8> {
        let mut header = vec![0x17, 0x06, 0x0A, 0x01, 0x09, 0x08, 0x00];
        header.extend([0x07, 0x0B, 0x01, 0x00, 0x01, 0x23, 0x03, 0x01, 0x01, 0x05]);
        header.extend([0x5D, 0x00, 0x00, 0x10, 0x00, 0x0C, 0x80, 0x9A, 0x00, 0x00]);
        let mut bytes = signature(18, header.len() as u64);
        bytes.extend([0xAA; 18]);
        bytes.extend(header);
        bytes
    }

    #[test]
    fn a_seven_zip_number_counts_its_extra_bytes_by_the_high_bits_of_its_first() {
        assert_eq!(number(&[0x7F]), Some((0x7F, 1)));
        assert_eq!(number(&[0x81, 0x23]), Some((0x123, 2)));
        assert_eq!(number(&[0xC0, 0x34, 0x12]), Some((0x1234, 3)));
        assert_eq!(number(&[0xFF, 1, 0, 0, 0, 0, 0, 0, 0]), Some((1, 9)));
        assert_eq!(number(&[0xC0, 0x34]), None);
    }

    #[test]
    fn a_seven_zip_archive_reads_its_signature_header_packed_streams_and_plain_header() {
        let root = read_tiled(fields, &plain());
        assert_eq!(root.value, "2 files · x86, LZMA2");
        assert_eq!(names(&root), ["Signature header", "Packed streams", "Header"]);
        let signature = child(&root, "Signature header");
        assert_eq!(signature.value, "version 0.4");
        let next = child(signature, "NextHeaderOffset");
        assert_eq!(
            (next.label.as_str(), next.value.as_str()),
            ("Header offset", "0x000000000000000A")
        );
        let packed = child(&root, "Packed streams");
        assert_eq!(names(packed), ["Pack stream"]);
        assert_eq!(packed.children[0].value, "x86, LZMA2 · 11 bytes unpacked");
        let header = child(&root, "Header");
        assert_eq!(names(header), ["kHeader", "MainStreamsInfo", "FilesInfo", "kEnd"]);
        let streams = child(header, "MainStreamsInfo");
        assert_eq!(
            names(streams),
            ["kMainStreamsInfo", "PackInfo", "CodersInfo", "SubStreamsInfo", "kEnd"]
        );
        let folder = child(child(streams, "CodersInfo"), "Folder");
        assert_eq!(names(folder), ["NumCoders", "Coder", "Coder", "BindPair"]);
        let lzma2 = &folder.children[2];
        assert_eq!(child(lzma2, "CodecId").value, "21 · LZMA2");
        assert_eq!(child(lzma2, "Properties").value, "8 MiB dictionary");
        let files = child(header, "FilesInfo");
        assert_eq!(
            names(files),
            ["kFilesInfo", "NumFiles", "Names", "Modification times", "Attributes", "kEnd"]
        );
        let names_field = child(files, "Names");
        assert_eq!(names_field.children.last().unwrap().value, "“b.txt”");
        let times = child(files, "Modification times");
        assert_eq!(child(times, "Time").value, "2023-11-14 22:13:20 UTC");
        assert_eq!(child(child(files, "Attributes"), "Attributes").value, "0x00000020 · archive");
    }

    #[test]
    fn an_encoded_seven_zip_header_shows_its_streams_and_its_packed_header() {
        let root = read_tiled(fields, &encoded());
        assert_eq!(root.value, "LZMA-encoded header");
        let header = child(&root, "Encoded header");
        assert_eq!(header.value, "LZMA, 8 bytes packed");
        assert_eq!(names(header), ["kEncodedHeader", "PackInfo", "CodersInfo", "kEnd"]);
        let coder = child(child(child(header, "CodersInfo"), "Folder"), "Coder");
        assert_eq!(child(coder, "Properties").value, "lc 3 · lp 0 · pb 2 · 1 MiB dictionary");
        let packed = child(&root, "Packed streams");
        assert_eq!(names(packed), ["Packed data", "Packed header"]);
        assert_eq!(packed.children[0].range, 32..42);
        assert_eq!(packed.children[1].range, 42..50);
        assert_eq!(packed.children[1].value, "LZMA · 154 bytes unpacked");
    }

    /// Writes `n` as a 7z number in its widest form.
    fn wide(n: u64) -> Vec<u8> {
        [vec![0xFF], n.to_le_bytes().to_vec()].concat()
    }

    #[test]
    fn a_seven_zip_header_longer_than_one_read_reads_to_its_end() {
        let count = 2000;
        let units: Vec<u8> =
            (0..count).flat_map(|k| utf16(&format!("file-{k:05}-with-a-long-name.txt"))).collect();
        let mut header = vec![0x01, 0x05];
        header.extend(wide(count));
        header.push(0x11);
        header.extend(wide(units.len() as u64 + 1));
        header.push(0x00);
        header.extend(units);
        header.push(0x14);
        header.extend(wide(2 + 8 * count));
        header.extend([0x01, 0x00]);
        header.extend((0..count).flat_map(|_| 0u64.to_le_bytes()));
        header.extend([0x00, 0x00]);
        let mut bytes = signature(0, header.len() as u64);
        bytes.extend(&header);
        let root = read_tiled(fields, &bytes);
        let header = child(&root, "Header");
        assert!(header.range.end - header.range.start > MAX_READ);
        assert_eq!(names(header), ["kHeader", "FilesInfo", "kEnd"]);
        let files = child(header, "FilesInfo");
        assert_eq!(names(files), ["kFilesInfo", "NumFiles", "Names", "Modification times", "kEnd"]);
        let names_field = child(files, "Names");
        assert_eq!(names_field.value, "2,000 names");
        assert_eq!(names_field.children.last().unwrap().value, "“file-01999-with-a-long-name.txt”");
    }

    #[test]
    fn a_seven_zip_property_that_is_not_known_is_passed_over_by_its_size() {
        let mut header = vec![0x01, 0x04];
        header.extend([0x06, 0x00, 0x01, 0x24, 0x02, 0xEE, 0xEE, 0x09, 0x0A, 0x25, 0x00, 0x00]);
        header.extend([0x07, 0x26, 0x01, 0xEE, 0x0B, 0x01, 0x00]);
        header.extend([0x01, 0x21, 0x21, 0x01, 0x16]);
        header.extend([0x0C, 0x0B, 0x27, 0x01, 0xEE, 0x00]);
        header.extend([0x08, 0x28, 0x00, 0x00]);
        header.push(0x00);
        header.extend([0x05, 0x01, 0x00, 0x00]);
        let mut bytes = signature(10, header.len() as u64);
        bytes.extend([0xAA; 10]);
        bytes.extend(header);
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "1 file · LZMA2");
        let header = child(&root, "Header");
        assert_eq!(names(header), ["kHeader", "MainStreamsInfo", "FilesInfo", "kEnd"]);
        let streams = child(header, "MainStreamsInfo");
        let pack = child(streams, "PackInfo");
        assert_eq!(
            names(pack),
            [
                "kPackInfo", "PackPos", "NumPackStreams", "Property", "kSize", "PackSize",
                "Property", "kEnd"
            ]
        );
        let property = child(pack, "Property");
        assert_eq!(names(property), ["NID", "Size", "Data"]);
        assert_eq!(child(property, "Data").value, "2 bytes");
        let coders = child(streams, "CodersInfo");
        assert_eq!(names(coders)[..2], ["kUnPackInfo", "Property"]);
        assert_eq!(
            names(child(streams, "SubStreamsInfo")),
            ["kSubStreamsInfo", "Property", "kEnd"]
        );
        assert_eq!(child(&root, "Packed streams").children[0].value, "LZMA2 · 11 bytes unpacked");
    }

    #[test]
    fn a_seven_zip_root_names_each_chain_of_codecs_of_its_folders() {
        let mut header = vec![0x01, 0x04];
        header.extend([0x06, 0x00, 0x02, 0x09, 0x05, 0x05, 0x00]);
        header.extend([0x07, 0x0B, 0x02, 0x00]);
        header.extend([0x02, 0x01, 0x04, 0x21, 0x21, 0x01, 0x16, 0x00, 0x01]);
        header.extend([0x01, 0x21, 0x21, 0x01, 0x16]);
        header.extend([0x0C, 0x05, 0x05, 0x05, 0x00]);
        header.extend([0x00, 0x00]);
        let mut bytes = signature(10, header.len() as u64);
        bytes.extend([0xAA; 10]);
        bytes.extend(header);
        let root = read_tiled(fields, &bytes);
        assert_eq!(root.value, "x86, LZMA2; LZMA2");
    }

    #[test]
    fn a_cut_or_garbled_seven_zip_archive_reads_as_a_partial_tree_without_panic() {
        for bytes in [plain(), encoded()] {
            assert_cuts_tile(fields, &bytes);
            for k in 6..bytes.len() {
                for byte in [0x00, 0xFF, 0x80] {
                    let mut garbled = bytes.clone();
                    garbled[k] = byte;
                    assert_tiled(&read(fields, &garbled).unwrap());
                }
            }
        }
        assert!(read(fields, b"PK\x03\x04").is_none());
    }

    #[test]
    fn a_header_with_more_fields_than_the_budget_leaves_the_rest_unread() {
        // A property may be repeated, and each one here gives the sizes of 100 packed streams.
        let mut header = vec![0x01, 0x04, 0x06, 0x00, 100];
        let sizes = [vec![0x09], vec![0x01; 100]].concat();
        header.extend(sizes.repeat(super::super::FIELD_BUDGET / 50));
        let mut bytes = signature(0, header.len() as u64);
        bytes.extend(header);
        let root = read_tiled(fields, &bytes);
        let header = child(&root, "Header");
        assert_eq!(header.children.last().unwrap().name, UNREAD);
        assert!(super::super::count(&header.children) <= super::super::FIELD_BUDGET + 8);
    }

    #[test]
    fn a_folder_of_many_bindings_finds_the_output_that_none_binds() {
        let count = 50_000u64;
        // A number below 2^21 takes three bytes, with its high bits in the first.
        let wide = |n: u64| [0xC0 | (n >> 16) as u8, n as u8, (n >> 8) as u8];
        let mut bytes = vec![0x01, 0x11, 0x00];
        bytes.extend(wide(count));
        bytes.extend(wide(count));
        for n in 0..count - 1 {
            bytes.extend([wide(n), wide(n)].concat());
        }
        let mut record = Record::new(&bytes, 0, Order::Little);
        let mut read = Folder::default();
        assert!(folder(&mut record, &mut read).is_some());
        assert_eq!(read.output, count - 1);
    }
}

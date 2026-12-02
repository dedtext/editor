//! The fields of the members of a gzip file.
//!
//! A member's compressed data does not give its own length, so the end of a member is known only where its extra field
//! gives the size of a BGZF block. Without one, the data of the first member runs to the trailer at the end of the
//! file, which is the trailer of the last member.

use super::{
    Encoding, MAX_FIELDS, MAX_READ, Order, Record, Source, blob, finish, flagged, hex, in_bytes,
    utc,
};
use crate::Field;

/// The flag that marks text.
const FTEXT: u64 = 1;
/// The flag that marks a header CRC-16.
const FHCRC: u64 = 1 << 1;
/// The flag that marks an extra field.
const FEXTRA: u64 = 1 << 2;
/// The flag that marks the original file name.
const FNAME: u64 = 1 << 3;
/// The flag that marks a comment.
const FCOMMENT: u64 = 1 << 4;
/// The flags that RFC 1952 reserves.
const RESERVED: u64 = 0xE0;

/// The size of a member's trailer.
const TRAILER: u64 = 8;

/// Reads the fields of the members of a gzip file.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    if !source.has(0, b"\x1f\x8b") {
        return None;
    }
    let len = source.len;
    let mut members = Vec::new();
    let mut value = String::new();
    let mut at = 0;
    while at < len && members.len() < MAX_FIELDS && source.room() {
        if !members.is_empty() && !source.has(at, b"\x1f\x8b") {
            break;
        }
        let (member, exact, name) = member(source, at);
        if members.is_empty() {
            value = name;
        }
        at = member.range.end;
        members.push(member);
        if !exact {
            break;
        }
    }
    let count = members.len();
    let children = match count {
        1 => members.pop().map(|member| member.children).unwrap_or_default(),
        _ => {
            value = source.total(count, "member");
            members
        }
    };
    let children = source.finish(children, 0..len, "Trailing bytes");
    Some(Field::new("gzip compressed data", value, 0..len).with(children))
}

/// Reads the member at `at`.
///
/// Gives the member, whether the size of a BGZF block ends it, and the original name or else the method.
fn member(source: &mut Source, at: u64) -> (Field, bool, String) {
    let len = source.len;
    let head = source.head(at, 10);
    let mut record = Record::new(&head, at, Order::Little);
    record.raw("ID1", 1, "0x1F");
    record.raw("ID2", 1, "0x8B");
    let method = record.code(("CM", "Method"), 1, self::method);
    let flags = record.number(("FLG", "Flags"), 1, |n| {
        let names = [
            (FTEXT, "text"),
            (FHCRC, "header CRC"),
            (FEXTRA, "extra"),
            (FNAME, "name"),
            (FCOMMENT, "comment"),
            (RESERVED, "reserved"),
        ];
        flagged(n, 1, &names)
    });
    record.number(("MTIME", "Modified"), 4, |n| if n == 0 { "none".into() } else { utc(n as i64) });
    record.code(("XFL", "Extra flags"), 1, |n| match n {
        2 => Some("best"),
        4 => Some("fastest"),
        _ => None,
    });
    record.code(("OS", "System"), 1, os);
    let mut children = record.fields;
    let flags = flags.unwrap_or_default();
    let mut at_field = source.clip(at..at + 10).end;
    let mut name = None;
    let mut block = None;
    if flags & FEXTRA != 0 && at_field < len {
        let (field, size) = extra(source, at_field);
        at_field = field.range.end;
        children.push(field);
        block = size;
    }
    if flags & FNAME != 0 && at_field < len {
        let (field, text) = zero_ended(source, "File name", at_field);
        at_field = field.range.end;
        children.push(field);
        name = Some(text);
    }
    if flags & FCOMMENT != 0 && at_field < len {
        let (field, _) = zero_ended(source, "Comment", at_field);
        at_field = field.range.end;
        children.push(field);
    }
    if flags & FHCRC != 0 && at_field < len {
        let crc = source.head(at_field, 2);
        let value = Order::Little.u16(&crc, 0).map_or(String::new(), |crc| hex(u64::from(crc), 2));
        let range = source.clip(at_field..at_field + 2);
        children.push(Field::new("CRC16", value, range.clone()).labeled("Checksum"));
        at_field = range.end;
    }
    let data = at_field;
    let block_end =
        block.map(|size| at + size + 1).filter(|&end| end <= len && data + TRAILER <= end);
    let exact = block_end.is_some();
    let end = block_end.unwrap_or(len);
    let trailer = end.checked_sub(TRAILER).filter(|&trailer| trailer >= data).unwrap_or(end);
    let data_name = if exact { "Compressed data" } else { "Compressed data to the last trailer" };
    children.push(blob(data_name, data..trailer));
    if trailer < end {
        let tail = source.head(trailer, TRAILER);
        let mut record = Record::new(&tail, trailer, Order::Little);
        record.address(("CRC32", "Checksum"), 4);
        record.number(("ISIZE", "Size mod 2³²"), 4, in_bytes);
        match exact {
            true => children.extend(record.fields),
            false => {
                let range = trailer..end;
                let fields = finish(record.fields, range.clone(), "Data");
                children.push(Field::new("Last trailer", "", range).with(fields));
            }
        }
    }
    let value = match name {
        Some(name) => name,
        None => method.and_then(self::method).unwrap_or_default().to_string(),
    };
    let range = at..end;
    let children = source.finish(children, range.clone(), "Data");
    (Field::new("Member", value.clone(), range).with(children), exact, value)
}

/// Reads the extra field at `at` and its subfields.
///
/// Gives the field and the BSIZE of a BGZF subfield, which is the size of its member less one.
fn extra(source: &mut Source, at: u64) -> (Field, Option<u64>) {
    let size = source.head(at, 2);
    let size = Order::Little.u16(&size, 0).map_or(0, u64::from);
    let range = source.clip(at..at + 2 + size);
    let bytes = source.head(at, 2 + size);
    let mut record = Record::new(&bytes, at, Order::Little);
    record.number(("XLEN", "Length"), 2, in_bytes);
    let mut block = None;
    while record.ahead(0, 4).is_some() && record.fields.len() < MAX_FIELDS {
        let mark = record.fields.len();
        let id = record.ahead(0, 2).map(|id| super::text(id, Encoding::Latin1)).unwrap_or_default();
        let length =
            record.ahead(2, 2).and_then(|n| Order::Little.u16(n, 0)).map_or(0, usize::from);
        if record.ahead(4, length).is_none() {
            break;
        }
        record.raw("SI1", 1, "");
        record.raw("SI2", 1, "");
        record.count(("LEN", "Length"), 2);
        let bgzf = id == "BC" && length == 2;
        match bgzf {
            true => {
                let size = record.number(("BSIZE", "Block size less one"), 2, in_bytes);
                block = block.or(size);
            }
            false => _ = record.raw("Data", length, in_bytes(length as u64)),
        }
        let what = if bgzf { format!("“{id}” · BGZF block") } else { format!("“{id}”") };
        record.group(mark, "Subfield", what);
    }
    let fields = finish(record.fields, range.clone(), "Data");
    (Field::new("Extra field", in_bytes(size), range).with(fields), block)
}

/// Reads the text at `at` that ends at a NUL into a field that `name` labels.
///
/// Text with no NUL in reach ends at the end of what was read. The text is Latin-1, as RFC 1952 names.
fn zero_ended(source: &mut Source, name: &str, at: u64) -> (Field, String) {
    let (text, size) = super::zero_ended(&source.head(at, MAX_READ), Encoding::Latin1);
    (Field::new(name, format!("“{text}”"), at..at + size as u64), text)
}

fn method(method: u64) -> Option<&'static str> {
    (method == 8).then_some("deflate")
}

/// Names the system that wrote a gzip file.
fn os(os: u64) -> Option<&'static str> {
    Some(match os {
        0 => "FAT",
        1 => "Amiga",
        2 => "VMS",
        3 => "Unix",
        4 => "VM/CMS",
        5 => "Atari TOS",
        6 => "HPFS",
        7 => "Macintosh",
        8 => "Z-System",
        9 => "CP/M",
        10 => "TOPS-20",
        11 => "NTFS",
        12 => "QDOS",
        13 => "Acorn RISCOS",
        255 => "unknown",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_cuts_tile, child, names, read, read_tiled};
    use super::*;

    fn gzip() -> Vec<u8> {
        let mut bytes = vec![0x1f, 0x8b, 8, (FNAME | FCOMMENT) as u8];
        bytes.extend(1_700_000_000u32.to_le_bytes());
        bytes.extend([2, 3]);
        bytes.extend(b"notes.txt\0");
        bytes.extend(b"hello\0");
        bytes.extend([0x4b, 0x4c, 0x4a, 0x06, 0x00]);
        bytes.extend(0x1234_5678u32.to_le_bytes());
        bytes.extend(3u32.to_le_bytes());
        bytes
    }

    #[test]
    fn a_gzip_reads_as_its_header_with_the_original_name_then_its_data_and_trailer() {
        let root = read_tiled(fields, &gzip());
        assert_eq!(root.value, "notes.txt");
        assert_eq!(
            names(&root),
            [
                "ID1",
                "ID2",
                "CM",
                "FLG",
                "MTIME",
                "XFL",
                "OS",
                "File name",
                "Comment",
                "Compressed data to the last trailer",
                "Last trailer"
            ]
        );
        assert_eq!(child(&root, "CM").value, "8 · deflate");
        assert_eq!(child(&root, "CM").label, "Method");
        assert_eq!(child(&root, "FLG").value, "0x18 · name, comment");
        assert_eq!(child(&root, "MTIME").value, "2023-11-14 22:13:20 UTC");
        assert_eq!(child(&root, "OS").value, "3 · Unix");
        assert_eq!(child(&root, "File name").range, 10..20);
        assert_eq!(child(&root, "Compressed data to the last trailer").range, 26..31);
        let trailer = child(&root, "Last trailer");
        assert_eq!(child(trailer, "CRC32").value, "0x12345678");
        assert_eq!(child(trailer, "ISIZE").value, "3 bytes");
    }

    #[test]
    fn a_gzip_cut_inside_its_name_ends_the_name_at_the_end_of_the_file() {
        let root = read(fields, &gzip()[..14]).unwrap();
        let last = root.children.last().unwrap();
        assert_eq!((last.name.as_str(), last.range.clone()), ("File name", 10..14));
        assert!(read(fields, &[0x1f, 0x8b, 8, 0xff]).is_some());
        assert!(read(fields, b"PK\x03\x04").is_none());
        let bytes = gzip();
        assert_cuts_tile(fields, &bytes);
    }

    #[test]
    fn a_bgzf_file_reads_as_members_whose_ends_its_block_sizes_give() {
        // Inflating each member with `zlib.decompressobj(31)` and its `unused_data` ends them at 40, 80 and 108, with
        // CRC-32 0x74B9326F and 180 bytes for the first.
        let bytes = include_bytes!("samples/gzip-bgzf-three-blocks.gz");
        let root = read_tiled(fields, bytes);
        assert_eq!(root.value, "3 members");
        let ranges: Vec<_> = root.children.iter().map(|member| member.range.clone()).collect();
        assert_eq!(ranges, [0..40, 40..80, 80..108]);
        let first = &root.children[0];
        assert_eq!(child(first, "CRC32").value, "0x74B9326F");
        assert_eq!(child(first, "ISIZE").value, "180 bytes");
        assert_eq!(child(first, "Compressed data").range, 18..32);
        let extra = child(first, "Extra field");
        assert_eq!(extra.range, 10..18);
        let subfield = child(extra, "Subfield");
        assert_eq!(subfield.value, "“BC” · BGZF block");
        assert_eq!(child(subfield, "BSIZE").value, "39 bytes");
        assert_eq!(child(&root.children[2], "ISIZE").value, "0 bytes");
    }

    #[test]
    fn a_gzip_of_two_members_claims_only_the_last_trailer() {
        // `cat a.gz b.gz`, where zlib ends the first member at 26 with CRC-32 0x363A3020 and the second at 52 with
        // 0xDD3861A8.
        let bytes = include_bytes!("samples/gzip-two-members.gz");
        let root = read_tiled(fields, bytes);
        assert_eq!(child(&root, "Compressed data to the last trailer").range, 10..44);
        let trailer = child(&root, "Last trailer");
        assert_eq!(trailer.range, 44..52);
        assert_eq!(child(trailer, "CRC32").value, "0xDD3861A8");
    }

    #[test]
    fn a_gzip_names_its_text_and_reserved_flags_and_splits_its_extra_subfields() {
        let mut bytes = vec![0x1f, 0x8b, 8, (FTEXT | FEXTRA | 0x20) as u8, 0, 0, 0, 0, 0, 3];
        bytes.extend([9, 0, b'R', b'A', 2, 0, 1, 2, 0xAA, 0xBB, 0xCC]);
        bytes.extend([3, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let root = read_tiled(fields, &bytes);
        assert_eq!(child(&root, "FLG").value, "0x25 · text, extra, reserved");
        let extra = child(&root, "Extra field");
        assert_eq!(names(extra), ["XLEN", "Subfield", "Data"]);
        assert_eq!(child(extra, "Subfield").range, 12..18);
        assert_eq!(child(extra, "Data").range, 18..21);
    }
}

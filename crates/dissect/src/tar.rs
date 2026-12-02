//! The fields of a tar archive's headers and the data of its entries.

use std::ops::Range;

use super::{
    Encoding, MAX_FIELDS, MAX_READ, Name, Order, Record, Source, blob, finish, in_bytes, latin,
    size, utc,
};
use crate::Field;

/// The size of a header and the unit that data is padded to.
const BLOCK: u64 = 512;

/// Reads the fields of a tar archive whose first header has a valid checksum.
pub(super) fn fields(source: &mut Source) -> Option<Field> {
    let first = source.head(0, BLOCK);
    if !valid(&first) {
        return None;
    }
    let len = source.len;
    let mut children = Vec::new();
    let mut files = 0;
    let mut global = Pax::default();
    let mut local = Pax::default();
    let mut long_name = None;
    let mut at = 0;
    while at < len && children.len() < MAX_FIELDS && source.room() {
        let block = source.head(at, BLOCK);
        if block.len() as u64 == BLOCK && block.iter().all(|&b| b == 0) {
            let second = source.head(at + BLOCK, BLOCK);
            let blocks =
                if second.len() as u64 == BLOCK && second.iter().all(|&b| b == 0) { 2 } else { 1 };
            let end = at + blocks * BLOCK;
            children.push(blob("End of archive", at..end));
            at = end;
            break;
        }
        if !valid(&block) {
            break;
        }
        let kind = block[156];
        let meta = matches!(kind, b'L' | b'K' | b'x' | b'g');
        let (entry, records) = match meta {
            true => entry(source, &block, at, Pax::default()),
            false => {
                let path = local.path.take().or(long_name.take()).or(global.path.clone());
                let size = local.size.take().or(global.size);
                entry(source, &block, at, Pax { path, size })
            }
        };
        match kind {
            b'L' => long_name = data_text(source, &entry),
            b'x' => local = records,
            b'g' => global.merge(records),
            b'K' => {}
            _ => {
                files += 1;
                local = Pax::default();
                long_name = None;
            }
        }
        at = entry.range.end;
        children.push(entry);
    }
    let rest = match at < len {
        true => source.head(at, MAX_READ),
        false => Vec::new(),
    };
    let zeros = rest.len() as u64 == len - at && rest.iter().all(|&b| b == 0);
    let files = source.total(files, "file");
    let children =
        source.finish(children, 0..len, if zeros { "Padding" } else { "Trailing bytes" });
    Some(Field::new("tar archive", files, 0..len).with(children))
}

/// The values of pax records that override the fields of the headers after them.
#[derive(Clone, Default)]
struct Pax {
    path: Option<String>,
    size: Option<u64>,
}

impl Pax {
    /// Replaces each value that `later` sets.
    fn merge(&mut self, later: Pax) {
        self.path = later.path.or(self.path.take());
        self.size = later.size.or(self.size);
    }
}

/// Whether `block` is a whole header whose checksum matches its bytes.
fn valid(block: &[u8]) -> bool {
    if block.len() as u64 != BLOCK {
        return false;
    }
    // Some old writers sum the bytes as signed.
    let sum = |value: fn(u8) -> i64| -> i64 {
        let bytes = block.iter().enumerate();
        bytes.map(|(k, &b)| value(if (148..156).contains(&k) { b' ' } else { b })).sum()
    };
    let stated = octal(&block[148..156]).map(|n| n as i64);
    stated == Some(sum(i64::from)) || stated == Some(sum(|b| i64::from(b as i8)))
}

/// The magic and version of a header in the old GNU format.
const GNU: &[u8] = b"ustar  \0";

/// Reads the header `block` at `at` with the sparse headers and the padded data after it.
///
/// The values of `pax` win over the name and the size of the header. Gives the entry and the values of its pax records.
fn entry(source: &mut Source, block: &[u8], at: u64, pax: Pax) -> (Field, Pax) {
    let posix = block[257..265] == *b"ustar\x0000";
    let gnu = block[257..265] == *GNU;
    let text = |range: Range<usize>| {
        let bytes = &block[range];
        super::text(bytes.split(|&b| b == 0).next().unwrap_or_default(), Encoding::Utf8)
    };
    let prefix = if posix { text(345..500) } else { String::new() };
    let path = match pax.path {
        Some(name) => name,
        None if prefix.is_empty() => text(0..100),
        None => format!("{prefix}/{}", text(0..100)),
    };
    let kind = block[156];
    let stated = octal(&block[124..136]).filter(|&n| n as i64 >= 0);
    let size = pax.size.or(stated).unwrap_or(0);
    let size = if (b'1'..=b'6').contains(&kind) { 0 } else { size };
    let header = Field::new("Header", in_bytes(BLOCK), at..at + BLOCK).lazy(header_members);
    let mut children = vec![header];
    let mut data_at = at + BLOCK;
    let mut extended = gnu && kind == b'S' && block[482] != 0;
    while extended && data_at < source.len && source.room() {
        let sparse = source.head(data_at, BLOCK);
        let range = source.clip(data_at..data_at + BLOCK);
        let fields = finish(sparse_header(&sparse, data_at), range.clone(), "Padding");
        children.push(Field::new("Sparse header", "", range.clone()).with(fields));
        extended = sparse.get(504).is_some_and(|&b| b != 0);
        data_at = range.end;
    }
    let data = source.clip(data_at..data_at.saturating_add(size));
    let padded = source.clip(data.end..data.end + (BLOCK - size % BLOCK) % BLOCK);
    let mut records = Pax::default();
    if !data.is_empty() {
        let mut field = blob("Data", data.clone());
        if matches!(kind, b'x' | b'g') {
            let bytes = source.head(data.start, data.end - data.start);
            let fields;
            (fields, records) = pax_records(&bytes, data.start);
            field = field.with(finish(fields, data.clone(), "Data"));
        }
        children.push(field);
    }
    if !padded.is_empty() {
        children.push(blob("Padding", padded.clone()));
    }
    let value = match kind {
        b'0' | 0 if path.ends_with('/') => "directory".into(),
        b'0' | 0 | b'7' => in_bytes(size),
        kind => kind_name(kind).unwrap_or("unknown").to_string(),
    };
    (Field::new(path, value, at..padded.end).with(children), records)
}

/// Splits the records of pax data at `at` into fields.
///
/// A record is `length keyword=value` and a newline. The records stop at the first one that does not parse. Gives the
/// fields and the values that override the fields of a header.
fn pax_records(bytes: &[u8], at: u64) -> (Vec<Field>, Pax) {
    let mut fields = Vec::new();
    let mut pax = Pax::default();
    let mut k = 0;
    while k < bytes.len() && fields.len() < MAX_FIELDS {
        let rest = &bytes[k..];
        let Some(space) = rest.iter().position(|&b| b == b' ') else { break };
        let length = std::str::from_utf8(&rest[..space]).ok().and_then(|n| n.parse::<usize>().ok());
        let Some(record) = length.and_then(|length| rest.get(..length)) else { break };
        let Some(body) = record.get(space + 1..record.len().saturating_sub(1)) else { break };
        let Some(equals) = body.iter().position(|&b| b == b'=') else { break };
        if record.last() != Some(&b'\n') {
            break;
        }
        let keyword = super::text(&body[..equals], Encoding::Utf8);
        let value = super::text(&body[equals + 1..], Encoding::Utf8);
        match keyword.as_str() {
            "path" => pax.path = Some(value.clone()),
            "size" => pax.size = value.parse().ok(),
            _ => {}
        }
        let start = at + k as u64;
        fields.push(Field::new(keyword, format!("“{value}”"), start..start + record.len() as u64));
        k += record.len();
    }
    (fields, pax)
}

/// Reads the fields of the header in `range`.
fn header_members(source: &mut Source, range: Range<u64>) -> Vec<Field> {
    let block = source.head(range.start, BLOCK);
    if block.len() as u64 != BLOCK {
        return Vec::new();
    }
    finish(header(&block, range.start), range, "Padding")
}

/// Splits the header `block` at `at` into fields.
///
/// The fields of ustar follow its magic. After them come the prefix of POSIX or the fields of the old GNU format.
fn header(block: &[u8], at: u64) -> Vec<Field> {
    let ustar = block[257..262] == *b"ustar";
    let posix = block[257..265] == *b"ustar\x0000";
    let gnu = block[257..265] == *GNU;
    let mut record = Record::new(block, at, Order::Big);
    record.text("name", 100, Encoding::Utf8);
    number(&mut record, Name("mode", ""), 8, |n| format!("0{n:o}"));
    number(&mut record, Name("uid", "Owner"), 8, |n| (n as i64).to_string());
    number(&mut record, Name("gid", "Group"), 8, |n| (n as i64).to_string());
    number(&mut record, Name("size", ""), 12, size);
    number(&mut record, Name("mtime", "Modified"), 12, |n| utc(n as i64));
    number(&mut record, Name("chksum", "Checksum"), 8, |n| format!("0{n:o}"));
    let kind = block[156];
    let flag = match kind {
        0 => "NUL".to_string(),
        kind => format!("“{}”", kind as char),
    };
    let value = match kind_name(kind) {
        Some(name) => format!("{flag} · {name}"),
        None => flag,
    };
    record.raw(("typeflag", "Type"), 1, value);
    record.text(("linkname", "Link"), 100, Encoding::Utf8);
    if ustar {
        record.text("magic", 6, Encoding::Ascii);
        record.raw("version", 2, format!("“{}”", latin(&block[263..265]).trim_end_matches('\0')));
        record.text(("uname", "User"), 32, Encoding::Utf8);
        record.text(("gname", "Group name"), 32, Encoding::Utf8);
        number(&mut record, Name("devmajor", "Device major"), 8, |n| n.to_string());
        number(&mut record, Name("devminor", "Device minor"), 8, |n| n.to_string());
    }
    if posix {
        record.text("prefix", 155, Encoding::Utf8);
    }
    if gnu {
        number(&mut record, Name("atime", "Accessed"), 12, time);
        number(&mut record, Name("ctime", "Changed"), 12, time);
        number(&mut record, Name("offset", "Volume offset"), 12, size);
        record.raw(("longnames", "Long names"), 4, "");
        record.raw("unused", 1, "");
        for k in 0..4 {
            sparse(&mut record, k);
        }
        record.number(("isextended", "Extended"), 1, yes);
        number(&mut record, Name("realsize", "Real size"), 12, size);
    }
    record.fields
}

/// Splits a GNU sparse header into fields.
///
/// Sparse headers follow a header whose `isextended` is set.
fn sparse_header(block: &[u8], at: u64) -> Vec<Field> {
    let mut record = Record::new(block, at, Order::Big);
    for k in 0..21 {
        sparse(&mut record, k);
    }
    record.number(("isextended", "Extended"), 1, yes);
    record.fields
}

/// Reads the `k`th entry of a GNU sparse map.
///
/// An entry is the offset in the file of a run of data and the length of the run.
fn sparse(record: &mut Record, k: usize) {
    let mark = record.fields.len();
    let offset = number(record, Name("offset", "Offset"), 12, size);
    let count = number(record, Name("numbytes", "Bytes"), 12, size);
    let value = match (offset, count) {
        (Some(offset), Some(count)) if count > 0 => {
            format!("{} at {}", in_bytes(count), size(offset))
        }
        _ => String::new(),
    };
    record.group(mark, Name("sp", &format!("Sparse {k}")), value);
}

/// Adds the next `width` bytes of `record` as a number that [`octal`] reads and `show` writes.
fn number(record: &mut Record, name: Name, width: usize, show: fn(u64) -> String) -> Option<u64> {
    let value = octal(record.ahead(0, width)?);
    record.raw(name, width, value.map_or(String::new(), show));
    value
}

/// Writes a time in seconds since 1970, or `none` for zero.
fn time(n: u64) -> String {
    match n {
        0 => "none".into(),
        n => utc(n as i64),
    }
}

fn yes(n: u64) -> String {
    if n != 0 { "yes".into() } else { "no".into() }
}

/// Maps a type flag to a word such as `directory`.
fn kind_name(kind: u8) -> Option<&'static str> {
    Some(match kind {
        b'0' | 0 => "file",
        b'1' => "hard link",
        b'2' => "symbolic link",
        b'3' => "character device",
        b'4' => "block device",
        b'5' => "directory",
        b'6' => "FIFO",
        b'7' => "contiguous file",
        b'g' => "pax global header",
        b'x' => "pax header",
        b'L' => "GNU long name",
        b'K' => "GNU long link name",
        b'D' => "GNU directory",
        b'M' => "GNU multivolume",
        b'S' => "GNU sparse file",
        b'V' => "GNU volume header",
        _ => return None,
    })
}

/// Reads the data of `entry` as text that ends at its first NUL.
fn data_text(source: &mut Source, entry: &Field) -> Option<String> {
    let data = entry.children.iter().find(|field| field.name == "Data")?;
    let bytes = source.read(data.range.start..data.range.end.min(data.range.start + MAX_READ))?;
    Some(super::text(bytes.split(|&b| b == 0).next().unwrap_or_default(), Encoding::Utf8))
}

/// Reads a number in octal with spaces or NULs around it, or in base 256 where its first bit is set.
///
/// A number in base 256 is signed.
fn octal(bytes: &[u8]) -> Option<u64> {
    if bytes.first().is_some_and(|&b| b & 0x80 != 0) {
        let rest = &bytes[1..];
        let (high, low) = rest.split_at(rest.len().saturating_sub(8));
        let sign = if bytes[0] == 0xFF { 0xFF } else { 0 };
        if high.iter().any(|&b| b != sign) {
            return None;
        }
        return Some(
            low.iter().fold(if sign == 0 { 0 } else { u64::MAX }, |n, &b| n << 8 | u64::from(b)),
        );
    }
    let digits = bytes.split(|&b| b == 0).next().unwrap_or_default();
    let digits = std::str::from_utf8(digits).ok()?.trim_matches(' ');
    if digits.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(digits, 8).ok()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_tiled, child, names, read, read_tiled};
    use super::*;

    /// Writes a ustar header for `name` of `kind` with `size` bytes of data.
    fn header(name: &str, kind: u8, size: usize) -> Vec<u8> {
        let mut block = vec![0; BLOCK as usize];
        block[..name.len()].copy_from_slice(name.as_bytes());
        block[100..107].copy_from_slice(b"0000644");
        block[108..115].copy_from_slice(b"0001750");
        block[116..123].copy_from_slice(b"0001750");
        block[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
        block[136..147].copy_from_slice(format!("{:011o}", 1_700_000_000).as_bytes());
        block[156] = kind;
        block[257..265].copy_from_slice(b"ustar\x0000");
        block[265..270].copy_from_slice(b"alice");
        block[345..348].copy_from_slice(b"src");
        block[148..156].fill(b' ');
        let sum: u32 = block.iter().map(|&b| u32::from(b)).sum();
        block[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        block
    }

    fn tar() -> Vec<u8> {
        let mut bytes = header("main.rs", b'0', 600);
        bytes.extend(vec![b'x'; 600]);
        bytes.extend(vec![0; 1024 - 600]);
        bytes.extend(header("lib", b'5', 0));
        bytes.extend(vec![0; 1024 + 512]);
        bytes
    }

    #[test]
    fn a_tar_reads_as_entries_of_a_header_and_padded_data_then_the_end_of_the_archive() {
        let root = read_tiled(fields, &tar());
        assert_eq!(root.value, "2 files");
        assert_eq!(names(&root), ["src/main.rs", "src/lib", "End of archive", "Padding"]);
        let file = &root.children[0];
        assert_eq!(file.value, "600 bytes");
        assert_eq!(names(file), ["Header", "Data", "Padding"]);
        assert_eq!(child(file, "Data").range, 512..1112);
        assert_eq!(child(file, "Padding").range, 1112..1536);
        let header = child(file, "Header");
        assert_eq!(child(header, "mode").value, "0644");
        assert_eq!(child(header, "size").value, "600");
        assert_eq!(child(header, "mtime").value, "2023-11-14 22:13:20 UTC");
        assert_eq!(child(header, "typeflag").value, "“0” · file");
        assert_eq!(child(header, "uname").value, "“alice”");
        assert_eq!(child(header, "mtime").label, "Modified");
        assert_eq!(child(header, "prefix").range, 345..500);
        assert_eq!(root.children[1].value, "directory");
        assert_eq!(child(&root, "End of archive").range, 2048..3072);
    }

    #[test]
    fn a_tar_cut_short_ends_its_data_at_the_end_of_the_file_and_a_bad_checksum_is_not_a_tar() {
        let root = read(fields, &tar()[..700]).unwrap();
        let data = child(&root.children[0], "Data");
        assert_eq!(data.range, 512..700);
        let mut bytes = tar();
        bytes[0] = b'n';
        assert!(read(fields, &bytes).is_none());
        assert!(read(fields, &[0; 1024]).is_none());
        assert!(read(fields, b"\x1f\x8b").is_none());
        let bytes = tar();
        for cut in (0..bytes.len()).step_by(97) {
            if let Some(root) = read(fields, &bytes[..cut]) {
                assert_tiled(&root);
            }
        }
    }

    #[test]
    fn a_pax_header_gives_the_path_and_the_size_of_the_entry_after_it() {
        // `python3 -c 'import tarfile; [print(m.name[:4], m.offset, m.offset_data, m.size) for m in
        // tarfile.open("tar-pax-long-path.tar")]'` prints `d/xx 1024 2560 600` and `café 3584 5120 3`.
        let bytes = include_bytes!("samples/tar-pax-long-path.tar");
        let root = read_tiled(fields, bytes);
        assert_eq!(root.value, "2 files");
        let long = format!("d/{}", "x".repeat(150));
        assert_eq!(root.children[2].name, long);
        let file = &root.children[2];
        assert_eq!(file.value, "600 bytes");
        assert_eq!(child(file, "Header").range, 2048..2560);
        assert_eq!(child(child(file, "Header"), "size").value, "0");
        assert_eq!(child(file, "Data").range, 2560..3160);
        assert_eq!(child(file, "Padding").range, 3160..3584);
        let cafe = &root.children[4];
        assert_eq!((cafe.name.as_str(), cafe.range.start), ("café.txt", 4608));
        assert_eq!(child(cafe, "Data").range, 5120..5123);
        let pax = child(&root.children[1], "Data");
        assert_eq!(names(pax), ["size", "path"]);
        assert_eq!(child(pax, "size").range, 1536..1548);
        let global = child(&root.children[0], "Data");
        assert_eq!(child(global, "comment").value, "“ded”");
    }

    #[test]
    fn a_global_pax_size_applies_to_the_entries_after_it() {
        let record = |text: &str| format!("{} {text}\n", text.len() + 3 + 1);
        let global = record("size=5");
        let mut bytes = header("g", b'g', global.len());
        bytes.extend(global.as_bytes());
        bytes.resize(1024, 0);
        bytes.extend(header("a", b'0', 0));
        bytes.extend(b"12345");
        bytes.resize(2048, 0);
        bytes.extend(vec![0; 1024]);
        let root = read_tiled(fields, &bytes);
        assert_eq!(names(&root), ["src/g", "src/a", "End of archive"]);
        assert_eq!(child(&root.children[1], "Data").range, 1536..1541);
    }

    #[test]
    fn a_gnu_sparse_file_puts_its_data_after_its_extended_sparse_headers() {
        // `python3 -c 'import tarfile; [print(m.name, m.offset_data, m.size, m.sparse) for m in
        // tarfile.open("tar-gnu-sparse-extended.tar")]'` prints the data of `sparse` at 1024 with 6 runs of 512 bytes
        // in 24,576 bytes, and `next` at 4096.
        let bytes = include_bytes!("samples/tar-gnu-sparse-extended.tar");
        let root = read_tiled(fields, bytes);
        assert_eq!(names(&root), ["sparse", "next", "End of archive"]);
        let sparse = &root.children[0];
        assert_eq!(names(sparse), ["Header", "Sparse header", "Data"]);
        assert_eq!(child(sparse, "Sparse header").range, 512..1024);
        assert_eq!(child(sparse, "Data").range, 1024..4096);
        assert_eq!(root.children[1].range.start, 4096);
        let header = child(sparse, "Header");
        assert_eq!(child(header, "isextended").range, 482..483);
        assert_eq!(child(header, "realsize").value, "24,576");
        assert_eq!(child(header, "realsize").range, 483..495);
        assert_eq!(child(header, "Padding").range, 495..512);
        let runs: Vec<_> = header.children.iter().filter(|f| f.name == "sp").collect();
        assert_eq!(runs.len(), 4);
        assert_eq!(runs[1].value, "512 bytes at 4,096");
        assert_eq!(runs[0].range, 386..410);
        let extended = child(sparse, "Sparse header");
        assert_eq!(extended.children[1].value, "512 bytes at 20,480");
        assert_eq!(child(extended, "isextended").range, 1016..1017);
        assert_eq!(child(extended, "Padding").range, 1017..1024);
        assert_eq!(child(child(&root.children[1], "Header"), "atime").range, 4441..4453);
    }

    #[test]
    fn a_tar_name_in_utf8_reads_as_utf8() {
        let mut bytes = header("café", b'0', 0);
        bytes.extend(vec![0; 1024]);
        let root = read(fields, &bytes).unwrap();
        assert_eq!(root.children[0].name, "src/café");
        assert_eq!(child(child(&root.children[0], "Header"), "name").value, "“café”");
    }

    #[test]
    fn the_header_of_an_entry_is_unread_until_it_is_loaded() {
        let root = std::env::temp_dir().join(format!("dissect-lazy-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("a.tar");
        std::fs::write(&path, crate::testing::tar(&["a.txt"])).unwrap();
        let mut archive = crate::archive(&path).unwrap();
        let header = &archive.children[0].children[0];
        assert!(header.is_unread() && header.children.is_empty());
        let members = header.load(&path);
        archive.fill(&[0, 0], members);
        let header = &archive.children[0].children[0];
        assert!(!header.is_unread());
        assert_eq!(child(header, "mode").value, "0644");
        std::fs::remove_dir_all(&root).unwrap();
        assert!(crate::Field::new("a", "", 0..4).load(&path).is_empty());
    }

    #[test]
    fn numbers_may_be_negative_and_a_checksum_may_sum_signed_bytes() {
        assert_eq!(octal(&[0xFF; 8]), Some(u64::MAX));
        assert_eq!(octal(&[0x80, 0, 0, 0, 0, 0, 1, 0]), Some(256));
        let mut block = header("caf\u{e9}", b'0', 0);
        let sum: i32 = block.iter().enumerate().fold(0, |sum, (k, &b)| {
            sum + i32::from(if (148..156).contains(&k) { b' ' as i8 } else { b as i8 })
        });
        block[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        assert!(valid(&block));
        block[0] = b'd';
        assert!(!valid(&block));
    }
}
